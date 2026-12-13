# Standalone Agy Continuity Adapter (Optional Example)

`agy_lane.py` is an optional, standalone Python 3.9+ adapter (standard library only, no installation step) that runs `agy` in a locally scoped conversation lane and reports conversation continuity (`reused` or `replaced`) to WorkFlow via `workflow --report-agent <PARENT_THREAD_ID>`.

It carries no personal paths, no personal settings, and no permission-bypass flags.

## Contract

### Agy invocation and validation

- Fresh run (initial run or rotation):
  ```sh
  agy --print "<task>" --output-format json
  ```
- Reused run (ordinary follow-up or first retry):
  ```sh
  agy --print "<task>" --output-format json --conversation "<conversation_id>"
  ```
- Before updating local lane state or reporting to WorkFlow, the adapter requires:
  1. Exit code `0` from `agy`.
  2. A JSON object on stdout with `"status": "SUCCESS"`, a non-empty string `"response"`, and a non-empty string `"conversation_id"`.
  3. On reuse, the returned `"conversation_id"` must equal the requested `--conversation` ID.
  4. On rotation, the returned `"conversation_id"` must differ from the previous conversation ID.
- On success, stdout prints only the `"response"` text (never `conversation_id`).
- If any check fails, or if `--failure-key` is passed for an unknown lane with no existing conversation, the adapter exits non-zero without mutating lane state or calling `workflow --report-agent`.

### Private local lane state and locking

- Lane state is stored privately under `$XDG_STATE_HOME/workflow-agy-lanes` (or `~/.local/state/workflow-agy-lanes` when `XDG_STATE_HOME` is unset), or at `--state-dir`.
- Newly created state directories use `0700` permissions (an existing `--state-dir` is left with its existing permissions); lock and state files use `0600` permissions and atomic writes.
- Each lane is scoped by the tuple `(parent_thread_uuid, resolved_cwd, lane_name)` hashed with SHA-256.
- An exclusive `flock` on the lane's `.lock` file serializes concurrent runs for the same scope.

### Retry and rotation policy

| Situation | `--failure-key` | Agy invocation | Continuity report |
| --- | --- | --- | --- |
| Initial run in lane | omitted | Fresh (`--print ... --output-format json`) | None |
| Retry on unknown lane | `--failure-key <key>` | Rejected before running `agy` | None |
| Ordinary follow-up | omitted | Resumes with `--conversation <id>` (clears failure streak) | `{"continuity":"reused"}` |
| First retry for a failure key (or a new failure key) | `--failure-key <key>` | Resumes with `--conversation <id>` | `{"continuity":"reused"}` |
| Second consecutive retry for the same failure key | `--failure-key <key>` | Rotates to a fresh run (no `--conversation`, resets streak) | `{"continuity":"replaced"}` |

### WorkFlow reporting privacy

When continuity is `reused` or `replaced`, the adapter runs:

```sh
workflow --report-agent <PARENT_THREAD_ID>
```

with stdin set strictly to `{"continuity":"reused"}` or `{"continuity":"replaced"}`. No Agy conversation IDs, lane names, or failure keys are ever sent to WorkFlow.

`CODEX_THREAD_ID` must be set in the environment to the tracked worker's child thread ID, matching WorkFlow's `--report-agent` contract.

## Examples

```sh
export CODEX_THREAD_ID="<child-worker-thread-uuid>"
PARENT="<parent-workflow-thread-uuid>"

# 1. Initial run (creates a new Agy conversation; no continuity report)
python3 examples/agy/agy_lane.py \
  --parent-thread "$PARENT" \
  --lane review \
  --task "Audit error handling in src/client.ts"

# 2. Ordinary follow-up (resumes the same conversation; reports {"continuity":"reused"})
python3 examples/agy/agy_lane.py \
  --parent-thread "$PARENT" \
  --lane review \
  --task "Also check retry backoff bounds"

# 3. First retry for a failure key (resumes; reports {"continuity":"reused"})
python3 examples/agy/agy_lane.py \
  --parent-thread "$PARENT" \
  --lane review \
  --failure-key lint-timeout \
  --task "Fix the lint timeout and re-verify"

# 4. Second consecutive retry for the same failure key (rotates; reports {"continuity":"replaced"})
python3 examples/agy/agy_lane.py \
  --parent-thread "$PARENT" \
  --lane review \
  --failure-key lint-timeout \
  --task "Start fresh to resolve the lint timeout"
```

Pass `--workflow-bin /path/to/workflow` if `workflow` is not on `PATH` and not installed at `~/.codex/skills/workflow-panel/scripts/workflow`.

## Mock tests

Run the standalone mock test suite (does not invoke a real `agy` or `workflow` binary):

```sh
python3 -m unittest discover -s examples/agy -v
```
