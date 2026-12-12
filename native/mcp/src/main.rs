#[path = "../../panel_open.rs"]
mod panel_open;
mod panels;
mod polls;
mod resource;
mod rpc;
mod schema;
mod tools;
mod turns;

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;

use panels::{Panels, Read};
use polls::Polls;
use rpc::{Command, Message};
use serde_json::Value;
use tools::Call;

pub(crate) enum Event {
    Input(Value),
    Changed(polls::Change),
    End(io::Result<()>),
}

struct Server {
    resource: resource::Cache,
    panels: Panels,
    polls: Polls,
}

fn main() -> io::Result<()> {
    let home = std::env::home_dir()
        .ok_or_else(|| io::Error::other("Home directory unavailable"))?
        .join(".codex");
    let bridge = std::env::current_exe()?.with_file_name("panel.js");
    let session_home = std::env::var_os("CODEX_HOME")
        .filter(|path| !path.is_empty())
        .map_or_else(|| home.clone(), PathBuf::from);
    let (sender, receiver) = mpsc::channel();
    let input = sender.clone();
    thread::Builder::new()
        .name("workflow-stdin".to_owned())
        .spawn(move || read_input(&input))?;
    let mut server = Server {
        resource: resource::Cache::new(&home, bridge),
        panels: Panels::new(home.join("workflow-panels"), session_home.join("sessions")),
        polls: Polls::new(sender),
    };
    let mut output = io::BufWriter::new(io::stdout().lock());
    loop {
        let event = match server.polls.next_timeout() {
            Some(timeout) => receiver.recv_timeout(timeout),
            None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let mut changed = None;
        match event {
            Ok(Event::Input(value)) => {
                if let Some(message) = Message::parse(value)
                    && let Some(reply) = server.handle(message)
                {
                    send(&mut output, &reply)?;
                }
            }
            Ok(Event::Changed(path)) => changed = Some(path),
            Ok(Event::End(result)) => return result,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        for (id, result) in server.polls.complete(changed.as_ref(), &server.panels) {
            send(&mut output, &rpc::response(id, Ok(result)))?;
        }
    }
}

impl Server {
    fn handle(&mut self, message: Message) -> Option<rpc::Response<'_>> {
        let (id, command) = match message {
            Message::Request { id, command } => (id, command),
            Message::Cancel(id) => {
                self.polls.cancel(&id);
                return None;
            }
        };
        let reply = match command {
            Err(error) => Err(error),
            Ok(Command::Immediate(value)) => Ok(value),
            Ok(Command::Static(result)) => {
                return Some(rpc::Response::Raw {
                    jsonrpc: "2.0",
                    id,
                    result,
                });
            }
            Ok(Command::Resource) => match self.resource.read() {
                Ok(result) => {
                    return Some(rpc::Response::Raw {
                        jsonrpc: "2.0",
                        id,
                        result,
                    });
                }
                Err(error) => Err(rpc::error(-32603, error)),
            },
            Ok(Command::Tool(call)) => {
                let (id, value) = self.tool(id, call)?;
                return Some(rpc::response(id, Ok(value)));
            }
        };
        Some(rpc::response(id, reply))
    }

    fn tool(&mut self, id: Value, call: Result<Call, String>) -> Option<(Value, Value)> {
        let result = match call {
            Err(error) => return Some((id, tools::error(error))),
            Ok(Call::Open(args)) => self.panels.open(&args.run, args.reopen),
            Ok(Call::Release(args)) => self.panels.release(args),
            Ok(Call::Read(args)) => match self.panels.read(args) {
                Ok(Read::Ready(result)) => Ok(result),
                Ok(Read::Wait { run, after }) => {
                    return self.polls.start(id, (run, after), &self.panels);
                }
                Err(error) => Err(error),
            },
        };
        Some((id, result.unwrap_or_else(tools::error)))
    }
}

fn read_input(sender: &Sender<Event>) {
    let result = read_lines(sender, io::stdin().lock());
    if sender.send(Event::End(result)).is_err() {
        // The output connection has already closed.
    }
}

fn read_lines(sender: &Sender<Event>, mut input: impl BufRead) -> io::Result<()> {
    let mut line = String::new();
    while input.read_line(&mut line)? != 0 {
        if let Ok(value) = serde_json::from_str(&line)
            && sender.send(Event::Input(value)).is_err()
        {
            break;
        }
        // Avoid retaining storage for unusually large requests for the life of the MCP process.
        if line.capacity() > 256 * 1024 {
            line = String::new();
        } else {
            line.clear();
        }
    }
    Ok(())
}

fn send(output: &mut impl Write, value: &rpc::Response<'_>) -> io::Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")?;
    output.flush()
}
