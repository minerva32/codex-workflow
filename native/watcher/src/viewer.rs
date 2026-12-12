use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, ErrorKind, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use tiny_http::{Header, Method, Response, Server};
use uuid::Uuid;

use crate::store::{read_json_if_present, write_json};
use crate::write_stdout;

const MOBILE_QUERY: &str = "?mobile=1";

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Viewer {
    #[serde(default)]
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    panel_key: Option<String>,
}

pub(crate) fn open(directory: &Path, html: &Path) -> Result<String> {
    let state_path = directory.join("viewer.json");
    let mut viewer = read_json_if_present::<Viewer>(&state_path)?.unwrap_or_default();
    let key = viewer.panel_key.take().filter(|key| !key.is_empty());
    let reachable = is_reachable(&viewer.url);
    if !reachable {
        viewer = start(html)?;
    }

    if !reachable || key.is_none() {
        viewer.panel_key = Some(key.unwrap_or_else(|| Uuid::new_v4().to_string()));
        write_json(&state_path, &viewer)?;
    }
    Ok(viewer.url)
}

pub(crate) fn mobile_url(url: &str) -> String {
    format!(
        "{}{MOBILE_QUERY}",
        url.replacen("127.0.0.1", "localhost", 1)
    )
}

fn matches_route(target: &str, route: &str) -> bool {
    match target.strip_prefix(route) {
        Some("" | MOBILE_QUERY) => true,
        Some(query) => query.strip_prefix("?mobile=1&_wf=").is_some_and(|nonce| {
            (1..=20).contains(&nonce.len()) && nonce.bytes().all(|byte| byte.is_ascii_digit())
        }),
        None => false,
    }
}

fn start(html: &Path) -> Result<Viewer> {
    let mut child = Command::new(env::current_exe()?)
        .arg("--detach")
        .arg("--serve")
        .arg(html)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut line = String::new();
    let pipe = child
        .stdout
        .take()
        .context("Missing viewer response pipe")?;
    let read = BufReader::new(pipe).read_line(&mut line);
    if matches!(read, Ok(0)) {
        let status = child.wait()?;
        anyhow::bail!("Loopback viewer could not start ({status}).");
    }
    read?;
    Ok(serde_json::from_str(&line)?)
}

fn is_reachable(url: &str) -> bool {
    let Some((port, route)) = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|url| url.split_once('/'))
    else {
        return false;
    };
    let Some(token) = route.strip_suffix("/workflow") else {
        return false;
    };
    if token.len() != 27
        || !token.bytes().all(|character| {
            character.is_ascii_alphanumeric() || character == b'_' || character == b'-'
        })
    {
        return false;
    }
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    let timeout = Duration::from_secs(1);
    let probe = |method| -> std::io::Result<Option<u16>> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        write!(
            stream,
            "{method} /{route}{MOBILE_QUERY} HTTP/1.0\r\nHost: {address}\r\n\r\n"
        )?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        let mut status = line.split_ascii_whitespace();
        Ok(match (status.next(), status.next()) {
            (Some("HTTP/1.0" | "HTTP/1.1"), Some(code)) if code.len() == 3 => code.parse().ok(),
            _ => None,
        })
    };
    match probe("HEAD") {
        Ok(Some(200)) => true,
        // Older native viewers return 404 for HEAD. Python viewers return 501.
        Ok(Some(404 | 501)) => matches!(probe("GET"), Ok(Some(200))),
        _ => false,
    }
}

pub(crate) fn serve(path: &Path) -> Result<()> {
    let mut token = [0; 20];
    getrandom::fill(&mut token).map_err(|error| anyhow!("Generating viewer token: {error}"))?;
    let route = format!("/{}/workflow", URL_SAFE_NO_PAD.encode(token));
    let server = Server::http((Ipv4Addr::LOCALHOST, 0)).map_err(anyhow::Error::msg)?;
    let address = server
        .server_addr()
        .to_ip()
        .context("Missing loopback address")?;
    let host = address.to_string();
    let mobile_host = format!("localhost:{}", address.port());
    let url = format!("http://{host}{route}");
    write_stdout(&Viewer {
        url,
        panel_key: None,
    })?;

    let headers = [
        ("Content-Type", "text/html; charset=utf-8"),
        ("Cache-Control", "no-store"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
    ]
    .map(|(name, value)| Header::from_bytes(name, value));
    ensure!(
        headers.iter().all(Result::is_ok),
        "Invalid loopback response header."
    );
    while let Some(request) = server.recv_timeout(Duration::from_secs(900))? {
        let request_host = request
            .headers()
            .iter()
            .find(|header| header.field.equiv("Host"));
        let response = if matches!(request.method(), Method::Get | Method::Head)
            && matches_route(request.url(), &route)
            && request_host.is_some_and(|header| {
                let value = header.value.as_str();
                value == host || value == mobile_host
            }) {
            let response = if request.method() == &Method::Head {
                fs::metadata(path).and_then(|metadata| {
                    if !metadata.is_file() {
                        return Err(ErrorKind::InvalidInput.into());
                    }
                    let metadata = fs::File::open(path)?.metadata()?;
                    if !metadata.is_file() {
                        return Err(ErrorKind::InvalidInput.into());
                    }
                    let length = usize::try_from(metadata.len()).ok();
                    Ok(Response::new(
                        200.into(),
                        Vec::new(),
                        Cursor::new(Vec::new()),
                        length,
                        None,
                    ))
                })
            } else {
                fs::read(path).map(Response::from_data)
            };
            match response {
                Ok(response) => headers
                    .iter()
                    .flatten()
                    .cloned()
                    .fold(response, Response::with_header)
                    .with_chunked_threshold(512 * 1024),
                Err(_) => Response::from_data(Vec::new()).with_status_code(500),
            }
        } else {
            Response::from_data(Vec::new()).with_status_code(404)
        };
        match request.respond(response) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::BrokenPipe | ErrorKind::ConnectionReset
                ) => {}
            Err(error) => eprintln!("Loopback viewer response failed: {error}"),
        }
    }
    Ok(())
}
