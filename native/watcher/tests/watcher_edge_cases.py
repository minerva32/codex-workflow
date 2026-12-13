"""Verify last-worker retries, damaged records, and late reports through the real CLIs."""

from collections.abc import Iterator
from contextlib import contextmanager
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
from time import sleep
from typing import BinaryIO
from uuid import UUID

from cli_parity import (
    BASE_PLAN, CHILD, PEER, PYTHON, RETRY, Fixture, Json, activity, encode, event,
    eventually, read_line,
)

LAST_WORKER_PLAN = {"title": "Last worker", "steps": [
    BASE_PLAN["steps"][0],
    {"name": "Join", "status": "pending", "agent_join": True, "after": [1]},
]}


@contextmanager
def watch(fixture: Fixture, plan: Json) -> Iterator[tuple[BinaryIO, BinaryIO, subprocess.Popen[bytes]]]:
    with fixture.watch(plan) as watcher:
        assert watcher.stdout is not None and watcher.stderr is not None
        read_line(watcher.stdout)
        viewer = fixture.viewer_pid(watcher.pid)
        try:
            yield watcher.stdout, watcher.stderr, watcher
            code = watcher.wait(timeout=3)
            assert code == 0, watcher.stderr.read().decode()
        finally:
            os.kill(viewer, signal.SIGTERM)


def last_worker_retry(fixture: Fixture, *, delayed: bool) -> None:
    fixture.append(event("task_started"))
    with watch(fixture, LAST_WORKER_PLAN) as (stdout, _, watcher):
        fixture.append(activity("started", "alpha", CHILD))
        assert read_line(stdout)["status"] == "in_progress"
        fixture.report(CHILD, result="first failed", continuity="reused")
        failure = activity("failed", "alpha", CHILD)
        retry = activity("started", "retry", RETRY)
        if delayed:
            fixture.append(failure)
        else:
            fixture.append(failure, retry)
        assert read_line(stdout)["status"] == "failed"
        first_result = "first failed"
        if delayed:
            assert fixture.state()["steps"][1]["status"] == "blocked"
            first_result = "refined result of first attempt"
            fixture.report(CHILD, result=first_result)
            # Wait past the legacy 0.75s grace to confirm reserved retries stay open.
            sleep(1.0)
            assert watcher.poll() is None, "Watcher exited before the reserved retry grace elapsed"
            fixture.append(retry)
        assert read_line(stdout)["agent"] == "/root/retry"
        step, join = fixture.state()["steps"]
        assert (step["attempt"], step["assignee_task"]) == (2, "retry")
        assert step["history"] == [{
            "attempt": 1, "state": "실패", "assignee": "alpha",
            "assignee_task": "alpha", "summary": first_result, "continuity": "reused",
        }]
        assert step.get("result") is None and "continuity" not in step and join["status"] == "pending"
        fixture.report(CHILD, outcome="failed", result="stale result", continuity="reused")
        fixture.report(RETRY, outcome="completed", result="retry passed", continuity="replaced")
        fixture.append(activity("completed", "retry", RETRY))
        assert read_line(stdout)["status"] == "completed"
    step, join = fixture.state()["steps"]
    assert step["result"] == "retry passed" and step["continuity"] == "replaced" and join["status"] == "completed"
    assert step["history"][0]["summary"] == first_result
    assert step["history"][0]["continuity"] == "reused"


def unused_reservation_waits_for_grace(fixture: Fixture) -> None:
    fixture.append(event("task_started"))
    with watch(fixture, LAST_WORKER_PLAN) as (stdout, _, watcher):
        fixture.append(activity("started", "alpha", CHILD), activity("failed", "alpha", CHILD))
        assert read_line(stdout)["status"] == "in_progress"
        assert read_line(stdout)["status"] == "failed"
        sleep(1.0)
        assert watcher.poll() is None, "Watcher exited early while a reserved retry was still available"
        fixture.append(event("task_complete"))
    step, join = fixture.state()["steps"]
    assert (step["status"], join["status"]) == ("failed", "blocked")


def malformed_transcript(fixture: Fixture) -> None:
    fixture.append(event("task_started"), b"{invalid-history}\n")
    plan = {"title": LAST_WORKER_PLAN["title"], "steps": [
        {"name": "<Alpha>", "status": "pending", "agent": "alpha"},
        LAST_WORKER_PLAN["steps"][1],
    ]}
    with watch(fixture, plan) as (stdout, _, _):
        fixture.append(activity("started", "alpha", CHILD))
        assert read_line(stdout)["status"] == "in_progress"
        fixture.append(
            b"{invalid-live-record}\n", b"\xff\n", encode([17]),
            b"[" * 1500 + b"0" + b"]" * 1500 + b"\n",
            event("item_completed", item={"type": "SubAgentActivity", "kind": []}),
            activity("completed", "alpha", CHILD),
        )
        assert read_line(stdout)["status"] == "completed"
    assert [step["status"] for step in fixture.state()["steps"]] == ["completed", "completed"]


def late_result(fixture: Fixture) -> None:
    keeper = str(UUID(int=42))
    plan = {**BASE_PLAN, "steps": [*BASE_PLAN["steps"], {
        "name": "Keeper", "status": "pending", "agent": "keeper",
    }]}
    fixture.append(event("task_started"))
    with watch(fixture, plan) as (stdout, _, _):
        fixture.append(
            activity("started", "alpha", CHILD), activity("started", "peer", PEER),
            activity("started", "keeper", keeper),
        )
        assert read_line(stdout)["status"] == "in_progress"
        assert read_line(stdout)["status"] == "in_progress"
        assert read_line(stdout)["status"] == "in_progress"
        fixture.append(activity("completed", "alpha", CHILD), activity("completed", "peer", PEER))
        assert read_line(stdout)["status"] == "completed"
        assert read_line(stdout)["status"] == "completed"
        assert fixture.state()["steps"][2]["status"] == "completed"
        fixture.report(CHILD, outcome="failed", result="late failed check", continuity="reused")
        eventually(lambda: fixture.state()["steps"][2]["status"] == "blocked")
        alpha = fixture.state()["steps"][0]
        assert (alpha["status"], alpha["result"], alpha.get("continuity")) == ("failed", "late failed check", "reused")
        fixture.report(keeper, outcome="completed", result="keeper checked")
        fixture.append(activity("failed", "keeper", keeper))
        assert read_line(stdout)["status"] == "failed"
        fixture.append(event("task_complete"))
    alpha, peer, join, keeper_step = fixture.state()["steps"]
    assert alpha["result"] == "late failed check" and alpha["continuity"] == "reused"
    assert peer["status"] == "completed"
    assert (keeper_step["status"], keeper_step["result"]) == ("failed", "keeper checked")
    assert join["status"] == "blocked"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        base = Path(directory)
        for runtime, command in (("Python", PYTHON), ("Rust", (str(Path(sys.argv[1]).resolve()),))):
            def fixture(case: str) -> Fixture:
                return Fixture(base / runtime / case, command)

            last_worker_retry(fixture("same-write-retry"), delayed=False)
            last_worker_retry(fixture("delayed-retry"), delayed=True)
            unused_reservation_waits_for_grace(fixture("unused-reservation"))
            malformed_transcript(fixture("malformed-transcript"))
            late_result(fixture("late-result"))
            print(f"{runtime}: last-worker retries, retry grace, malformed transcript, late result passed")
