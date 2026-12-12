"""Register WorkFlow in a temporary Codex profile and exercise the installed components."""
import argparse
import json
import os
from pathlib import Path
from select import select
import shutil
import signal
import subprocess
import tempfile
from urllib.parse import urlsplit
from urllib.request import urlopen
from uuid import uuid4


def tool_message(number, method, params):
    return {"jsonrpc": "2.0", "id": number, "method": method, "params": params}


def read_mcp(plugin, env, thread, viewer_url, snapshot):
    manifest = json.loads((plugin / "mcp.json").read_text())
    launcher = manifest["mcpServers"]["workflow_dag"]
    args = {"threadId": thread, "viewerUrl": viewer_url}
    requests = [
        tool_message(1, "initialize", {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "WorkFlow install smoke", "version": "1"},
        }),
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        tool_message(2, "resources/read", {"uri": "ui://workflow-dag/panel.html"}),
        tool_message(3, "tools/call", {"name": "open_workflow", "arguments": args}),
        tool_message(4, "tools/call", {"name": "open_workflow", "arguments": args}),
        tool_message(5, "tools/call", {"name": "open_workflow", "arguments": {**args, "reopen": True}}),
    ]
    with subprocess.Popen(
        [launcher["command"], *launcher["args"]], cwd=plugin, env=env,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as process:
        results = {}
        def send(request):
            process.stdin.write(json.dumps(request) + "\n")
            process.stdin.flush()
            if "id" not in request:
                return
            assert select([process.stdout], [], [], 10)[0], "MCP response timed out"
            response = json.loads(process.stdout.readline())
            assert "error" not in response, response.get("error")
            assert response["id"] == request["id"]
            results[response["id"]] = response["result"]

        try:
            for request in requests:
                send(request)
            read_args = {
                **results[5]["_meta"]["run"],
                "observed": {"running": [], "done": 0, "scroll": 0},
            }
            send(tool_message(6, "tools/call", {"name": "read_workflow_snapshot", "arguments": read_args}))
            before = results[6]["structuredContent"]
            metadata = snapshot.stat()
            original = snapshot.read_bytes()
            changed = original.replace(b"Installed stage", b"Refreshed stage")
            assert changed != original and len(changed) == len(original)
            replacement = snapshot.with_suffix(".next")
            replacement.write_bytes(changed)
            os.utime(replacement, ns=(metadata.st_atime_ns, metadata.st_mtime_ns))
            replacement.replace(snapshot)
            send(tool_message(7, "tools/call", {"name": "read_workflow_snapshot", "arguments": read_args}))
            after = results[7]["structuredContent"]
            assert before["version"] != after["version"] and "Refreshed stage" in after["main"]
            if results[5]["_meta"]["backend"] == "Node.js MCP":
                read_args["observed"]["mode"] = "fullscreen"
                marker = snapshot.parent / "panel-presence" / read_args["panelId"]
                send(tool_message(8, "tools/call", {"name": "read_workflow_snapshot", "arguments": read_args}))
                os.utime(marker, ns=(1_000_000_000, 1_000_000_000))
                send(tool_message(9, "tools/call", {"name": "read_workflow_snapshot", "arguments": read_args}))
                assert marker.stat().st_mtime_ns == 1_000_000_000
                marker.unlink()
                send(tool_message(10, "tools/call", {"name": "read_workflow_snapshot", "arguments": read_args}))
                assert marker.read_bytes() == b""
                send(tool_message(11, "tools/call", {
                    "name": "release_workflow_panel", "arguments": results[5]["_meta"]["run"],
                }))
                send(tool_message(12, "tools/call", {"name": "read_workflow_snapshot", "arguments": read_args}))
                assert not marker.exists()
                opened = snapshot.parent / "desktop-opened"
                opened.unlink()
                (snapshot.parent / "app-events.jsonl").write_bytes(
                    b"!" * (64 * 1024 - 4) + b'\n{"m\\u006fde":"fullscreen"}'
                )
                send(tool_message(13, "tools/call", {"name": "open_workflow", "arguments": args}))
                assert results[13]["isError"] and opened.is_file()
                replacement.write_bytes(b"\xff<main>Invalid \xe2 value</main>\xff<main>later</main>")
                replacement.replace(snapshot)
                send(tool_message(14, "tools/call", {"name": "read_workflow_snapshot", "arguments": read_args}))
                assert results[14]["structuredContent"]["main"] == "<main>Invalid \ufffd value</main>"
                replacement.write_bytes(b"<main>" + b"\x80" * (1024 * 1024 // 3 + 1) + b"</main>")
                replacement.replace(snapshot)
                send(tool_message(15, "tools/call", {"name": "read_workflow_snapshot", "arguments": read_args}))
                assert results[15]["isError"]
        finally:
            process.terminate()
            process.wait(timeout=5)
    return results


def smoke_test(source, profile, mode):
    codex = profile / ".codex"
    skills = codex / "skills"
    thread = str(uuid4())
    env = {**os.environ, "HOME": str(profile), "CODEX_HOME": str(codex), "CODEX_THREAD_ID": thread}
    env.pop("WORKFLOW_USE_LEGACY", None)
    if mode == "upgrade":
        env["WORKFLOW_USE_LEGACY"] = "1"
    for name in ("workflow-panel", "workflow-mobile"):
        shutil.copytree(source / "skills" / name, skills / name)
    scripts = skills / "workflow-panel/scripts"
    if mode != "legacy":
        shutil.copy2(source / "workflow-dag/dist/workflow", scripts / "workflow-native")

    def codex_json(*args):
        output = subprocess.check_output(["codex", "plugin", *args, "--json"], env=env, text=True, timeout=30)
        return json.loads(output)

    codex_json("marketplace", "add", str(source))
    installed = codex_json("add", "workflow-dag@local-workflow")
    plugin = Path(installed["installedPath"])
    version = json.loads((plugin / ".codex-plugin/plugin.json").read_text())["version"]
    assert version == installed["version"] == json.loads((plugin / "plugin.json").read_text())["version"]
    assert (skills / "workflow-mobile/SKILL.md").is_file()
    plan = {"title": "Package smoke", "steps": [{"name": "Installed stage", "status": "in_progress"}]}
    prepared = subprocess.check_output(
        [scripts / "workflow"], env=env, input=json.dumps(plan), text=True, timeout=10,
    )
    viewer = json.loads(prepared)
    assert viewer["openPanel"] is True
    port = urlsplit(viewer["url"]).port
    process_ids = subprocess.check_output(
        ["lsof", "-nP", "-t", f"-iTCP:{port}", "-sTCP:LISTEN"], text=True,
    ).split()
    owned = []
    try:
        assert len(process_ids) == 1
        command = subprocess.check_output(["ps", "-p", process_ids[0], "-o", "command="], text=True)
        assert str(profile.resolve()) in command and "--serve" in command, "Unexpected viewer process"
        owned.append(int(process_ids[0]))
        assert ("workflow-native" if mode == "native" else "workflow.py") in command
        with urlopen(viewer["mobileUrl"], timeout=3) as response:
            assert response.status == 200 and response.headers["Cache-Control"] == "no-store"
            assert "Installed stage" in response.read().decode()
        results = read_mcp(plugin, env, thread, viewer["url"], Path(viewer["path"]))
        assert results[1]["serverInfo"]["version"] == version
        resource = results[2]["contents"][0]["text"]
        assert 'id="workflow-loading"' in resource and "startWorkflowPanel" in resource
        view = results[3]["_meta"]
        assert "Installed stage" in view["main"] and view["run"]["threadId"] == thread
        assert view["build"] == version and view["backend"] == ("Rust MCP" if mode == "native" else "Node.js MCP")
        assert results[4]["isError"] and "_meta" not in results[4], results[4]
        assert results[5]["_meta"]["run"]["panelId"] != view["run"]["panelId"]
        updated = json.loads(subprocess.check_output(
            [scripts / "workflow"], env=env, input=json.dumps(plan), text=True, timeout=10,
        ))
        assert updated["openPanel"] is False
    finally:
        for pid in owned:
            os.kill(pid, signal.SIGTERM)
    print(f"{mode}: {version} registered, {view['backend']} and watcher selected, App HTML and mobile snapshot read")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("native", "legacy", "upgrade"))
    parser.add_argument("source", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="workflow-install-") as profile:
        smoke_test(args.source.resolve(), Path(profile).resolve(), args.mode)
