// Supply space, dir and stage as in workflow_focus.py. Stage 'before' measures the old Tab path.
const page = (await useTaskSpace(space)).page('p1');
const results = [], timings = [];
const press = key => page.keyboard.press(key);

async function read() {
  return page.evaluate(async () => {
    for (let i = 0; i < 3; i++) await new Promise(requestAnimationFrame);
    const $ = selector => document.querySelector(selector);
    const el = document.activeElement, rect = el.getBoundingClientRect();
    const viewport = $('.viewport');
    return {
      width: innerWidth, dark: matchMedia('(prefers-color-scheme: dark)').matches,
      count: document.querySelectorAll('.workflow-task').length,
      locate: document.querySelectorAll('button.task-locate').length,
      focus: el.matches('.task-locate') ? 'locate' : el.dataset.taskStep ? 'task' + el.dataset.taskStep : el.dataset.step || el.id || el.className,
      ring: el.matches(':focus-visible'), visible: rect.height > 0 && rect.top >= 0 && rect.bottom <= innerHeight &&
        rect.left >= 0 && rect.right <= innerWidth,
      selected: Number($('.node[aria-pressed=true]').dataset.step),
      task: Number($('.workflow-task[aria-pressed=true]').dataset.taskStep), detail: $('#detail h2').textContent,
      follow: $('.follow-toggle').ariaPressed === 'true', zoom: Number($('.graph').style.zoom) || 1,
      status142: $('[data-task-step="142"]')?.dataset.status,
      graph: [viewport.scrollLeft, viewport.scrollTop], pageY: scrollY, events: actions.splice(0),
    };
  });
}

async function refresh(name) {
  await page.waitForFunction(() => Boolean(deliver), undefined, { timeout: 2000 });
  await page.evaluate(name => {
    const send = deliver;
    deliver = null;
    send(pages[name]);
  }, name);
  return read();
}

