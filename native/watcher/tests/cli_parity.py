"""Run the same real CLI, transcript, filesystem, and HTTP checks against both watchers."""

from __future__ import annotations

import argparse
from collections.abc import Callable, Iterator, Sequence
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager, redirect_stderr
import fcntl
from html.parser import HTMLParser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from io import BytesIO, StringIO
import json
import os
from pathlib import Path
from runpy import run_path
import select
import signal
from socket import timeout as SocketTimeout
import subprocess
import sys
import tempfile
from time import perf_counter, sleep
from typing import BinaryIO, Union
from unittest.mock import Mock, patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import UUID

Json = Union[str, int, bool, None, list["Json"], dict[str, "Json"]]
ROOT = Path(__file__).resolve().parents[3]
PYTHON = (sys.executable, str(ROOT / "skills/workflow-panel/scripts/workflow.py"))
PARENT = "55a25285-184c-4031-aa4a-5b0753685459"
CHILD, RETRY, PEER = (str(UUID(int=n)) for n in (1, 2, 3))
TURN = "fixture-turn"
BASE_PLAN = {
    "title": '검증 <&> "재시도"',
    "handoffs": [{
        "id": "review", "from": 1, "to": 3, "from_attempt": 1, "to_attempt": 1,
        "summary": "Review <source> & check", "received": True,
    }],
    "steps": [
        {"name": "<Alpha>", "status": "pending", "agent": "alpha", "retry_agents": ["retry"]},
        {"name": "Peer &", "status": "pending", "agent": "peer"},
        {"name": "Join", "status": "pending", "after": [1, 2, 1], "agent_join": True},
    ],
}


def encode(value: Json) -> bytes:
    return json.dumps(value, ensure_ascii=False).encode() + b"\n"


def event(kind: str, turn: str = TURN, **fields: Json) -> bytes:
    return encode({
        "timestamp": "fixture-time",
        "type": "event_msg",
        "payload": {"type": kind, "turn_id": turn, **fields},
    })


def activity(kind: str, task: str, child: str, turn: str = TURN) -> bytes:
    return event("item_completed", turn, item={
        "type": "SubAgentActivity",
        "kind": kind,
        "agent_path": f"/root/{task}",
        "agent_thread_id": child,
    })


def read_line(stdout: BinaryIO) -> Json:
    ready, _, _ = select.select([stdout], [], [], 10)
    assert ready, "Watcher did not emit a JSON response"
    line = stdout.readline()
    assert line, "Watcher exited before the expected JSON response"
    return json.loads(line)


def eventually(check: Callable[[], bool]) -> None:
    deadline = perf_counter() + 5
    while not check():
        assert perf_counter() < deadline, "Watcher did not publish the expected state"
        sleep(0.025)


