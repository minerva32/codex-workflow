// Supply space, dir and stage as in workflow_focus.py. Use stage 'before' for the original.
const task = await useTaskSpace(space);
const page = task.page('p1');
const results = [];
const initial = ['1/2', '0/3', '0/2', '0/1', '0/1', '0/1'];
const done = ['2/2', '1/3', '1/2', '0/1', '0/1', '0/1'];
for (const width of [390, 1440]) {
  for (const theme of ['light', 'dark']) {
    await page.cdp('Emulation.setDeviceMetricsOverride', { width, height: 740, deviceScaleFactor: 1, mobile: false });
    await page.cdp('Emulation.setEmulatedMedia', { features: [
      { name: 'prefers-reduced-motion', value: 'reduce' },
      { name: 'prefers-color-scheme', value: theme },
    ] });
    await page.goto(`file://${dir}/${stage}.html`);
    await page.snapshot();
    await page.focus('.node[data-step="1"]');
    await page.keyboard.press('Space');
    await page.evaluate(() => {
      document.querySelector('.viewport').scrollLeft = 18;
      // Observe whether the renderer parsed a card or the full graph, without changing either.
      window.parsed = [];
      const html = Object.getOwnPropertyDescriptor(Element.prototype, 'innerHTML');
      Object.defineProperty(HTMLTemplateElement.prototype, 'innerHTML', {
        get: html.get, set(value) {
          html.set.call(this, value);
          parsed.push(this.content.firstElementChild.tagName);
        },
      });
    });
    for (const [name, expected, parser] of [
      ['mixed', initial, 'MAIN'], ['completed', ['2/2', ...initial.slice(1)], 'LI'],
      ['retry', initial, 'LI'], ['retry', initial, ''], ['batch', done, 'MAIN'],
      ['rebuilt', ['2/2', '2/4', '0/1', '0/1', '0/1', '0/1'], 'MAIN'], ['reset', ['1/1'], 'MAIN'],
    ]) {
      await page.waitForFunction(() => Boolean(deliver), undefined, { timeout: 3000 });
      const state = await page.evaluate(async name => {
        const previous = document.querySelector('main');
        deliver(pages[name]);
        deliver = null;
        await new Promise(requestAnimationFrame);
        await new Promise(requestAnimationFrame);
        const headings = [...document.querySelectorAll('.lane h2')];
        return {
          counts: headings.map(h => h.querySelector('.wave-count')?.textContent ?? null),
          labels: headings.map(h => h.getAttribute('aria-label')),
          fits: headings.every(h => h.scrollWidth <= h.clientWidth),
          focus: document.activeElement.dataset.step,
          selected: document.querySelector('.node[aria-pressed=true]').dataset.step,
          left: document.querySelector('.viewport').scrollLeft,
          parser: parsed.splice(0).join(), rebuilt: !previous.isConnected,
          attempt: document.querySelector('.node[data-step="2"]')?.dataset.attempt,
        };
      }, name);
      const ok = state.counts.length === expected.length && expected.every((value, index) => {
        const [n, total] = value.split('/');
        return state.counts[index] === (stage === 'before' ? null : `${n} / ${total}`) &&
          state.labels[index] === (stage === 'before' ? null : `Wave ${index + 1}, ${total}개 중 ${n}개 완료`);
      }) && state.fits && state.focus === '1' && state.selected === '1' &&
        state.left === (name === 'reset' ? 0 : 18) && state.parser === parser &&
        state.rebuilt === ['rebuilt', 'reset'].includes(name) && (name !== 'retry' || state.attempt === '2');
      results.push({ width, theme, name, expected, ...state, ok });
      if (name === 'mixed') await page.screenshot({ path: `${dir}/${stage}-${width}-${theme}.png` });
    }
  }
}
await page.cdp('Emulation.clearDeviceMetricsOverride');
await page.cdp('Emulation.setEmulatedMedia', { features: [] });
const failures = results.filter(r => !r.ok).length;
console.log(JSON.stringify({ stage, total: results.length, failures, results }));
if (failures) throw new Error('Wave regression');
