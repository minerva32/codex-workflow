---
name: workflow-panel
description: Opens a live workflow DAG in the Codex desktop right panel at the start of substantial multi-stage work and keeps its stages and dependencies current. Also use when the user asks for a workflow graph, live status, or OmO-style workflow visibility.
---

# Workflow panel

Start the panel before substantial implementation, investigation, or other work with distinct stages worth tracking. In local Codex desktop chats, use automatic tracking below whenever two or more subagents will run concurrently, before spawning any of them. Use the panel for a direct request for workflow visibility even on a small task. Reuse the active WorkFlow tab for the same chat across follow-ups. Keep simple answers and one-step actions in chat.

Run `~/.codex/skills/workflow-panel/scripts/workflow` and pass a full snapshot as JSON on stdin. The launcher uses the installed native watcher when available and falls back to `workflow.py` on older installs. The watcher uses `CODEX_THREAD_ID` to isolate the current chat. Supply short user-facing labels in the user's language. `after` lists the 1-based indices of earlier prerequisite stages. Use actual prerequisites so independent work appears in the same wave. Optional `detail` records the latest relevant activity, result, or blocker for the node inspector.

```json
{"title":"검색 속도 개선","steps":[{"name":"병목 확인","status":"completed"},{"name":"인덱스 변경","status":"in_progress","after":[1]},{"name":"비교용 측정 준비","status":"in_progress","after":[1]},{"name":"성능 재측정","status":"pending","after":[2,3]}]}
```

Each write returns `url`, `path`, and `openPanel`. Run the installed script at its given absolute path so it saves the files under `~/.codex/workflow-panels/<threadId>`, where the MCP App reads them. In Codex desktop, call the installed `workflow-dag@local-workflow` plugin's `open_workflow` for the chat's first automatic open when `openPanel` is true. Pass `threadId` set to the current `CODEX_THREAD_ID` and `viewerUrl` set to the returned `url`. On subsequent turns, publish snapshots and reuse the same tab, including after a loopback URL change. If the tab was closed, keep publishing snapshots and leave it closed. To reopen it on explicit user request, call `open_workflow` with `reopen: true` and the current viewer URL. If opening the tab fails, verify the storage path and tool availability, then report any remaining blocker. Open a browser tab only when the user asks for the browser view.

For in-chat links on Android Codex Remote, use the sibling [workflow-mobile](../workflow-mobile/SKILL.md) skill when the user wants the mobile preview.

For a checkpoint-driven view, run the script again with the revised snapshot after meaningful progress. Use `pending`, `in_progress`, `verifying`, `completed`, `failed`, `blocked`, or `cancelled` according to observed state. Set `progress` to the latest concrete milestone and `result` to the confirmed outcome or reason for failure, blockage, or cancellation. The inspector shows the state-appropriate field when the user selects a node. Keep step order stable during updates. Before the final response, record the actual outcome and any unfinished stages. The user can close the tab at any time, and the saved HTML remains available.

`publication: "queued"` means an active watcher accepted the full revision for publication. Where a later action depends on the revised graph, verify that the watcher has applied it before dispatching. Normal snapshot writes report `publication: "applied"`.

When a completed turn is followed by a new request, the native panel shows the new turn's observed phases in the same tab while waiting for its detailed graph. Publish a new full snapshot near the start of substantial work, with the current request's title, stages, and dependencies.

For a confirmed continuation of the current goal, preserve the saved plan before publishing the first update. Check the native `task_started` attribution for a goal turn linked to the prior turn by `parent_turn_id` and the same `root_turn_id`, or confirm a same-ID restart after interruption. Read `workflow-state.json` and the authored stamp in `workflow.html` in the current panel directory. Keep the title and existing stage positions, status, details, results, and attempt numbers where they still apply. Set the new snapshot's `continues_from` to the previous `<!-- WorkFlow plan: … -->` number as a string. The Rust writer validates the stamp and carries saved results and progress for matching stages. For a fresh retry, set its node pending with the next attempt number and the new task name before dispatch. A separate composer request uses a fresh plan without `continues_from`.

When the user adds instructions to a running turn, the native panel shows the request as under review when the same turn records an `item_completed` `UserMessage` with a client ID. Find that event's `item.id` in this chat's transcript. Once you incorporate the request, put that ID in `responds_to` on the full snapshot that implements the change. The native panel shows completion only after the matching snapshot has been published. Keep unaffected completions, assignees, attempts and results as you revise. For a queued revision, verify it was applied before dispatch. While tracking workers the title and registered worker stages stay in place. Continue to use the same tab and arm a fresh watcher when changing registered worker assignments.

