import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const templatePath = path.join(root, 'skills/workflow-panel/scripts/workflow.html');
const chromeCandidates = [
  process.env.CHROME_BIN,
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/Applications/Chromium.app/Contents/MacOS/Chromium',
].filter(Boolean);
const chromeBin = chromeCandidates.find(candidate => fs.existsSync(candidate));

function escapeAttr(value) {
  return String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('"', '&quot;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;');
}

function renderNode({
  step,
  wave = 0,
  status = 'pending',
  state = '대기 중',
  name,
  attempt = 1,
  after = '',
  detail = '',
  progress = '',
  result = '',
  history = [],
  assignee = '',
  continuity,
}) {
  const continuityAttr = continuity !== undefined ? ` data-continuity="${escapeAttr(continuity)}"` : '';
  return `<li>
  <button class="node ${status}" type="button" data-step="${step}" data-wave="${wave}" data-attempt="${attempt}"
          data-after="${escapeAttr(after)}" data-detail="${escapeAttr(detail)}" data-progress="${escapeAttr(progress)}" data-result="${escapeAttr(result)}" data-history="${escapeAttr(JSON.stringify(history))}"${continuityAttr}
          aria-controls="detail" aria-pressed="false">
    <span class="node-name">${escapeAttr(name)}</span>
    <span class="node-meta"><span class="state">${escapeAttr(state)}</span><span class="node-assignee" title="${escapeAttr(assignee)}">${escapeAttr(assignee)}</span></span>
  </button>
</li>`;
}

function renderMain({ title = '연속성 테스트', turn = 'turn-1', waves }) {
  const lanes = waves
    .map(
      (nodes, index) =>
        `<section class="lane"><h2>Wave ${index + 1}</h2><ul>${nodes.map(renderNode).join('')}</ul></section>`,
    )
    .join('');
  const total = waves.reduce((sum, nodes) => sum + nodes.length, 0);
  const completed = waves.flat().filter(n => n.status === 'completed').length;
  return `<main>
  <header class="top" data-workflow-turn="${escapeAttr(turn)}"><p>WorkFlow</p><span>${completed} / ${total} 완료</span></header>
  <div class="heading-row">
    <h1>${escapeAttr(title)}</h1>
    <div class="graph-tools">
      <button type="button" class="follow-toggle" aria-label="진행 중인 작업 자동 따라가기" aria-pressed="true" aria-controls="workflow-graph"></button>
      <button type="button" class="motion-toggle" aria-label="모션 일시 정지" aria-pressed="false" aria-controls="workflow-graph"></button>
    </div>
  </div>
  <progress value="${completed}" max="${total}" aria-label="완료한 단계"></progress>
  <div class="viewport" role="region" aria-label="WorkFlow 그래프" tabindex="0">
    <div id="workflow-graph" class="graph" style="--waves:${waves.length}">
      <svg class="edges" aria-hidden="true"></svg>
      ${lanes}
    </div>
  </div>
  <section id="detail" class="detail" aria-label="선택한 작업" aria-live="polite">
    <header><h2></h2><span class="state"></span></header>
    <p class="detail-assignee" hidden>담당 <strong></strong></p>
    <div class="stage-update" hidden><h3></h3><p class="summary"></p></div>
    <details class="attempt-history" hidden>
      <summary>이전 시도 <span class="attempt-count"></span></summary>
      <ol></ol>
    </details>
    <dl hidden>
      <div hidden><dt>선행 작업</dt><dd class="upstream"></dd></div>
      <div hidden><dt>후속 작업</dt><dd class="downstream"></dd></div>
    </dl>
  </section>
</main>`;
}

test('workflow.html script parses cleanly', () => {
  const html = fs.readFileSync(templatePath, 'utf8');
  const match = html.match(/<script>([\s\S]*?)<\/script>/);
  assert.ok(match, 'workflow.html should contain an inline script');
  assert.doesNotThrow(() => new Function(match[1]));
});

