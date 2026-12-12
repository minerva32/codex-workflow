mod support;

use std::fs;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};
use support::{
    Client, FIRST_MAIN, KEY, NEXT_MAIN, ROTATED_KEY, ROTATED_URL, URI, URL, atomic_write, observe,
};

#[test]
fn opens_desktop_only_once_until_the_user_requests_it_again() {
    let mut client = Client::start();
    let events = client.directory.join("app-events.jsonl");
    fs::write(&events, "{\"mode\":\"inline\"}\n{partial\n").unwrap();
    let marker = client.directory.join("desktop-opened");
    assert_eq!(client.open(ROTATED_URL)["isError"], true);
    assert!(
        !marker.exists(),
        "invalid URL must leave the first open available"
    );

    let first = client.open(URL);
    let run = first["_meta"]["run"].clone();
    assert!(run["panelId"].is_string());
    let duplicate = client.open(URL);
    assert_eq!(duplicate["isError"], true);
    assert!(duplicate.get("_meta").is_none());
    assert_eq!(
        client.tool("release_workflow_panel", run),
        json!({"content": []})
    );

    client.restart();
    assert_eq!(client.open(URL)["isError"], true);
    let explicit = client.reopen(URL);
    assert!(explicit["_meta"]["run"]["panelId"].is_string());
    assert_ne!(
        explicit["_meta"]["run"]["panelId"],
        first["_meta"]["run"]["panelId"]
    );

    fs::remove_file(&marker).unwrap();
    fs::write(&events, "{\"mode\":\"fullscreen\"}\n").unwrap();
    assert_eq!(
        client.open(URL)["isError"],
        true,
        "migrate a closed tab from an older install"
    );
    assert!(marker.exists());
}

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
fn reads_first_exact_main_and_applies_the_limit_after_lossy_decoding() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let args = observe(&opened["_meta"]["run"], None);
    let snapshot = client.directory.join("workflow.html");
    let read = |client: &mut Client| client.tool("read_workflow_snapshot", args.clone());

    fs::write(
        &snapshot,
        [
            b"</main><main id='ignored'>\xf0\x90\x80<main>\x80".as_slice(),
            "한<main>".as_bytes(),
            b"\xf0\x90\x80</main>\x80</main><main>later</main>",
        ]
        .concat(),
    )
    .unwrap();
    assert_eq!(
        read(&mut client),
        json!({"content": [], "structuredContent": {
            "main": "<main>�한<main>�</main>",
            "version": "f5832dea92f485fe7f6e7803105aff834940e872db87ef43080008eaa4a6f0f3"
        }})
    );

    let mut html = b"<main>".to_vec();
    html.resize(1024 * 1024 - "�</main>".len(), b'x');
    html.extend_from_slice(b"\xff</main>");
    fs::write(&snapshot, &html).unwrap();
    let exact = read(&mut client);
    assert_eq!(
        exact["structuredContent"]["main"].as_str().unwrap().len(),
        1024 * 1024
    );
    assert_eq!(
        exact["structuredContent"]["version"],
        "271d62192be05f6f449e40b640520d6211e332fcac4739820918eee8bca2e95b"
    );

    html.insert(b"<main>".len(), b'x');
    fs::write(&snapshot, &html).unwrap();
    assert_eq!(
        read(&mut client),
        json!({
            "content": [{"type": "text", "text": "Invalid workflow snapshot."}], "isError": true
        })
    );
}

#[test]
fn leaves_empty_presence_untouched_and_repairs_changed_markers() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let run = &opened["_meta"]["run"];
    let args = observe(run, None);
    let presence = client
        .directory
        .join("panel-presence")
        .join(run["panelId"].as_str().unwrap());
    let expected = client.tool("read_workflow_snapshot", args.clone());
    assert_eq!(expected["structuredContent"]["main"], FIRST_MAIN);

    let file = fs::File::options().write(true).open(&presence).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800))
        .unwrap();
    let modified = file.metadata().unwrap().modified().unwrap();
    drop(file);
    assert_eq!(
        client.tool("read_workflow_snapshot", args.clone()),
        expected
    );
    assert_eq!(
        fs::metadata(&presence).unwrap().modified().unwrap(),
        modified
    );

    fs::write(&presence, "stale contents").unwrap();
    assert_eq!(
        client.tool("read_workflow_snapshot", args.clone()),
        expected
    );
    assert_eq!(fs::metadata(&presence).unwrap().len(), 0);
    fs::remove_file(&presence).unwrap();
    assert_eq!(client.tool("read_workflow_snapshot", args), expected);
    assert_eq!(fs::metadata(&presence).unwrap().len(), 0);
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
        client.reopen(ROTATED_URL)["_meta"]["run"]["panelKey"],
        ROTATED_KEY
    );
}

