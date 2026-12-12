import { App } from "@modelcontextprotocol/ext-apps/app-with-deps";
import manifest from "../workflow-dag/.codex-plugin/plugin.json" with { type: "json" };

const app = new App({ name: "WorkFlow", version: manifest.version }, {}, { autoResize: false });
const maxObservedStages = 500;
let activeMount;

function mountPanelId(initialId) {
  const crypto = globalThis.crypto;
  if (crypto?.randomUUID) return crypto.randomUUID();
  if (!crypto?.getRandomValues) return initialId;
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

function observedSteps(elements, field, include) {
  const steps = new Set();
  for (const element of elements) {
    const step = Number(element.dataset[field]);
    if (steps.has(step) || (include && !include(element))) continue;
    steps.add(step);
    if (steps.size === maxObservedStages) break;
  }
  return [...steps];
}

function observedMovingSteps() {
  const runningEdges = document.querySelectorAll(".edge.running");
  if (!runningEdges.length) return [];
  const movingEdges = new Set();
  // Synchronize browser animations once, even when many edges are running.
  for (const animation of document.getAnimations()) {
    if (animation.playState !== "running") continue;
    let edge = animation.effect?.target?.closest?.(".edge.running");
    while (edge) {
      movingEdges.add(edge);
      edge = edge.parentElement?.closest(".edge.running");
    }
  }
  return observedSteps(runningEdges, "to", (edge) => movingEdges.has(edge));
}

function applyTheme(context) {
  if (context?.theme === "dark" || context?.theme === "light") {
    document.documentElement.style.colorScheme = context.theme;
  }
}

app.onhostcontextchanged = applyTheme;
app.onteardown = async () => {
  const mount = activeMount;
  activeMount = undefined;
  if (mount) {
    const { run, controller } = mount;
    controller.abort();
    if (run.panelKey && run.panelId) {
      await app.callServerTool({ name: "release_workflow_panel", arguments: run }).catch(() => {});
    }
  }
  return {};
};
app.ontoolresult = async (result) => {
  const placeholder = document.querySelector("#workflow-loading");
  if (!placeholder) return;
  const { run, main } = result._meta ?? {};
  const initial = new DOMParser().parseFromString(main ?? "", "text/html").querySelector("main:has(.graph .node)");
  if (!run || !initial) {
    placeholder.textContent = "WorkFlow를 불러오지 못했습니다.";
    return;
  }
  const mountedRun = { ...run, panelId: mountPanelId(run.panelId) };
  const controller = new AbortController();
  activeMount = { run: mountedRun, controller };
  const { backend, build } = result._meta;
  placeholder.replaceWith(initial);
  globalThis.startWorkflowPanel(async (after) => {
    const selection = document.querySelector(".node[aria-pressed='true']");
    const selected = Number(selection?.dataset.step);
    const observed = {
      mode: app.getHostContext()?.displayMode,
      selected: selected || undefined,
      selectedState: selection?.classList[1],
      attempt: Number(selection?.dataset.attempt) || undefined,
      inspector: document.querySelector(".stage-update").dataset.kind || undefined,
      running: observedSteps(document.querySelectorAll(".node:is(.in_progress, .verifying)"), "step"),
      moving: observedMovingSteps(),
      settled: observedSteps(document.querySelectorAll(".edge.completed"), "to"),
      done: document.querySelector("progress").value,
      scroll: Math.max(0, Math.round(document.querySelector(".viewport").scrollLeft)),
    };
    const snapshot = await app.callServerTool({ name: "read_workflow_snapshot", arguments: { ...mountedRun, observed, after } },
      { signal: controller.signal });
    const content = snapshot.structuredContent;
    if (snapshot.isError || typeof content?.main !== "string" || typeof content?.version !== "string") {
      throw new Error("Workflow snapshot unavailable.");
    }
    return content;
  }, { continuous: true, signal: controller.signal, initialVersion: result._meta.version,
    buildLabel: [`WorkFlow ${build ?? manifest.version}`, backend].filter(Boolean).join(" · ") });
};

app.connect().then(() => applyTheme(app.getHostContext())).catch(() => {
  const placeholder = document.querySelector("#workflow-loading");
  if (placeholder) placeholder.textContent = "Codex 앱 탭에 연결하지 못했습니다.";
});
