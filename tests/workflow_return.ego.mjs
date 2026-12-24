// Supply space, dir and stage as in workflow_focus.py. Stage 'before' reproduces the original behavior.
const page = (await useTaskSpace(space)).page('p1');
const before = stage === 'before', results = [];
const card = step => `.node[data-step="${step}"]`;
const task = step => `.workflow-task[data-task-step="${step}"]`;
const press = key => page.keyboard.press(key);

async function read() {
  return page.evaluate(async () => {
    for (let i = 0; i < 3; i++) await new Promise(requestAnimationFrame);
    const $ = s => document.querySelector(s);
    const selected = $('.node[aria-pressed=true]'), active = document.activeElement;
    const box = selected.getBoundingClientRect(), frame = $('.viewport').getBoundingClientRect();
    const inside = box.left >= frame.left && box.right <= frame.right && box.top >= frame.top && box.bottom <= frame.bottom;
    return {
      width: innerWidth, height: innerHeight, dark: matchMedia('(prefers-color-scheme: dark)').matches,
      focus: Number(active.dataset.step) || active.id || (active.dataset.taskStep ? 'task' + active.dataset.taskStep : active.className),
      ring: active.matches(':focus-visible'), selected: Number(selected.dataset.step),
      task: Number($('.workflow-task[aria-pressed=true]').dataset.taskStep),
      detail: $('#detail h2').textContent, follow: $('.follow-toggle').ariaPressed === 'true',
      zoom: Number($('.graph').style.zoom) || 1, pageY: scrollY, graphY: $('.viewport').scrollTop,
      bounds: [box.left, box.top, box.right, box.bottom].map(Math.round), inside,
      visible: inside && box.left >= 0 && box.right <= innerWidth && box.top >= 0 && box.bottom <= innerHeight,
      events: actions.splice(0),
    };
  });
}

for (const width of [390, 1440]) for (const theme of ['light', 'dark']) {
  await page.cdp('Emulation.setDeviceMetricsOverride', { width, height: 620, deviceScaleFactor: 1, mobile: false });
  await page.cdp('Emulation.setEmulatedMedia', { features: [
    { name: 'prefers-reduced-motion', value: 'reduce' }, { name: 'prefers-color-scheme', value: theme },
  ] });
  await page.goto(`file://${dir}/${stage}.html`);
  await page.snapshot({ scope: 'full_page' });
  const rows = await page.evaluate(() => {
    window.actions = [];
    for (const type of ['keydown', 'click']) window.addEventListener(type, e => {
      const item = e.target.closest('button, input');
      actions.push({ action: e.key ?? 'click', target: item?.dataset.taskStep || item?.dataset.step || item?.id,
        trusted: e.isTrusted, handled: e.defaultPrevented });
    });
    return [...document.querySelectorAll('.lane')].map(l => l.querySelectorAll('.node').length);
  });
  function record(action, state, selected, ok) {
    results.push({ action, ...state, ok: ok && state.width === width && state.height === 620 &&
      state.dark === (theme === 'dark') && state.selected === selected && state.task === selected &&
      state.detail === `검증 항목 ${selected}` && state.events.every(e => e.trusted) });
  }
  const initial = await read();
  record('layout', initial, 135, rows.join() === '25,25,25,25,25,25' && initial.follow);
  for (const [key, zoom] of [['Enter', .95], ['Space', 1.25], ['click', initial.zoom]]) {
    await page.focus(card(13));
    await press('Enter');
    // Stress CSS scales in addition to the renderer's own auto-fit scale.
    if (key !== 'click') await page.evaluate(z => { document.querySelector('.graph').style.zoom = z; }, zoom);
    await press('End');
    const away = await read();
    record('End before ' + key, away, 13, away.focus === 25 && !away.follow && !away.inside && away.zoom === zoom &&
      away.events.some(e => e.action === 'End' && e.target === '13' && e.handled));
    if (key === 'click') await page.click(task(13));
    else {
      await page.focus(task(12));
      await press('Tab');
      await press(key);
    }
    const back = await read();
    record('Tasks 13 ' + key, back, 13, !back.follow && back.inside && back.events.some(e =>
      e.action === 'click' && e.target === '13') && (before ? back.focus === 'task13' && back.zoom === 1 && !back.visible :
      back.focus === 13 && back.zoom === zoom && back.visible && (key === 'click' || back.ring)));
    if (key === 'Space') await page.screenshot({ path: `${dir}/${stage}-${width}-${theme}.png` });
    await page.click('.follow-toggle');
    const following = await read();
    record('crosshair after ' + key, following, 142, following.follow && following.focus === 'follow-toggle');
  }
  await page.focus(task(142));
  await press('Enter');
  const active = await read();
  record('follow on', active, 142, before ? !active.follow && active.zoom === 1 && active.focus === 'task142' :
    active.follow && active.zoom === initial.zoom && active.focus === 142 && active.ring && active.visible);
  await page.click(task(14));
  const other = await read();
  record('different task', other, 14, other.focus === 'task14' && !other.follow && other.zoom === 1 && other.inside);
  await page.fill('#outside', 'abc');
  for (const key of ['Home', 'End', 'Escape', 'Enter', 'Space']) await press(key);
  const input = await read();
  input.value = await page.evaluate(() => document.querySelector('#outside').value);
  record('outside input', input, 14, input.focus === 'outside' && input.events.length === 5 &&
    input.events.every(e => e.target === 'outside' && !e.handled) &&
    input.value === 'abc ');
}
await page.cdp('Emulation.clearDeviceMetricsOverride');
await page.cdp('Emulation.setEmulatedMedia', { features: [] });
const failures = results.filter(r => !r.ok).length;
console.log(JSON.stringify({ stage, total: results.length, failures, results }));
if (failures) throw new Error('Task return regression');