#[test]
fn follows_real_turn_events_on_the_same_panel_until_its_own_plan_arrives() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let run = &opened["_meta"]["run"];
    assert_eq!(opened["_meta"]["main"], FIRST_MAIN);
    let snapshot = client.directory.join("workflow.html");
    let directory = client.directory.join("../../sessions/2026/12/01");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join(format!("rollout-{}.jsonl", support::THREAD));
    let started = chrono::Utc::now() + chrono::Duration::seconds(1);
    let event = |kind, id| {
        json!({"type":"event_msg","timestamp":started.to_rfc3339(),"payload":{"type":kind,"turn_id":id}}).to_string()
    };
    use std::io::Write as _;
    let mut log = fs::File::create(log).unwrap();
    write!(log, "{}", event("task_started", "follow-up")).unwrap();
    let read = |client: &mut Client| {
        client.tool("read_workflow_snapshot", observe(run, None))["structuredContent"]["main"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        read(&mut client),
        FIRST_MAIN,
        "partial JSONL is not an event"
    );
    let pending = client.request("tools/call", json!({"name": "read_workflow_snapshot", "arguments": observe(run, Some(&opened["_meta"]["version"]))}));
    client.rpc("ping", json!({}));
    writeln!(log, "\n{}", event("task_complete", "other")).unwrap();
    let updated = client.output.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(updated["id"], pending);
    assert!(
        updated["result"]["structuredContent"]["main"]
            .as_str()
            .unwrap()
            .contains("class=\"node in_progress\"")
    );
    let current = read(&mut client);
    assert!(current.contains("요청 검토"));
    assert!(current.contains("응답 전달"));
    assert!(!current.contains("새 지시"));
    writeln!(
        log,
        "{}",
        json!({
            "type":"event_msg","timestamp":started.to_rfc3339(),"payload":{
                "type":"item_completed","turn_id":"follow-up","item":{
                    "type":"McpToolCall","status":"completed","server":"codex_app",
                    "tool":"update_running_summary","arguments":{"labels":["WorkFlow <상태> 검증"]}
                }
            }
        })
    )
    .unwrap();
    assert!(read(&mut client).contains("WorkFlow &lt;상태&gt; 검증"));
    writeln!(log, "{}", event("turn_aborted", "follow-up")).unwrap();
    assert!(read(&mut client).contains("class=\"node cancelled\""));
    let next = event("task_started", "next-follow-up");
    writeln!(log, "{next}\n{}", event("task_complete", "next-follow-up")).unwrap();
    assert!(read(&mut client).contains("class=\"node completed\""));
    atomic_write(&snapshot, NEXT_MAIN);
    fs::File::open(&snapshot)
        .unwrap()
        .set_modified((started + chrono::Duration::seconds(1)).into())
        .unwrap();
    assert_eq!(read(&mut client), NEXT_MAIN);
}

