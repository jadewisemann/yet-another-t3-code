# YATT 확장

업스트림 T3 Code에 없거나, 업스트림과 다르게 동작하는 yatt-server의 기능입니다. 업스트림 클라이언트는 여기 있는 필드를 받아도 무시하고, 업스트림 서버는 여기 있는 명령과 메서드를 모르므로 YATT 앱은 그 실패를 조용히 넘깁니다. 적합성 시나리오가 아니라 Go 단위 테스트(`session_worktrees_test.go`)로 검증합니다.

## 정리(settle)와 섹션

- EXT-1. `thread.settle`과 `thread.unsettle` 명령은 업스트림과 같은 모양입니다. settle하면 셸 스레드의 `settledAt`이 그 시각(`settledAt`을 주면 그 값)이 되고 `settledOverride`는 `"settled"`가 됩니다. unsettle하면 `settledAt`은 `null`, `unsettledAt`은 그 시각, `settledOverride`는 `"active"`가 됩니다. 스레드의 `updatedAt`은 바뀌지 않습니다.
- EXT-2. yatt-server는 스레드를 스스로 settle하지 않습니다. 업스트림의 자동 settle(`thread.auto-settle`)은 구현하지 않으며, settle은 사용자의 명령으로만 일어납니다.
- EXT-3. `thread.section.set`(`threadId`, `section`)은 스레드를 사이드바 섹션에 넣습니다. 앞뒤 공백을 뺀 이름이 비었거나 `section`이 `null`이면 섹션에서 뺍니다. 섹션이 있는 스레드만 셸 스레드에 `section` 필드가 붙습니다. 섹션을 바꿔도 `updatedAt`은 바뀌지 않아서 목록 순서가 유지됩니다.

## 세션이 만든 worktree

- EXT-4. 턴이 시작되기 직전에 서버는 스레드 작업 폴더가 속한 저장소의 worktree 목록(`git worktree list`)과 HEAD를 기록합니다. 턴이 끝나면 목록을 다시 읽어서, 그사이에 새로 생긴 worktree를 그 스레드의 세션 worktree로 등록합니다. 메인 worktree, 스레드 자신의 작업 폴더, 프로젝트 폴더, 다른 스레드의 worktree는 제외합니다.
- EXT-5. 세션 worktree의 시작점(`base`)은 그 worktree의 HEAD와 턴 시작 때 스레드 작업 폴더 HEAD의 merge-base입니다. 이후 모든 턴의 시작과 끝에 세션 worktree를 체크포인트와 같은 방식(추적하지 않는 파일 포함, 무시된 파일 제외)으로 `refs/yatt/session-worktrees/<키>/turn/<n>/{start,end}`에 스냅숏합니다. 기록은 `userdata/session-worktrees/<키>.json`에 두며 이벤트 로그에는 남기지 않습니다.
- EXT-6. `orchestration.getTurnDiff`와 `getFullThreadDiff`의 성공 값에는, 요청한 턴 범위에서 바뀐 세션 worktree가 있을 때만 `worktrees: [{path, branch, diff}]`가 붙습니다. 범위가 0번 턴부터면 `base`부터, 아니면 범위 첫 턴의 시작 스냅숏부터 마지막 턴의 끝 스냅숏까지의 패치입니다. worktree 폴더가 지워졌어도 스냅숏 ref가 저장소에 남아 있으면 계속 보여 줍니다.

## 스레드의 PR

- EXT-7. `yatt.getThreadPullRequests`(`threadId`)는 스레드 작업 폴더와 세션 worktree들의 현재 브랜치마다 `gh pr list --head <브랜치> --state all`을 실행해서, 열린 PR을 먼저, 그다음 최근에 바뀐 순서로 돌려줍니다. 값은 `{threadId, pullRequests: [{number, title, url, state, isDraft, headRefName, updatedAt, worktreePath}], error?}`입니다. `gh`는 `YATT_GH_BIN`, `PATH`, `/opt/homebrew/bin`, `/usr/local/bin` 순서로 찾고, 없거나 실패하면 빈 목록과 `error`를 돌려줍니다. 브랜치가 없으면(detached HEAD) 빈 목록입니다.

## 프로바이더와 실행 실패

- EXT-8. `yatt.getProviders`(인자 없음)는 Codex CLI와 Claude Code를 실행할 수 있는지 돌려줍니다. 값은 `{providers: [{instanceId, driver, label, command, installed, binaryPath?, version?, message?, installUrl, installCommand, loginCommand, signedIn, account?}], path}`입니다. 실행 파일은 `YATT_CODEX_BIN`/`YATT_CLAUDE_BIN`, 없으면 `PATH`에서 찾고, `--version`이 10초 안에 성공해야 `installed`가 참입니다. 찾지 못했거나 실행되지 않으면 `message`에 이유를 담습니다. 설치되어 있으면 Codex는 `codex login status`, Claude Code는 `claude auth status`로 로그인 여부를 확인해서 `signedIn`에 담고, 읽을 수 있는 답이 없으면 `null`로 둡니다. 로그인하지 않았으면 `message`에 `loginCommand`를 실행하라고 적습니다. `installCommand`와 `loginCommand`는 터미널에서 실행할 설치 명령과 로그인 명령입니다. 부를 때마다 다시 확인합니다.
- EXT-9. `yatt-server serve`는 시작할 때 로그인 셸(`$SHELL -ilc`)이 설정하는 `PATH`와 `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`, `~/.claude/local` 같은 설치 폴더를 자기 `PATH` 뒤에 붙입니다. 이미 있던 항목이 앞에 남으므로 먼저 찾힙니다. Finder에서 연 앱은 launchd의 짧은 `PATH`만 받기 때문입니다. `YATT_SKIP_LOGIN_PATH=1`이면 하지 않습니다.
- EXT-10. 실행이 시작되지 못하거나 프로바이더가 턴을 실패로 끝내면, 서버는 실행을 `failed`로 끝내기 전에 `type: "error"` 턴 항목을 남기고 `failure.message`에 이유를 적습니다. 실행 파일이 없을 때는 무엇을 설치해야 하는지, Claude Code가 실패한 결과(`result`)를 보냈을 때는 그 문구, Codex가 `turn.error.message`를 보냈을 때는 그 문구가 들어갑니다.

## 시작한 스레드의 모델

- EXT-11. `message.dispatch`는 `modelSelection`을 함께 받을 수 있습니다. 주면 그 메시지의 턴과 이후 턴이 그 모델로 실행되고, 스레드의 `modelSelection`도 그 값으로 바뀌어 `thread.metadata-updated` 이벤트로 알려집니다. 프로바이더 인스턴스(`instanceId`)는 스레드의 것과 같아야 하며, 다르면 명령은 `OrchestrationV2DispatchCommandError`로 거절됩니다. 주지 않거나 지금 값과 같으면 아무것도 바뀌지 않습니다.
