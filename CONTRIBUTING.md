# Contributing to WorkFlow

Use `main` as the integration branch. Create a short-lived branch and a separate Git worktree from `origin/main` for each change.

| Branch | Scope | Verify before merging |
| --- | --- | --- |
| `desktop/<task>` | Codex desktop panel and MCP App | Desktop panel behavior |
| `mobile/<task>` | Android Codex Remote link and preview | Link delivery, opening, and live refresh on Android |
| `shared/<task>` | Watcher, snapshots, shared renderer, or repository tooling | Both desktop and mobile for shared behavior. Check the affected workflow for tooling-only changes. |

Keep each pull request focused on its change. When desktop and mobile depend on the same change, include the shared implementation and the checks for both surfaces in one pull request. Use a new worktree when a different session is already editing the main checkout.

Record user-facing changes under `Unreleased` in [CHANGELOG.md](CHANGELOG.md). Use `Desktop`, `Mobile`, and `Shared` headings as applicable. Release desktop and mobile under one project tag. Increase the patch version by one when publishing a release and move the relevant `Unreleased` entries under that version.
