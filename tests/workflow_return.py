"""Render 25 parallel paths with two active tasks for workflow_return.ego.mjs."""

from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'skills/workflow-panel/scripts'))
from workflow import TEMPLATE, render

steps = [{'name': f'검증 항목 {i}',
          'status': 'completed' if i <= 125 else 'in_progress' if i in (135, 142) else 'pending',
          'after': [i - 25] if i > 25 else []} for i in range(1, 151)]
template = (Path(sys.argv[1]) if len(sys.argv) > 1 else TEMPLATE).read_text()
print(render({'title': '선택한 작업으로 돌아가기', 'steps': steps},
             template[:template.index("if (document.querySelector('.graph'))")].replace(
                 '<!-- workflow -->', '<!-- workflow --><input id="outside" aria-label="메모" value="abc">')))
print('startWorkflowPanel(null, {continuous: true});</script></body></html>')
