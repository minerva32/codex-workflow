# Changelog

Each release increments the patch number by one, as in `1.2.0 → 1.2.1`.

## Unreleased

## [1.2.4] · 2026-12-27

### Shared

- Read just the graph on refresh and reject snapshots cut off before the viewer script.
- Skip dependency scans when a stage's name and status are unchanged.
- Check viewer availability with HEAD in the Python fallback and keep compatibility with older viewers.

- Use Home or End on a graph card to focus the first or last stage in its Wave without changing the selection.
- Count each offscreen active stage once, even when it crosses two edges of the graph.
- Show completed and total stages in each Wave heading, including updates on retry.
- Keep keyboard focus on the selected stage when a plan update removes the focused graph or Tasks button. Leave focus outside the panel alone.
- Accept optional `continuity` (`reused` or `replaced`) fields in `workflow --report-agent` after verifying the actual conversation ID, extend the unused reserved retry grace window to 90 seconds, and add an optional standalone Python Agy continuity lane adapter and mock tests under `examples/agy/`.
- Reuse unchanged legacy snapshots and trim the native and fallback MCP packages.
- Strip native watcher release symbols to reduce the macOS download size.
- Start native transcript watching faster when the active turn started near the end of a long session, and reuse the serialized MCP tools list.

### Desktop

- Jump to the selected row from the Tasks heading in plans with three or more stages.
- Bring the selected graph card back into view and focus it when you choose the same stage again in Tasks. Keep zoom and auto-follow unchanged.
- Show `↻` (resumed conversation) and `⇄` (changed conversation) continuity indicators on stage nodes, details, and attempt history, even when the wrapper name differs.
- Inspect recorded handoffs on graph arrows, including acknowledgement and attempt history.
- Summarize completions, retries, recoveries and unresolved failures on return to a hidden panel.

- Animate the first board and newly added cards, carrying each visible dependent card from its prerequisite. Distinguish retries in place and respect paused or reduced motion.
- Jump to an unfinished prerequisite from a waiting stage and highlight the dependency in the graph.
- Inspect the added and changed stages after an additional request is applied, including before and after values.
- Preserve the authored DAG across confirmed goal continuations, including completed results and retry history.
- Show a follow-up request as under review until the snapshot that acknowledges it is published.
- Update a changed stage in place and reuse graph geometry and inspector references across progress snapshots.
- Show a live Tasks checklist beneath the graph. In wide views, stage details and Tasks sit side by side below the full-width DAG. Completed tasks gain a muted strike-through.
- Open the WorkFlow tab automatically once per chat. Follow-up turns keep publishing updates, and a closed tab reopens on request.
- Expand the graph in wide desktop views, with larger cards and room for more waves.
- Keep moving dashed links into running stages. On completion, trace incoming links in green before wrapping the completed card.

## [1.2.3] · 2026-12-03

### Desktop

- Animate running stage outlines and carry completion color from the finished stage into its outgoing arrows. Start a blue outline only when the successor begins running.
- Limit long card titles to two or three lines and keep the full title in stage details. Use arrow keys to move between nodes and jump directly to active stages outside the viewport.
- Detect the first session transcript during an open MCP poll and clear the steering review when work resumes on a turn awaiting its first detailed plan.

### Mobile

- Open a live WorkFlow graph from the same Android Codex Remote chat. The separate mobile skill posts the preview link when two tracked workers are running.
- Recover live updates after a stalled HTTP response while preserving the last confirmed graph.

### Shared

- Bound connection handling and request read time in the Python fallback viewer so a stalled request cannot block the viewer indefinitely.
- Ship and test matching Apple Silicon release assets, clarify native and legacy installation, and display the active MCP version and backend on the WorkFlow label.

## [1.2.2] · 2026-12-02

- Reconcile unfinished stages when a Codex turn ends or is interrupted. Distinguish consecutive short turns and refresh the live view promptly when the session log changes or is replaced.
- Track a reserved retry after the last worker fails, skip malformed transcript records, and merge late results for the current attempt while monitoring is active. Distinguish a queued plan revision from an applied one.
- Focus a stage that blocks downstream work. Preserve scroll, keyboard focus, attempt history, and arrow entrance motion across plan revisions. Offer readable navigation between widely separated active stages.
- Keep snapshot updates available for large graphs, show reconnecting status when refreshes fail, and prevent late polls from reactivating a closed tab.

## 1.2.1 · 2026-12-01

- Show the current request's stages in the same tab after a completed turn. Use the detailed graph as soon as it is available.
- Flag instructions added during a running turn. Apply plan revisions while the native watcher continues to track worker progress and attempts.
- Hide scrollbars while keeping graph panning and scrolling available.

## [1.2.0] · 2026-12-01

- Run the event watcher and MCP server as native Rust executables. Keep the Python and Node.js launch paths available in source builds.
- Speed up watcher startup, lower the MCP server's memory use, and skip graph layout work for progress-only updates. [Performance measurements](docs/performance/README.md)
- Give the graph more vertical room and draw long connections with rounded bends. Pending nodes appear without incoming arrows. When work starts, the arrow travels from its predecessor with a dashed trail. Completed connections become solid.
- Smoothly scroll the graph when automatic focus moves to a node outside the viewport. Keep the same scale across all waves when zooming out to show parallel work.

## [1.1.1] · 2026-11-30

- Reuse the WorkFlow tab across turns in the same chat, including after a viewer URL change.
- Track panel presence so closing the tab allows the next workflow to reopen it. Keep snapshots isolated by chat.
- Show the actual task name on the node and the worker nickname in the details when available.

## [1.1.0] · 2026-11-30

- Publish the initial Codex Desktop MCP App, local marketplace, and WorkFlow skill.
- Show a horizontal live graph with waves, subagent lifecycle updates, stage details, and retry history.
- Follow active work automatically and support manual panning, an animation pause control, and the Codex theme.

[1.2.3]: https://github.com/minerva32/codex-workflow/releases/tag/v1.2.3
[1.2.2]: https://github.com/minerva32/codex-workflow/releases/tag/v1.2.2
[1.2.0]: https://github.com/minerva32/codex-workflow/releases/tag/v1.2.0
[1.1.1]: https://github.com/minerva32/codex-workflow/tree/62383b25b33c98890b6a7f6219e2337b766aebdf
[1.1.0]: https://github.com/minerva32/codex-workflow/tree/dc568a28f0d1b739a5f230e0a7793878a8cd9e26
