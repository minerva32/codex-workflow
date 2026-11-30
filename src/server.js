import { appendFile, readFile } from "node:fs/promises";
import { watch } from "node:fs";
import { createHash } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { McpServer } from "@modelcontextprotocol/server";
import { StdioServerTransport } from "@modelcontextprotocol/server/stdio";
import { RESOURCE_MIME_TYPE, registerAppResource, registerAppTool } from "@modelcontextprotocol/ext-apps/server";
import { z } from "zod";

const home = join(homedir(), ".codex");
const uiUri = "ui://workflow-dag/panel.html";
const server = new McpServer({ name: "workflow_dag", version: "1.1.0" });
const watchedRun = z.object({
  threadId: z.uuid(),
  viewerUrl: z.string().regex(/^http:\/\/127\.0\.0\.1:[0-9]{1,5}\/[A-Za-z0-9_-]{27}\/workflow$/),
});
const observedPanel = z.object({
  mode: z.enum(["inline", "fullscreen", "pip"]).optional(),
  selected: z.number().int().positive().optional(),
  selectedState: z.enum(["pending", "in_progress", "verifying", "completed", "failed", "blocked", "cancelled"]).optional(),
  attempt: z.number().int().positive().optional(),
  inspector: z.enum(["progress", "result"]).optional(),
  running: z.array(z.number().int().positive()).max(500),
  moving: z.array(z.number().int().positive()).max(500).optional(),
  settled: z.array(z.number().int().positive()).max(500).optional(),
  done: z.number().int().nonnegative(),
  scroll: z.number().int().nonnegative(),
});
const lastObservation = new Map();

async function readSnapshot({ threadId, viewerUrl }) {
  const path = join(home, "workflow-panels", threadId);
  const viewer = JSON.parse(await readFile(join(path, "viewer.json"), "utf8"));
  if (viewer.url !== viewerUrl) throw new Error("This workflow viewer is no longer current.");
  const html = await readFile(join(path, "workflow.html"), "utf8");
  const main = html.match(/<main>[^]*?<\/main>/)?.[0];
  if (!main || Buffer.byteLength(main) > 1024 * 1024) throw new Error("Invalid workflow snapshot.");
  return main;
}

function snapshotVersion(main) {
  return createHash("sha256").update(main).digest("hex");
}

async function waitForSnapshot(run, after) {
  const path = join(home, "workflow-panels", run.threadId);
  const controller = new AbortController();
  let changed;
  const update = new Promise((resolve) => { changed = resolve; });
  const watcher = watch(path, { signal: controller.signal }, (_event, name) => {
    if (name === "workflow.html" || name === "viewer.json") changed();
  });
  watcher.on("error", changed);
  try {
    const main = await readSnapshot(run);
    if (snapshotVersion(main) !== after) return main;
    await Promise.race([update, sleep(6500, undefined, { signal: controller.signal })]);
    return await readSnapshot(run);
  } finally {
    controller.abort();
  }
}

registerAppResource(server, "WorkFlow", uiUri, { mimeType: RESOURCE_MIME_TYPE }, async () => {
  const template = await readFile(join(home, "skills/workflow-panel/scripts/workflow.html"), "utf8");
  const bridge = await readFile(new URL("./panel.js", import.meta.url), "utf8");
  const text = template
    .replace("<!-- workflow -->", '<main id="workflow-loading" role="status">WorkFlow 연결 중…</main>')
    .replace("</body>", () => `<script>${bridge.replaceAll("</script", "<\\/script")}</script></body>`);
  return { contents: [{
    uri: uiUri, mimeType: RESOURCE_MIME_TYPE, text,
    _meta: { ui: { prefersBorder: false }, "openai/ui": { availableDisplayModes: ["fullscreen"], preferredDisplayMode: "fullscreen" } },
  }] };
});

registerAppTool(server, "open_workflow", {
  title: "WorkFlow",
  description: "Open this chat's prepared live workflow DAG before spawning parallel Codex subagents. Use the thread ID and viewer URL from the already-running workflow panel watcher.",
  inputSchema: watchedRun,
  annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: false },
  _meta: {
    ui: { resourceUri: uiUri, visibility: ["model"] },
    "openai/ui": { preferredModelDisplayMode: "fullscreen" },
  },
}, async (run) => {
  const main = await readSnapshot(run);
  return { content: [{ type: "text", text: "WorkFlow를 표시할 준비가 됐습니다." }], _meta: { run, main, version: snapshotVersion(main) } };
});

registerAppTool(server, "read_workflow_snapshot", {
  title: "WorkFlow 상태 갱신",
  inputSchema: watchedRun.extend({ observed: observedPanel, after: z.string().regex(/^[a-f0-9]{64}$/).optional() }),
  annotations: { destructiveHint: false, idempotentHint: true, openWorldHint: false },
  _meta: { ui: { visibility: ["app"] } },
}, async ({ observed, after, ...run }) => {
  const main = await readSnapshot(run);
  const receipt = JSON.stringify(observed);
  if (lastObservation.get(run.viewerUrl) !== receipt) {
    lastObservation.set(run.viewerUrl, receipt);
    await appendFile(join(home, "workflow-panels", run.threadId, "app-events.jsonl"),
      `${JSON.stringify({ at: new Date().toISOString(), ...observed })}\n`, { mode: 0o600 });
  }
  const next = after && snapshotVersion(main) === after ? await waitForSnapshot(run, after) : main;
  const version = snapshotVersion(next);
  return { content: [], structuredContent: { version, main: version === after ? "" : next } };
});

await server.connect(new StdioServerTransport());
