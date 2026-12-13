#!/usr/bin/env python3
"""Optional standalone WorkFlow adapter for Agy conversation continuity."""

from __future__ import annotations

import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from typing import Any, Iterator
from uuid import UUID

REPORT_CONTINUITY_VALUES = ("reused", "replaced")


class AgyAdapterError(RuntimeError):
    """Raised when Agy execution, validation, or WorkFlow reporting fails."""


def default_state_dir() -> Path:
    xdg_state = os.environ.get("XDG_STATE_HOME", "").strip()
    base = Path(xdg_state) if xdg_state else Path.home() / ".local" / "state"
    return base / "workflow-agy-lanes"


def resolve_workflow_bin(explicit: str | None = None) -> str:
    if explicit:
        return explicit
    on_path = shutil.which("workflow")
    if on_path:
        return on_path
    installed = Path.home() / ".codex" / "skills" / "workflow-panel" / "scripts" / "workflow"
    if installed.is_file():
        return str(installed)
    raise AgyAdapterError(
        "WorkFlow CLI not found. Pass --workflow-bin or place 'workflow' on PATH."
    )


def normalize_parent_thread(parent_thread: str) -> str:
    try:
        return str(UUID(parent_thread.strip()))
    except ValueError as exc:
        raise ValueError(f"Invalid parent thread UUID: {parent_thread!r}") from exc


def normalize_non_empty(value: str, label: str) -> str:
    cleaned = value.strip()
    if not cleaned:
        raise ValueError(f"{label} must be non-empty.")
    return cleaned