#[test]
fn keeps_the_live_graph_until_a_revised_plan_answers_steering() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let run = &opened["_meta"]["run"];
    let directory = client.directory.join("../../sessions/2026/12/01");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join(format!("rollout-{}.jsonl", support::THREAD));
    let started = chrono::Utc::now() + chrono::Duration::seconds(1);
    let planned = started + chrono::Duration::seconds(2);
    let steered = started + chrono::Duration::seconds(3);
    let graph = |time: chrono::DateTime<chrono::Utc>, phase| {
        format!(
            "<main>\n  <!-- WorkFlow plan: {} -->\n<header class=\"top\"><p>WorkFlow</p><span>진행 중</span></header><h1>{phase}</h1></main>",
            time.timestamp_nanos_opt().unwrap()
        )
    };
    let board = client.directory.join("workflow.html");
    fs::write(&board, graph(planned, "기존 상세 단계")).unwrap();
    let evt = |when: chrono::DateTime<chrono::Utc>, payload| {
        json!({"type":"event_msg","timestamp":when.to_rfc3339(),"payload":payload}).to_string()
    };
    let msg = |id| json!({"type":"item_completed","turn_id":"active","item":{"type":"UserMessage","id":id,"client_id":id}});
    fs::write(
        &log,
        format!(
            "{}\n{}\n{}\n",
            evt(started, json!({"type":"task_started","turn_id":"active"})),
            evt(started, msg("original")),
            evt(steered, msg("add-on"))
        ),
    )
    .unwrap();
    let read = |client: &mut Client| {
        client.tool("read_workflow_snapshot", observe(run, None))["structuredContent"]["main"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let current = read(&mut client);
    assert!(current.contains("기존 상세 단계"));
    assert!(current.contains("추가 요청 검토 중"));
    fs::write(&board, graph(planned, "기존 작업 진행 갱신")).unwrap();
    assert!(read(&mut client).contains("추가 요청 검토 중"));
    let revised = graph(
        steered + chrono::Duration::seconds(1),
        "추가 단계가 반영된 그래프",
    );
    let revised = revised.replacen(
        "\n<header",
        "\n  <!-- WorkFlow request: add-on -->\n<header",
        1,
    );
    fs::write(&board, &revised).unwrap();
    let result = read(&mut client);
    assert!(result.contains("추가 단계가 반영된 그래프"));
    assert!(result.contains("추가 요청 반영 완료"));
}

#[test]
fn reconciles_an_authored_board_after_abort_and_preserves_completed_results() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let run = &opened["_meta"]["run"];
    let directory = client.directory.join("../../sessions/2026/12/01");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join(format!("rollout-{}.jsonl", support::THREAD));
    let now = chrono::Utc::now();
    let event = |kind, id| {
        json!({"type":"event_msg","timestamp":now.to_rfc3339(),"payload":{"type":kind,"turn_id":id}}).to_string()
    };
    let started = event("task_started", "authored");
    let ended = event("turn_aborted", "authored");
    fs::write(&log, format!("{started}\n{ended}\n")).unwrap();
    let revision = (now + chrono::Duration::milliseconds(200))
        .timestamp_nanos_opt()
        .unwrap();
    let board = format!(
        r#"<main>
  <!-- WorkFlow plan: {revision} -->
  <header class="top"><p>WorkFlow</p><span>2개 실행 중 · 1 / 4 완료</span></header>
  <button class="node completed" data-result="preserved result"><span class="state">완료</span></button>
  <button class="node verifying" data-result=""><span class="state">검증 중</span></button>
  <button class="node pending" data-result=""><span class="state">대기</span></button>
  <button class="node in_progress" data-result="partial"><span class="state">진행 중</span>
    <span class="node-name">WorkFlow &lt;상태&gt; &amp; 검증</span>
  </button></main>"#
    );
    let path = client.directory.join("workflow.html");
    atomic_write(&path, &board);
    let latest = client.tool("read_workflow_snapshot", observe(run, None));
    let main = latest["structuredContent"]["main"].as_str().unwrap();
    assert_eq!(main.matches("class=\"node cancelled\"").count(), 2);
    assert!(main.contains("class=\"node pending\"") && main.contains("preserved result"));
    assert!(main.contains("중단 · 1 / 4 완료"));
    assert!(main.contains("WorkFlow &lt;상태&gt; &amp; 검증"));
    assert!(!main.contains("data-result=\"partial\""));
    assert_eq!(fs::read_to_string(&path).unwrap(), board);
    let started = event("task_started", "completed");
    let ended = event("task_complete", "completed");
    atomic_write(&log, &format!("{started}\n{ended}\n"));
    let latest = client.tool("read_workflow_snapshot", observe(run, None));
    let main = latest["structuredContent"]["main"].as_str().unwrap();
    assert_eq!(main.matches("class=\"node blocked\"").count(), 2);
    assert!(main.contains("확인 필요 · 1 / 4 완료"));
    assert!(main.contains("preserved result"));
}