test('continuity UI handles initial, live, same-DAG, topology, and reset flows', { skip: !chromeBin }, () => {
  const baseSteps = [
    { step: 1, wave: 0, status: 'completed', state: '완료', name: '일반 작업', result: '완료됨' },
    { step: 2, wave: 0, status: 'in_progress', state: '진행 중', name: '재사용 작업', assignee: 'worker-a', continuity: 'reused' },
    {
      step: 3,
      wave: 1,
      status: 'in_progress',
      state: '진행 중',
      name: '교체 작업',
      attempt: 3,
      after: '1 2',
      assignee: 'worker-b',
      continuity: 'replaced',
      history: [
        { attempt: 1, state: '실패', assignee: 'worker-0', summary: '초기 시도 실패' },
        { attempt: 2, state: '실패', assignee: 'worker-a', continuity: 'reused', summary: '재사용 시도 실패' },
        { attempt: 3, state: '완료', assignee: 'worker-b', continuity: 'replaced', summary: '교체 시도 기록' },
      ],
    },
    { step: 4, wave: 1, status: 'pending', state: '대기 중', name: '알 수 없는 값', after: '1', continuity: 'unknown' },
  ];

  const initialMain = renderMain({ waves: [baseSteps.slice(0, 2), baseSteps.slice(2)] });

  // Poll 1: single-node fast path on step 3 (replaced -> reused + new history item)
  const poll1Steps = baseSteps.map(step =>
    step.step === 3
      ? {
          ...step,
          attempt: 4,
          continuity: 'reused',
          history: [
            ...step.history,
            { attempt: 4, state: '진행 중', assignee: 'worker-b', continuity: 'reused', summary: '다시 재사용' },
          ],
        }
      : step,
  );
  const poll1Main = renderMain({ waves: [poll1Steps.slice(0, 2), poll1Steps.slice(2)] });

  // Poll 2: single-node fast path on step 3 (reused -> ordinary / removed)
  const poll2Steps = poll1Steps.map(step => {
    if (step.step !== 3) return step;
    const { continuity, ...rest } = step;
    return rest;
  });
  const poll2Main = renderMain({ waves: [poll2Steps.slice(0, 2), poll2Steps.slice(2)] });

  // Poll 3: same-DAG multi-node update (step 1 ordinary -> replaced + history; step 2 reused -> ordinary)
  const poll3Steps = poll2Steps.map(step => {
    if (step.step === 1) {
      return {
        ...step,
        continuity: 'replaced',
        history: [{ attempt: 1, state: '완료', assignee: 'worker-c', continuity: 'replaced', summary: '교체 완료' }],
      };
    }
    if (step.step === 2) {
      const { continuity, ...rest } = step;
      return rest;
    }
    return step;
  });
  const poll3Main = renderMain({ waves: [poll3Steps.slice(0, 2), poll3Steps.slice(2)] });

  // Poll 4: same-turn topology change (add step 5 with reused)
  const poll4Main = renderMain({
    waves: [
      poll3Steps.slice(0, 2),
      poll3Steps.slice(2),
      [{ step: 5, wave: 2, status: 'pending', state: '대기 중', name: '추가 단계', after: '3', continuity: 'reused' }],
    ],
  });

  // Poll 5: full reset / new turn with ordinary work only
  const poll5Main = renderMain({
    turn: 'turn-2',
    title: '새 작업',
    waves: [[{ step: 1, wave: 0, status: 'pending', state: '대기 중', name: '새 일반 작업' }]],
  });

  const template = fs.readFileSync(templatePath, 'utf8');
  const scriptMatch = template.match(/<script>([\s\S]*?)<\/script>/);
  assert.ok(scriptMatch);
  // Strip the auto-boot block so the harness controls startWorkflowPanel directly.
  const panelCode = scriptMatch[1].replace(/if \(document\.querySelector\('\.graph'\)\)[\s\S]*$/, '');
  const headHtml = template.slice(0, template.indexOf('<!-- workflow -->'));

  const harness = `
${headHtml}
${initialMain}
<pre id="test-result"></pre>
<script>
${panelCode}
(async () => {
  const results = [];
  const check = (name, cond, detail) => results.push({ name, ok: Boolean(cond), detail });
  const queue = ${JSON.stringify([poll1Main, poll2Main, poll3Main, poll4Main, poll5Main])};
  let version = 1;
  let deliver;
  const controller = new AbortController();
  const readSnapshot = () => new Promise(resolve => { deliver = resolve; });
  const pushNext = async () => {
    while (!deliver) await new Promise(r => setTimeout(r, 10));
    const nextMain = queue.shift();
    const resolve = deliver;
    deliver = null;
    resolve({ main: nextMain, version: ++version });
    await new Promise(r => setTimeout(r, 40));
  };
  const nodeOf = step => document.querySelector('.node[data-step="' + step + '"]');
  const iconOf = step => nodeOf(step)?.querySelector('.node-continuity');
  const detailContinuity = () => document.querySelector('#detail .detail-continuity');
  const historyWrap = () => document.querySelector('#detail .attempt-history');

  startWorkflowPanel(readSnapshot, { continuous: true, signal: controller.signal, initialVersion: 1 });

  // 1. Initial render checks
  check('init-ordinary-no-icon', !iconOf(1), iconOf(1)?.outerHTML);
  check('init-unknown-no-icon', !iconOf(4), iconOf(4)?.outerHTML);
  check('init-reused-icon',
    iconOf(2)?.dataset.continuity === 'reused'
    && iconOf(2)?.querySelector('.node-continuity-icon')?.textContent === '↻'
    && iconOf(2)?.querySelector('.node-continuity-icon')?.getAttribute('aria-hidden') === 'true'
    && iconOf(2)?.title === '기존 담당 재사용'
    && iconOf(2)?.querySelector('.sr-only')?.textContent.includes('기존 담당 재사용'),
    iconOf(2)?.outerHTML);
  check('init-replaced-icon',
    iconOf(3)?.dataset.continuity === 'replaced'
    && iconOf(3)?.querySelector('.node-continuity-icon')?.textContent === '⇄'
    && iconOf(3)?.querySelector('.node-continuity-icon')?.getAttribute('aria-hidden') === 'true'
    && iconOf(3)?.title === '새 담당으로 교체'
    && iconOf(3)?.querySelector('.sr-only')?.textContent.includes('새 담당으로 교체'),
    iconOf(3)?.outerHTML);

  nodeOf(1).click();
  check('init-inspector-ordinary-hidden', detailContinuity().hidden === true, detailContinuity().outerHTML);

  nodeOf(2).click();
  check('init-inspector-reused',
    detailContinuity().hidden === false
    && detailContinuity().dataset.continuity === 'reused'
    && detailContinuity().querySelector('.detail-continuity-icon')?.textContent === '↻'
    && detailContinuity().querySelector('.detail-continuity-text')?.textContent === '기존 담당 재사용',
    detailContinuity().outerHTML);

  nodeOf(3).click();
  check('init-inspector-replaced',
    detailContinuity().hidden === false
    && detailContinuity().dataset.continuity === 'replaced'
    && detailContinuity().querySelector('.detail-continuity-icon')?.textContent === '⇄'
    && detailContinuity().querySelector('.detail-continuity-text')?.textContent === '새 담당으로 교체',
    detailContinuity().outerHTML);

  const initAttempts = [...historyWrap().querySelectorAll('ol > li')];
  check('init-history-collapsed', historyWrap().open === false, historyWrap().open);
  check('init-history-attempts',
    initAttempts.length === 3
    && initAttempts[0].querySelector('.attempt-continuity')?.dataset.continuity === 'replaced'
    && initAttempts[0].querySelector('.attempt-continuity')?.textContent.includes('새 담당으로 교체')
    && initAttempts[1].querySelector('.attempt-continuity')?.dataset.continuity === 'reused'
    && initAttempts[1].querySelector('.attempt-continuity')?.textContent.includes('기존 담당 재사용')
    && !initAttempts[2].querySelector('.attempt-continuity'),
    initAttempts.map(li => li.innerHTML));

  // 2. Live single-node change: replaced -> reused + history update, preserving collapsed history
  await pushNext();
  check('live-single-reused-icon',
    iconOf(3)?.dataset.continuity === 'reused'
    && iconOf(3)?.querySelector('.node-continuity-icon')?.textContent === '↻',
    iconOf(3)?.outerHTML);
  check('live-single-inspector-reused',
    detailContinuity().hidden === false
    && detailContinuity().querySelector('.detail-continuity-text')?.textContent === '기존 담당 재사용',
    detailContinuity().outerHTML);
  check('live-single-history-updated-and-collapsed',
    historyWrap().open === false
    && historyWrap().querySelectorAll('ol > li').length === 4
    && historyWrap().querySelector('ol > li .attempt-continuity')?.dataset.continuity === 'reused',
    { open: historyWrap().open, count: historyWrap().querySelectorAll('ol > li').length });

  // 3. Live single-node change: reused -> ordinary (removed)
  await pushNext();
  check('live-single-cleared-no-icon', !iconOf(3) && nodeOf(3).dataset.continuity === undefined, {
    icon: iconOf(3)?.outerHTML,
    attr: nodeOf(3).dataset.continuity,
  });
  check('live-single-cleared-inspector-hidden', detailContinuity().hidden === true && historyWrap().open === false, {
    hidden: detailContinuity().hidden,
    open: historyWrap().open,
  });

  // 4. Same-DAG multi-node update
  nodeOf(1).click();
  await pushNext();
  check('same-dag-step1-replaced',
    iconOf(1)?.dataset.continuity === 'replaced'
    && detailContinuity().hidden === false
    && detailContinuity().querySelector('.detail-continuity-text')?.textContent === '새 담당으로 교체'
    && historyWrap().open === false
    && historyWrap().querySelector('ol > li .attempt-continuity')?.dataset.continuity === 'replaced',
    { icon: iconOf(1)?.outerHTML, detail: detailContinuity().outerHTML, open: historyWrap().open });
  check('same-dag-step2-cleared', !iconOf(2), iconOf(2)?.outerHTML);

  // 5. Same-turn topology change (adds step 5) preserves collapsed history and renders new icon
  await pushNext();
  check('topology-preserves-collapsed-and-continuity',
    iconOf(1)?.dataset.continuity === 'replaced'
    && iconOf(5)?.dataset.continuity === 'reused'
    && detailContinuity().hidden === false
    && historyWrap().open === false,
    { step1: iconOf(1)?.outerHTML, step5: iconOf(5)?.outerHTML, open: historyWrap().open });

  // 6. Full reset / new turn with ordinary work
  await pushNext();
  check('reset-ordinary-no-icons',
    document.querySelectorAll('.node-continuity').length === 0
    && detailContinuity().hidden === true
    && historyWrap().hidden === true
    && historyWrap().open === false,
    { icons: document.querySelectorAll('.node-continuity').length, detailHidden: detailContinuity().hidden });

  controller.abort();
  document.getElementById('test-result').textContent = JSON.stringify(results);
})();
</script>
</body>
</html>`;

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'workflow-continuity-ui-'));
  const profileDir = path.join(tmpDir, 'profile');
  const testFile = path.join(tmpDir, 'index.html');
  fs.mkdirSync(profileDir);
  fs.writeFileSync(testFile, harness, 'utf8');
  try {
    const dom = execFileSync(
      chromeBin,
      [
        '--headless=new',
        '--disable-gpu',
        `--user-data-dir=${profileDir}`,
        '--virtual-time-budget=5000',
        '--dump-dom',
        `file://${testFile}`,
      ],
      { encoding: 'utf8', timeout: 20000 },
    );
    const match = dom.match(/<pre id="test-result">([\s\S]*?)<\/pre>/);
    assert.ok(match && match[1].trim(), 'Browser harness should emit JSON test results');
    const results = JSON.parse(match[1].replaceAll('&amp;', '&').replaceAll('&lt;', '<').replaceAll('&gt;', '>'));
    const failures = results.filter(entry => !entry.ok);
    assert.deepEqual(failures, [], `UI assertions failed: ${JSON.stringify(failures, null, 2)}`);
    assert.ok(results.length >= 14, `Expected all continuity checks to run, got ${results.length}`);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});