def lane_scope_key(parent_thread: str, cwd: Path, lane: str) -> str:
    parent = normalize_parent_thread(parent_thread)
    resolved_cwd = str(cwd.resolve())
    lane_name = normalize_non_empty(lane, "lane")
    encoded = json.dumps([parent, resolved_cwd, lane_name], separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def ensure_private_dir(path: Path) -> None:
    try:
        path.mkdir(parents=True, mode=0o700)
    except FileExistsError:
        if not path.is_dir():
            raise AgyAdapterError(f"State path is not a directory: {path}")
        return
    os.chmod(path, 0o700)


@contextmanager
def lane_lock(state_dir: Path, scope_key: str) -> Iterator[None]:
    ensure_private_dir(state_dir)
    lock_path = state_dir / f"{scope_key}.lock"
    fd = os.open(str(lock_path), os.O_CREAT | os.O_RDWR, 0o600)
    try:
        os.chmod(lock_path, 0o600)
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        try:
            fcntl.flock(fd, fcntl.LOCK_UN)
        finally:
            os.close(fd)


def load_lane_state(path: Path) -> dict[str, Any]:
    if not path.exists():
        return {}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise AgyAdapterError(f"Failed to read lane state: {exc}") from exc
    if not isinstance(data, dict):
        raise AgyAdapterError("Corrupted lane state: expected a JSON object.")
    return data


def save_lane_state(path: Path, state: dict[str, Any]) -> None:
    ensure_private_dir(path.parent)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=str(path.parent))
    try:
        os.chmod(tmp_name, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump(state, handle, ensure_ascii=False, separators=(",", ":"))
            handle.write("\n")
        os.replace(tmp_name, path)
    except Exception:
        try:
            os.unlink(tmp_name)
        except OSError:
            pass
        raise


def decide_continuity(
    state: dict[str, Any], failure_key: str | None
) -> tuple[str | None, str | None, str | None, int]:
    """Return (reuse_conversation_id, continuity_report, next_failure_key, next_streak)."""
    prev_id = state.get("conversation_id")
    if not isinstance(prev_id, str) or not prev_id.strip():
        prev_id = None

    last_failure_key = state.get("last_failure_key")
    if not isinstance(last_failure_key, str) or not last_failure_key.strip():
        last_failure_key = None

    streak = state.get("consecutive_failures", 0)
    if not isinstance(streak, int) or streak < 0:
        streak = 0

    if prev_id is None:
        if failure_key is not None:
            raise AgyAdapterError(
                "Cannot retry an unknown lane with no existing conversation."
            )
        return None, None, None, 0

    if failure_key is None:
        return prev_id, "reused", None, 0

    if last_failure_key == failure_key and streak >= 1:
        return None, "replaced", None, 0

    return prev_id, "reused", failure_key, 1


def build_agy_command(agy_bin: str, task: str, conversation_id: str | None) -> list[str]:
    command = [agy_bin, "--print", task, "--output-format", "json"]
    if conversation_id is not None:
        command.extend(["--conversation", conversation_id])
    return command


def validate_agy_response(
    stdout: str,
    expected_conversation_id: str | None,
    previous_conversation_id: str | None,
    continuity: str | None,
) -> tuple[str, str]:
    try:
        payload = json.loads(stdout)
    except json.JSONDecodeError as exc:
        raise AgyAdapterError(f"Agy did not return valid JSON: {exc}") from exc

    if not isinstance(payload, dict):
        raise AgyAdapterError("Agy JSON response must be an object.")

    status = payload.get("status")
    if status != "SUCCESS":
        raise AgyAdapterError(f"Agy run did not succeed (status={status!r}).")

    response = payload.get("response")
    if not isinstance(response, str) or not response.strip():
        raise AgyAdapterError("Agy response is missing a non-empty response.")

    returned_id = payload.get("conversation_id")
    if not isinstance(returned_id, str) or not returned_id.strip():
        raise AgyAdapterError("Agy response is missing a non-empty conversation_id.")

    if expected_conversation_id is not None and returned_id != expected_conversation_id:
        raise AgyAdapterError(
            "Agy returned a different conversation_id than requested for reuse."
        )

    if continuity == "replaced" and previous_conversation_id is not None and returned_id == previous_conversation_id:
        raise AgyAdapterError(
            "Agy returned the previous conversation_id after rotation."
        )

    return response, returned_id


def report_continuity(
    parent_thread: str,
    continuity: str,
    workflow_bin: str | None = None,
    env: dict[str, str] | None = None,
) -> None:
    if continuity not in REPORT_CONTINUITY_VALUES:
        raise ValueError(f"Invalid continuity value: {continuity!r}")

    binary = resolve_workflow_bin(workflow_bin)
    payload = json.dumps({"continuity": continuity}, separators=(",", ":")) + "\n"
    try:
        proc = subprocess.run(
            [binary, "--report-agent", parent_thread],
            input=payload,
            capture_output=True,
            text=True,
            env=env,
            check=False,
        )
    except OSError as exc:
        raise AgyAdapterError(
            f"Failed to execute WorkFlow CLI ({binary!r}): {exc}"
        ) from exc
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip()
        raise AgyAdapterError(
            f"workflow --report-agent failed with exit code {proc.returncode}: {detail}"
        )


def run_lane(
    *,
    parent_thread: str,
    lane: str,
    task: str,
    cwd: Path | None = None,
    failure_key: str | None = None,
    state_dir: Path | None = None,
    agy_bin: str = "agy",
    workflow_bin: str | None = None,
    timeout: float | None = None,
    env: dict[str, str] | None = None,
) -> str:
    normalized_parent = normalize_parent_thread(parent_thread)
    normalized_lane = normalize_non_empty(lane, "lane")
    normalized_task = normalize_non_empty(task, "task")
    normalized_failure_key = (
        normalize_non_empty(failure_key, "failure_key")
        if failure_key is not None
        else None
    )
    resolved_cwd = (cwd or Path.cwd()).resolve()
    if not resolved_cwd.is_dir():
        raise ValueError(f"Working directory does not exist: {resolved_cwd}")
    resolved_state_dir = state_dir or default_state_dir()
    scope_key = lane_scope_key(normalized_parent, resolved_cwd, normalized_lane)
    state_path = resolved_state_dir / f"{scope_key}.json"

    with lane_lock(resolved_state_dir, scope_key):
        state = load_lane_state(state_path)
        previous_id = state.get("conversation_id")
        if not isinstance(previous_id, str) or not previous_id.strip():
            previous_id = None

        reuse_id, continuity, next_failure_key, next_streak = decide_continuity(
            state, normalized_failure_key
        )
        command = build_agy_command(agy_bin, normalized_task, reuse_id)
        try:
            proc = subprocess.run(
                command,
                cwd=str(resolved_cwd),
                capture_output=True,
                text=True,
                timeout=timeout,
                env=env,
                check=False,
            )
        except OSError as exc:
            raise AgyAdapterError(f"Failed to execute Agy CLI ({agy_bin!r}): {exc}") from exc
        except subprocess.TimeoutExpired as exc:
            raise AgyAdapterError(f"Agy CLI timed out after {timeout}s.") from exc

        if proc.returncode != 0:
            detail = (proc.stderr or proc.stdout).strip()
            raise AgyAdapterError(
                f"Agy CLI failed with exit code {proc.returncode}: {detail}"
            )

        response, returned_id = validate_agy_response(
            proc.stdout,
            expected_conversation_id=reuse_id,
            previous_conversation_id=previous_id,
            continuity=continuity,
        )

        save_lane_state(
            state_path,
            {
                "conversation_id": returned_id,
                "last_failure_key": next_failure_key,
                "consecutive_failures": next_streak,
            },
        )

        if continuity is not None:
            report_continuity(
                normalized_parent,
                continuity,
                workflow_bin=workflow_bin,
                env=env,
            )

        return response


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run Agy in a scoped local continuity lane and report continuity to WorkFlow."
    )
    parser.add_argument(
        "--parent-thread",
        required=True,
        help="Parent WorkFlow CODEX_THREAD_ID (UUID) for lane scoping and --report-agent.",
    )
    parser.add_argument(
        "--lane",
        required=True,
        help="Logical lane name within the parent thread and working directory.",
    )
    parser.add_argument(
        "--task",
        required=True,
        help="Prompt string passed to `agy --print <task> --output-format json`.",
    )
    parser.add_argument(
        "--cwd",
        type=Path,
        default=None,
        help="Working directory for Agy and lane state scoping (defaults to current directory).",
    )
    parser.add_argument(
        "--failure-key",
        default=None,
        help="Failure key for a retry. First retry resumes; second consecutive rotates.",
    )
    parser.add_argument(
        "--state-dir",
        type=Path,
        default=None,
        help="Private local directory for lane state (defaults to $XDG_STATE_HOME/workflow-agy-lanes).",
    )
    parser.add_argument(
        "--agy-bin",
        default="agy",
        help="Path or name of the Agy CLI executable (default: agy).",
    )
    parser.add_argument(
        "--workflow-bin",
        default=None,
        help="Path or name of the WorkFlow CLI executable for --report-agent.",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=None,
        help="Optional timeout in seconds for the Agy CLI invocation.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        response = run_lane(
            parent_thread=args.parent_thread,
            lane=args.lane,
            task=args.task,
            cwd=args.cwd,
            failure_key=args.failure_key,
            state_dir=args.state_dir,
            agy_bin=args.agy_bin,
            workflow_bin=args.workflow_bin,
            timeout=args.timeout,
        )
    except (AgyAdapterError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(response)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
