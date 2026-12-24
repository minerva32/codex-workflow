<div align="center">

<img src="docs/assets/workflow-mark.svg" width="76" height="76" alt="" />

# WorkFlow

Follow parallel agents, retries, and handoffs in the Codex Desktop side panel.

[Install](#install-on-macos) · [Demos](#demos) · [Releases](https://github.com/minerva32/codex-workflow/releases) · [Changelog](CHANGELOG.md)

</div>

---

## Demos

> Review this TypeScript SDK for release. Run API contracts, error handling, test coverage, performance, packaging, and documentation checks in parallel, merge the findings, and write a release decision.

<p>
  <img src="docs/assets/workflow-demo.gif" alt="WorkFlow dark-theme replay showing six concurrent TypeScript SDK release checks, merging findings, and auto-focusing a newly added release decision" width="100%" />
</p>

Six agents review the SDK in parallel. Follow the green paths as their findings converge on a release decision.

### Adaptive Retry

<p>
  <img src="docs/assets/adaptive-retry.gif" alt="WorkFlow dark-theme replay showing a missing HTTP export where Finch resumes, Robin takes over, and attempt history opens" width="100%" />
</p>

Finch retries a missing export in the same conversation **↻**. Robin takes over in a new one **⇄**. Expand the node to compare both failed attempts.

### Interactive Inspection

<p>
  <img src="docs/assets/interactive-inspection.gif" alt="WorkFlow dark-theme replay showing Iris sending Sage a schema and 72 test cases on a handoff arrow, followed by a return summary with two finished checks" width="100%" />
</p>

Select the arrow to see what Iris sent to Sage. When you return, the summary shows how many checks finished.

> *All three demos are English dark-theme replays captured from the public WorkFlow desktop renderer with sample data.*

## Navigation

| Action | How |
| --- | --- |
| Inspect a stage or handoff | Click a node for progress, results, nickname, or attempt history, or click an arrow for recorded handoffs. |
| Jump in plan order | Find Tasks below the details, or beside them in wide views. With three or more stages, use **선택한 작업 찾기** to focus the selected row. Activate that row to return to its card without changing zoom or auto-follow. |
| Follow or pan the graph | Click the crosshair to follow the active wave, drag to pan, or click the off-screen arrow badge. |
| Move with the keyboard | Use arrow keys to move between graph cards. Home and End focus the first and last cards in the same Wave. Press Enter or Space to open details. |
| Check version and status | Hover over WorkFlow for the version and MCP backend. One tab stays live across follow-ups. |

## Install on macOS

WorkFlow pairs a local MCP App with a Codex skill. You need Codex Desktop with local MCP Apps and its `codex` CLI.

### Prebuilt package for Apple Silicon

Download the `macos-arm64.tar.gz` package and `SHA256SUMS` from the [latest release](https://github.com/minerva32/codex-workflow/releases/latest). Keep the extracted folder in a stable location because Codex uses it as the local marketplace source.

```sh
shasum -a 256 -c SHA256SUMS
tar -xzf codex-workflow-v1.2.3-macos-arm64.tar.gz
cd codex-workflow-v1.2.3
```

Use the filenames from the release you download, then continue to **Register the native build** below.

### Build from source

Native source builds require Rust 1.91 or newer with Cargo and Node.js 22 or newer with npm.

```sh
git clone https://github.com/minerva32/codex-workflow.git
cd codex-workflow
npm ci
npm run build
```

### Register the native build

From the extracted package or the source checkout, run:

```sh
mkdir -p "$HOME/.codex/skills"
cp -R skills/workflow-panel "$HOME/.codex/skills/"
install -m 755 workflow-dag/dist/workflow "$HOME/.codex/skills/workflow-panel/scripts/workflow-native"
codex plugin marketplace add "$PWD"
codex plugin add workflow-dag@local-workflow
```

Start a new chat after installing. Ask Codex to use the `workflow-panel` skill on a task. To make WorkFlow the default for parallel delegation, add this instruction to `~/.codex/AGENTS.md`:

> Apply the workflow-panel skill before parallel subagent work. Prepare the pending worker nodes and start the watcher. When it reports `openPanel: true`, open the WorkFlow tab before spawning the first worker. Update snapshots on follow-up turns and reopen the tab only when I ask. Use the same task names in the plan and agent calls.

For LazyCodex `/ulw` runs, ask Codex to map WorkFlow to the plan's stages and use the reporting commands described in the [skill](skills/workflow-panel/SKILL.md).

Install the optional Android ChatGPT Codex Remote skill alongside `workflow-panel` with this command.

```sh
cp -R skills/workflow-mobile "$HOME/.codex/skills/"
```

Ask Codex to follow WorkFlow from Android Remote. The [mobile skill](skills/workflow-mobile/SKILL.md) posts one link in the current chat when two workers are running. Tap the link to open ChatGPT's computer preview, then tap a stage to see its details. The graph refreshes while the preview stays open. Ask for a fresh link if the local viewer has expired. The two skills share the same watcher and snapshot.

`npm run build` builds the native `workflow` and `workflow-mcp` executables for the current machine and places them in `workflow-dag/dist/` with the browser's `panel.js`. The skill launcher finds `workflow-native` next to `workflow.html`. The plugin launcher finds `workflow-mcp` next to `panel.js`. The installed native components run without Node.js or Python.

### Register the legacy build

The legacy build requires Node.js 22 or newer with npm and Python 3.9 or newer. Run this from a fresh source checkout.

```sh
npm ci
npm run build:legacy
mkdir -p "$HOME/.codex/skills"
cp -R skills/workflow-panel "$HOME/.codex/skills/"
codex plugin marketplace add "$PWD"
codex plugin add workflow-dag@local-workflow
```

If a native installation is already present, start Codex with `WORKFLOW_USE_LEGACY=1` in its environment to select both the Node.js MCP server and the Python watcher. Keep the legacy build's `server.mjs` available in the installed plugin. The MCP launcher looks for `node` on the Codex process's `PATH` and in the standard Homebrew locations for Apple Silicon and Intel Macs.

## Optional Agy continuity example

For teams delegating worker lanes through the `agy` CLI, [examples/agy/README.md](examples/agy/README.md) provides a small, optional, standalone Python adapter (`examples/agy/agy_lane.py`) and mock tests. It keeps per-lane conversation state local and private, resumes on ordinary follow-ups and first retries, rotates on a second consecutive retry with the same failure key, and reports only `{"continuity":"reused"}` or `{"continuity":"replaced"}` via `workflow --report-agent`.

## Local data

The watcher reads local Codex session events and writes a per-chat snapshot under `~/.codex/workflow-panels/`. The plugin reads those snapshots to update the view. Subagent tracking depends on the session event format in your Codex build.
