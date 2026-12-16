# GPUI 앱(`gpui/`, 패키지 이름 `gpui-app`) 구조 메모

순수 Rust(GPUI) 앱. 예전 Tauri 앱에서 옮겨 왔고(옛 코드는 git 이력에만 있다), AI 기능과 ssh_config 가져오기는 일부러 뺐다.

## 모듈
- `app.rs` `AppView`: 탭 줄, 사이드바(세션 트리 / SFTP 패널), 터미널 영역(분할 화면), 모달·우클릭 메뉴. 대화상자는 `modal`(하나만), 그 위에 다른 것을 띄울 때는 `under`에 맡긴다(설정 창 위 마스터 비밀번호 등).
- `terminal.rs`: alacritty_terminal 위의 터미널. 전송은 로컬 PTY / SSH(`ssh.rs`) / 관리자 셸(`admin.rs`).
- `sftp.rs`(백엔드), `sftp_view.rs`(패널), `edit.rs`(내려받아 편집·저장하면 자동 업로드).
- `profile_form.rs`, `settings_form.rs`, `icon_picker.rs`, `dialogs.rs`, `master_form.rs`, `widgets.rs`: 화면 조각. 색은 `widgets::*()` 함수로만 쓴다(밝은/어두운 테마 전환).

## 기억할 것
- **글꼴**: Font Awesome TTF는 DirectWrite가 타이포그래피 패밀리명(nameID 16)으로 묶어서, 스타일별로 패밀리 이름을 다르게 바꿔 넣었다(`assets/fonts`). 터미널 글꼴(JetBrains Mono, Cascadia Mono)도 `fonts.rs`로 앱에 포함한다. 기본 글꼴은 JetBrains Mono. D2Coding은 `]`가 다르게 보여 터미널 글꼴 목록에서 뺐다(저장된 설정에 있으면 읽을 때 기본값으로 되돌린다). 세로 탭 한글은 한때 D2Coding 윤곽선으로 그렸지만 지금은 시스템 글꼴의 일반 글자이고, 영문·숫자만 Arial(없으면 내장 JetBrains Mono) 윤곽선으로 눕혀 그린다(`vtext.rs`). 그래서 D2Coding 파일은 앱에 없다. 아이콘 코드 표는 `assets/fa-icons.json`.
- **관리자 셸**: 앱이 127.0.0.1에 토큰이 든 리스너를 열고, UAC로 승격된 자기 자신(`--admin-helper`)이 거기로 접속해 PTY를 띄우고 프레임(HELLO, DATA, RESIZE, EXIT)으로 중계한다.
- **터미널 위치 따라가기**: SFTP 패널의 체크박스가 켜지면 셸에 한 줄(`CWD_HOOK`, 프롬프트마다 OSC 7 출력)을 입력한다. 출력에서 OSC 7을 `osc7.rs`가 골라 `TerminalEvent::Cwd`로 알린다. 입력하던 글자가 있으면 Ctrl+U/Ctrl+Y로 보존하고, vim 같은 전체 화면 프로그램이 떠 있으면 끝난 뒤에 넣는다.
- **스니펫**(`snippets.rs`, 사이드바 세 번째 탭): 이름 + 명령(여러 줄 가능)의 전역 목록을 `snippets.json`에 둔다. 행을 클릭하면 `TerminalView::paste_text`로 지금 탭에 입력만 하고 Enter는 누르지 않는다(여러 줄이면 붙여넣기와 같은 확인). 앱에 여러 줄 입력칸(`TextField`는 한 줄)이 없어서 명령은 클립보드로만 넣고 바꾼다(앱 안에서 직접 타이핑해 고치는 창은 없다). 탭은 SSH가 아닌 로컬 탭에서도 보인다. 직접 고치려면 `snippets.json`을 연다.
- **SFTP 패널**: SSH 탭마다 `SftpView` 하나(경로·이동 기록이 탭마다 따로). 대화상자와 우클릭 메뉴는 이벤트(`SftpEvent`)로 앱에 부탁하고 답은 `Callback`으로 받는다. 편집 감시 결과(`EditEvent`)는 지금 탭의 패널 메시지로 간다.
- **분할 화면**: 탭은 그대로 탭 하나=터미널 하나. 묶음(`group`)은 하나, 최대 4칸, 지금 탭이 묶음에 있으면 묶음 전체가 보인다. 동시 입력은 `TerminalEvent::Typed`로 같은 묶음의 다른 칸에 전달한다. 칸 사이 경계는 4px(기존은 2px 선에 넓은 잡는 영역)이다.
- **메시지**: `gpui/src/messages/{ko,en-US}.json`, `t`/`t_args`. 두 파일의 키·`{값}` 일치는 테스트가 확인한다. 쓰지 않는 키는 테스트가 못 잡으므로 가끔 직접 훑는다(동적 키: `settings.ansi.*`, `settings.help.*.title/body`, `settings.colors.filter.*`). 백엔드 오류 문구는 한국어로 두고 번역하지 않는다.
- **데이터 파일**: 실행 파일 옆(또는 `TOYTERM_DATA`)에서 기존 앱의 profiles.json, settings.json, known_hosts.json, secrets.json을 그대로 읽는다. 프로필 아이콘은 `extra["icon"]`에 원본 JSON을 보존한다.
- 앱을 시험으로 켜기 전에 떠 있는 앱을 끄고 하나만 남긴다(실행 중이면 exe가 잠겨 빌드가 실패한다).

## 오류 로그
`gpui/src/log.rs`. 오류가 날 때만 `데이터 폴더/logs/toyterm.log`에 덧붙인다(정상이면 파일 없음). 실행마다 첫 기록 앞에 머리말(버전, 설치형/포터블, 윈도우 버전), 512KB를 넘으면 `.old`로 교체. 패닉 훅이 메시지·위치·호출 순서를 남긴다. 기록 지점: 설정·프로필 읽기 실패, 업데이트 설치 실패. 비밀번호·호스트·계정은 넘기지 않는다.