#[test]
fn distinguishes_short_turns_and_rewinds_a_replaced_transcript() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let run = &opened["_meta"]["run"];
    let directory = client.directory.join("../../sessions/2026/12/01");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("rollout-{}.jsonl", support::THREAD));
    let started = chrono::Utc::now() + chrono::Duration::seconds(5);
    let event = |kind, turn| {
        json!({"type":"event_msg","timestamp":started.to_rfc3339(),"payload":{"type":kind,"turn_id":turn}}).to_string()
    };
    let pair = |turn| {
        format!(
            "{}\n{}\n",
            event("task_started", turn),
            event("task_complete", turn)
        )
    };
    fs::write(&path, pair("a")).unwrap();
    let first = client.tool("read_workflow_snapshot", observe(run, None));
    use std::io::Write as _;
    write!(
        fs::OpenOptions::new().append(true).open(&path).unwrap(),
        "{}",
        pair("b")
    )
    .unwrap();
    let second = client.tool("read_workflow_snapshot", observe(run, None));
    assert_ne!(
        first["structuredContent"]["version"],
        second["structuredContent"]["version"]
    );
    let third = event("task_started", "c");
    atomic_write(
        &path,
        &format!("{third}\n{{\"filler\":\"{}\"}}\n", "x".repeat(2048)),
    );
    let result = client.tool("read_workflow_snapshot", observe(run, None));
    assert!(
        result["structuredContent"]["main"]
            .as_str()
            .unwrap()
            .contains("class=\"node in_progress\"")
    );
}

#[test]
fn preserves_release_across_restart_and_accepts_a_large_observation() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let old = &opened["_meta"]["run"];
    let old_id = old["panelId"].as_str().unwrap();
    let presence = client.directory.join("panel-presence");
    client.tool("read_workflow_snapshot", observe(old, None));
    assert!(presence.join(old_id).exists());
    assert_eq!(
        client.tool("release_workflow_panel", old.clone()),
        json!({"content": []})
    );
    client.restart();
    assert_eq!(
        client.tool("read_workflow_snapshot", observe(old, None))["structuredContent"]["main"],
        FIRST_MAIN
    );
    assert!(!presence.join(old_id).exists());
    let new = client.reopen(URL)["_meta"]["run"].clone();
    assert_ne!(new["panelId"], old["panelId"]);
    let mut argument = observe(&new, None);
    argument["observed"]["settled"] = json!((1..=501).collect::<Vec<_>>());
    assert_eq!(
        client.tool("read_workflow_snapshot", argument)["structuredContent"]["main"],
        FIRST_MAIN
    );
    assert!(presence.join(new["panelId"].as_str().unwrap()).exists());
    let observations = fs::read_to_string(client.directory.join("app-events.jsonl")).unwrap();
    let last: Value = serde_json::from_str(observations.lines().last().unwrap()).unwrap();
    assert_eq!(last["settled"].as_array().unwrap().len(), 500);
}

