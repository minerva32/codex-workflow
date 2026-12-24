"""Render the keyboard replay for workflow_keyboard.ego.mjs. Optional argument selects a baseline."""

import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'skills/workflow-panel/scripts'))
from workflow import TEMPLATE, render


def snapshot(parents):
    steps = [{'name': f'검증 항목 {i}', 'status': 'in_progress', 'after': [p] if p else []}
             for i, p in enumerate(parents, 1)]
    return render({'title': '대규모 작업 탐색', 'steps': steps}, '<!-- workflow -->')


large = snapshot([None] * 25 + list(range(1, 126)))
# First wave [1, 3, 5], middle [2, 4, 6], last [7].
rebuilt = snapshot([None, 1, None, 3, None, 5, 6])
template = (Path(sys.argv[1]) if len(sys.argv) > 1 else TEMPLATE).read_text()
print(template[:template.index("if (document.querySelector('.graph'))")]
      .replace('<!-- workflow -->', large + '<input id="outside" aria-label="메모" value="abc">'))
print('const rebuilt = ' + json.dumps(rebuilt, ensure_ascii=False) + ';')
print("""
let deliver;
startWorkflowPanel(() => new Promise(resolve => { deliver = resolve; }), {continuous: true});
</script></body></html>""")
