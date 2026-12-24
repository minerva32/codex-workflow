"""Render a long Tasks list with status and removal updates for workflow_discovery.ego.mjs."""

import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'skills/workflow-panel/scripts'))
from workflow import TEMPLATE, render


def snapshot(steps):
    return render({'title': '선택한 작업 찾기', 'steps': steps}, '<!-- workflow -->')


steps = [{'name': f'검증 항목 {i}',
          'status': 'completed' if i <= 125 else 'in_progress' if i in (135, 142) else 'pending',
          'after': [i - 25] if i > 25 else []} for i in range(1, 151)]
template = (Path(sys.argv[1]) if len(sys.argv) > 1 else TEMPLATE).read_text()
print(template[:template.index('<!-- workflow -->')])
print(snapshot(steps))
print('<input id="outside" aria-label="메모" value="abc">')
print(template[template.index('<script>'):template.index("if (document.querySelector('.graph'))")])
steps[141]['status'] = 'completed'
pages = {'update': snapshot(steps), 'short': snapshot(steps[:130])}
steps[129]['status'] = 'in_progress'
pages['later'] = snapshot(steps[:130])
pages['tiny'] = snapshot(steps[:2])
print('const pages = ' + json.dumps(pages, ensure_ascii=False) + ';')
print('let deliver; startWorkflowPanel(() => new Promise(resolve => { deliver = resolve; }), {continuous: true});')
print('</script></body></html>')
