---
name: workflow-mobile
description: Posts a live WorkFlow DAG link in the current Android ChatGPT Codex Remote chat. Use when the user wants to follow WorkFlow or parallel subagents from Android Remote.
---

# WorkFlow Mobile

Use the current chat's snapshot and watcher from [workflow-panel](../workflow-panel/SKILL.md). The shared launcher is at `~/.codex/skills/workflow-panel/scripts/workflow`. Keep any watcher already following the current batch.

- When the user wants mobile tracking, post the prepared snapshot's `mobileUrl` once in assistant commentary as soon as the watcher reports two tracked subagents running concurrently. Post the link during the run so the user can follow it from their phone.
- When the user directly asks to open the current graph, post the link immediately. Share the loopback link only in the current chat. Reuse it for stage updates and retries in the same turn while its viewer is reachable.
- Use the prepared `mobileUrl` as the target of a descriptive Markdown link. It includes `localhost` and the mobile query needed for live refresh. A tap opens ChatGPT's computer preview with stage details and live updates. ChatGPT controls any confirmation it shows.

The Mac must remain connected to Codex Remote. The loopback viewer expires after 15 minutes without requests. Use a newly prepared link if it expires.
