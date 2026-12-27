import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import {test} from 'node:test';

const html = readFileSync(new URL('../skills/workflow-panel/scripts/workflow.html', import.meta.url), 'utf8');
function source(html, name) {
  const start = html.indexOf('  function ' + name + '(');
  const end = html.indexOf('\n  }', start);
  assert.ok(start >= 0 && end > start, name);
  return html.slice(start, end + 4);
}

const extract = runInNewContext('(' + source(html, 'extractMainSlice') + ')');

test('read only the graph from a complete snapshot or a bare fragment', () => {
  const graph = '<main class="preview"><div>&lt;/main&gt;</div></main>';
  const script = '<script>const end = "</main>"</script>';
  assert.equal(extract(graph), graph);
  assert.equal(extract('<head><script src="a"></script></head>' + graph + script), graph);
  assert.equal(extract(graph + graph), graph);
});

test('ignore incomplete snapshots and tag literals in viewer code', () => {
  for (const bad of ['', html, '<main>unfinished', '<mainly>abc</main>',
    '<script>const example = "<main>placeholder</main>"</script>',
    '<main>bad<SCRIPT>const end = "</main>"</SCRIPT>',
    '<main>bad<script type="module">const end = "</main>"</script>']) {
    assert.equal(extract(bad), null);
  }
});

// Execute the production branch with an instrumented Array, independent of a DOM implementation.
function evaluate(html, status, prerequisites) {
  let calls = 0;
  const after = [...prerequisites];
  after.includes = function (id) {
    calls++;
    return Array.prototype.includes.call(this, id);
  };
  const context = {
    selected: {dataset: {step: 'selected'}, classList: {contains: value => value === status}},
    nodeInfo: new Map([['selected', {after}]]),
  };
  const patch = source(html, 'patchNode');
  const branch = patch.slice(patch.indexOf('    const selectedInfo ='), patch.indexOf('    return {'));
  const changed = runInNewContext(`(node, stateChanged, stateTextChanged, nameChanged) => {
    ${branch}
    return selectedPrereqChanged;
  }`, context);
  return {changed: (id, ...flags) => changed({dataset: {step: id}}, ...flags), calls: () => calls};
}

test('scan prerequisites only for relevant changes on a waiting selection', () => {
  for (const status of ['pending', 'blocked', 'in_progress', 'completed']) {
    const current = evaluate(html, status, ['1']);
    for (let i = 1; i <= 150; i++) {
      assert.equal(current.changed(String(i), false, false, false), false);
    }
    assert.equal(current.calls(), 0);
    const waiting = status === 'pending' || status === 'blocked';
    for (const id of ['1', '2']) {
      for (let bits = 1; bits < 8; bits++) {
        const flags = [1, 2, 4].map(bit => Boolean(bits & bit));
        assert.equal(current.changed(id, ...flags), waiting && id === '1');
      }
    }
    assert.equal(current.calls(), waiting ? 14 : 0);
  }
});
