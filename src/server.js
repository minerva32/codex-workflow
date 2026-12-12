import { access, appendFile, mkdir, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { createReadStream, watch } from "node:fs";
import { createHash, randomUUID } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { McpServer } from "@modelcontextprotocol/server";
import { StdioServerTransport } from "@modelcontextprotocol/server/stdio";
import { RESOURCE_MIME_TYPE, registerAppResource, registerAppTool } from "@modelcontextprotocol/ext-apps/server";
import { z } from "zod";
import manifest from "../workflow-dag/.codex-plugin/plugin.json" with { type: "json" };

const home = join(homedir(), ".codex");
const uiUri = "ui://workflow-dag/panel.html";
const server = new McpServer({ name: "workflow_dag", version: manifest.version });
const watchedRun = z.object({
  threadId: z.uuid(),
  viewerUrl: z.string().regex(/^http:\/\/127\.0\.0\.1:[0-9]{1,5}\/[A-Za-z0-9_-]{27}\/workflow$/),
});
const panelRun = watchedRun.extend({ panelKey: z.uuid().optional(), panelId: z.uuid().optional() });
const observedPanel = z.object({
  mode: z.enum(["inline", "fullscreen", "pip"]).optional(),
  selected: z.number().int().positive().optional(),
  selectedState: z.enum(["pending", "in_progress", "verifying", "completed", "failed", "blocked", "cancelled"]).optional(),
  attempt: z.number().int().positive().optional(),
  inspector: z.enum(["progress", "result"]).optional(),
  running: z.array(z.number().int().positive()).max(4096),
  moving: z.array(z.number().int().positive()).max(4096).optional(),
  settled: z.array(z.number().int().positive()).max(4096).optional(),
  done: z.number().int().nonnegative(),
  scroll: z.number().int().nonnegative(),
});
const lastObservation = new Map();
let lastSnapshot;

async function rememberDesktopOpen(path) {
  try {
    await writeFile(join(path, "desktop-opened"), "", { flag: "wx", mode: 0o600 });
    return true;
  } catch (error) {
    if (error.code === "EEXIST") return false;
    throw error;
  }
}

async function hasFullscreenEvent(file) {
  const fullscreen = (line) => {
    try { return JSON.parse(line)?.mode === "fullscreen"; }
    catch (error) {
      if (error instanceof SyntaxError) return false;
      throw error;
    }
  };
  let pending = [];
  try {
    for await (const chunk of createReadStream(file, { encoding: "utf8" })) {
      const lines = chunk.split("\n");
      const tail = lines.pop();
      if (lines.length === 0) {
        pending.push(tail);
        continue;
      }
      if (pending.length) lines[0] = pending.join("") + lines[0];
      if (lines.some(fullscreen)) return true;
      pending = [tail];
    }
  } catch (error) {
    if (error.code === "ENOENT") return false;
    throw error;
  }
  return fullscreen(pending.join(""));
}

async function desktopWasOpened(path) {
  try {
    await access(join(path, "desktop-opened"));
    return true;
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }

  // Migrate desktop observations from installs that tracked only the active tab.
  const ifPresent = (error) => {
    if (error.code !== "ENOENT") throw error;
  };
  const presence = await readdir(join(path, "panel-presence")).catch(ifPresent);
  if (!presence?.length && !await hasFullscreenEvent(join(path, "app-events.jsonl"))) return false;
  await rememberDesktopOpen(path);
  return true;
}

async function claimDesktopTab(path, reopen) {
  if ((!reopen && await desktopWasOpened(path)) || (!await rememberDesktopOpen(path) && !reopen)) {
    throw new Error("This chat's WorkFlow tab has already been opened. Use reopen: true only if the user asks.");
  }
}

async function readViewer({ threadId, viewerUrl, panelKey }) {
  const path = join(home, "workflow-panels", threadId);
  const viewer = JSON.parse(await readFile(join(path, "viewer.json"), "utf8"));
  if (panelKey ? viewer.panelKey !== panelKey : viewer.url !== viewerUrl) {
    throw new Error("This workflow viewer is no longer current.");
  }
  return { path, viewer };
}

async function readMain(path) {
  const file = join(path, "workflow.html");
  const revision = await stat(file, { bigint: true }).then(fileRevision);
  if (lastSnapshot?.file === file && lastSnapshot.revision === revision) {
    return lastSnapshot.value;
  }
  const html = await readFile(file);
  const start = html.indexOf("<main>");
  const end = start < 0 ? -1 : html.indexOf("</main>", start + "<main>".length);
  if (end < 0) throw new Error("Invalid workflow snapshot.");
  const main = html.toString("utf8", start, end + "</main>".length);
  if (Buffer.byteLength(main) > 1024 * 1024) throw new Error("Invalid workflow snapshot.");
  const value = { main, version: createHash("sha256").update(main).digest("hex") };
  const current = await stat(file, { bigint: true }).then(fileRevision, () => undefined);
  // The watcher can replace the path while readFile is in progress.
  if (current === revision) lastSnapshot = { file, revision, value };
  return value;
}

function fileRevision({ dev, ino, size, mtimeNs, ctimeNs }) {
  return `${dev}:${ino}:${size}:${mtimeNs}:${ctimeNs}`;
}

async function readSnapshot(run) {
  const { path } = await readViewer(run);
  return readMain(path);
}

function releaseMarker(path, run) {
  return join(path, "panel-released", `${run.panelKey}-${run.panelId}`);
}

async function isReleased(path, run) {
  if (!run.panelKey || !run.panelId) return false;
  try {
    await access(releaseMarker(path, run));
    return true;
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return false;
  }
}

async function hasEmptyPresence(file) {
  try {
    const metadata = await stat(file);
    return metadata.isFile() && metadata.size === 0;
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return false;
  }
}

async function waitForSnapshot(run, after, requestSignal) {
  const path = join(home, "workflow-panels", run.threadId);
  const controller = new AbortController();
  const signal = AbortSignal.any([controller.signal, requestSignal]);
  signal.throwIfAborted();
  let changed;
  const update = new Promise((resolve) => { changed = resolve; });
  const watcher = watch(path, { signal }, (_event, name) => {
    if (name === "workflow.html" || name === "viewer.json") changed();
  });
  watcher.on("error", changed);
  try {
    const snapshot = await readSnapshot(run);
    if (snapshot.version !== after) return snapshot;
    await Promise.race([update, sleep(6500, undefined, { signal })]);
    signal.throwIfAborted();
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
  description: "Open this chat's WorkFlow tab automatically only when the workflow script returns openPanel: true. Pass reopen: true only when the user explicitly requests opening it again. Existing tabs update from snapshots.",
  inputSchema: watchedRun.extend({ reopen: z.boolean().optional() }),
  annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: false },
  _meta: {
    ui: { resourceUri: uiUri, visibility: ["model"] },
    "openai/ui": { preferredModelDisplayMode: "fullscreen" },
  },
}, async ({ reopen = false, ...run }) => {
  const { path, viewer } = await readViewer(run);
  const snapshot = await readMain(path);
  await claimDesktopTab(path, reopen);
  const panel = { ...run, panelKey: viewer.panelKey, panelId: randomUUID() };
  return { content: [{ type: "text", text: "WorkFlow를 표시할 준비가 됐습니다." }], _meta: {
    run: panel, ...snapshot, build: manifest.version, backend: "Node.js MCP",
  } };
});

