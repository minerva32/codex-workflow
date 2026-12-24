// Provide space, dir and stage as in workflow_focus.py. 'before' expects unhandled Home/End.
const page = (await useTaskSpace(space)).page('p1');
const before = stage === 'before';
const results = [];
const focus = step => page.focus(`.node[data-step="${step}"]`);
const press = key => page.keyboard.press(key);

async function check(action, focus, selected, handled, zoom = 1) {
  const state = await page.evaluate(async () => {
    for (let i = 0; i < 3; i++) await new Promise(requestAnimationFrame);
    const el = document.activeElement;
    const viewport = document.querySelector('.viewport');
    const r = el.getBoundingClientRect(), v = viewport.getBoundingClientRect();
    return {
      width: innerWidth, dark: matchMedia('(prefers-color-scheme: dark)').matches,
      reduced: matchMedia('(prefers-reduced-motion: reduce)').matches,
      events: keys.splice(0), focus: Number(el.dataset.step) || el.id ||
        (el.matches('.active-stages') ? 'active-stages' : 'task' + el.dataset.taskStep),
      selected: Number(document.querySelector('.node[aria-pressed=true]').dataset.step),
      detail: document.querySelector('#detail h2').textContent,
      zoom: Number(document.querySelector('.graph').style.zoom) || 1,
      left: viewport.scrollLeft, top: viewport.scrollTop, documentY: scrollY,
      visible: el.matches(':focus-visible') && r.left >= v.left - 1 && r.right <= v.right + 1 &&
        r.top >= v.top - 1 && r.bottom <= v.bottom + 1,
    };
  });
  const ok = state.events.length > 0 && state.events.every(e => e.trusted && e.handled === handled) &&
    state.focus === focus && state.selected === selected && state.detail === `검증 항목 ${selected}` &&
    state.zoom === zoom && state.reduced && (!handled || (state.visible && state.documentY === state.events[0].documentY));
  results.push({ action, expected: { focus, selected, handled, zoom }, ...state, ok });
}

async function boundary(key, from, to, selected, zoom = 1) {
  await press(key);
  await check(key, before ? from : to, selected, !before, zoom);
  const { events } = results.at(-1);
  results.at(-1).ok &&= events.length === 1 && events[0].key === key && +events[0].step === from;
}

for (const width of [390, 1440]) {
  for (const theme of ['light', 'dark']) {
    await page.cdp('Emulation.setDeviceMetricsOverride', { width, height: 620, deviceScaleFactor: 1, mobile: false });
    await page.cdp('Emulation.setEmulatedMedia', { features: [
      { name: 'prefers-reduced-motion', value: 'reduce' },
      { name: 'prefers-color-scheme', value: theme },
    ] });
    await page.goto(`file://${dir}/${stage}.html`);
    await page.snapshot();
    await page.click('.follow-toggle');
    await page.focus('.viewport');
    await press('Tab');
    const layout = await page.evaluate(() => {
      window.keys = [];
      window.addEventListener('keydown', e => keys.push({
        key: e.key, trusted: e.isTrusted, handled: e.defaultPrevented, step: e.target.dataset.step, documentY: scrollY,
      }));
      return {
        rows: [...document.querySelectorAll('.lane')].map(l => l.querySelectorAll('.node').length),
        shortcuts: [...new Set([...document.querySelectorAll('.node')].map(n => n.ariaKeyShortcuts))],
        focused: document.activeElement.dataset.step, width: innerWidth,
        dark: matchMedia('(prefers-color-scheme: dark)').matches,
      };
    });
    results.push({ action: 'Tab', ...layout, ok: layout.width === width && layout.dark === (theme === 'dark') &&
      layout.focused === '1' && layout.rows.join() === '25,25,25,25,25,25' &&
      layout.shortcuts.length === 1 && layout.shortcuts[0] === (before ? null : 'Home End') });
    await boundary('End', 1, 25, 1);
    if (before) await page.waitForFunction(() => {
      const v = document.querySelector('.viewport');
      return v.scrollTop + v.clientHeight >= v.scrollHeight - 1;
    }, undefined, { timeout: 3000 });
    await page.screenshot({ path: `${dir}/${stage}-${width}-${theme}.png` });
    if (width === 390 && theme === 'dark') {
      await focus(1);
      for (let i = 0; i < 24; i++) await press('ArrowDown');
      await check('24 ArrowDown', 25, 1, true);
      const route = results.at(-1);
      route.ok &&= route.events.length === 24 && route.events.every((e, i) => e.key === 'ArrowDown' && +e.step === i + 1);
      await boundary('Home', 25, 1, 1);
      await boundary('End', before ? 25 : 1, 25, 1);
    } else if (before) await focus(25);
    await press('Enter');
    await check('Enter', 25, 25, false);
    await boundary('Home', 25, 1, 25);
    if (before) await focus(1);
    await press('Space');
    await check('Space', 1, 1, false);
    await page.evaluate(() => { document.querySelector('.graph').style.zoom = '0.95'; });
    await focus(63);
    await boundary('End', 63, 75, 1, .95);
    await boundary('Home', before ? 63 : 75, 51, 1, .95);
    await focus(63);
    for (const combo of ['Shift+Home', 'Control+End', 'Meta+Home', 'Alt+End']) {
      await press(combo);
      await check(combo, 63, 1, false, .95);
    }
    for (const [selector, target] of [['.active-stages', 'active-stages'],
      ['.workflow-task[data-task-step="2"]', 'task2'], ['#outside', 'outside']]) {
      await page.focus(selector);
      await press('Home');
      await check(selector, target, 1, false, .95);
    }
    await page.evaluate(() => { deliver(rebuilt); });
    await page.waitForFunction(() => document.querySelectorAll('.node').length === 7, undefined, { timeout: 3000 });
    await page.snapshot();
    await focus(4);
    await boundary('End', 4, 6, 1, .95);
    await boundary('Home', before ? 4 : 6, 2, 1, .95);
    await focus(7);
    await boundary('Home', 7, 7, 1, .95);
    await boundary('End', 7, 7, 1, .95);
  }
}
await page.cdp('Emulation.clearDeviceMetricsOverride');
await page.cdp('Emulation.setEmulatedMedia', { features: [] });
const failures = results.filter(r => !r.ok).length;
console.log(JSON.stringify({ stage, total: results.length, failures, results }));
if (failures) throw new Error('Keyboard regression');
