#!/usr/bin/env python3
"""Persist a workflow snapshot and serve only that file to a local viewer."""

from __future__ import annotations

import argparse
from contextlib import ExitStack, closing
import fcntl
from html import escape
from http.client import HTTPConnection, HTTPException
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from io import BufferedReader, RawIOBase
import json
import os
from pathlib import Path
import re
import secrets
from socket import socket
from socket import timeout as SocketTimeout
import subprocess
import sys
import tempfile
from threading import BoundedSemaphore
from time import monotonic, sleep
from typing import Final
from uuid import UUID, uuid4


STATUSES = {"pending": "대기", "in_progress": "진행 중", "verifying": "검증 중", "completed": "완료",
            "failed": "실패", "blocked": "막힘", "cancelled": "중단"}
TEMPLATE = Path(__file__).with_name("workflow.html")
AGENT_STATES = {"started": "in_progress", "completed": "completed", "failed": "failed",
                "interrupted": "cancelled", "cancelled": "cancelled"}
TERMINAL = {"completed", "failed", "blocked", "cancelled"}
ACTIVE = {"in_progress", "verifying"}
CONTINUITIES = {"reused", "replaced"}
POLL_INTERVAL = .15
RETRY_GRACE = 90
VIEWER_REQUEST_TIMEOUT: Final = 3.0
VIEWER_MAX_CONNECTIONS: Final = 8


def atomic_write(path, content):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False, mode="w",
                                     encoding="utf-8") as output:
        output.write(content)
        temporary = Path(output.name)
    temporary.replace(path)


def validate_continuity(value):
    if not isinstance(value, str) or value not in CONTINUITIES:
        raise ValueError("Invalid continuity.")
    return value


def validate_step_continuity(step):
    if "continuity" in step:
        validate_continuity(step["continuity"])
    if "history" in step:
        history = step["history"]
        if not isinstance(history, list):
            raise ValueError("Invalid history.")
        for entry in history:
            if not isinstance(entry, dict):
                raise ValueError("Invalid history.")
            if "continuity" in entry:
                validate_continuity(entry["continuity"])


def report_agent(directory, child, update):
    limits = {"progress": 240, "result": 700}
    if not isinstance(update, dict) or not update or update.keys() - (limits.keys() | {"phase", "outcome", "continuity"}):
        raise ValueError("Report progress, result, phase, outcome, or continuity only.")
    for field, limit in limits.items():
        if field in update and (not isinstance(update[field], str) or len(update[field]) > limit):
            raise ValueError(f"{field} must be text of at most {limit} characters.")
    if "phase" in update and update["phase"] not in ACTIVE:
        raise ValueError("Invalid active phase.")
    if "outcome" in update and update["outcome"] not in TERMINAL:
        raise ValueError("Invalid terminal outcome.")
    if "continuity" in update:
        validate_continuity(update["continuity"])
    if not (directory / "viewer.json").is_file():
        raise ValueError("No prepared workflow for the parent chat.")
    reports = directory / "agent-reports"
    reports.mkdir(exist_ok=True, mode=0o700)
    path = reports / f"{child}.json"
    current = json.loads(path.read_text()) if path.exists() else {}
    atomic_write(path, json.dumps(current | update, ensure_ascii=False))


def remember_attempt(step, previous):
    if previous["status"] not in TERMINAL:
        return
    history = step.setdefault("history", [])
    attempt = previous.get("attempt", 1)
    if any(item["attempt"] == attempt for item in history):
        return
    entry = {"attempt": attempt, "state": STATUSES[previous["status"]], "assignee": previous.get("assignee", ""),
             "assignee_task": previous.get("assignee_task", ""),
             "summary": previous.get("result") or previous.get("progress") or previous.get("detail", "")}
    if "continuity" in previous:
        entry["continuity"] = validate_continuity(previous["continuity"])
    history.append(entry)


