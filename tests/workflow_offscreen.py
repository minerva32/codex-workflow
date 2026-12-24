"""Render the real scrollable WorkFlow graph. Optional argument selects a baseline template."""

import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'skills/workflow-panel/scripts'))
from workflow import TEMPLATE, render


def snapshot(active):
    steps = [{'name': name, 'status': active.get(i, 'completed' if i >= 10 else 'pending'),
              'after': [i - 1] if i > 10 else []}
             for i, name in enumerate(('변경 검토', '호환성 확인', '접근성 확인', '회귀 테스트',
                                       '성능 측정', '문서 검토', '오류 확인', '배포 점검', '준비 확인',
                                       '경로 검토', '환경 구성', '빌드', '패키지 확인', '설치 확인',
                                       '통합 테스트'), 1)]
    return render({'title': '배포 준비', 'steps': steps}, '<!-- workflow -->')


pages = {
    'one': snapshot({1: 'in_progress'}),
    'many': snapshot({1: 'in_progress', 2: 'verifying', 9: 'in_progress', 15: 'verifying'}),
    'none': snapshot({}),
}
template = (Path(sys.argv[1]) if len(sys.argv) > 1 else TEMPLATE).read_text()
print(template[:template.index("if (document.querySelector('.graph'))")]
      .replace('<!-- workflow -->', pages['one']))
print('const pages = ' + json.dumps(pages, ensure_ascii=False) + ';')
print("""
let deliver;
startWorkflowPanel(() => new Promise(resolve => { deliver = resolve; }), {continuous: true});
</script></body></html>""")
