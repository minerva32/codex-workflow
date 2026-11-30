import { App } from "@modelcontextprotocol/ext-apps";

const app = new App({ name: "WorkFlow", version: "1.1.1" }, {}, { autoResize: false });
let activeRun;

function applyTheme(context) {
  if (context?.theme === "dark" || context?.theme === "light") {
    document.documentElement.style.colorScheme = context.theme;
  }
}

app.onhostcontextchanged = applyTheme;
app.onteardown = async () => {
  const run = activeRun;
  activeRun = undefined;
  if (run?.panelKey && run?.panelId) {
    await app.callServerTool({ name: "release_workflow_panel", arguments: run }).catch(() => {});
  }
  return {};
};
app.ontoolresult = async (result) => {
  const placeholder = document.querySelector("#workflow-loading");
  if (!placeholder) return;
  const { run, main } = result._meta ?? {};
  let after = result._meta?.version;
  const initial = new DOMParser().parseFromString(main ?? "", "text/html").querySelector("main:has(.graph)");
  if (!run || !initial) {
    placeholder.textContent = "WorkFlow를 불러오지 못했습니다.";
    return;
  }
  activeRun = run;
  placeholder.replaceWith(initial);
  globalThis.startWorkflowPanel(async () => {
    if (!activeRun) return "";
    const selection = document.querySelector(".node[aria-pressed='true']");
    const selected = Number(selection?.dataset.step);
    const moving = [...document.querySelectorAll(".edge.running")]
      .filter((edge) => edge.getAnimations({ subtree: true }).some((animation) => animation.playState === "running"))
      .map((edge) => Number(edge.dataset.to));
    const observed = {
      mode: app.getHostContext()?.displayMode,
      selected: selected || undefined,
      selectedState: selection?.classList[1],
      attempt: Number(selection?.dataset.attempt) || undefined,
      inspector: document.querySelector(".stage-update").dataset.kind || undefined,
      running: [...document.querySelectorAll(".node:is(.in_progress, .verifying)")].map((node) => Number(node.dataset.step)),
      moving: [...new Set(moving)],
      settled: [...new Set([...document.querySelectorAll(".edge.completed")].map((edge) => Number(edge.dataset.to)))],
      done: document.querySelector("progress").value,
      scroll: Math.max(0, Math.round(document.querySelector(".viewport").scrollLeft)),
    };
    const snapshot = await app.callServerTool({ name: "read_workflow_snapshot", arguments: { ...run, observed, after } });
    if (snapshot.isError || !snapshot.structuredContent) throw new Error("Workflow snapshot unavailable.");
    after = snapshot.structuredContent.version;
    return snapshot.structuredContent?.main ?? "";
  }, { continuous: true });
};

app.connect().then(() => applyTheme(app.getHostContext())).catch(() => {
  const placeholder = document.querySelector("#workflow-loading");
  if (placeholder) placeholder.textContent = "Codex 앱 탭에 연결하지 못했습니다.";
});
