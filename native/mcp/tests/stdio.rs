mod support;

use std::fs;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{
    Client, FIRST_MAIN, KEY, NEXT_MAIN, ROTATED_KEY, ROTATED_URL, URI, URL, atomic_write, observe,
};

#[test]
fn negotiates_legacy_protocol_and_delivers_the_mcp_app_resource() {
    let mut client = Client::start();
    for (requested, negotiated) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-03-26"),
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("unknown", "2025-11-25"),
    ] {
        let initialized = client.rpc("initialize", json!({
            "protocolVersion": requested, "capabilities": {}, "clientInfo": {"name": "test", "version": "1"},
        }));
        assert_eq!(initialized["protocolVersion"], negotiated);
        assert_eq!(initialized["serverInfo"]["name"], "workflow_dag");
    }
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let tools = client.rpc("tools/list", json!({}));
    let open = &tools["tools"][0];
    assert_eq!(open["_meta"]["ui"]["visibility"], json!(["model"]));
    assert_eq!(open["_meta"]["ui"]["resourceUri"], URI);
    assert_eq!(open["_meta"]["ui/resourceUri"], URI);
    assert_eq!(
        open["_meta"]["openai/ui"]["preferredModelDisplayMode"],
        "fullscreen"
    );
    for index in [1, 2] {
        assert_eq!(
            tools["tools"][index]["_meta"]["ui"]["visibility"],
            json!(["app"])
        );
    }
    assert_eq!(
        client.rpc("resources/list", json!({}))["resources"][0]["uri"],
        URI
    );
    let resource = client.rpc(
        "resources/read",
        json!({"uri": open["_meta"]["ui"]["resourceUri"]}),
    );
    let content = &resource["contents"][0];
    assert_eq!(content["mimeType"], "text/html;profile=mcp-app");
    assert_eq!(
        content["_meta"]["openai/ui"]["availableDisplayModes"],
        json!(["fullscreen"])
    );
    assert_eq!(
        content["text"],
        r#"<body><main id="workflow-loading" role="status">WorkFlow 연결 중…</main><script>window.bridge = '$& <\/script>'</script></body>"#
    );
}

#[test]
fn delivers_atomic_updates_to_concurrent_reads_and_keeps_released_presence_removed() {
    let mut client = Client::start();
    let opened = client.open(URL);
    assert_eq!(opened["_meta"]["main"], FIRST_MAIN);
    let run = &opened["_meta"]["run"];
    let version = &opened["_meta"]["version"];
    let presence = client
        .directory
        .join("panel-presence")
        .join(run["panelId"].as_str().unwrap());
    let arguments = observe(run, Some(version));
    let read = json!({"name": "read_workflow_snapshot", "arguments": arguments});
    let first = client.request("tools/call", read.clone());
    let second = client.request("tools/call", read);
    assert_eq!(client.rpc("ping", json!({})), json!({}));
    assert!(presence.is_file());
    let observations = fs::read_to_string(client.directory.join("app-events.jsonl")).unwrap();
    let observations: Vec<Value> = observations
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(observations.len(), 1);
    assert_eq!(observations[0]["mode"], "fullscreen");
    assert_eq!(observations[0]["running"], json!([1]));
    assert_eq!(
        client.tool("release_workflow_panel", run.clone()),
        json!({"content": []})
    );
    assert!(!presence.exists());
    let written = Instant::now();
    atomic_write(&client.directory.join("workflow.html"), NEXT_MAIN);
    let mut responses = [
        client.output.recv_timeout(Duration::from_secs(2)).unwrap(),
        client.output.recv_timeout(Duration::from_secs(2)).unwrap(),
    ];
    responses.sort_by_key(|response| response["id"].as_u64().unwrap());
    for (response, id) in responses.iter().zip([first, second]) {
        assert_eq!(response["id"], id);
        assert_eq!(response["result"]["structuredContent"]["main"], NEXT_MAIN);
        assert_ne!(&response["result"]["structuredContent"]["version"], version);
    }
    assert!(
        written.elapsed() < Duration::from_secs(4),
        "atomic replacement should wake the polls before the 6.5-second deadline"
    );
    client.tool("read_workflow_snapshot", observe(run, None));
    assert!(!presence.exists());
}

#[test]
fn honors_panel_key_across_url_rotation_and_returns_empty_after_an_idle_wait() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let run = &opened["_meta"]["run"];
    let version = &opened["_meta"]["version"];
    atomic_write(
        &client.directory.join("viewer.json"),
        &json!({"url": ROTATED_URL, "panelKey": KEY}).to_string(),
    );
    let stale = client.open(URL);
    assert_eq!(stale["isError"], true);
    assert_eq!(
        stale["content"][0]["text"],
        "This workflow viewer is no longer current."
    );
    assert_eq!(
        client.tool("read_workflow_snapshot", observe(run, None))["structuredContent"]["main"],
        FIRST_MAIN
    );
    let start = Instant::now();
    let idle = client.tool("read_workflow_snapshot", observe(run, Some(version)));
    assert!(
        start.elapsed() >= Duration::from_secs(6),
        "idle wait returned too early"
    );
    assert_eq!(
        idle["structuredContent"],
        json!({"version": version, "main": ""})
    );
    let pending = client.request(
        "tools/call",
        json!({"name": "read_workflow_snapshot", "arguments": observe(run, Some(version))}),
    );
    client.rpc("ping", json!({}));
    atomic_write(
        &client.directory.join("viewer.json"),
        &json!({"url": ROTATED_URL, "panelKey": ROTATED_KEY}).to_string(),
    );
    let rejected = client.output.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(rejected["id"], pending);
    assert_eq!(rejected["result"]["isError"], true);
    assert_eq!(
        rejected["result"]["content"][0]["text"],
        "This workflow viewer is no longer current."
    );
    assert_eq!(
        client.open(ROTATED_URL)["_meta"]["run"]["panelKey"],
        ROTATED_KEY
    );
}
