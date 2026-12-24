// Supply space, dir and stage as in workflow_focus.py. 'before' asserts the original defect.
const task = await useTaskSpace(space);
const page = task.page('p1');
const results = [];
const before = stage === 'before';

async function check(name, count, arrows, options, focus, left, top) {
  const state = await page.evaluate(async () => {
    for (let i = 0; i < 3; i++) await new Promise(requestAnimationFrame);
    const select = document.querySelector('.active-stages');
    const viewport = document.querySelector('.viewport');
    const frame = viewport.getBoundingClientRect();
    const cards = [...document.querySelectorAll('.node.in_progress,.node.verifying')].map(node => {
      const r = node.getBoundingClientRect();
      return [node.dataset.step, ...[r.left - frame.left, frame.right - r.right,
        r.top - frame.top, frame.bottom - r.bottom].map(Math.round)];
    });
    return {
      width: innerWidth, dark: matchMedia('(prefers-color-scheme: dark)').matches, cards,
      hidden: select.hidden, hint: select.options[0]?.text, label: select.getAttribute('aria-label'),
      options: [...select.options].slice(1).map(o => o.value).join(),
      focus: document.activeElement.dataset.step || document.activeElement.className,
      selected: document.querySelector('.node[aria-pressed=true]').dataset.step,
      left: viewport.scrollLeft, top: viewport.scrollTop,
    };
  });
  const clipped = state.cards.filter(([, ...gaps]) => gaps.some(g => g < -1));
  const digits = state.hint?.match(/\d+/g) ?? [];
  const directions = (state.hint?.match(/[←→↑↓]/g) ?? []).sort().join('');
  const ok = state.hidden === !count && clipped.length === count &&
    state.focus === focus && state.selected === '1' && state.left === left && state.top === top &&
    (!count || (state.options === options && directions === [...arrows].sort().join('') &&
      state.label.includes('진행 중인 작업으로 이동') && (before
        ? digits.length === arrows.length && (name !== 'corner' || digits.join() === '1,1')
        : digits.join() === String(count) && state.label.includes(`화면 밖 ${count}개`))));
  results.push({ name, count, arrows, ...state, ok });
}

async function refresh(name) {
  await page.waitForFunction(() => Boolean(deliver), undefined, { timeout: 3000 });
  await page.evaluate(name => { deliver(pages[name]); deliver = null; }, name);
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
    await check('visible', 0, '', '', 'follow-toggle', 0, 0);
    await page.evaluate(() => document.querySelector('.viewport').scrollTo(79, 65));
    await page.waitForFunction(() => !document.querySelector('.active-stages').hidden, undefined, { timeout: 3000 });
    await page.snapshot();
    await page.keyboard.press('Shift+Tab');
    await check('corner', 1, '←↑', '1', 'active-stages', 79, 65);
    await page.screenshot({ path: `${dir}/${stage}-${width}-${theme}.png` });
    await refresh('many');
    await check('many', 4, '←→↑↓', '1,2,9,15', 'active-stages', 79, 65);
    await page.screenshot({ path: `${dir}/${stage}-many-${width}-${theme}.png` });
    await page.evaluate(() => document.querySelector('.viewport').scrollLeft = 0);
    await check('partial', 3, '→↑↓', '1,2,9,15', 'active-stages', 0, 65);
    await refresh('many');
    await check('duplicate', 3, '→↑↓', '1,2,9,15', 'active-stages', 0, 65);
    await refresh('one');
    await check('one', 1, '↑', '1', 'active-stages', 0, 65);
    await page.keyboard.press('w'); // Native select type-ahead for Wave 1.
    await check('jump', 0, '', '', '1', 0, 0);
    await page.evaluate(() => document.querySelector('.viewport').scrollTo(79, 65));
    await page.waitForFunction(() => !document.querySelector('.active-stages').hidden, undefined, { timeout: 3000 });
    await page.focus('.active-stages');
    await refresh('none');
    await check('stopped', 0, '', '', 'follow-toggle', 79, 65);
  }
}
await page.cdp('Emulation.clearDeviceMetricsOverride');
await page.cdp('Emulation.setEmulatedMedia', { features: [] });
const failures = results.filter(r => !r.ok).length;
console.log(JSON.stringify({ stage, total: results.length, failures, results }));
if (failures) throw new Error('Offscreen selector regression');