def restore_history(plan, path):
    try:
        previous = json.loads(path.read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return
    if previous["title"] != plan["title"]:
        return
    for step, old in zip(plan["steps"], previous["steps"]):
        attempt = step.get("attempt", 1)
        old_attempt = old.get("attempt", 1)
        if step["name"] != old["name"] or attempt < old_attempt:
            continue
        step["history"] = old.get("history", [])
        if attempt > old_attempt:
            remember_attempt(step, old)
        elif step["status"] != "pending":
            for field in ("assignee", "assignee_task", "continuity"):
                if field in old:
                    step.setdefault(field, old[field])


def handoff_attribute(plan):
    records = plan.get("handoffs", [])
    if not isinstance(records, list):
        raise ValueError("Expected a handoff list.")
    seen = set()
    items = []
    for record in records:
        item = {"received": False, **record}
        keys = ("id", "from", "to", "from_attempt", "to_attempt", "summary", "received")
        if set(item) != set(keys) or type(item["received"]) is not bool:
            raise ValueError("Invalid handoff fields.")
        if any(type(item[k]) is not int or item[k] < 1 for k in keys[1:5]):
            raise ValueError("Invalid handoff step or attempt.")
        steps = plan["steps"]
        source, target = item["from"], item["to"]
        if not (source < target <= len(steps) and source in steps[target - 1].get("after", [])
                and item["from_attempt"] <= steps[source - 1].get("attempt", 1)
                and item["to_attempt"] <= steps[target - 1].get("attempt", 1)):
            raise ValueError("Invalid handoff dependency or attempt.")
        summary = item["summary"]
        if (not isinstance(item["id"], str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,96}", item["id"])
                or item["id"] in seen or not isinstance(summary, str) or not summary.strip()
                or len(summary) > 320 or re.search(r"[\x00-\x1f\x7f-\x9f]", summary)):
            raise ValueError("Invalid handoff ID or summary.")
        seen.add(item["id"])
        items.append({key: item[key] for key in keys})
    return ' data-handoffs="' + escape(json.dumps(items, ensure_ascii=False, separators=(",", ":"))) + '"' if items else ""


def render(plan, template):
    title = escape(plan["title"])
    steps = plan["steps"]
    if not steps:
        raise ValueError("Provide at least one workflow stage.")
    completed = sum(step["status"] == "completed" for step in steps)
    running = sum(step["status"] in ACTIVE for step in steps)
    progress = f"{completed} / {len(steps)} 완료"
    if running:
        progress = f"{running}개 실행 중 · {progress}"
    lanes = []
    wave_by_step = []
    name_by_step = []
    for number, step in enumerate(steps, start=1):
        status = step["status"]
        attempt = step.get("attempt", 1)
        if type(attempt) is not int or attempt < 1:
            raise ValueError(f"Stage {number} must have a positive attempt number.")
        state = ("재작업 · " if attempt > 1 and status in ACTIVE | {"pending"} else "") + STATUSES[status]
        name = escape(step["name"])
        nickname = step.get("assignee", "")
        assignee_task = step.get("assignee_task") or nickname
        assignee_label = f"{assignee_task} ({nickname})" if nickname and nickname != assignee_task else assignee_task
        validate_step_continuity(step)
        detail = escape(step.get("detail", ""))
        progress_text = escape(step.get("progress", ""))
        result_text = escape(step.get("result", ""))
        history = escape(json.dumps(step.get("history", []), ensure_ascii=False))
        continuity = f' data-continuity="{step["continuity"]}"' if "continuity" in step else ""
        dependencies = step.get("after", [])
        if any(type(index) is not int or not 1 <= index < number for index in dependencies):
            raise ValueError(f"Stage {number} must reference earlier prerequisites.")
        wave = 1 + max((wave_by_step[index - 1] for index in dependencies), default=-1)
        wave_by_step.append(wave)
        if wave == len(lanes):
            lanes.append([])
        dependencies = dict.fromkeys(dependencies)
        after = " ".join(map(str, dependencies))
        upstream = ", ".join(name_by_step[index - 1] for index in dependencies)
        name_by_step.append(name)
        relation = f'<span id="after-{number}" class="sr-only">선행 작업: {upstream}</span>' if upstream else ""
        described_by = f' aria-describedby="after-{number}"' if upstream else ""
        lanes[wave].append(f'''<li>
  <button class="node {status}" type="button" data-step="{number}" data-wave="{wave}" data-attempt="{attempt}"
          data-after="{after}" data-detail="{detail}" data-progress="{progress_text}" data-result="{result_text}" data-history="{history}"{continuity}
          aria-controls="detail" aria-pressed="false"{described_by}>
    <span class="node-name">{name}</span>
    <span class="node-meta"><span class="state">{state}</span><span class="node-assignee" title="{escape(assignee_label)}">{escape(assignee_task)}</span></span>
  </button>
  {relation}
</li>''')
    rows = "".join(f'''<section class="lane" aria-labelledby="wave-{wave}">
  <h2 id="wave-{wave}">Wave {wave}</h2>
  <ul>{''.join(nodes)}</ul>
</section>''' for wave, nodes in enumerate(lanes, start=1))
    return template.replace("<!-- workflow -->", f'''
<main>
  <header class="top"><p>WorkFlow</p><span>{progress}</span></header>
  <div class="heading-row">
    <h1>{title}</h1>
    <div class="graph-tools">
      <button type="button" class="follow-toggle" aria-label="진행 중인 작업 자동 따라가기" aria-pressed="true" aria-controls="workflow-graph" title="자동 따라가기 켜짐">
        <svg class="icon" viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="5.5"/><path d="M10 2v4m0 8v4M2 10h4m8 0h4"/><circle class="follow-dot" cx="10" cy="10" r="1.25" stroke="none"/></svg>
      </button>
      <button type="button" class="motion-toggle" aria-label="모션 일시 정지" aria-pressed="false" aria-controls="workflow-graph" title="모션 일시 정지">
        <svg class="icon pause-icon" viewBox="0 0 20 20" aria-hidden="true"><path d="M7 5v10m6-10v10"/></svg>
        <svg class="icon resume-icon" viewBox="0 0 20 20" aria-hidden="true"><path d="m7 4 9 6-9 6z"/></svg>
      </button>
    </div>
  </div>
  <progress{handoff_attribute(plan)} value="{completed}" max="{len(steps)}" aria-label="완료한 단계"></progress>
  <div class="viewport" role="region" aria-label="WorkFlow 그래프" tabindex="0">
    <div id="workflow-graph" class="graph" style="--waves:{len(lanes)}">
      <svg class="edges" aria-hidden="true"></svg>
      {rows}
    </div>
  </div>
  <section id="detail" class="detail" aria-label="선택한 작업" aria-live="polite">
    <header><h2></h2><span class="state"></span></header>
    <p class="detail-assignee" hidden>담당 <strong></strong></p>
    <div class="stage-update" hidden><h3></h3><p class="summary"></p></div>
    <details class="attempt-history" hidden>
      <summary>이전 시도 <span class="attempt-count"></span></summary>
      <ol></ol>
    </details>
    <dl hidden>
      <div hidden><dt title="선행 작업"><svg class="icon" viewBox="0 0 20 20" aria-hidden="true"><path d="M3 10h10m-4-4 4 4-4 4m7-9v10"/></svg><span class="sr-only">선행 작업</span></dt><dd class="upstream"></dd></div>
      <div hidden><dt title="후속 작업"><svg class="icon" viewBox="0 0 20 20" aria-hidden="true"><path d="M4 5v10m3-5h10m-4-4 4 4-4 4"/></svg><span class="sr-only">후속 작업</span></dt><dd class="downstream"></dd></div>
    </dl>
  </section>
</main>''')


class ViewerRequestReader(RawIOBase):
    """Apply one read budget across the request line and all headers."""

    def __init__(self, connection: socket) -> None:
        super().__init__()
        self.connection = connection
        self.deadline = monotonic() + VIEWER_REQUEST_TIMEOUT

    def readable(self) -> bool:
        return True

    def readinto(self, buffer: bytearray | memoryview) -> int:
        remaining = self.deadline - monotonic()
        if remaining <= 0:
            raise SocketTimeout("WorkFlow request read deadline expired")
        self.connection.settimeout(remaining)
        return self.connection.recv_into(buffer)


class ViewerServer(ThreadingHTTPServer):
    """Bound the number of connections the local viewer handles at once."""

    def __init__(self, address: tuple[str, int], handler: type[BaseHTTPRequestHandler]) -> None:
        super().__init__(address, handler)
        self.connection_slots = BoundedSemaphore(VIEWER_MAX_CONNECTIONS)

    def process_request(self, request: socket, client_address: tuple[str, int]) -> None:
        if not self.connection_slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        started = False
        try:
            super().process_request(request, client_address)
            started = True
        finally:
            if not started:
                self.connection_slots.release()

    def process_request_thread(self, request: socket, client_address: tuple[str, int]) -> None:
        try:
            super().process_request_thread(request, client_address)
        finally:
            self.connection_slots.release()


def serve(path: Path) -> None:
    route = "/" + secrets.token_urlsafe(20) + "/workflow"
    mobile_route = route + "?mobile=1"
    mobile_poll = re.compile(re.escape(mobile_route) + r"&_wf=[0-9]{1,20}")

    class Handler(BaseHTTPRequestHandler):
        timeout = VIEWER_REQUEST_TIMEOUT

        def setup(self) -> None:
            super().setup()
            self.rfile.close()
            self.rfile = BufferedReader(ViewerRequestReader(self.connection))

        def do_GET(self):
            self.connection.settimeout(VIEWER_REQUEST_TIMEOUT)
            port = self.server.server_port
            host = self.headers.get("Host")
            if host in (f"127.0.0.1:{port}", f"localhost:{port}") and (
                self.path in (route, mobile_route) or mobile_poll.fullmatch(self.path)
            ):
                try:
                    if self.command == "HEAD":
                        if not path.is_file():
                            return self.send_error(500)
                        with path.open("rb") as snapshot:
                            length = os.fstat(snapshot.fileno()).st_size
                    else:
                        data = path.read_bytes()
                        length = len(data)
                except OSError:
                    return self.send_error(500)
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(length))
                self.send_header("Cache-Control", "no-store")
                self.send_header("Referrer-Policy", "no-referrer")
                self.send_header("X-Content-Type-Options", "nosniff")
                self.end_headers()
                if self.command != "HEAD":
                    self.wfile.write(data)
            else:
                self.send_error(404)

        do_HEAD = do_GET

        def log_message(self, *_):
            pass

    with ViewerServer(("127.0.0.1", 0), Handler) as server:
        server.timeout = 900
        server.stop = False

        def stop_on_idle():
            server.stop = True

        server.handle_timeout = stop_on_idle
        url = f"http://127.0.0.1:{server.server_port}{route}"
        print(json.dumps({"url": url}), flush=True)
        while not server.stop:
            server.handle_request()