For automatic tracking, add `"agent":"task_name"` to each worker node and start it as `pending`. A pending join can use `"agent_join":true` with `after` pointing to the worker nodes. Run the same script with `--watch-agents`. It prints the view URL, stays active in the shell session, and updates those steps from the current turn's recorded `SubAgentActivity` events. Before spawning agents with those exact task names, call the opener only if `openPanel` is true. The MCP App writes timestamped state observations to `app-events.jsonl` beside the returned HTML. For a dedicated-tab verification, require a fresh observation showing the pending graph before the first spawn and compare its subsequent observations with the actual lifecycle events. Wait for the watcher to finish and check its outcome. The watcher reads this chat's local session file and publishes only status and the supplied node descriptions. Its event format depends on the local Codex version.

For tasks without tracked Codex subagents, use the checkpoint updates described above. The graph lays out waves left to right and animates running paths. When waves overflow, drag the graph background with the mouse to pan horizontally. The crosshair shows whether automatic following is on. While following, all active nodes are highlighted, and the entire graph zooms out uniformly when needed to fit them together. When every stage settles, the inspector selects the final stage. Panning, choosing a node, or opening its history suspends following. Turn following back on with the crosshair to return to the active nodes or final result. Automatic selection respects keyboard focus in the graph.

Each tracked node shows the actual Codex task name after the recorded start. The detail also shows the Codex nickname when available. A retry updates both from the new worker and keeps the previous assignment in the collapsed history.

In `ulw` or `ulw-execute`, map independent plan items to nodes in the same wave and show acceptance checks and delivery as dependent stages. Give every tracked worker the parent `CODEX_THREAD_ID` and the command below in its handoff. Have it report at meaningful checkpoints and publish its verified result and outcome before returning. The watcher matches reports to the actual child thread ID recorded in a start event. A report cannot start or end a worker. `phase: "verifying"` can show checks in progress. A completed Codex worker's declared `outcome` distinguishes successful work from `failed`, `blocked` (including an unmet `[~]` item), or `cancelled` work. Keep manual review, PR, and delivery states current from their actual approvals, CI, or landing result. Use the plan, evidence ledger, and actual tool outcomes as the ground truth when a stage reopens.

```sh
"$HOME/.codex/skills/workflow-panel/scripts/workflow" --report-agent PARENT_THREAD_ID <<'JSON'
{"phase":"verifying","progress":"변경을 적용했고 회귀 검사를 시작했습니다."}
JSON
```

At the end, send `{"outcome":"completed","result":"회귀 검사 3건 통과. 변경은 검증용 worktree에 저장했습니다."}` with the same command. For failure, report the failed check and the observed reason. If interrupted before a result is reported, the watcher records the interruption and the last progress report in the node's result. Use short, user-facing summaries and avoid copying command output or transcript text into reports.

When LazyCodex `ulw`/`ulw-execute` reopens a stage after a failed gate, blocker, interruption, or plan change, keep the workflow title, stage name, and stage position stable. Increment its `attempt` (the first pass is `1`), update its `detail` with the observed reason and next action, and reset only downstream stages whose results are invalidated. For an anticipated retry while the same batch is still running, give that step a `retry_agents` array of the reserved task names when arming it. A real start from such a name reopens the same node, increments its attempt, and resets affected automatic joins. Once a batch watcher has finished, arm it again with the retry's task name on the existing stage before redispatching. The watcher preserves the previous terminal outcome in the inspector's collapsed attempt history and clears prior progress and result text at the actual start so the main detail tracks the new attempt. For work performed in the current chat, publish `in_progress` when that stage actually reopens. The live view follows the reopened stage in the same tab when automatic following is on.

The watcher consumes ready events before exiting and briefly waits for an unused reserved retry when its last tracked work fails. Re-arm before a later dispatch once the watcher has exited. A terminal report still belongs to its recorded child and attempt. Send it before returning so it can update the graph while monitoring is active.

Enter short labels and findings only. Keep prompts, transcripts, secrets, and raw tool outputs out of the snapshot. The viewer serves only the generated HTML on loopback and exits after 15 minutes without requests.

## Handoffs and return summary

When actually handing off a result, include a top-level `handoffs` array in the full snapshot. Record the sending and receiving step numbers (1-based), their attempts, a unique event ID (letters, digits, hyphens or underscores), and a short, non-sensitive summary. Only record direct dependencies. Keep prior records in revisions and retry snapshots. Remap endpoints when reordering and drop removed dependencies. A dependency alone supplies no evidence of transmission.

```json
{"title":"Review","steps":[{"name":"Collect","status":"completed"},{"name":"Review","status":"in_progress","after":[1]}],"handoffs":[{"id":"sources_1","from":1,"to":2,"from_attempt":1,"to_attempt":1,"summary":"Three source references for review","received":false}]}
```

After a recipient confirms the item or demonstrates reading it, set `received` to true on that record and republish. Keep it false while unconfirmed. Use a fresh ID for each new transfer. Click a recorded connector or focus it and press Enter or Space to inspect the handoff. After returning to a hidden panel, review the summary of changes since leaving. Recovery counts are a subset of completed steps.
