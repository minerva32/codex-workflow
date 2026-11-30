# WorkFlow

WorkFlow is a local Codex Desktop plugin and skill. It opens a horizontal, live task graph in the Codex side panel and follows the stages of a chat.

- Watch parallel subagents start, finish, or stop. Each worker node shows its recorded Codex task name. The details also show its nickname when available.
- Click a node to read its progress, result, or blocker. Retries reuse the same node and preserve previous attempts in a collapsed section.
- Follow the active wave with the crosshair or drag the graph background to look around. The panel follows the Codex theme.
- Keep one WorkFlow tab open across follow-ups in the same chat. The graph updates as new stages are prepared.

## Install on macOS

You need Codex Desktop with local MCP Apps, its `codex` CLI, Python 3.9 or newer, and Node.js 22 or newer.

```sh
git clone https://github.com/minerva32/codex-workflow.git
cd codex-workflow
npm ci
npm run build
mkdir -p "$HOME/.codex/skills"
cp -R skills/workflow-panel "$HOME/.codex/skills/"
codex plugin marketplace add "$PWD"
codex plugin add workflow-dag@local-workflow
```

Start a new chat after installing. Ask Codex to use the `workflow-panel` skill on a task. To make WorkFlow the default for parallel delegation, add this instruction to `~/.codex/AGENTS.md`:

> Apply the workflow-panel skill before parallel subagent work. Prepare the pending worker nodes, start the watcher, and open the WorkFlow tab before spawning the first worker. Use the same task names in the plan and agent calls.

For LazyCodex `/ulw` runs, ask Codex to map WorkFlow to the plan's stages and use the reporting commands described in the [skill](skills/workflow-panel/SKILL.md).

## Local data

The watcher reads local Codex session events and writes a per-chat snapshot under `~/.codex/workflow-panels/`. The plugin reads those snapshots to update the view. Subagent tracking depends on the session event format in your Codex build.
