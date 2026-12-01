# WorkFlow 성능 최적화

2026-12-01 · Apple Silicon macOS 27.2.1 · Codex 로컬 MCP App

## 출처 목록

[sources.csv](sources.csv)는 **고유 문헌 1,000건**입니다. 코드·런타임, 빌드, 렌더링, 통신을 각각 250건으로 나눴습니다. [Crossref REST API](https://www.crossref.org/documentation/retrieve-metadata/rest-api/)에서 주제별 제목 검색으로 학술지 논문과 학회 발표를 검색하고, 제목의 주제 적합성을 검사했습니다. DOI, 정규화한 제목, URL 기준으로 중복을 제거했습니다. CSV에는 검색어, 제목, 연도, 학술지·학회명, DOI 링크와 검토 수준이 있습니다. SHA-256은 `da5ca549a9213d2d3eb4b1e1b9de498924f95640d9fd0129bc5dc2a7ef1b4c0b`입니다.

CSV는 제목·서지 정보 수준의 문헌 목록입니다. WorkFlow에 적용하는 변경은 관련 기술의 1차 자료를 따로 읽고, 기존 코드와 로컬 측정으로 검증합니다.

| 영역 | 관찰한 병목 | 구현 근거 |
| --- | --- | --- |
| 이벤트 추적 | 기록이 길어질수록 Python이 모든 JSON 객체를 구성하는 비용이 커짐 | [Rust `BufRead::read_until`](https://doc.rust-lang.org/std/io/trait.BufRead.html#method.read_until), [Serde JSON `RawValue`](https://docs.rs/serde_json/latest/serde_json/value/struct.RawValue.html) |
| 통신 | 로컬 MCP 프로세스의 초기화·메모리 비용과 변경 대기 중 독립 요청 응답 | [MCP stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports), [MCP Apps](https://modelcontextprotocol.io/seps/1865-mcp-apps-interactive-user-interfaces-for-mcp), [notify](https://docs.rs/notify/latest/notify/) |
| 렌더링 | 진행 문구만 달라져도 모든 카드 경계를 읽고 SVG 연결선을 다시 그림 | [Chrome의 강제 레이아웃 설명](https://developer.chrome.com/docs/performance/insights/forced-reflow), [MDN `requestAnimationFrame`](https://developer.mozilla.org/en-US/docs/Web/API/Window/requestAnimationFrame) |
| 빌드 | 기존 esbuild 브리지는 작은 소스와 빠른 재빌드를 가짐. Rust 네이티브 바이너리는 별도 빌드 필요 | [Cargo 프로필](https://doc.rust-lang.org/cargo/reference/profiles.html), [Cargo 타이밍](https://doc.rust-lang.org/cargo/reference/timings.html), [esbuild API](https://esbuild.github.io/api/) |

## 적용과 비교 결과

| 측정 항목 | 이전 | Rust 이식·렌더링 개선 후 |
| --- | ---: | ---: |
| 감시기 시작, 실제 40.0 MB 기록, 9회 교차 실행 중앙값 | 192.9 ms | 25.1 ms |
| 감시기 시작, 합성 39.0 MB 기록, 9회 교차 실행 중앙값 | 227.5 ms | 32.3 ms |
| MCP `initialize` 왕복, 3회 중앙값 | 160.68 ms | 19.55 ms |
| MCP 초기화 직후 RSS, 3회 중앙값 | 70,288 KiB | 6,080 KiB |
| MCP 10 KB 파일 원자 교체부터 응답까지, p50 / p95 | 15.08 / 15.84 ms | 14.59 / 14.89 ms |
| 진행 문구 갱신, Chromium 432×640, 11노드 중앙값 | 3.0 ms | 0.6 ms |
| 같은 문구 갱신, 50노드 중앙값 | 7.9 ms | 0.9 ms |
| 같은 문구 갱신, 150노드 중앙값 | 12.3 ms | 1.3 ms |
| 150노드 문구 갱신당 카드 경계 읽기 / SVG 속성 쓰기 | 151 / 431 | 0 / 0 |

감시기 시간은 실행부터 첫 JSON 줄까지이며, 이미 응답 중인 뷰어를 재사용하는 조건입니다. MCP는 설치된 동일 런처에서 Node 호환 모드와 Rust 기본 모드를 각각 격리된 로컬 stdio 연결로 3회 실행했고, 회당 10 KB HTML을 20번 원자 교체했습니다. 40.0 MB 기록은 최종 모듈 분리 전, 합성 기록과 회귀 테스트는 분리 후 측정했습니다. 표의 p50과 p95는 각 실행에서 얻은 값을 다시 중앙값으로 요약했습니다. 렌더링 시간은 Chromium에서 진행 문구만 변경하는 12회 적용의 중앙값이며 화면 전체의 프레임 시간과 구분됩니다.

- **이벤트 감시** — Rust는 재사용하는 64 KiB 리더와 줄 버퍼로 JSONL을 읽습니다. 라이프사이클의 필요한 필드만 해석하고, 미완성 마지막 줄은 다음 읽기로 넘깁니다. 보고는 작업자별 파일 잠금을 사용하고 스냅샷은 원자 교체합니다.
- **MCP 통신** — 네이티브 서버가 레거시 stdio 요청과 MCP App 메타데이터를 유지합니다. 디렉터리 변경을 기다리는 동안 다른 요청에 답하고, 스냅샷 버전이 같으면 빈 본문을 돌려줍니다. 구·신 서버를 19개 요청으로 비교해 JSON 응답과 브라우저 리소스를 확인했습니다.
- **렌더링** — 그래프 구조와 상태가 같은 경우 바뀐 노드·상세 필드만 갱신합니다. 기하 갱신은 화면 프레임에 맞춰 합치며, 실제 간격이나 상태가 달라질 때 화살표를 다시 배치합니다. Chromium에서 균일 줌, 완료 결과, 이전 시도 기록, 드래그, 키보드 포커스와 모션 감소를 검증했습니다.
- **빌드** — esbuild는 기존 MCP App 브리지를 계속 번들링합니다. Rust 바이너리는 잠금 파일을 사용해 빌드하며 두 크레이트가 Cargo 출력 디렉터리를 공유합니다. 이 Mac의 첫 릴리스 빌드는 약 21초, 변경 없는 재빌드는 0.45초였습니다. 기존 JavaScript 빌드 중앙값은 0.21초로, 소스 릴리스 빌드가 길어졌습니다. 로컬 툴체인의 선택적 디버그 심볼 제거에서 경고가 있었고, 배포된 실행 파일의 실제 호출은 통과했습니다.

## 재현

```sh
npm ci
npm run build
cargo test --locked --release --manifest-path native/mcp/Cargo.toml
python3 native/watcher/tests/cli_parity.py workflow-dag/dist/workflow
python3 native/watcher/tests/benchmark_arming.py workflow-dag/dist/workflow
```

마지막 명령은 기본 합성 기록과 격리된 임시 홈에서 Python·Rust를 비교합니다. 긴 실제 기록을 사용할 때는 `--transcript`에 로컬 JSONL 경로를 전달합니다. 통합 검증에서는 Rust 감시기의 라이프사이클 이벤트가 Rust MCP 스냅샷으로 전달되고, 재시도·담당자·조인·탭 재사용·리스 해제가 이어지는 것을 확인했습니다.

로컬 설치 검증은 등록된 마켓플레이스와 Codex 플러그인 캐시의 런처를 갱신한 뒤 수행했습니다. 이미 열린 탭은 같은 탭으로 계속 스냅샷을 읽습니다. 새 UI 코드와 Rust MCP 프로세스는 탭·서버가 새로 초기화될 때 로드됩니다.

설치된 Rust 감시기를 직접 사용한 Codex 실행에서도 두 검증 에이전트의 실제 시작과 완료를 기록했습니다. 기존 전용 패널의 관측 로그에서 두 노드가 동시에 실행 중인 상태와 두 노드의 완료 전환을 확인했습니다.
