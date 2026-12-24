"""Print an isolated Wave replay page. Pass the original template path for comparison."""

import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'skills/workflow-panel/scripts'))
from workflow import TEMPLATE, render


def snapshot(steps):
    return render({'title': '배포 준비', 'steps': steps}, '<!-- workflow -->')


mixed = [
    {'name': '변경 검토', 'status': 'completed'},
    {'name': '의존성 확인', 'status': 'in_progress'},
    {'name': '통합 테스트', 'status': 'verifying', 'after': [1]},
    {'name': '호환성 확인', 'status': 'failed', 'after': [1]},
    {'name': '추가 검토', 'status': 'cancelled', 'after': [1]},
    {'name': '호환성 보고', 'status': 'blocked', 'after': [4]},
    {'name': '테스트 보고', 'status': 'pending', 'after': [3]},
    {'name': '결과 취합', 'status': 'pending', 'after': [6, 7]},
    {'name': '배포 검토', 'status': 'pending', 'after': [8]},
    {'name': '배포 공지', 'status': 'pending', 'after': [9]},
]
completed = [mixed[0], dict(mixed[1], status='completed'), *mixed[2:]]
retry = [mixed[0], dict(mixed[1], attempt=2), *mixed[2:]]
batch = [dict(step, status='completed') if i in (2, 3, 7) else step
         for i, step in enumerate(retry, 1)]
rebuilt = [*batch[:6], dict(batch[6], after=[1]), *batch[7:]]
pages = {name: snapshot(steps) for name, steps in (
    ('mixed', mixed), ('completed', completed), ('retry', retry),
    ('batch', batch), ('rebuilt', rebuilt), ('reset', mixed[:1]))}
# Freeze only the transport header so the single-card changes qualify for the LI patch.
marker = '<div class="viewport"'
for name in ('completed', 'retry'):
    pages[name] = pages['mixed'].split(marker)[0] + marker + pages[name].split(marker)[1]

template = (Path(sys.argv[1]) if len(sys.argv) > 1 else TEMPLATE).read_text()
print(template[:template.index("if (document.querySelector('.graph'))")]
      .replace('<!-- workflow -->', pages['mixed']))
print('const pages = ' + json.dumps(pages, ensure_ascii=False) + ';')
print("""
let deliver;
startWorkflowPanel(() => new Promise(resolve => { deliver = resolve; }), {continuous: true});
</script></body></html>""")
