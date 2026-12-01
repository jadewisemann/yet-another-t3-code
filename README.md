# YATT: Yet Another T3 Code

(예전 이름은 YAT3입니다. 이미 `yat3` cask를 설치했다면 `brew update && brew upgrade`로 `yatt`로 옮겨지고, 설정 폴더도 처음 실행할 때 옮겨집니다.)

[T3 Code](https://github.com/pingdotgg/t3code)를 [GPUI](https://www.gpui.rs/)(Zed의 Rust UI 프레임워크)로 다시 만든 네이티브 클라이언트입니다. 에이전트 실행, 스레드 저장, 프로바이더 연결은 T3 Code 서버를 Go로 옮긴 `yatt-server`(`server/`)가 처리하며, 이 서버가 앱 안에 들어 있습니다. 앱은 서버의 WebSocket RPC에 접속해서 스레드를 보여 주고 명령을 보냅니다. 서버는 T3 Code와 같은 프로토콜을 쓰므로, 다른 컴퓨터에서 실행 중인 T3 Code 서버에도 연결할 수 있습니다.

| 라이트 | 다크 |
|---|---|
| ![light](docs/screenshots/light.png) | ![dark](docs/screenshots/dark.png) |

## 현재 되는 것

- 프로젝트 추가 (사이드바의 Add 버튼이나 `Cmd-Shift-O`로 폴더 선택)
- 프로젝트별 스레드 목록. 행 앞의 아이콘은 네 가지 상태를 나타냅니다: 아무것도 없으면 대기, 고리는 실행 중, 빨간 점은 응답 필요(행에 "needs you" 배지도 붙음), 강조색 점은 끝났지만 아직 보지 않은 스레드입니다. 다른 스레드가 응답을 기다리면 사이드바 아래에 "N needs you"가 나타나고, 누르거나 `Cmd-Shift-J`를 누르면 그 스레드로 갑니다.
- **섹션**: `Cmd-Shift-S`로 열린 스레드를 섹션에 넣습니다. 헤더에 이름을 입력하는 칸이 열리고, Tab을 누르면 이미 있는 섹션 이름이 차례로 채워지며, 비운 채 Enter를 누르면 섹션에서 뺍니다. 섹션이 없는 스레드가 맨 위에, 그 아래로 섹션이 이름순으로 표시됩니다. 섹션 제목을 누르거나 `Cmd-Alt-S`(열린 스레드의 섹션)를 누르면 접고 펼 수 있고, 접힌 상태는 설정 폴더의 `sidebar.json`에 남습니다.
- **정리(settle)**: `Cmd-E`로 열린 스레드를 settle하면 맨 아래 Settled 섹션으로 옮겨지고, 다시 누르면 원래 섹션으로 돌아옵니다. 자동 settle은 없어서 사용자가 settle한 스레드만 옮겨지며, settle한 스레드에 메시지를 보내면 다시 원래 섹션으로 돌아옵니다. Settled 섹션은 처음에 접혀 있고 `Cmd-Shift-E`로 펼칩니다.
- 대화 보기와 실시간 스트리밍, 메시지 보내기 (실행 중이면 대기열에 추가)
- 새 스레드 시작 (같은 프로젝트에서 최근에 쓴 모델과 실행 모드를 재사용하고, 처음에는 Codex 기본 모델을 사용). 제목은 첫 메시지를 보고 Codex가 지어 줍니다.
- **입력창 도구 막대**: 새 스레드를 시작할 때 입력창 아래의 칩으로 프로젝트, 모델, 실행 위치(Project folder 또는 New worktree)를 고르고, Attach로 파일을 붙입니다. 열린 스레드에서는 같은 자리에 그 스레드의 모델과 실행 위치가 표시됩니다. 입력창은 여러 줄을 받으며, Shift-Enter로 줄을 바꾸고 Enter로 보냅니다.
- **빠른 이동과 명령 팔레트**: `Cmd-K`(또는 `Cmd-P`)로 빠른 이동 창을 열고 제목, 프로젝트, 섹션 이름으로 스레드를 찾습니다. 응답이 필요한 스레드와 실행 중인 스레드가 맨 위에 나오고, 그다음 최근 순입니다. `>`로 시작하면(또는 `Cmd-Shift-P`) 같은 창이 명령 팔레트가 되어 지금 쓸 수 있는 명령을 단축키와 함께 보여 줍니다. 사이드바의 스레드를 우클릭하면 Rename, Move to section, Settle, Archive 메뉴가 나옵니다.
- **슬래시 명령**: 입력창 맨 앞에 `/`를 치면 지금 쓸 수 있는 명령 목록이 열립니다. 계속 입력하면 걸러지고, 위아래 화살표로 고르고 Enter로 실행하며, Tab은 선택한 명령을 채웁니다. `/model <모델>`, `/section <섹션>`, `/rename <제목>`처럼 인자를 받는 명령은 공백 뒤에 후보가 나옵니다. 목록에 없는 `/…` 텍스트는 메시지로 그대로 보냅니다. 명령 목록은 단축키 도움말과 같은 `src/commands.rs`에서 나옵니다.
- **모델 선택**: 새 스레드를 시작할 때 입력창 아래의 모델 칩을 누르면 Codex 모델(GPT-6 Astra, GPT-6.1 Sol, GPT-6 Luna)과 Claude 모델(Opus 5.5, Sonnet 5.5, Fable 5.2, Haiku 5.5) 목록이 열리고, `Cmd-Shift-M`은 다음 모델로 바로 넘어갑니다. 이 컴퓨터에 설치되지 않은 프로바이더의 모델은 고를 수 없고, 기본 모델도 설치된 프로바이더에서 고릅니다. 열린 스레드에서도 모델 칩이나 `/model`로 같은 프로바이더의 다른 모델을 고를 수 있고, 고른 모델은 다음 메시지부터 적용됩니다. 다른 프로바이더의 모델은 새 스레드에서만 고를 수 있습니다. 모델을 바꾸는 기능은 yatt-server의 확장(EXT-11)이라서 T3 Code 서버에 연결했을 때는 적용되지 않습니다.
- **첫 실행 안내**: 처음 실행하면 서버, 에이전트, 프로젝트의 세 단계를 차례로 안내합니다. 서버는 자동으로 시작되고, 시작하지 못하면 오류와 Try again 버튼이 나옵니다. 에이전트 단계는 Codex CLI와 Claude Code의 설치 여부, 버전, 로그인 여부(`codex login status`, `claude auth status`)를 보여 주고, 빠진 것이 있으면 설치 명령과 로그인 명령을 복사할 수 있게 보여 줍니다. 하나라도 준비되면 Continue로 넘어가고, 첫 프로젝트 폴더를 고르면 스레드 화면이 열립니다. 이미 프로젝트가 있는 서버라면 이 단계를 건너뜁니다.
- **실패 이유 표시**: 에이전트를 시작하지 못했거나 턴이 실패하면, 그 이유가 대화에 빨간 상자로 나옵니다.
- **worktree 스레드**: 새 스레드를 시작할 때 입력창 아래의 Project folder 칩이나 `Cmd-Alt-W`로 New worktree를 고르면, 서버가 현재 HEAD에서 임시 브랜치(`t3/…`)를 만들고 `~/.yatt/server/worktrees/<저장소>/` 아래에 git worktree를 만든 뒤 그 안에서 에이전트를 실행합니다. 열린 스레드는 입력창 아래에 브랜치를 표시합니다.
- **스레드 이름 변경**: `F2`, 헤더의 Rename 버튼, 제목이나 목록 항목 더블클릭
- **검토 패널**: 턴이 끝나면 헤더의 Changes 버튼에 그 턴의 변경량(`+42 −6`)이 표시됩니다. 버튼이나 `Cmd-Shift-D`로 오른쪽 검토 패널을 열면 위에 PR과 변경 요약, 그 아래에 바뀐 파일 목록과 고른 파일의 diff가 나옵니다. diff에는 옛 줄 번호와 새 줄 번호가 붙고, 추가한 줄과 지운 줄은 배경색으로 구분합니다. 범위는 [This turn | All turns] 세그먼트나 `Cmd-Alt-D`로 바꾸고, 패널에 포커스가 있을 때 `J`/`K`(또는 위아래 화살표)로 파일을 오가며 `Esc`로 닫습니다. 에이전트가 턴 도중에 만든 git worktree의 파일은 "Worktree <브랜치>" 묶음으로 따로 표시됩니다. 패널 아래에는 Terminal, Open PR, Settle 버튼이 있고, 패널의 왼쪽 가장자리를 끌어 폭을 바꾸면 그 폭이 `sidebar.json`에 저장됩니다.
- **PR 보기**: 스레드 폴더나 에이전트가 만든 worktree의 브랜치에 PR이 있으면 헤더에 `PR #번호 open` 같은 버튼이 나오고, 변경 패널 위쪽에 PR 목록이 나옵니다. `Cmd-Alt-P`로 첫 PR을 브라우저에서 엽니다. PR은 GitHub CLI(`gh`)로 찾으므로 `gh auth login`이 되어 있어야 하며, 턴이 끝날 때마다 다시 확인합니다.
- **첨부 파일**: 입력창의 Attach 버튼이나 `Cmd-Shift-A`로 이미지나 파일을 고르면 서버로 바로 올라가고, 메시지를 보낼 때 함께 전달됩니다. 이미지는 에이전트에게 이미지로 전달되고, 다른 파일은 서버에 저장된 경로가 메시지에 붙습니다. 칩의 ✕를 누르면 올린 파일을 지웁니다.
- **터미널**: `Cmd-J`(또는 `` Ctrl-` ``)로 열린 스레드의 터미널을 아래쪽에 엽니다. 셸은 서버가 스레드의 worktree나 프로젝트 폴더에서 실행하므로, 패널을 닫거나 다른 스레드로 옮겨도 계속 실행되고 다시 열면 이전 출력이 보입니다. 터미널 안에서 `Cmd-K`는 빠른 이동 대신 화면을 비우고, 셸이 끝나면 Enter로 새 셸을 시작합니다.
- 실행 중지, 스레드 보관
- **타임라인**: 메시지 사이에 에이전트가 한 일(명령 실행, 파일 수정, 파일 읽기, 웹 검색, 기타 도구)을 "Ran cargo test, edited a.rs and b.rs" 같은 한 줄로 묶어 보여 줍니다. 누르면 펼쳐져서 각 명령과 출력의 마지막 줄, 바뀐 파일이 나옵니다. 에이전트의 답변은 Markdown(제목, 목록, 인용, 코드 블록, 인라인 코드, 굵게, 링크)으로 표시하고, 실행 중에 보낸 메시지에는 "Queued" 표시가 붙습니다. 실행하는 동안 헤더에 경과 시간이 보입니다.
- **응답 카드**: 승인 요청이 오면 입력창 바로 위에 카드가 나타나고 키보드 포커스를 가져갑니다. 명령이면 실행할 명령을, 파일 변경이면 바뀔 파일을 보여 주며, `Enter`는 승인, `Alt-Enter`는 이 세션 동안 승인, `Esc`는 거절입니다. `/approve`, `/approve-session`, `/deny`로도 답할 수 있습니다. 에이전트의 질문에는 보기를 고르거나 입력창에 쓴 내용으로 답합니다.
- 단축키와 색상, 글꼴을 설정 파일로 변경 (재시작 없이 다시 불러오기 가능)

아직 없는 것: 메시지 텍스트 선택, 표 렌더링.

## 설치

### Homebrew (macOS Apple silicon)

```sh
brew tap jadewisemann/yatt https://github.com/jadewisemann/yet-another-t3-code
brew install --cask yatt
```

Homebrew 설치만으로 끝나며, T3 Code 앱이나 Node.js를 따로 설치할 필요가 없습니다. 에이전트로 쓸 Codex CLI(`codex`)나 Claude Code(`claude`)는 따로 설치하고 로그인해 두어야 합니다. 업데이트는 `brew upgrade --cask yatt`로 합니다. 설치하면 `/Applications/YATT.app`과 터미널용 `yatt` 명령이 함께 생깁니다. 앱은 개발자 서명 없이 ad-hoc 서명만 되어 있으므로, cask가 설치 직후 격리 속성(quarantine)을 지워서 바로 열리게 합니다.

새 버전은 `Cargo.toml`의 `version`을 올려 main에 병합하면 배포됩니다. `Release` 워크플로가 macOS 앱을 빌드해 GitHub Release를 만들고, `Casks/yatt.rb`의 버전과 sha256을 자동으로 갱신합니다.

### 직접 빌드

Rust stable, Go(버전은 `server/go.mod`), Xcode Command Line Tools가 있으면 됩니다. (Metal 셰이더를 실행 시점에 컴파일하므로 Xcode 전체는 필요하지 않습니다.)

```sh
cargo build --release
scripts/bundle-macos.sh        # yatt-server를 빌드해 넣은 target/release/YATT.app 생성
```

## 서버와 연결하기

### 같은 Mac (기본, 자동)

macOS 앱 안에 `yatt-server`가 `YATT.app/Contents/Resources/yatt-server`로 들어 있습니다. YATT를 실행하면 이미 실행 중인 `yatt-server`가 있으면 그 서버를 쓰고, 없으면 내장 서버를 빈 포트로 띄운 뒤 앱을 종료할 때 함께 끕니다. 토큰은 `yatt-server auth session issue`로 1년짜리를 발급받으므로 링크를 붙여 넣을 일이 없습니다.

서버 데이터는 `~/.yatt/server`에 저장됩니다(`YATT_SERVER_HOME`으로 변경 가능). T3 Code의 `~/.t3`와는 따로 두므로, 두 서버가 같은 데이터베이스를 건드리지 않습니다. 그래서 T3 Code에서 만든 프로젝트와 스레드는 보이지 않으며, 프로젝트는 YATT에서 다시 추가해야 합니다. 서버 출력은 설정 폴더의 `server.log`에 남습니다. 터미널에서 `yatt pair`를 실행해도 같은 방식으로 연결 정보를 만듭니다.

에이전트로 쓰는 Codex CLI는 `PATH`의 `codex`, Claude Code는 `claude`를 사용합니다(`YATT_CODEX_BIN`, `YATT_CLAUDE_BIN`으로 변경 가능). Finder에서 연 앱은 짧은 `PATH`만 받기 때문에, 서버는 시작할 때 로그인 셸의 `PATH`와 Homebrew, `~/.local/bin` 같은 설치 폴더를 덧붙여서 찾습니다.

### 다른 컴퓨터의 서버에 연결하는 경우

서버가 실행되는 컴퓨터에서 페어링 링크를 만듭니다.

```sh
yatt-server auth pairing create    # T3 Code 서버라면 `t3 pair`
```

출력된 `http://…/pair#token=…` 링크를 YATT 첫 화면 왼쪽 아래의 Connect to another server…를 눌러 나오는 칸에 붙여 넣고 Enter를 누르면 연결됩니다. 터미널에서 `yatt pair <링크>`로 해도 됩니다. 발급된 토큰은 설정 폴더의 `connection.json`에 저장되며 30일 동안 유효합니다. 만료되면 앱이 다시 페어링 화면을 보여 줍니다.

`T3_SERVER_URL`과 `T3_TOKEN` 환경 변수를 지정하면 저장된 연결 대신 그 값을 사용합니다.

## 설정

설정 폴더는 macOS에서 `~/Library/Application Support/yatt`, Linux에서 `~/.config/yatt`입니다 (`YATT_CONFIG_DIR`로 변경 가능, 이전 이름 `YAT3_CONFIG_DIR`도 인식). `Cmd-,`를 누르면 설정 화면이 열립니다. 설정 화면에는 네 페이지가 있습니다. Agents에서는 에이전트 CLI의 설치 상태와 설치 명령을 확인하고 새 스레드의 모델과 폴더를 고를 수 있습니다. Server에서는 주소와 서버 로그를 보고 서버를 다시 시작하거나 다른 서버에 연결할 수 있습니다. Keymap과 Appearance에서는 현재 단축키와 테마 값을 보고 `keymap.json`, `theme.json`을 바로 열 수 있습니다. 설정 폴더는 설정 화면 왼쪽 아래에서 열 수 있고, 파일을 고친 뒤 `Cmd-Shift-,`를 누르면 다시 불러옵니다. 설정 화면은 Esc로 닫습니다.

### 단축키: `keymap.json`

Zed와 같은 형식입니다. 기본값 위에 덧붙이며, `null`로 지정하면 그 키의 기본 동작을 없앱니다. `secondary-`는 macOS에서 `cmd`, 그 밖의 OS에서 `ctrl`을 뜻합니다. 예시는 [examples/keymap.json](examples/keymap.json)에 있습니다.

```json
[
  { "context": "Workspace", "bindings": { "cmd-r": "yatt::RenameThread", "f2": null } }
]
```

| 동작 | 이름 | 기본 키 |
|---|---|---|
| 새 스레드 | `yatt::NewThread` | `cmd-n` |
| 프로젝트 추가 | `yatt::AddProject` | `cmd-shift-o` |
| 다음 메시지의 모델 바꾸기 | `yatt::CycleModel` | `cmd-shift-m` |
| 새 스레드를 worktree / 프로젝트 폴더에서 시작 | `yatt::ToggleWorktree` | `cmd-alt-w` |
| 파일 첨부 | `yatt::AttachFiles` | `cmd-shift-a` |
| 터미널 보이기 / 숨기기 | `yatt::ToggleTerminal` | `cmd-j`, `` ctrl-` `` |
| 터미널 비우기 (터미널 안에서) | `yatt::ClearTerminal` | `cmd-k` |
| 스레드 이름 변경 | `yatt::RenameThread` | `f2`, `cmd-shift-r` |
| 다음 / 이전 스레드 | `yatt::NextThread` / `yatt::PreviousThread` | `cmd-]` / `cmd-[`, `alt-down` / `alt-up` |
| 입력창으로 이동 | `yatt::FocusComposer` | `cmd-l` |
| 사이드바 표시 전환 | `yatt::ToggleSidebar` | `cmd-b` |
| 변경 내용 패널 열기 / 닫기 | `yatt::ToggleDiff` | `cmd-shift-d` |
| 변경 내용: 이번 턴 / 모든 턴 | `yatt::ToggleDiffScope` | `cmd-alt-d` |
| 실행 중지 | `yatt::StopThread` | `cmd-.` |
| 스레드 찾기 (빠른 이동) | `yatt::QuickOpen` | `cmd-k`, `cmd-p` |
| 명령 찾기 (명령 팔레트) | `yatt::CommandPalette` | `cmd-shift-p` |
| 응답을 기다리는 다음 스레드로 이동 | `yatt::NextWaiting` | `cmd-shift-j` |
| 승인 / 이 세션 동안 승인 / 거절 (응답 카드) | `yatt::ApproveRequest` / `yatt::ApproveForSession` / `yatt::DeclineRequest` | `enter` / `alt-enter` / `escape` |
| 스레드 보관 | `yatt::ArchiveThread` | `cmd-shift-backspace` |
| 스레드 settle / 되돌리기 | `yatt::ToggleSettled` | `cmd-e` |
| 스레드를 섹션으로 옮기기 | `yatt::MoveToSection` | `cmd-shift-s` |
| 열린 스레드의 섹션 접기 / 펴기 | `yatt::ToggleSection` | `cmd-alt-s` |
| Settled 섹션 보이기 / 숨기기 | `yatt::ToggleSettledSection` | `cmd-shift-e` |
| 스레드의 PR 열기 | `yatt::OpenPullRequest` | `cmd-alt-p` |
| 단축키 목록 | `yatt::ToggleShortcuts` | `cmd-/` |
| 설정 다시 불러오기 | `yatt::ReloadConfig` | `cmd-shift-,` |
| 설정 화면 열기 / 닫기 | `yatt::OpenSettings` | `cmd-,` |
| 설정 폴더 열기 | `yatt::OpenConfigFolder` | (설정 화면, 명령 팔레트) |
| 연결 해제 후 다시 페어링 | `yatt::Disconnect` | (메뉴) |

입력창 안의 편집 키(`text_input::Submit`, `text_input::Cancel` 등)도 `"context": "TextInput"`으로 바꿀 수 있습니다.

### 외형: `theme.json`

기본 팔레트는 Claude 앱처럼 따뜻한 중성색과 테라코타 강조색을 씁니다. 지정한 항목만 덮어씁니다. 예시는 [examples/theme.json](examples/theme.json)에 있습니다.

- `mode`: `auto`(시스템 따라감), `light`, `dark`
- `uiFont`, `messageFont`, `codeFont`, `fontSize`: 화면 글꼴, 대화 본문 글꼴(macOS 기본값 Georgia), diff 글꼴(macOS 기본값 Menlo), 기본 크기
- `light`, `dark`: `background`, `sidebar`, `surface`, `border`, `text`, `muted`, `accent`, `accentText`, `selection`, `rowHover`, `rowSelected`, `userBubble`, `danger`, `working`, `added`, `removed` 색상 (`#rgb`, `#rrggbb`, `#rrggbbaa`)

## 구조

| 파일 | 역할 |
|---|---|
| `src/rpc.rs` | Effect RPC 프로토콜 클라이언트 (별도 스레드의 tokio + WebSocket) |
| `src/protocol.rs` | 사용하는 orchestration v2 메시지와 명령 정의 |
| `src/config.rs` | 페어링(토큰 교환)과 연결 정보 저장 |
| `src/local.rs` | 내장 `yatt-server` 실행과 종료, 토큰 발급 |
| `server/` | T3 Code 서버를 Go로 옮긴 `yatt-server` |
| `src/workspace.rs` | 메인 화면 |
| `src/keymap.rs` | 액션 정의, 기본 단축키, `keymap.json` 로더 |
| `src/theme.rs` | 팔레트와 `theme.json` 로더 |
| `src/text_input.rs` | IME를 지원하는 한 줄 입력창 (GPUI 예제 기반) |

서버 프로토콜의 기준은 업스트림 `packages/contracts/src/orchestrationV2.ts`와 `rpc.ts`입니다. 서버가 `orchestrationProtocol` 버전을 올리면 접속이 거부되며(HTTP 426), 그때 이 클라이언트를 갱신해야 합니다.

### 실제 서버 없이 화면 확인하기

```sh
pip install websockets==10.4
python3 scripts/fake-server.py &
T3_SERVER_URL=http://127.0.0.1:3999 T3_TOKEN=x cargo run
```

## Go 서버

`server/`의 `yatt-server`는 T3 Code 서버를 Go로 다시 구현한 것입니다. 업스트림 계약에서 자동으로 뽑은 스펙(`spec/`)과, 업스트림 서버에서 기록한 적합성 시나리오(`conformance/`)를 기준으로 구현합니다. 계획과 단계는 [docs/go-port/PLAN.md](docs/go-port/PLAN.md), 현재 구현 범위는 [spec/coverage.md](spec/coverage.md)에 있습니다. 지금은 YATT가 쓰는 기능(프로젝트, 스레드, Codex와 Claude Code 실행, 대기열, 승인 요청, 제목 생성, 체크포인트, 턴 diff, worktree 스레드, 첨부 파일, 터미널)을 구현했습니다.

## 라이선스와 출처

`src/text_input.rs`는 GPUI의 `examples/input.rs`(Apache-2.0, Zed Industries)를 바탕으로 수정했습니다. `vendor/xattr`는 xattr 0.2.3(MIT/Apache-2.0)에 최신 libc 호환 수정을 한 줄 더한 사본입니다.
