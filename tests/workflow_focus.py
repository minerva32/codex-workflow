"""Run from the repo root with an existing agent-owned Ego Lite space and p1.

python3 -B tests/workflow_focus.py > "$PWD/focus.html"
{ echo "const space='YOUR_SPACE', dir='$PWD', stage='focus';"; cat tests/workflow_focus.ego.mjs; } | ego-browser nodejs
"""

import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'skills/workflow-panel/scripts'))
from workflow import TEMPLATE, render


def snapshot(steps, turn='one'):
    plan = {'title': '배포 준비', 'steps': steps}
    return render(plan, '<!-- workflow -->').replace(
        '<header class="top">', f'<header class="top" data-workflow-turn="{turn}">')


steps = [
    {'name': '변경 검토', 'status': 'in_progress'},
    {'name': '테스트', 'status': 'pending', 'after': [1]},
    {'name': '결과 확인', 'status': 'pending', 'after': [2]},
]
# Moving step 3 to the first wave changes DOM order without changing its ID.
reordered = steps[:2] + [dict(steps[2], after=[])]
pages = {
    'full': snapshot(steps),
    'short': snapshot(steps[:2]),
    'reordered': snapshot(reordered),
    'reset': snapshot(steps[:2], 'two'),
}

template = TEMPLATE.read_text()
print(template[:template.index('<!-- workflow -->')])
print(pages['full'])
print('<button id="outside" data-step="2">외부 버튼</button>')
print(template[template.index('<script>'):template.index("if (document.querySelector('.graph'))")])
print('const pages = ' + json.dumps(pages, ensure_ascii=False) + ';')
print("""
let deliver;
startWorkflowPanel(() => new Promise(resolve => { deliver = resolve; }), {continuous: true});
async function refreshCase(name) {
  const send = deliver;
  deliver = null;
  send(pages[name]);
  await new Promise(requestAnimationFrame);
  await new Promise(requestAnimationFrame);
}
</script></body></html>""")