for (const width of [390, 1440]) for (const theme of ['light', 'dark']) {
  await page.cdp('Emulation.setDeviceMetricsOverride', { width, height: 620, deviceScaleFactor: 1, mobile: false });
  await page.cdp('Emulation.setEmulatedMedia', { features: [
    { name: 'prefers-reduced-motion', value: 'reduce' }, { name: 'prefers-color-scheme', value: theme },
  ] });
  await page.goto(`file://${dir}/${stage}.html`);
  await page.snapshot({ scope: 'full_page' });
  await page.evaluate(() => {
    window.actions = [];
    // Ego scrolls an offscreen button into view before the pointer reaches it.
    addEventListener('pointerdown', e => {
      if (!e.target.closest('.task-locate')) return;
      const viewport = document.querySelector('.viewport');
      actions.push({ key: 'pointerdown', target: 'locate', trusted: e.isTrusted,
        graph: [viewport.scrollLeft, viewport.scrollTop] });
    }, true);
    for (const name of ['keydown', 'click']) addEventListener(name, e => {
      const el = e.target.closest('button, input');
      actions.push({ key: e.key ?? 'click', trusted: e.isTrusted,
        target: el?.matches('.task-locate') ? 'locate' : el?.dataset.taskStep || el?.dataset.step || el?.id || el?.className });
    });
  });
  function record(action, state, selected, ok) {
    results.push({ action, ...state, ok: Boolean(ok && state.width === width && state.dark === (theme === 'dark') &&
      state.selected === selected && state.task === selected && state.detail === `검증 항목 ${selected}` &&
      state.events.every(e => e.trusted)) });
  }
  await page.focus('.node[data-step="150"]');
  const initial = await read();
  record('before Tasks', initial, 135, initial.count === 150 && initial.focus === '150' && initial.follow);
  await press('Tab');
  const entry = await read();
  await page.screenshot({ path: `${dir}/${stage}-${width}-${theme}.png` });
  if (stage === 'before') {
    record('first Tab', entry, 135, !entry.locate && entry.focus === 'task1' && entry.ring && entry.visible &&
      entry.events.length === 1 && entry.events[0].key === 'Tab');
    if (width === 390 && theme === 'light') {
      for (let n = 1; n < 135; n++) await press('Tab');
      const end = await read();
      record('135 Tabs', end, 135, end.events.length === 134 && end.events.every((e, i) =>
        e.key === 'Tab' && Number(e.target) === i + 1) && end.focus === 'task135' && end.visible && end.ring);
    }
  } else {
    record('first Tab', entry, 135, entry.locate === 1 && entry.focus === 'locate' && entry.ring && entry.visible &&
      entry.events.length === 1 && entry.events[0].key === 'Tab' && entry.status142 === 'in_progress');
    async function locate(key, from, selected) {
      if (key === 'click') await page.click('.task-locate');
      else await press(key);
      const state = await read();
      const clicks = state.events.filter(e => e.key === 'click');
      const graph = key === 'click' ? state.events.find(e => e.key === 'pointerdown' && e.trusted)?.graph : from.graph;
      record('locate ' + key, state, selected, state.focus === 'task' + selected && state.visible &&
        (key === 'click' || state.ring) && state.zoom === from.zoom && state.follow === from.follow &&
        state.graph.join() === graph?.join() && clicks.length === 1 && clicks[0].target === 'locate');
    }
    await locate('Enter', entry, 135);
    await press('Tab');
    const next = await read();
    record('next row', next, 135, next.focus === 'task136' && next.ring && next.visible);
    await press('Shift+Tab');
    const back = await read();
    record('previous row', back, 135, back.focus === 'task135' && back.ring && back.visible);

    await page.focus('.task-locate');
    await press('Tab');
    const first = await read();
    record('skip locator', first, 135, first.focus === 'task1' && first.visible && first.ring);
    await press('Shift+Tab');
    const reverse = await read();
    record('back to locator', reverse, 135, reverse.focus === 'locate' && reverse.ring && reverse.visible);
    await locate('Space', reverse, 135);
    await locate('click', await read(), 135);

    await page.focus('#outside');
    await press('Shift+Tab');
    const last = await read();
    record('reverse entry', last, 135, last.focus === 'task150' && last.ring && last.visible);
    await press('Tab');
    await press('End');
    await press('Space');
    const outside = await read();
    outside.value = await page.evaluate(() => document.querySelector('#outside').value);
    record('outside input', outside, 135, outside.focus === 'outside' && outside.value === 'abc ');

    await press('Shift+Tab');
    await press('Shift+Tab');
    const browsing = await read();
    record('manual browsing', browsing, 135, browsing.focus === 'task149' && browsing.visible && browsing.ring);
    const updated = await refresh('update');
    record('status refresh', updated, 135, updated.status142 === 'completed' && updated.focus === browsing.focus &&
      updated.ring && updated.visible && updated.pageY === browsing.pageY && updated.follow);
    await page.focus('.node[data-step="150"]');
    await press('Tab');
    const ready = await read();
    record('locator before deletion', ready, 135, ready.focus === 'locate' && ready.ring && ready.visible);
    const short = await refresh('short');
    record('selected row removed', short, 126, short.count === 130 && short.locate === 1 &&
      short.focus === 'locate' && short.ring && short.visible && short.follow);
    const later = await refresh('later');
    record('new active row', later, 130, later.focus === 'locate' && later.locate === 1 && later.follow);
    await locate('Enter', later, 130);
    await press('Shift+Tab');
    await press('Space');
    const other = await read();
    record('activate different row', other, 129, other.focus === 'task129' && !other.follow && other.zoom === 1);
    await page.focus('.task-locate');
    await locate('Enter', await read(), 129);
    await press('Enter');
    const returned = await read();
    record('return to card', returned, 129, returned.focus === '129' && returned.ring && !returned.follow);
    await page.focus('.task-locate');
    const tiny = await refresh('tiny');
    record('locator removed', tiny, 2, tiny.count === 2 && !tiny.locate && tiny.focus === 'task2' && tiny.ring);

    // Restore all 150 rows before timing the same selection sequence as the baseline.
    await page.goto(`file://${dir}/${stage}.html`);
    await page.snapshot({ scope: 'full_page' });
  }

  const samples = await page.evaluate(() => {
    const cards = [...document.querySelectorAll('.node')], list = document.querySelector('.workflow-tasks');
    if (cards.length !== 150 || list.querySelectorAll('.workflow-task').length !== 150) throw new Error('Expected 150 rows');
    const values = [];
    for (let i = 0; i < 60; i++) {
      const card = cards[(i * 37) % cards.length];
      const start = performance.now();
      card.click();
      void list.offsetHeight;
      if (i >= 10) values.push(performance.now() - start);
      if (card.ariaPressed !== 'true') throw new Error('Card not selected');
    }
    return values.sort((a, b) => a - b);
  });
  timings.push({ width, theme, p95ms: samples[Math.ceil(samples.length * .95) - 1], samples });
}
await page.cdp('Emulation.clearDeviceMetricsOverride');
await page.cdp('Emulation.setEmulatedMedia', { features: [] });
const failures = results.filter(r => !r.ok).length;
console.log(JSON.stringify({ stage, total: results.length, failures, results, timings }));
if (failures) throw new Error('Task discovery regression');