def viewer_is_reachable(viewer):
    url = viewer.get("url")
    if not isinstance(url, str):
        return False
    match = re.fullmatch(r"http://127\.0\.0\.1:([1-9][0-9]{0,4})(/[A-Za-z0-9_-]{27}/workflow)", url)
    if not match or int(match[1]) > 65535:
        return False

    def probe(method):
        with closing(HTTPConnection("127.0.0.1", int(match[1]), timeout=1)) as connection:
            connection.request(method, match[2] + "?mobile=1", headers={"Host": f"127.0.0.1:{match[1]}"})
            with connection.getresponse() as response:
                return response.status

    try:
        status = probe("HEAD")
        if status in (404, 405, 501):
            status = probe("GET")
        return status == 200
    except (OSError, HTTPException):
        return False


def desktop_was_opened(directory):
    marker = directory / "desktop-opened"
    if marker.exists():
        return True
    previously_opened = next((directory / "panel-presence").glob("*"), None) is not None
    if not previously_opened:
        try:
            with (directory / "app-events.jsonl").open("rb") as events:
                for line in events:
                    try:
                        event = json.loads(line)
                    except (ValueError, RecursionError):
                        continue
                    if isinstance(event, dict) and event.get("mode") == "fullscreen":
                        previously_opened = True
                        break
        except FileNotFoundError:
            pass
    if previously_opened:
        try:
            os.close(os.open(marker, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
        except FileExistsError:
            pass
    return previously_opened

def decode_transcript_event(line: bytes) -> dict | None:
    try:
        # Compact objects with this prefix cannot start with a BOM or UTF-16/32.
        if line.startswith(b'{"'):
            event = json.loads(line.decode("utf-8", "surrogatepass"))
        else:
            event = json.loads(line)
    except (ValueError, RecursionError):
        print("Skipping invalid Codex transcript record.", file=sys.stderr)
        return None
    if isinstance(event, dict) and event.get("type") == "event_msg" and isinstance(event.get("payload"), dict):
        return event
    return None


def arm_transcript(file):
    turn = None
    for line in file:
        if not line.endswith(b"\n"):
            file.seek(-len(line), os.SEEK_CUR)
            break
        event = decode_transcript_event(line)
        if event is None:
            continue
        payload = event["payload"]
        turn_id = payload.get("turn_id")
        if payload.get("type") == "task_started":
            turn = turn_id if isinstance(turn_id, str) else None
        elif payload.get("type") in ("task_complete", "turn_aborted") and turn_id == turn:
            turn = None
    if not turn:
        raise ValueError("No active Codex turn was found in this chat's transcript.")
    return turn


def settle_joins(joins):
    for join, prerequisites in joins:
        status = "completed"
        for prerequisite in prerequisites:
            upstream = prerequisite["status"]
            if upstream not in TERMINAL:
                status = "pending"
                break
            if upstream != "completed":
                status = "blocked"
        join["status"] = status


def agent_nickname(child, transcript, sessions):
    try:
        pattern = f"*-{UUID(child)}.jsonl"
        path = next(transcript.parent.glob(pattern), None) or next(sessions.rglob(pattern), None)
        if path:
            with path.open() as file:
                event = json.loads(file.readline())
            if event.get("type") == "session_meta":
                nickname = event.get("payload", {}).get("agent_nickname")
                if isinstance(nickname, str) and nickname.strip():
                    return nickname.strip()[:80]
    except (OSError, ValueError):
        pass
    return None


def track_agents(file, turn, steps, workers, publish, reports, transcript, sessions):
    accepted_threads = {}
    seen_children = set()
    started_tasks = set()
    terminal_events = {}
    report_paths = {}
    report_cache = {}
    nickname_retry = {}
    stages = {id(step): step for step in workers.values()}
    joins = [(step, [steps[index - 1] for index in step["after"]])
             for step in steps if step.get("agent_join")]

    def read_report(child):
        path = report_paths.get(child)
        if path is None:
            return {}
        try:
            stamp = path.stat().st_mtime_ns
            if report_cache.get(child, (None,))[0] != stamp:
                report_cache[child] = (stamp, json.loads(path.read_text()))
        except (FileNotFoundError, json.JSONDecodeError):
            return {}
        return report_cache[child][1]

    def refresh_terminal(step: dict, child: str) -> bool:
        recorded_status, initial_result, initial_continuity = terminal_events[child]
        report = read_report(child)
        status = report.get("outcome", recorded_status) if recorded_status == "completed" else recorded_status
        result = report.get("result")
        if not result and status == "cancelled":
            last_progress = report.get("progress") or step.get("progress")
            result = "작업 실행이 중단됐습니다."
            if last_progress:
                result += f"\n마지막 진행 보고\n{last_progress}"
        result = result or initial_result
        reported_continuity = report.get("continuity")
        continuity = (
            reported_continuity
            if isinstance(reported_continuity, str) and reported_continuity in CONTINUITIES
            else initial_continuity
        )
        changed = (
            step["status"] != status
            or step.get("result") != result
            or step.get("continuity") != continuity
        )
        step["status"] = status
        if result is None:
            step.pop("result", None)
        else:
            step["result"] = result
        if continuity is None:
            step.pop("continuity", None)
        else:
            step["continuity"] = continuity
        return changed

    def refresh_reports():
        changed = False
        for key, child in accepted_threads.items():
            step = stages[key]
            if step["status"] not in ACTIVE:
                changed |= refresh_terminal(step, child)
                continue
            if child in nickname_retry and monotonic() >= nickname_retry[child]:
                nickname = agent_nickname(child, transcript, sessions)
                if nickname:
                    step["assignee"] = nickname
                    del nickname_retry[child]
                    changed = True
                else:
                    nickname_retry[child] = monotonic() + 1
            report = read_report(child)
            reported_continuity = report.get("continuity")
            continuity = (
                reported_continuity
                if isinstance(reported_continuity, str) and reported_continuity in CONTINUITIES
                else None
            )
            for field, value in (
                ("progress", report.get("progress")),
                ("status", report.get("phase")),
                ("continuity", continuity),
            ):
                if value is not None and value != step.get(field):
                    step[field] = value
                    changed = True
        if changed:
            settle_joins(joins)
            publish()

    deadline = monotonic() + 900
    retry_deadline = None
    while monotonic() < deadline:
        offset = file.tell()
        line = file.readline()
        if not line.endswith(b"\n"):
            file.seek(offset)
            refresh_reports()
            wait = POLL_INTERVAL
            if all(step["status"] in TERMINAL for step in stages.values()):
                if not any(stages[key]["status"] != "completed" and
                           any(name not in started_tasks for name in stages[key].get("retry_agents", []))
                           for key in accepted_threads):
                    return
                if retry_deadline is None:
                    retry_deadline = monotonic() + RETRY_GRACE
                remaining = retry_deadline - monotonic()
                if remaining <= 0:
                    return
                wait = min(wait, remaining)
            sleep(wait)
            continue
        event = decode_transcript_event(line)
        if event is None:
            continue
        payload = event["payload"]
        if payload.get("turn_id") != turn:
            continue
        if payload.get("type") in ("task_complete", "turn_aborted"):
            refresh_reports()
            break
        item = payload.get("item")
        if payload.get("type") != "item_completed" or not isinstance(item, dict) or item.get("type") != "SubAgentActivity":
            continue
        agent, child, kind = (item.get(field) for field in ("agent_path", "agent_thread_id", "kind"))
        if not isinstance(agent, str) or not isinstance(child, str) or not isinstance(kind, str):
            continue
        status = AGENT_STATES.get(kind)
        if agent not in workers or not status or not child:
            continue
        step = workers[agent]
        key = id(step)
        if status == "in_progress" and step["status"] not in ACTIVE and child not in seen_children:
            if previous := accepted_threads.get(key):
                refresh_terminal(step, previous)
                terminal_events.pop(previous, None)
                report_paths.pop(previous, None)
                report_cache.pop(previous, None)
            if step["status"] in TERMINAL:
                remember_attempt(step, step)
                step["attempt"] = step.get("attempt", 1) + 1
                step.pop("continuity", None)
            if step.get("attempt", 1) > 1:
                step.pop("progress", None)
                step.pop("result", None)
            seen_children.add(child)
            accepted_threads[key] = child
            try:
                report_paths[child] = reports / f"{UUID(child)}.json"
            except ValueError:
                pass
            nickname = agent_nickname(child, transcript, sessions)
            step["assignee_task"] = agent.rsplit("/", 1)[-1]
            started_tasks.add(step["assignee_task"])
            step["assignee"] = nickname or step["assignee_task"]
            if not nickname:
                nickname_retry[child] = monotonic() + 1
        elif status not in TERMINAL or accepted_threads.get(key) != child or step["status"] not in ACTIVE:
            continue
        else:
            if nickname_retry.pop(child, None) is not None:
                nickname = agent_nickname(child, transcript, sessions)
                if nickname:
                    step["assignee"] = nickname
            terminal_events[child] = status, step.get("result"), step.get("continuity")
            refresh_terminal(step, child)
            status = step["status"]
        retry_deadline = None
        step["status"] = status
        settle_joins(joins)
        publish()
        print(json.dumps({"agent": agent, "status": status, "timestamp": event.get("timestamp")}), flush=True)
    if all(step["status"] in TERMINAL for step in stages.values()):
        return
    for step in workers.values():
        if step["status"] not in TERMINAL:
            step["status"] = "blocked"
            step["detail"] = "추적이 종료되어 완료 상태를 확인하지 못했습니다."
    settle_joins(joins)
    publish()
    raise RuntimeError("The turn ended or monitoring expired before all tracked agents reported a terminal event.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serve", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--watch-agents", action="store_true", help="Follow Codex subagent lifecycle events for this chat.")
    parser.add_argument("--report-agent", type=UUID, metavar="PARENT_THREAD_ID", help="Save a progress or result update for the parent WorkFlow watcher.")
    args = parser.parse_args()
    if args.serve:
        serve(args.serve)
        return

    thread = UUID(os.environ["CODEX_THREAD_ID"])
    root = Path.home() / ".codex" / "workflow-panels"
    if args.report_agent:
        report_agent(root / str(args.report_agent), thread, json.load(sys.stdin))
        return
    directory = root / str(thread)
    html = directory / "workflow.html"
    state = directory / "workflow-state.json"
    template = TEMPLATE.read_text(encoding="utf-8")
    plan = json.load(sys.stdin)
    for step in plan["steps"]:
        validate_step_continuity(step)

    def publish():
        document = render(plan, template)
        atomic_write(state, json.dumps(plan, ensure_ascii=False))
        atomic_write(html, document)

    if args.watch_agents:
        workers = {}
        for step in plan["steps"]:
            if "agent" in step:
                if step["status"] != "pending":
                    raise ValueError("Tracked steps must start pending.")
                retry_agents = step.get("retry_agents", [])
                if not isinstance(retry_agents, list):
                    raise ValueError("retry_agents must be a list of task names.")
                for name in [step["agent"], *retry_agents]:
                    if not isinstance(name, str) or not re.fullmatch(r"[a-z0-9_]+", name) or f"/root/{name}" in workers:
                        raise ValueError("Tracked agents must have unique task names.")
                    workers[f"/root/{name}"] = step
            if step.get("agent_join") and ("agent" in step or not step.get("after") or step["status"] != "pending"):
                raise ValueError("An agent join must start pending with prerequisites.")
        if not workers:
            raise ValueError("Provide at least one tracked agent task name.")
        codex_home = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")
        sessions = codex_home / "sessions"
        transcript, = sessions.rglob(f"*-{thread}.jsonl")
    directory.mkdir(parents=True, exist_ok=True, mode=0o700)
    with ExitStack() as resources:
        lock = resources.enter_context((directory / "viewer.lock").open("a"))
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.watch_agents:
            file = resources.enter_context(transcript.open("rb"))
            turn = arm_transcript(file)
        restore_history(plan, state)
        publish()
        viewer_state = directory / "viewer.json"
        viewer = json.loads(viewer_state.read_text()) if viewer_state.exists() else {}
        panel_key = viewer.get("panelKey") or str(uuid4())
        if not viewer_is_reachable(viewer):
            process = subprocess.Popen([sys.executable, __file__, "--serve", str(html)],
                                       stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                       stderr=subprocess.DEVNULL, start_new_session=True, text=True)
            with process.stdout:
                viewer = json.loads(process.stdout.readline())
        if viewer.get("panelKey") != panel_key:
            viewer["panelKey"] = panel_key
            atomic_write(viewer_state, json.dumps(viewer))
        url = viewer["url"]
        mobile_url = url.replace("127.0.0.1", "localhost", 1) + "?mobile=1"
        print(json.dumps({"url": url, "mobileUrl": mobile_url, "path": str(html),
                          "openPanel": not desktop_was_opened(directory),
                          "publication": "applied"}), flush=True)
        if args.watch_agents:
            track_agents(file, turn, plan["steps"], workers, publish,
                         directory / "agent-reports", transcript, sessions)


if __name__ == "__main__":
    main()