registerAppTool(server, "read_workflow_snapshot", {
  title: "WorkFlow 상태 갱신",
  inputSchema: panelRun.extend({ observed: observedPanel, after: z.string().regex(/^[a-f0-9]{64}$/).optional() }),
  annotations: { destructiveHint: false, idempotentHint: true, openWorldHint: false },
  _meta: { ui: { visibility: ["app"] } },
}, async ({ observed, after, ...run }, { mcpReq }) => {
  const initial = await readSnapshot(run);
  const path = join(home, "workflow-panels", run.threadId);
  const released = await isReleased(path, run);
  if (!released && run.panelKey && run.panelId && observed.mode === "fullscreen") {
    const presence = join(path, "panel-presence");
    const marker = join(presence, run.panelId);
    // An existing empty marker only records that the panel opened.
    if (!await hasEmptyPresence(marker)) {
      await mkdir(presence, { recursive: true, mode: 0o700 });
      await writeFile(marker, "", { mode: 0o600 });
      if (await isReleased(path, run)) await rm(marker, { force: true });
    }
  }
  for (const key of ["running", "moving", "settled"]) {
    if (observed[key]) observed[key] = observed[key].slice(0, 500);
  }
  const receipt = JSON.stringify(observed);
  const observer = run.panelId ?? run.viewerUrl;
  if (!released && lastObservation.get(observer) !== receipt) {
    lastObservation.set(observer, receipt);
    await appendFile(join(path, "app-events.jsonl"),
      `${JSON.stringify({ at: new Date().toISOString(), ...observed })}\n`, { mode: 0o600 });
  }
  const { main, version } = after && initial.version === after ? await waitForSnapshot(run, after, mcpReq.signal) : initial;
  return { content: [], structuredContent: { version, main: version === after ? "" : main } };
});

registerAppTool(server, "release_workflow_panel", {
  title: "WorkFlow 탭 닫기",
  inputSchema: watchedRun.extend({ panelKey: z.uuid(), panelId: z.uuid() }),
  annotations: { destructiveHint: false, idempotentHint: true, openWorldHint: false },
  _meta: { ui: { visibility: ["app"] } },
}, async (run) => {
  const { path } = await readViewer(run);
  await mkdir(join(path, "panel-released"), { recursive: true, mode: 0o700 });
  await writeFile(releaseMarker(path, run), "", { mode: 0o600 });
  await rm(join(path, "panel-presence", run.panelId), { force: true });
  lastObservation.delete(run.panelId);
  return { content: [] };
});

await server.connect(new StdioServerTransport());