#[test]
fn requires_the_applied_workflow_plan_to_acknowledge_the_received_request() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let run = &opened["_meta"]["run"];
    let directory = client.directory.join("../../sessions/2026/12/01");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join(format!("rollout-{}.jsonl", support::THREAD));
    let started = chrono::Utc::now() + chrono::Duration::seconds(1);
    let planned = started + chrono::Duration::seconds(1);
    let steered = started + chrono::Duration::seconds(2);
    let resumed = started + chrono::Duration::seconds(3);
    let steered_again = started + chrono::Duration::seconds(4);
    let resumed_again = started + chrono::Duration::seconds(5);
    let revised_at = started + chrono::Duration::seconds(6);
    let evt = |when: chrono::DateTime<chrono::Utc>, payload| {
        json!({"type":"event_msg","timestamp":when.to_rfc3339(),"payload":payload}).to_string()
    };
    let msg = |id| json!({"type":"item_completed","turn_id":"follow-up","item":{"type":"UserMessage","id":id,"client_id":id}});
    let read = |client: &mut Client| {
        client.tool("read_workflow_snapshot", observe(run, None))["structuredContent"]["main"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    use std::io::Write as _;
    let mut handle = fs::File::create(&log).unwrap();
    writeln!(
        handle,
        "{}\n{}\n{}",
        evt(
            started,
            json!({"type":"task_started","turn_id":"follow-up"})
        ),
        evt(started, msg("first")),
        evt(steered, msg("steering"))
    )
    .unwrap();
    let during_steer = read(&mut client);
    assert!(during_steer.contains("추가 요청 검토 중"));
    assert!(during_steer.contains("추가 요청을 확인하고 있습니다."));

    writeln!(
        handle,
        "{}",
        evt(
            resumed,
            json!({
                "type":"item_completed","turn_id":"follow-up","item":{
                    "type":"McpToolCall","status":"completed","server":"codex_app",
                    "tool":"update_running_summary","arguments":{"labels":["후속 작업 진행"]}
                }
            })
        )
    )
    .unwrap();
    let after_summary = read(&mut client);
    assert!(after_summary.contains("후속 작업 진행"));
    assert!(after_summary.contains("추가 요청 검토 중"));
    assert!(!after_summary.contains("추가 요청 반영 완료"));

    writeln!(handle, "{}", evt(steered_again, msg("steering-2"))).unwrap();
    let during_second_steer = read(&mut client);
    assert!(during_second_steer.contains("추가 요청 검토 중"));
    assert!(during_second_steer.contains("추가 요청을 확인하고 있습니다."));

    writeln!(
        handle,
        "{}",
        evt(
            resumed_again,
            json!({"type":"item_completed","turn_id":"follow-up","item":{"type":"CommandExecution"}})
        )
    )
    .unwrap();
    let after_command = read(&mut client);
    assert!(after_command.contains("추가 요청 검토 중"));
    assert!(!after_command.contains("추가 요청 반영 완료"));

    let graph = |time: chrono::DateTime<chrono::Utc>, phase| {
        format!(
            "<main>\n  <!-- WorkFlow plan: {} -->\n<header class=\"top\"><p>WorkFlow</p><span>진행 중</span></header><h1>{phase}</h1></main>",
            time.timestamp_nanos_opt().unwrap()
        )
    };
    let board = client.directory.join("workflow.html");
    atomic_write(&board, &graph(planned, "이전 계획"));
    let stale_authored = read(&mut client);
    assert!(stale_authored.contains("이전 계획"));
    assert!(stale_authored.contains("추가 요청 검토 중"));

    let acknowledge = |at, id| {
        graph(at, "수정 반영 계획").replacen(
            "\n<header",
            &format!("\n  <!-- WorkFlow request: {id} -->\n<header"),
            1,
        )
    };
    let revised = graph(revised_at, "별개 계획 발행");
    atomic_write(&board, &revised);
    assert!(read(&mut client).contains("추가 요청 검토 중"));
    atomic_write(&board, &acknowledge(revised_at, "steering"));
    assert!(read(&mut client).contains("추가 요청 검토 중"));
    atomic_write(&board, &acknowledge(steered_again, "steering-2"));
    assert!(read(&mut client).contains("추가 요청 검토 중"));

    atomic_write(&board, &acknowledge(revised_at, "steering-2"));
    let applied = read(&mut client);
    assert!(applied.contains("수정 반영 계획"));
    assert!(applied.contains("추가 요청 반영 완료"));
    assert!(!applied.contains("추가 요청 검토 중"));
    writeln!(
        handle,
        "{}",
        evt(revised_at + chrono::Duration::seconds(1), msg("steering-3"))
    )
    .unwrap();
    let newer = read(&mut client);
    assert!(!newer.contains("추가 요청 반영 완료"));
    assert!(newer.contains("추가 요청 검토 중"));
}

#[test]
fn wakes_waiting_reads_within_one_second_when_initial_transcript_is_created() {
    let mut client = Client::start();
    let opened = client.open(URL);
    let run = &opened["_meta"]["run"];
    let version = &opened["_meta"]["version"];
    let arguments = observe(run, Some(version));
    let read = json!({"name": "read_workflow_snapshot", "arguments": arguments});
    let first = client.request("tools/call", read.clone());
    let second = client.request("tools/call", read);
    assert_eq!(client.rpc("ping", json!({})), json!({}));

    let sessions = client.directory.join("../../sessions");
    let day = sessions.join("2026/12/03");
    let transcript = day.join(format!("rollout-{}.jsonl", support::THREAD));
    let started = chrono::Utc::now() + chrono::Duration::seconds(1);
    let line = json!({
        "type":"event_msg",
        "timestamp":started.to_rfc3339(),
        "payload":{"type":"task_started","turn_id":"initial-absent-dir"}
    })
    .to_string();

    let created = Instant::now();
    fs::create_dir_all(&day).unwrap();
    fs::write(&transcript, format!("{line}\n")).unwrap();
    let mut responses = [
        client.output.recv_timeout(Duration::from_secs(1)).unwrap(),
        client.output.recv_timeout(Duration::from_secs(1)).unwrap(),
    ];
    assert!(
        created.elapsed() < Duration::from_secs(1),
        "initial transcript creation with new sessions dir should wake polls within 1s"
    );
    responses.sort_by_key(|response| response["id"].as_u64().unwrap());
    for (response, id) in responses.iter().zip([first, second]) {
        assert_eq!(response["id"], id);
        let main = response["result"]["structuredContent"]["main"]
            .as_str()
            .unwrap();
        assert!(main.contains("class=\"node in_progress\""));
        assert_ne!(&response["result"]["structuredContent"]["version"], version);
    }

    fs::remove_file(&transcript).unwrap();
    let history = sessions.join("2025/01/01");
    fs::create_dir_all(&history).unwrap();
    fs::write(
        history.join("rollout-00000000-0000-0000-0000-000000000000.jsonl"),
        "{}\n",
    )
    .unwrap();
    client.restart();
    let reopened = client.reopen(URL);
    let run = &reopened["_meta"]["run"];
    let version = &reopened["_meta"]["version"];
    let pending = client.request(
        "tools/call",
        json!({"name": "read_workflow_snapshot", "arguments": observe(run, Some(version))}),
    );
    assert_eq!(client.rpc("ping", json!({})), json!({}));

    let created = Instant::now();
    fs::write(&transcript, format!("{line}\n")).unwrap();
    let reply = client.output.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(
        created.elapsed() < Duration::from_secs(1),
        "initial transcript creation in existing sessions dir should wake poll within 1s"
    );
    assert_eq!(reply["id"], pending);
    assert!(
        reply["result"]["structuredContent"]["main"]
            .as_str()
            .unwrap()
            .contains("class=\"node in_progress\"")
    );
}

#[test]
fn refreshes_mcp_app_resource_after_same_size_same_mtime_atomic_replacements() {
    let mut client = Client::start();
    let template = client
        .directory
        .join("../../skills/workflow-panel/scripts/workflow.html");
    let bridge = client.directory.join("../../../panel.js");
    let read = |client: &mut Client| client.rpc("resources/read", json!({"uri": URI}));
    let initial = read(&mut client);
    assert_eq!(read(&mut client), initial);

    for (path, replacement, expected) in [
        (
            &template,
            "<body><!-- workfl0w --></body>",
            "<!-- workfl0w --><script>",
        ),
        (
            &bridge,
            r#"window.bridge = '!& </script>'"#,
            r#"window.bridge = '!& <\/script>'"#,
        ),
    ] {
        let original = fs::metadata(path).unwrap();
        assert_eq!(original.len(), replacement.len() as u64);
        let mtime = original.modified().unwrap();
        let temp = path.with_extension("next");
        fs::write(&temp, replacement).unwrap();
        fs::File::options()
            .write(true)
            .open(&temp)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        fs::rename(temp, path).unwrap();
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), mtime);

        let updated = read(&mut client);
        assert!(
            updated["contents"][0]["text"]
                .as_str()
                .unwrap()
                .contains(expected)
        );
    }

    fs::remove_file(&bridge).unwrap();
    let id = client.request("resources/read", json!({"uri": URI}));
    let missing = client.output.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(missing["id"], id);
    assert_eq!(missing["error"]["code"], -32603);

    let prefix = "x".repeat(64 * 1024);
    for js in [format!("{prefix}a"), prefix.clone(), format!("{prefix}b")] {
        fs::write(&bridge, &js).unwrap();
        let restored = read(&mut client);
        assert!(
            restored["contents"][0]["text"]
                .as_str()
                .unwrap()
                .contains(&format!("<script>{js}</script>"))
        );
        assert_eq!(read(&mut client), restored);
    }
}

