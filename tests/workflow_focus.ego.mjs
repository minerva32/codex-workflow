// In an agent-owned Ego Lite space, provide space, dir and stage as shown in workflow_focus.py.
const task = await useTaskSpace(space);
const page = task.page('p1');
const key = name => page.keyboard.press(name);
const results = [];

async function load() {
  await page.goto(`file://${dir}/${stage}.html`);
  await page.snapshot();
  await page.evaluate(() => {
    window.focuses = [];
    const focus = HTMLElement.prototype.focus;
    HTMLElement.prototype.focus = function(options) {
      window.focuses.push(options?.preventScroll);
      return focus.call(this, options);
    };
  });
}

async function refresh(name) {
  await page.waitForFunction(() => Boolean(deliver), undefined, { timeout: 2000 });
  await page.evaluate(name => refreshCase(name), name);
}

async function check(name, focus, selected = '1', restored = false) {
  const state = await page.evaluate(() => {
    const el = document.activeElement;
    const { step, taskStep } = el.dataset;
    return {
      focus: el.id || (taskStep ? 'task' + taskStep : step ? 'node' + step : el.tagName),
      selected: document.querySelector('.node[aria-pressed=true]').dataset.step,
      nodes: [...document.querySelectorAll('.node')].map(n => n.dataset.step).join(''),
      events: window.focuses.splice(0),
      visible: el.matches(':focus-visible'),
      scroll: [scrollX, scrollY, document.querySelector('.viewport').scrollLeft],
    };
  });
  const ok = state.focus === focus && state.selected === selected &&
    (!restored || (state.events.length === 1 && state.events[0] === true));
  results.push({ case: name, expected: { focus, selected, restored }, ...state, ok });
}

const previous = {
  node: '.node[data-step="2"]',
  task: '.workflow-task[data-task-step="2"]',
  outside: '.workflow-task[data-task-step="3"]',
};
for (const width of [390, 1440]) {
  for (const theme of ['light', 'dark']) {
    await page.cdp('Emulation.setDeviceMetricsOverride', { width, height: 740, deviceScaleFactor: 1, mobile: false });
    await page.cdp('Emulation.setEmulatedMedia', { features: [
      { name: 'prefers-reduced-motion', value: 'reduce' },
      { name: 'prefers-color-scheme', value: theme },
    ] });
    for (const [type, selector] of Object.entries(previous)) {
      await load();
      const label = [type, width, theme].join('-');
      await page.focus(selector);
      await key('Tab');
      await check(label + '-initial', type === 'outside' ? type : type + '3');
      await refresh('short');
      await check(label, type === 'outside' ? type : 'node1', '1', type !== 'outside');
      const result = results.at(-1);
      result.ok &&= result.visible && result.nodes === '12' && (type !== 'outside' || !result.events.length);
      result.shot = await page.screenshot({ path: `${dir}/${label}-${stage}.png` });
      if (type !== 'outside') {
        await key('Tab');
        await check(label + '-Tab', 'node2');
        await key('Space');
        await check(label + '-Space', 'node2', '2');
      }
    }
  }
}

for (const type of ['node', 'task']) {
  await load();
  await page.focus(type === 'node' ? '.node[data-step="3"]' : '.workflow-task[data-task-step="3"]');
  await check(type + '-survivor-initial', type + '3');
  await refresh('reordered');
  await check(type + '-reordered', type + '3', '1', true);
  results.at(-1).ok &&= results.at(-1).nodes === '132';
  await key('Space');
  await check(type + '-activated', type + '3', '3');
  await refresh('short');
  await check(type + '-removed-selected', 'node1', '1', true);
  await refresh('reset');
  await check(type + '-new-turn', 'BODY');
}
await page.cdp('Emulation.clearDeviceMetricsOverride');
await page.cdp('Emulation.setEmulatedMedia', { features: [] });
const failures = results.filter(r => !r.ok).length;
console.log(JSON.stringify({ stage, total: results.length, failures, results }, null, 2));
if (failures) throw new Error('Focus regression');