class Nodes(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.nodes: list[dict[str, str | None | Json]] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        fields = dict(attrs)
        if tag == "button" and "data-step" in fields:
            history = json.loads(fields["data-history"] or "[]")
            self.nodes.append({**fields, "data-history": history})


class Fixture:
    def __init__(self, base: Path, command: tuple[str, ...]) -> None:
        self.command = command
        self.env = {**os.environ, "HOME": str(base / "home"),
                    "CODEX_HOME": str(base / "codex"), "CODEX_THREAD_ID": PARENT}
        self.env.pop("WORKFLOW_TEMPLATE", None)
        self.directory = base / "home/.codex/workflow-panels" / PARENT
        self.transcript = base / "codex/sessions/date" / f"rollout-{PARENT}.jsonl"
        self.transcript.parent.mkdir(parents=True)
        self.state_path = self.directory / "workflow-state.json"
        self.viewer_path = self.directory / "viewer.json"

    def append(self, *lines: bytes) -> None:
        with self.transcript.open("ab") as output:
            output.writelines(lines)

    def command_run(self, *args: str, payload: Json, thread: str = PARENT) -> subprocess.CompletedProcess[bytes]:
        return subprocess.run(
            [*self.command, *args], env={**self.env, "CODEX_THREAD_ID": thread},
            input=encode(payload), capture_output=True, timeout=10, check=False,
        )

    @contextmanager
    def watch(self, plan: Json) -> Iterator[subprocess.Popen[bytes]]:
        with subprocess.Popen(
            [*self.command, "--watch-agents"], env=self.env,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0,
        ) as process:
            assert process.stdin is not None
            process.stdin.write(encode(plan))
            process.stdin.close()
            try:
                yield process
            finally:
                if process.poll() is None:
                    process.kill()

    def viewer_pid(self, watcher_pid: int) -> int:
        processes = subprocess.check_output(["ps", "-axo", "pid=,ppid="], text=True)
        children = [int(pid) for pid, ppid in (line.split() for line in processes.splitlines())
                    if int(ppid) == watcher_pid]
        assert len(children) == 1, "Unable to identify the watcher-owned viewer"
        return children[0]

    def state(self) -> dict:
        return json.loads(self.state_path.read_text())

    def report(self, child: str, **update: Json) -> None:
        result = self.command_run("--report-agent", PARENT, payload=update, thread=child)
        assert result.returncode == 0, result.stderr.decode()
        assert not result.stdout

    def nickname(self, child: str, name: str) -> None:
        path = self.transcript.with_name(f"rollout-{child}.jsonl")
        path.write_bytes(encode({"type": "session_meta", "payload": {"agent_nickname": name}}))


def http_check(url: str, mobile_url: str | None = None) -> str:
    with urlopen(url, timeout=2) as response:
        assert response.status == 200
        assert response.headers["Cache-Control"] == "no-store"
        assert response.headers["Referrer-Policy"] == "no-referrer"
        assert response.headers["X-Content-Type-Options"] == "nosniff"
        html = response.read().decode()
    invalid = [Request(url, headers={"Host": "bad.example"}), Request(url + "/other")]
    if mobile_url is not None:
        assert mobile_url == url.replace("127.0.0.1", "localhost", 1) + "?mobile=1"
        for endpoint in (mobile_url, mobile_url + "&_wf=1780000000000"):
            with urlopen(endpoint, timeout=2) as response:
                assert response.headers["Cache-Control"] == "no-store"
                assert response.read().decode() == html
        with urlopen(Request(mobile_url, method="HEAD"), timeout=2) as response:
            assert response.status == 200
            assert response.headers["Cache-Control"] == "no-store"
            assert response.read() == b""
        invalid.extend((Request(mobile_url + "&_wf=invalid"), Request(url + "?_wf=1")))
        def read_viewer(endpoint: str) -> str:
            with urlopen(endpoint, timeout=2) as response:
                return response.read().decode()

        with ThreadPoolExecutor(max_workers=4) as clients:
            assert list(clients.map(read_viewer, (url, mobile_url) * 2)) == [html] * 4
    for request in invalid:
        try:
            with urlopen(request, timeout=2):
                raise AssertionError("An unrelated route or host was accepted")
        except HTTPError as error:
            assert error.code == 404
    return html


def python_transcript_decoding() -> None:
    decode = run_path(PYTHON[1])["decode_transcript_event"]
    record = event("task_started", "한글 🌊\nturn")
    expected = json.loads(record)
    text = record.decode("utf-8")
    with redirect_stderr(StringIO()) as diagnostics:
        for encoded in (
            record, b" " + record, b"\xef\xbb\xbf" + record,
            *(text.encode(encoding) for encoding in (
                "utf-16", "utf-16-be", "utf-16-le", "utf-32", "utf-32-be", "utf-32-le",
            )),
        ):
            assert decode(encoded) == expected

        escaped = event("task_started", "escaped").replace(b"escaped", b"\\ud800")
        literal = escaped.replace(b"\\ud800", b"\xed\xa0\x80")
        assert decode(escaped) == decode(literal) == json.loads(escaped)
        assert not diagnostics.getvalue()

        malformed = (b'{"', b'{"\n', b'{"}', record.replace(b"turn", b"\xff"))
        for invalid in malformed:
            assert decode(invalid) is None
        warning = "Skipping invalid Codex transcript record.\n"
        assert diagnostics.getvalue() == warning * len(malformed)

    def previous_diagnostic(line: bytes) -> str:
        try:
            json.loads(line)
        except RecursionError:
            return warning
        return ""

    limit = sys.getrecursionlimit()
    for depth in range(max(1, limit - 20), limit + 1):
        nested = b'{"deep":' + b"[" * depth + b"0" + b"]" * depth + b"}\n"
        expected_diagnostic = previous_diagnostic(nested)
        with redirect_stderr(StringIO()) as diagnostics:
            assert decode(nested) is None
        assert diagnostics.getvalue() == expected_diagnostic


def python_viewer_probe() -> None:
    reachable = run_path(PYTHON[1])["viewer_is_reachable"]
    route = "/" + "a" * 27 + "/workflow"
    url = f"http://127.0.0.1:9000{route}"
    with patch("socket.create_connection") as connect:
        for invalid in (None, url + "?mobile=1", url.replace("127.0.0.1", "example.org"),
                        url.replace("9000", "65536"), url.replace("aa", "a", 1)):
            assert not reachable({"url": invalid})
        connect.assert_not_called()

    for statuses, expected in (
        ((200,), True), ((404, 200), True), ((405, 200), True), ((501, 200), True),
        ((404, 404), False), ((500,), False), ((302,), False),
    ):
        sockets = [Mock() for _ in statuses]
        for sock, status in zip(sockets, statuses):
            sock.makefile.return_value = BytesIO(f"HTTP/1.0 {status} Test\r\n\r\n".encode())
        with patch("socket.create_connection", side_effect=sockets):
            assert reachable({"url": url}) is expected
        for sock, method in zip(sockets, ("HEAD", "GET")):
            request = sock.sendall.call_args.args[0]
            assert request.startswith(f"{method} {route}?mobile=1 HTTP/".encode())
            assert b"\r\nHost: 127.0.0.1:9000\r\n" in request
            sock.close.assert_called()
    with patch("socket.create_connection", side_effect=TimeoutError):
        assert not reachable({"url": url})


def python_viewer_request_limits() -> None:
    viewer = run_path(PYTHON[1])
    reader_type = viewer["ViewerRequestReader"]
    connection = Mock()
    connection.recv_into.return_value = 1
    deadline = viewer["VIEWER_REQUEST_TIMEOUT"]
    clock = Mock(side_effect=[0, deadline / 4, deadline / 2, deadline])
    with patch.dict(reader_type.readinto.__globals__, {"monotonic": clock}):
        with reader_type(connection) as reader:
            buffer = bytearray(2)
            assert reader.readinto(buffer) == 1
            assert reader.readinto(buffer) == 1
            assert [entry.args[0] for entry in connection.settimeout.call_args_list] == [
                deadline * .75, deadline * .5,
            ]
            try:
                reader.readinto(buffer)
            except SocketTimeout:
                assert connection.recv_into.call_count == 2
            else:
                raise AssertionError("An expired read budget reached the socket")

    limit = viewer["VIEWER_MAX_CONNECTIONS"]
    client = ("127.0.0.1", 10000)
    accepted = [Mock() for _ in range(limit)]
    overflow = Mock()
    with viewer["ViewerServer"](("127.0.0.1", 0), BaseHTTPRequestHandler) as server:
        with (
            patch.object(ThreadingHTTPServer, "process_request") as launch,
            patch.object(ThreadingHTTPServer, "process_request_thread"),
            patch.object(server, "shutdown_request") as close,
        ):
            for conn in accepted:
                server.process_request(conn, client)
            assert launch.call_count == limit
            server.process_request(overflow, client)
            close.assert_called_once_with(overflow)
            assert launch.call_count == limit
            server.process_request_thread(accepted[0], client)
            server.process_request(overflow, client)
            launch.assert_called_with(overflow, client)
            for conn in (*accepted[1:], overflow):
                server.process_request_thread(conn, client)


def native_viewer_response_framing(binary: Path, directory: Path) -> None:
    snapshot = directory / "snapshot.html"
    threshold = 512 * 1024
    snapshot.write_bytes(b"a" * (threshold - 1))
    with subprocess.Popen(
        [binary, "--serve", snapshot], stdout=subprocess.PIPE, stdin=subprocess.DEVNULL,
    ) as process:
        try:
            assert process.stdout is not None
            url = read_line(process.stdout)["url"]
            with urlopen(url, timeout=2) as response:
                assert response.headers["Content-Length"] == str(threshold - 1)
                assert response.headers["Transfer-Encoding"] is None
                assert response.headers["Cache-Control"] == "no-store"
                assert response.read() == b"a" * (threshold - 1)
            with urlopen(Request(f"{url}?mobile=1", method="HEAD"), timeout=2) as response:
                assert response.status == 200
                assert response.headers["Content-Length"] == str(threshold - 1)
                assert response.headers["Cache-Control"] == "no-store"
                assert response.read() == b""
            with urlopen(Request(url, headers={"TE": "chunked"}), timeout=2) as response:
                assert response.headers["Transfer-Encoding"] == "chunked"
                assert response.headers["Content-Length"] is None
                assert response.read() == b"a" * (threshold - 1)

            updated = directory / "updated.html"
            updated.write_bytes(b"b" * threshold)
            updated.replace(snapshot)
            with urlopen(url, timeout=2) as response:
                assert response.headers["Transfer-Encoding"] == "chunked"
                assert response.headers["Content-Length"] is None
                assert response.read() == b"b" * threshold
            with urlopen(Request(url, method="HEAD"), timeout=2) as response:
                assert response.headers["Transfer-Encoding"] == "chunked"
                assert response.headers["Content-Length"] is None
                assert response.read() == b""
            snapshot.unlink()
            for target, host, status in [
                (f"{url}/missing", {}, 404),
                (url, {"Host": "example.com"}, 404),
                (url, {}, 500),
            ]:
                try:
                    with urlopen(Request(target, headers=host, method="HEAD"), timeout=2):
                        raise AssertionError("The native viewer accepted an invalid HEAD request")
                except HTTPError as error:
                    assert error.code == status
                    assert error.headers["Content-Length"] == "0"
                    assert error.read() == b""
        finally:
            process.terminate()


def exercise(fixture: Fixture, *, rust: bool) -> tuple[dict, list[dict], dict]:
    partial = activity("started", "alpha", CHILD)
    fixture.append(event("task_started"), activity("started", "retry", RETRY), partial[:-5])
    fixture.nickname(CHILD, "처음 <&>")
    with ExitStack() as cleanup, fixture.watch(BASE_PLAN) as watcher:
        assert watcher.stdout is not None
        ready = read_line(watcher.stdout)
        assert ready["openPanel"] is True
        assert ready["publication"] == "applied"
        assert ready["path"] == str(fixture.directory / "workflow.html")
        viewer_pid = fixture.viewer_pid(watcher.pid)
        cleanup.callback(os.kill, viewer_pid, signal.SIGTERM)
        viewer = json.loads(fixture.viewer_path.read_text())
        assert viewer["url"] == ready["url"]
        assert UUID(viewer["panelKey"]).version == 4
        assert fixture.state()["steps"][0]["status"] == "pending"
        assert not select.select([watcher.stdout], [], [], 0.25)[0], "Partial lifecycle was consumed"
        locked = fixture.command_run("--watch-agents", payload=BASE_PLAN)
        assert locked.returncode != 0
        assert "재시도" in http_check(ready["url"], ready["mobileUrl"])

        fixture.append(partial[-5:], activity("started", "retry", RETRY, "different-turn"),
                       activity("started", "invalid-name", RETRY), activity("completed", "retry", RETRY))
        assert read_line(watcher.stdout) == {
            "agent": "/root/alpha", "status": "in_progress", "timestamp": "fixture-time",
        }
        assert fixture.state()["steps"][0]["assignee"] == "처음 <&>"
        fixture.report(CHILD, progress="trace", phase="verifying", continuity="reused")
        eventually(
            lambda: fixture.state()["steps"][0]["status"] == "verifying"
            and fixture.state()["steps"][0].get("continuity") == "reused"
        )
        if rust:
            presence = fixture.directory / "panel-presence"
            presence.mkdir()
            old_lease = presence / str(CHILD)
            old_lease.touch()
            os.utime(old_lease, (1, 1))
            revised = {**BASE_PLAN, "steps": [
                *BASE_PLAN["steps"],
                {"name": "추가 점검", "status": "pending", "after": [1]},
            ]}
            os.kill(watcher.pid, signal.SIGSTOP)
            try:
                reassigned = {**BASE_PLAN, "steps": [
                    {**BASE_PLAN["steps"][0], "agent": "replacement"},
                    *BASE_PLAN["steps"][1:],
                ]}
                rejected = fixture.command_run(payload=reassigned)
                assert rejected.returncode != 0
                assert b"Keep the title and tracked stages in place" in rejected.stderr
                edit = fixture.command_run(payload=revised)
                assert edit.returncode == 0, edit.stderr.decode()
                receipt = json.loads(edit.stdout)
                assert receipt["publication"] == "queued" and receipt["openPanel"] is False
                assert receipt["url"] == ready["url"]
                assert len(fixture.state()["steps"]) == 3
            finally:
                os.kill(watcher.pid, signal.SIGCONT)
            eventually(lambda: len(fixture.state()["steps"]) == 4)
            assert fixture.state()["steps"][0]["status"] == "verifying"
            assert fixture.state()["steps"][0]["progress"] == "trace"
            assert fixture.state()["steps"][0]["continuity"] == "reused"
            assert "추가 점검" in http_check(ready["url"])
            revert = fixture.command_run(payload=BASE_PLAN)
            assert revert.returncode == 0, revert.stderr.decode()
            eventually(lambda: len(fixture.state()["steps"]) == 3)
        fixture.report(CHILD, result="first failed", outcome="failed")
        fixture.append(activity("completed", "alpha", CHILD), activity("started", "retry", RETRY))
        assert read_line(watcher.stdout)["status"] == "failed"
        assert read_line(watcher.stdout)["agent"] == "/root/retry"
        fixture.nickname(RETRY, "새 닉네임")
        eventually(lambda: fixture.state()["steps"][0]["assignee"] == "새 닉네임")
        attempt = fixture.state()["steps"][0]
        assert attempt["attempt"] == 2 and attempt["assignee_task"] == "retry"
        assert attempt["history"] == [{
            "attempt": 1, "state": "실패", "assignee": "처음 <&>",
            "assignee_task": "alpha", "summary": "first failed", "continuity": "reused",
        }]
        assert "progress" not in attempt and "result" not in attempt and "continuity" not in attempt
        fixture.append(activity("failed", "alpha", CHILD), activity("started", "peer", PEER))
        assert read_line(watcher.stdout)["agent"] == "/root/peer"
        fixture.report(PEER, progress="last peer progress")
        fixture.report(RETRY, result="second success", continuity="replaced")
        fixture.append(activity("completed", "retry", RETRY))
        assert read_line(watcher.stdout)["status"] == "completed"
        assert fixture.state()["steps"][2]["status"] == "pending"
        fixture.append(activity("interrupted", "peer", PEER))
        assert read_line(watcher.stdout)["status"] == "cancelled"
        assert watcher.wait(timeout=5) == 0
        final = fixture.state()
        assert [step["status"] for step in final["steps"]] == ["completed", "cancelled", "blocked"]
        assert final["steps"][1]["result"] == "작업 실행이 중단됐습니다.\n마지막 진행 보고\nlast peer progress"

        html = http_check(ready["url"])
        parsed = Nodes()
        parsed.feed(html)
        assert len(parsed.nodes) == 3
        assert parsed.nodes[0].get("data-continuity") == "replaced"
        assert "data-continuity" not in parsed.nodes[1] and "data-continuity" not in parsed.nodes[2]
        assert parsed.nodes[2]["data-after"] == "1 2"
        assert parsed.nodes[0]["data-history"] == attempt["history"]
        assert "&lt;Alpha&gt;" in html
        assert final["handoffs"] == BASE_PLAN["handoffs"]
        assert 'data-handoffs="' in html and "Review &lt;source&gt; &amp; check" in html
        if rust:
            concurrent_reports(fixture)

        # A stale URL prepares a new viewer without re-opening a previously closed tab.
        cleanup.pop_all()
        os.kill(viewer_pid, signal.SIGTERM)
        (fixture.directory / "desktop-opened").unlink(missing_ok=True)
        (fixture.directory / "panel-presence" / str(CHILD)).unlink(missing_ok=True)
        (fixture.directory / "app-events.jsonl").write_text('{"mode":"fullscreen"}\n')
        fixture.append(event("task_started", "abort"))
        next_plan = json.loads(json.dumps(BASE_PLAN))
        next_plan["steps"][0]["attempt"] = 3
        with fixture.watch(next_plan) as aborted:
            assert aborted.stdout is not None
            restarted = read_line(aborted.stdout)
            restarted_pid = fixture.viewer_pid(aborted.pid)
            cleanup.callback(os.kill, restarted_pid, signal.SIGTERM)
            assert restarted["openPanel"] is False
            assert restarted["url"] != viewer["url"]
            assert json.loads(fixture.viewer_path.read_text())["panelKey"] == viewer["panelKey"]
            fixture.append(event("turn_aborted", "abort"))
            assert aborted.wait(timeout=5) != 0
        blocked = fixture.state()
        assert [step["status"] for step in blocked["steps"]] == ["blocked", "blocked", "blocked"]
        assert [item["summary"] for item in blocked["steps"][0]["history"]] == [
            "first failed", "second success",
        ]
        assert [item.get("continuity") for item in blocked["steps"][0]["history"]] == [
            "reused", "replaced",
        ]
        assert "continuity" not in blocked["steps"][0]
        continuity_snapshots_and_validation(fixture)
        return final, parsed.nodes, blocked


def continuity_snapshots_and_validation(fixture: Fixture) -> None:
    def publish(plan: Json) -> tuple[dict, list[dict[str, str | None | Json]]]:
        result = fixture.command_run(payload=plan)
        assert result.returncode == 0, result.stderr.decode()
        parsed = Nodes()
        parsed.feed((fixture.directory / "workflow.html").read_text())
        return fixture.state(), parsed.nodes

    state, nodes = publish({
        "title": "Continuity Snapshot",
        "steps": [
            {"name": "Stage", "status": "in_progress", "continuity": "reused"},
            {"name": "Plain", "status": "pending", "after": [1]},
        ],
    })
    assert state["steps"][0]["continuity"] == "reused"
    assert nodes[0].get("data-continuity") == "reused"
    assert "data-continuity" not in nodes[1]

    state, nodes = publish({
        "title": "Continuity Snapshot",
        "steps": [
            {"name": "Stage", "status": "verifying"},
            {"name": "Plain", "status": "pending", "after": [1]},
        ],
    })
    assert state["steps"][0]["continuity"] == "reused"
    assert nodes[0].get("data-continuity") == "reused"

    state, nodes = publish({
        "title": "Continuity Snapshot",
        "steps": [
            {"name": "Stage", "status": "failed", "continuity": "replaced", "result": "pass 1 failed"},
            {"name": "Plain", "status": "pending", "after": [1]},
        ],
    })
    assert state["steps"][0]["continuity"] == "replaced"
    assert nodes[0].get("data-continuity") == "replaced"

    state, nodes = publish({
        "title": "Continuity Snapshot",
        "steps": [
            {"name": "Stage", "status": "in_progress", "attempt": 2},
            {"name": "Plain", "status": "pending", "after": [1]},
        ],
    })
    assert "continuity" not in state["steps"][0]
    assert "data-continuity" not in nodes[0]
    assert state["steps"][0]["history"][0]["continuity"] == "replaced"
    assert nodes[0]["data-history"][0]["continuity"] == "replaced"

    state, nodes = publish({
        "title": "Continuity Snapshot",
        "steps": [
            {"name": "Stage", "status": "in_progress", "attempt": 3, "continuity": "reused"},
            {"name": "Plain", "status": "pending", "after": [1]},
        ],
    })
    assert state["steps"][0]["continuity"] == "reused"
    assert nodes[0].get("data-continuity") == "reused"

    for invalid in ("fresh", "", None, 1, True, ["reused"]):
        bad_step = fixture.command_run(payload={
            "title": "Bad Continuity",
            "steps": [{"name": "Stage", "status": "pending", "continuity": invalid}],
        })
        assert bad_step.returncode != 0, f"Accepted invalid step continuity: {invalid!r}"
        bad_history = fixture.command_run(payload={
            "title": "Bad History Continuity",
            "steps": [{
                "name": "Stage",
                "status": "pending",
                "history": [{
                    "attempt": 1, "state": "실패", "assignee": "",
                    "assignee_task": "", "summary": "", "continuity": invalid,
                }],
            }],
        })
        assert bad_history.returncode != 0, f"Accepted invalid history continuity: {invalid!r}"
        bad_report = fixture.command_run(
            "--report-agent", PARENT, payload={"continuity": invalid}, thread=CHILD,
        )
        assert bad_report.returncode != 0, f"Accepted invalid report continuity: {invalid!r}"


def concurrent_reports(fixture: Fixture) -> None:
    child = str(UUID(int=99))
    path = fixture.directory / "agent-reports" / f"{child}.json"
    with path.with_suffix(".lock").open("a") as lock, ThreadPoolExecutor(2) as writers:
        fcntl.flock(lock, fcntl.LOCK_EX)
        progress = writers.submit(fixture.report, child, progress="parallel", phase="verifying")
        result = writers.submit(fixture.report, child, result="confirmed", outcome="completed")
        sleep(0.1)
        assert not progress.done() and not result.done()
        fcntl.flock(lock, fcntl.LOCK_UN)
        progress.result(timeout=5)
        result.result(timeout=5)
    assert json.loads(path.read_text()) == {
        "progress": "parallel", "phase": "verifying", "result": "confirmed", "outcome": "completed",
    }


def main(argv: Sequence[str]) -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    options = parser.parse_args(argv)
    python_transcript_decoding()
    python_viewer_probe()
    python_viewer_request_limits()
    assert run_path(PYTHON[1])["RETRY_GRACE"] == 90
    with tempfile.TemporaryDirectory() as directory:
        base = Path(directory)
        native_viewer_response_framing(options.binary.resolve(), base)
        python = exercise(Fixture(base / "python", PYTHON), rust=False)
        rust = exercise(Fixture(base / "rust", (str(options.binary.resolve()),)), rust=True)
        assert rust == python, "Python and Rust emitted different snapshots or node data"
    print("Python/Rust lifecycle, snapshot, report, and HTTP parity passed")


if __name__ == "__main__":
    main(sys.argv[1:])