#[test]
fn carries_the_existing_graph_only_across_verified_turn_lineage() {
    use std::io::Write as _;
    let mut client = Client::start();
    let run = client.open(URL)["_meta"]["run"].clone();
    let directory = client.directory.join("../../sessions/2026/12/01");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join(format!("rollout-{}.jsonl", support::THREAD));
    let mut file = fs::File::create(log).unwrap();
    let start = chrono::Utc::now() + chrono::Duration::seconds(1);
    let mut emit = |seconds, payload| {
        let at = start + chrono::Duration::seconds(seconds);
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","timestamp":at.to_rfc3339(),"payload":payload})
        )
        .unwrap();
    };
    let turn = |id, parent, root, trigger| {
        json!({"type":"task_started","turn_id":id,"turn_attribution":{
            "turn_id":id,"parent_turn_id":parent,"root_turn_id":root,"turn_trigger":trigger
        }})
    };
    let board = |seconds, title| {
        let at = start + chrono::Duration::seconds(seconds);
        format!(
            "<main>\n  <!-- WorkFlow plan: {} -->\n<header class=\"top\"><p>WorkFlow</p><span>1개 실행 중 · 1 / 2 완료</span></header><h1>{title}</h1><button class=\"node completed\" data-result=\"검증한 산출물\"></button><button class=\"node in_progress\" data-attempt=\"2\" data-history=\"앞선 실패\" data-result=\"\"><span class=\"state\">진행 중</span></button></main>",
            at.timestamp_nanos_opt().unwrap()
        )
    };
    let path = client.directory.join("workflow.html");
    let read = |client: &mut Client| {
        client.tool("read_workflow_snapshot", observe(&run, None))["structuredContent"]["main"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    emit(0, turn("original", None, "original", "composer"));
    let before = board(1, "중단 전 계획");
    atomic_write(&path, &before);
    assert_eq!(read(&mut client), before);

    emit(
        2,
        json!({"type":"turn_aborted","turn_id":"original","reason":"interrupted"}),
    );
    let stopped = read(&mut client);
    assert!(stopped.contains("node cancelled"));
    assert!(stopped.contains("검증한 산출물"));

    emit(3, turn("resume", Some("original"), "original", "goal"));
    assert_eq!(read(&mut client), before);
    client.restart();
    assert_eq!(read(&mut client), before);
    emit(
        4,
        json!({"type":"turn_aborted","turn_id":"resume","reason":"interrupted"}),
    );
    emit(5, turn("resume-again", Some("resume"), "original", "goal"));
    assert_eq!(read(&mut client), before);
    let revised = board(6, "재개 후 계획");
    atomic_write(&path, &revised);
    assert_eq!(read(&mut client), revised);

    emit(
        7,
        json!({"type":"turn_aborted","turn_id":"resume-again","reason":"interrupted"}),
    );
    emit(8, turn("new", None, "new", "composer"));
    let unrelated = read(&mut client);
    assert!(unrelated.contains("현재 요청"));
    assert!(!unrelated.contains("검증한 산출물"));
    emit(9, json!({"type":"task_complete","turn_id":"new"}));
    emit(
        10,
        turn("unlinked-goal", Some("wrong-parent"), "new", "goal"),
    );
    assert!(read(&mut client).contains("현재 요청"));
}
