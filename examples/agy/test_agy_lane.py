#!/usr/bin/env python3
"""Mock tests for the standalone Agy continuity lane adapter."""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest
from uuid import uuid4

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import agy_lane  # noqa: E402


def write_executable(path: Path, body: str) -> Path:
    path.write_text(body, encoding="utf-8")
    path.chmod(0o755)
    return path


MOCK_AGY_SCRIPT = """#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys
import time

state_file = Path(os.environ["MOCK_AGY_LOG"])
behavior_file = Path(os.environ["MOCK_AGY_BEHAVIOR"])
behavior = json.loads(behavior_file.read_text(encoding="utf-8"))

argv = sys.argv[1:]
delay = behavior.get("delay", 0)
if delay:
    time.sleep(delay)

calls = []
if state_file.exists():
    calls = json.loads(state_file.read_text(encoding="utf-8"))

call_index = len(calls)
calls.append({"argv": argv, "cwd": os.getcwd()})
state_file.write_text(json.dumps(calls), encoding="utf-8")

responses = behavior.get("responses", [])
if call_index < len(responses):
    spec = responses[call_index]
else:
    conv = None
    if "--conversation" in argv:
        conv = argv[argv.index("--conversation") + 1]
    else:
        conv = f"conv-{call_index + 1}"
    spec = {
        "exit_code": 0,
        "stdout": json.dumps({
            "status": "SUCCESS",
            "conversation_id": conv,
            "response": f"ok-{call_index + 1}",
        }),
    }

if "stderr" in spec:
    sys.stderr.write(spec["stderr"])
if "stdout" in spec:
    sys.stdout.write(spec["stdout"])
raise SystemExit(spec.get("exit_code", 0))
"""

MOCK_WORKFLOW_SCRIPT = """#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

log_file = Path(os.environ["MOCK_WORKFLOW_LOG"])
records = []
if log_file.exists():
    records = json.loads(log_file.read_text(encoding="utf-8"))

records.append({
    "argv": sys.argv[1:],
    "stdin": sys.stdin.read(),
    "thread_id": os.environ.get("CODEX_THREAD_ID"),
})
log_file.write_text(json.dumps(records), encoding="utf-8")
raise SystemExit(int(os.environ.get("MOCK_WORKFLOW_EXIT", "0")))
"""


class AgyLaneTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.state_dir = self.root / "state"
        self.work_a = self.root / "repo-a"
        self.work_b = self.root / "repo-b"
        self.work_a.mkdir()
        self.work_b.mkdir()

        self.agy_bin = write_executable(self.root / "mock-agy", MOCK_AGY_SCRIPT)
        self.workflow_bin = write_executable(self.root / "mock-workflow", MOCK_WORKFLOW_SCRIPT)
        self.agy_log = self.root / "agy-calls.json"
        self.workflow_log = self.root / "workflow-calls.json"
        self.behavior_file = self.root / "agy-behavior.json"
        self.set_behavior({})

        self.parent_a = str(uuid4())
        self.parent_b = str(uuid4())
        self.child_thread = str(uuid4())

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def set_behavior(self, behavior: dict) -> None:
        self.behavior_file.write_text(json.dumps(behavior), encoding="utf-8")

    def base_env(self) -> dict[str, str]:
        return {
            **os.environ,
            "CODEX_THREAD_ID": self.child_thread,
            "MOCK_AGY_LOG": str(self.agy_log),
            "MOCK_AGY_BEHAVIOR": str(self.behavior_file),
            "MOCK_WORKFLOW_LOG": str(self.workflow_log),
        }

    def read_agy_calls(self) -> list[dict]:
        if not self.agy_log.exists():
            return []
        return json.loads(self.agy_log.read_text(encoding="utf-8"))

    def read_workflow_calls(self) -> list[dict]:
        if not self.workflow_log.exists():
            return []
        return json.loads(self.workflow_log.read_text(encoding="utf-8"))

    def run_adapter(
        self,
        *,
        task: str,
        parent_thread: str | None = None,
        lane: str = "review",
        cwd: Path | None = None,
        failure_key: str | None = None,
        state_dir: Path | None = None,
    ) -> str:
        return agy_lane.run_lane(
            parent_thread=parent_thread or self.parent_a,
            lane=lane,
            task=task,
            cwd=cwd or self.work_a,
            failure_key=failure_key,
            state_dir=state_dir or self.state_dir,
            agy_bin=str(self.agy_bin),
            workflow_bin=str(self.workflow_bin),
            env=self.base_env(),
        )

    def test_initial_followup_retry_and_rotation_contract(self) -> None:
        # 1. Initial run: fresh conversation, no --conversation, no continuity report.
        first = self.run_adapter(task="initial audit")
        self.assertEqual(first, "ok-1")
        self.assertEqual(self.read_workflow_calls(), [])

        # 2. Ordinary follow-up: explicit --conversation conv-1, reports reused only.
        followup = self.run_adapter(task="follow-up check")
        self.assertEqual(followup, "ok-2")

        # 3. First retry with failure_key="lint-fail": resumes conv-1, reports reused.
        retry1 = self.run_adapter(task="retry lint 1", failure_key="lint-fail")
        self.assertEqual(retry1, "ok-3")

        # 4. Second consecutive retry with same failure_key="lint-fail": rotates (no --conversation), reports replaced.
        retry2 = self.run_adapter(task="retry lint 2", failure_key="lint-fail")
        self.assertEqual(retry2, "ok-4")

        # 5. Next retry with same failure_key on the fresh conversation: resumes conv-4, reports reused.
        retry3 = self.run_adapter(task="retry lint 3", failure_key="lint-fail")
        self.assertEqual(retry3, "ok-5")

        # 6. Retry with a different failure_key resets streak and resumes conv-4, reports reused.
        retry_diff = self.run_adapter(task="retry test 1", failure_key="test-fail")
        self.assertEqual(retry_diff, "ok-6")

        # 7. Ordinary follow-up clears failure streak and resumes conv-4, reports reused.
        followup2 = self.run_adapter(task="ordinary follow-up")
        self.assertEqual(followup2, "ok-7")

        # 8. Retry with "test-fail" after ordinary follow-up is again a first retry (resumes, does not rotate).
        retry_after_followup = self.run_adapter(task="retry test again", failure_key="test-fail")
        self.assertEqual(retry_after_followup, "ok-8")

        agy_calls = self.read_agy_calls()
        self.assertEqual(
            [c["argv"] for c in agy_calls],
            [
                ["--print", "initial audit", "--output-format", "json"],
                ["--print", "follow-up check", "--output-format", "json", "--conversation", "conv-1"],
                ["--print", "retry lint 1", "--output-format", "json", "--conversation", "conv-1"],
                ["--print", "retry lint 2", "--output-format", "json"],
                ["--print", "retry lint 3", "--output-format", "json", "--conversation", "conv-4"],
                ["--print", "retry test 1", "--output-format", "json", "--conversation", "conv-4"],
                ["--print", "ordinary follow-up", "--output-format", "json", "--conversation", "conv-4"],
                ["--print", "retry test again", "--output-format", "json", "--conversation", "conv-4"],
            ],
        )

        # Verify no permission-bypass flags or --continue ever appear.
        for call in agy_calls:
            for forbidden in ("--dangerously-skip-permissions", "--continue", "-c", "--mode", "--settings"):
                self.assertNotIn(forbidden, call["argv"])

        # Verify WorkFlow --report-agent payloads contain ONLY {"continuity": ...} and NO IDs.
        wf_calls = self.read_workflow_calls()
        self.assertEqual(
            [c["argv"] for c in wf_calls],
            [["--report-agent", self.parent_a]] * 7,
        )
        parsed_payloads = [json.loads(c["stdin"]) for c in wf_calls]
        self.assertEqual(
            parsed_payloads,
            [
                {"continuity": "reused"},
                {"continuity": "reused"},
                {"continuity": "replaced"},
                {"continuity": "reused"},
                {"continuity": "reused"},
                {"continuity": "reused"},
                {"continuity": "reused"},
            ],
        )
        for raw_record in wf_calls:
            self.assertNotIn("conv-", raw_record["stdin"])
            self.assertNotIn("lint-fail", raw_record["stdin"])
            self.assertNotIn("review", raw_record["stdin"])
            self.assertEqual(raw_record["thread_id"], self.child_thread)

    def test_state_scoped_by_parent_cwd_and_lane_with_private_permissions(self) -> None:
        self.run_adapter(task="a", parent_thread=self.parent_a, cwd=self.work_a, lane="review")
        self.run_adapter(task="b", parent_thread=self.parent_b, cwd=self.work_a, lane="review")
        self.run_adapter(task="c", parent_thread=self.parent_a, cwd=self.work_b, lane="review")
        self.run_adapter(task="d", parent_thread=self.parent_a, cwd=self.work_a, lane="tests")

        # All four scopes are independent initial runs, so none passed --conversation and none reported continuity.
        agy_calls = self.read_agy_calls()
        self.assertEqual(len(agy_calls), 4)
        for call in agy_calls:
            self.assertNotIn("--conversation", call["argv"])
        self.assertEqual(self.read_workflow_calls(), [])

        # Follow-up on the original scope resumes conv-1 specifically.
        resumed = self.run_adapter(task="a2", parent_thread=self.parent_a, cwd=self.work_a, lane="review")
        self.assertEqual(resumed, "ok-5")
        self.assertEqual(self.read_agy_calls()[-1]["argv"][-2:], ["--conversation", "conv-1"])
        self.assertEqual(len(self.read_workflow_calls()), 1)

        # Verify private permissions (0700 on newly created state dir, 0600 on state/lock files).
        self.assertEqual(stat.S_IMODE(self.state_dir.stat().st_mode), 0o700)
        json_files = list(self.state_dir.glob("*.json"))
        lock_files = list(self.state_dir.glob("*.lock"))
        self.assertEqual(len(json_files), 4)
        self.assertEqual(len(lock_files), 4)
        for path in (*json_files, *lock_files):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)

        # Existing --state-dir permissions must not be modified by chmod.
        existing_dir = self.root / "existing-state"
        existing_dir.mkdir(mode=0o755)
        existing_dir.chmod(0o755)
        self.run_adapter(task="existing-dir-check", lane="other", state_dir=existing_dir)
        self.assertEqual(stat.S_IMODE(existing_dir.stat().st_mode), 0o755)
        for path in (*existing_dir.glob("*.json"), *existing_dir.glob("*.lock")):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)

    def test_unknown_retry_lane_rejected_before_running_agy(self) -> None:
        with self.assertRaises(agy_lane.AgyAdapterError):
            self.run_adapter(task="retry unknown", lane="never-started", failure_key="lint-fail")
        self.assertEqual(self.read_agy_calls(), [])
        self.assertEqual(self.read_workflow_calls(), [])
        scope = agy_lane.lane_scope_key(self.parent_a, self.work_a, "never-started")
        self.assertFalse((self.state_dir / f"{scope}.json").exists())

    def test_validation_rejects_bad_status_exit_response_or_mismatched_conversation_id(self) -> None:
        # Establish a valid lane first -> conv-1
        self.run_adapter(task="seed")
        self.assertEqual(len(self.read_workflow_calls()), 0)

        failure_specs = [
            # Non-zero exit code
            {"exit_code": 1, "stdout": json.dumps({"status": "SUCCESS", "conversation_id": "conv-1", "response": "ok"}), "stderr": "boom"},
            # Non-SUCCESS status
            {"exit_code": 0, "stdout": json.dumps({"status": "ERROR", "conversation_id": "conv-1", "response": "ok"})},
            # Invalid JSON
            {"exit_code": 0, "stdout": "not-json"},
            # Missing response
            {"exit_code": 0, "stdout": json.dumps({"status": "SUCCESS", "conversation_id": "conv-1"})},
            # Empty / whitespace response
            {"exit_code": 0, "stdout": json.dumps({"status": "SUCCESS", "conversation_id": "conv-1", "response": "   "})},
            # Non-string response
            {"exit_code": 0, "stdout": json.dumps({"status": "SUCCESS", "conversation_id": "conv-1", "response": 123})},
            # Missing conversation_id
            {"exit_code": 0, "stdout": json.dumps({"status": "SUCCESS", "response": "ok"})},
            # Mismatched conversation_id on reuse
            {"exit_code": 0, "stdout": json.dumps({"status": "SUCCESS", "conversation_id": "conv-wrong", "response": "ok"})},
        ]
        self.set_behavior({"responses": [{}] + failure_specs})

        for idx, _ in enumerate(failure_specs, start=1):
            with self.assertRaises(agy_lane.AgyAdapterError):
                self.run_adapter(task=f"bad-{idx}", failure_key="err-key")

        # No continuity report was sent for any failed validation, and state still holds conv-1 without advancing streak.
        self.assertEqual(self.read_workflow_calls(), [])
        scope = agy_lane.lane_scope_key(self.parent_a, self.work_a, "review")
        saved = json.loads((self.state_dir / f"{scope}.json").read_text(encoding="utf-8"))
        self.assertEqual(
            saved,
            {"conversation_id": "conv-1", "last_failure_key": None, "consecutive_failures": 0},
        )

    def test_rotation_rejects_unchanged_conversation_id(self) -> None:
        self.set_behavior({
            "responses": [
                {"exit_code": 0, "stdout": json.dumps({"status": "SUCCESS", "conversation_id": "conv-1", "response": "ok-1"})},
                {"exit_code": 0, "stdout": json.dumps({"status": "SUCCESS", "conversation_id": "conv-1", "response": "ok-2"})},
                # Rotation returns same conv-1 -> must fail before reporting replaced
                {"exit_code": 0, "stdout": json.dumps({"status": "SUCCESS", "conversation_id": "conv-1", "response": "ok-3"})},
            ]
        })
        self.run_adapter(task="seed")
        self.run_adapter(task="retry 1", failure_key="same")
        self.assertEqual(len(self.read_workflow_calls()), 1)

        with self.assertRaises(agy_lane.AgyAdapterError):
            self.run_adapter(task="retry 2", failure_key="same")

        # Still only the 1 reused report; no replaced report was sent.
        self.assertEqual(len(self.read_workflow_calls()), 1)

    def test_lane_locking_serializes_concurrent_calls(self) -> None:
        self.set_behavior({"delay": 0.1})

        def invoke(label: str) -> dict:
            return self.run_adapter(task=label)

        with ThreadPoolExecutor(max_workers=2) as pool:
            f1 = pool.submit(invoke, "first")
            f2 = pool.submit(invoke, "second")
            r1 = f1.result()
            r2 = f2.result()

        # Because the lane lock serializes the two calls, one starts fresh (conv-1) and the second reuses conv-1.
        self.assertEqual({r1, r2}, {"ok-1", "ok-2"})
        calls = self.read_agy_calls()
        self.assertEqual(len(calls), 2)
        self.assertNotIn("--conversation", calls[0]["argv"])
        self.assertEqual(calls[1]["argv"][-2:], ["--conversation", "conv-1"])
        self.assertEqual(len(self.read_workflow_calls()), 1)
        self.assertEqual(json.loads(self.read_workflow_calls()[0]["stdin"]), {"continuity": "reused"})

    def test_cli_entrypoint_prints_only_response(self) -> None:
        proc = subprocess.run(
            [
                sys.executable,
                str(SCRIPT_DIR / "agy_lane.py"),
                "--parent-thread",
                self.parent_a,
                "--lane",
                "cli-lane",
                "--task",
                "hello",
                "--cwd",
                str(self.work_a),
                "--state-dir",
                str(self.state_dir),
                "--agy-bin",
                str(self.agy_bin),
                "--workflow-bin",
                str(self.workflow_bin),
            ],
            env=self.base_env(),
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout, "ok-1\n")
        self.assertNotIn("conv-", proc.stdout)
        self.assertNotIn("conversation_id", proc.stdout)

    def test_workflow_report_failure_raises_and_invalid_inputs_rejected(self) -> None:
        self.run_adapter(task="seed")
        env = {**self.base_env(), "MOCK_WORKFLOW_EXIT": "2"}
        with self.assertRaises(agy_lane.AgyAdapterError):
            agy_lane.run_lane(
                parent_thread=self.parent_a,
                lane="review",
                task="follow-up",
                cwd=self.work_a,
                state_dir=self.state_dir,
                agy_bin=str(self.agy_bin),
                workflow_bin=str(self.workflow_bin),
                env=env,
            )

        with self.assertRaises(ValueError):
            self.run_adapter(task="x", parent_thread="not-a-uuid")
        with self.assertRaises(ValueError):
            self.run_adapter(task="x", lane="   ")
        with self.assertRaises(ValueError):
            self.run_adapter(task="   ")
        with self.assertRaises(ValueError):
            self.run_adapter(task="x", failure_key="   ")


if __name__ == "__main__":
    unittest.main()
