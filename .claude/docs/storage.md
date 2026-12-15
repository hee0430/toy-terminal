# 저장 파일 위치

모두 `gpui/src/paths.rs`의 `data_path()`가 정한 폴더에 둔다. **실행 파일과 같은 폴더**(portable)이고, 환경변수 `TOYTERM_DATA`가 있으면 그 폴더를 쓴다(개발 중 다른 데이터로 띄울 때). 새 데이터 파일은 `current_exe()`를 직접 쓰지 말고 `data_path()`를 쓴다. 폴더에 쓸 수 없으면 저장 시 오류만 표시하고 대체 경로는 없다.

- 앱은 **단일 인스턴스**다(`single.rs`). 같은 데이터 폴더를 쓰는 두 번째 실행은 기존 창을 앞으로 가져오고 끝나서, 아래 파일을 두 프로세스가 덮어쓰는 일이 없다. `TOYTERM_DATA`가 다르면 따로 뜬다. 시작 때 임시 편집 파일을 지우는 `edit::cleanup_stale()`은 첫 인스턴스에서만 돈다(`main.rs`).
- 설정 > 일반의 [데이터 폴더 열기]로 이 폴더를 연다. 가져오기·내보내기 기능은 따로 없고, 백업·이전은 파일 복사다 (`profiles.json`만 옮기면 저장한 비밀번호가 안 따라오니 `secrets.json`도 같이).
- `profiles.json`: 프로필 트리. 비밀번호·키 암호는 저장하지 않는다.
- `secrets.json`: 저장한 비밀번호·키 암호. 마스터 비밀번호(저장하지 않음)로 Argon2id 키를 만들어 AES-256-GCM으로 암호화하고, 항목 id를 추가 인증 데이터로 묶는다. 마스터 비밀번호가 맞는지는 고정 문구를 암호화한 검증값으로 확인한다. 잠금을 푼 키는 앱이 켜져 있는 동안 메모리에만 둔다(`secrets.rs`). 잊으면 복구할 수 없어 전체 삭제(`reset`)만 가능하다.
- `known_hosts.json`: SSH 호스트 지문. `{"호스트:포트": "SHA256:..."}`. 파일이 없으면 빈 목록이지만, 깨진 파일은 빈 목록으로 보지 않고 오류를 낸다(지문 검증이 조용히 꺼지는 것을 막기 위함).
- `recent.json`: 새 세션 창의 "최근 접속"(호스트·포트·사용자, 최대 10개). 비밀번호는 저장하지 않는다(`recent.rs`).
- `settings.json`: 테마, 언어, 색상 구성(`custom` 포함), 편집기, 글꼴, 키워드 강조(`highlight`) 등(`settings.rs`의 `Settings`). 읽을 때 항목별로 검사해서 틀린 값은 기본값으로 두고, 깨진 파일은 오류로 알린 뒤 기본값으로 시작한다. 모르는 항목은 `extra`에 담아 저장할 때 그대로 돌려 쓴다.
- `settings.json`의 `highlight`: 키워드 강조. 단어는 최대 50개(`MAX_WORDS`), 한 단어 100자, 한 줄에 칠하는 개수에 상한이 있다(`highlight.rs`).
- `icons/`: URL에서 내려받은 세션 아이콘 이미지(png/jpg/gif/webp/ico, 최대 1MB, SVG 불가). 프로필의 `icon` 필드가 파일 이름을 가리킨다. 프로필을 지우거나 아이콘을 바꿔도 파일은 지우지 않는다(`icons.rs`).
- `logs/toyterm.log`: 오류가 났을 때만 한 줄씩 덧붙인다(`log.rs`).

# 안전 점검에서 정한 규칙

- 터미널에 붙여넣는 모든 글은 `terminal.rs`의 `sanitize_paste()`로 제어 문자를 지운다. 붙여넣기 감싸기를 `ESC[201~`로 끝내고 뒤의 명령을 실행시키는 pastejacking을 막기 위함이다. 새 붙여넣기 경로를 만들면 반드시 이 함수를 거친다.
- 서버가 준 파일 이름은 `sftp.rs`의 `safe_name()`을 통과해야 로컬에 쓴다: 경로를 벗어나는 이름, Windows 장치 이름(`CON`, `NUL`, `COM1`…), 끝이 점·공백인 이름은 거절한다.
- 앱을 끝낼 때도 임시 편집 파일을 지운다(`main.rs`의 `on_app_quit`). 편집기가 잡고 있어 못 지운 파일은 다음 시작 때 다시 지운다.
- 탭 키는 영숫자와 `_`만 허용해야 임시 폴더 경로로 쓴다(`edit.rs`의 `start`). 이 검사가 없으면 `..`이나 `C:\` 같은 값으로 엉뚱한 폴더가 만들어지거나 지워질 수 있다.
- `cargo audit`는 설치되어 있지 않다.

# SFTP 파일 편집

SFTP 목록에서 편집 가능한 파일을 우클릭 → [편집]. `edit.rs`의 `start`가 `%TEMP%\toyterm-gpui-edit\<탭 키>\<난수>\`에 내려받고(5MB 이하, 앞 8KB에 NUL이 있으면 이진 파일로 거절) 편집기를 연 뒤, 1초마다 임시 파일의 수정 시각·크기를 보다가 저장이 끝나면 서버에 올린다. 올리기 전에 항상 "업로드할까요?"를 묻고(`EditEvent::Confirm`), 서버 파일의 mtime이 내려받을 때와 다르면 `conflict`로 덮어쓰기 경고를 같이 보여 준다. 탭을 닫으면 감시를 멈추고 임시 폴더를 지우며, 앱 시작 때도 남은 임시 폴더를 지운다. 편집기를 닫은 시점은 알 수 없어서 탭을 닫을 때까지 감시한다.
편집기는 설정의 `editor`(비어 있으면 PowerShell `Start-Process -Verb Edit`, 실패하면 메모장). "열기"가 아니라 "편집" 동작만 쓰는 것은 `.bat`, `.sh` 같은 파일이 연결 프로그램으로 실행되는 것을 막기 위함이다.

# SFTP 경로 표시

`sftp::list`는 `/`로 시작하는 경로를 서버에 물어 풀지 않고(심볼릭 링크 유지) 문자열로만 정리한다. 상대 경로나 빈 경로일 때만 서버의 `canonicalize`로 홈을 알아낸다. 폴더를 가리키는 심볼릭 링크는 `metadata`로 확인해 폴더로 표시한다.

# SSH 지문 확인 흐름

`hostkeys::verify`가 저장된 지문과 비교해 같으면 통과시키고, 처음이거나 달라졌으면 터미널 화면에서 묻는다. 답은 `HostKeyAnswer`: `Trust`(저장) / `Once`(이번만) / `Cancel`. 화면이 닫히는 등 답이 없으면 취소로 본다.

# SFTP 폴더 다운로드·업로드

`sftp::plan_download`가 선택 항목을 하위까지 풀어 파일 목록을 만든다. 서버가 준 이름이 `safe_name()`을 통과하지 못하면 건너뛰고(개수는 `skipped`), 심볼릭 링크 폴더는 따라가지 않는다. 업로드 쪽은 항목 수 상한이 2만 개다(`MAX_UPLOAD_ITEMS`).

# 버전과 빌드

원본은 `gpui/Cargo.toml`의 `version` 하나다. 화면은 `env!("CARGO_PKG_VERSION")`으로 가져와 `v1.1.6`처럼 보여 준다(본 화면과 설정의 "정보"). 버전을 올릴 때는 `Cargo.toml`과 `Cargo.lock`의 `gpui-app`을 같이 고친다.

`gpui/installer/build.ps1`이 `cargo build --release` 뒤 NSIS로 `gpui/dist/ToyTerm_<버전>_x64-setup.exe`를 만들고, `publish.ps1`이 서명(`tools/signer`의 Rust 도구, `latest.json` 생성)과 GitHub 릴리즈 올리기까지 한다. 서명 도구는 `publish.ps1`이 `tools/signer` 폴더에서 빌드한다(`gpui/`에서 빌드하면 오프라인 vendor 설정이 걸려 실패함). 서명 형식은 앱(`update.rs`)이 읽는 것과 같은 prehash(ED) minisign이고, 서명 뒤 앱과 같은 조건으로 한 번 더 검증한 다음에야 올린다. 서명 암호는 환경변수 `TOYTERM_SIGNING_KEY_PASSWORD`로만 넘긴다. 서명 키는 `gpui/installer/keys/toyterm.key`(`.gitignore`로 제외한 폴더, **절대 커밋 금지**)이고, 새 PC에서는 이 키 파일을 직접 옮겨 와야 한다. 잃어버리면 기존 사용자에게 업데이트를 줄 수 없다. NSIS는 `gpui/installer/tools/nsis/`에 둔다(`makensis.exe`가 그 폴더 바로 아래에 오게). 이 폴더는 git에 올리지 않으므로 새 PC에서는 NSIS 3.x를 받아 직접 풀어야 하고, 없으면 `build.ps1`이 안내하며 멈춘다.

# 라이선스

프로젝트는 MIT(`LICENSE`, 저작권자 hee0430). 배포 파일에 들어가는 라이브러리의 라이선스 전문은 `THIRD_PARTY_LICENSES.md`이고, 글꼴·아이콘·색상 구성의 고지는 `THIRD_PARTY_NOTICES.md`다. `THIRD_PARTY_LICENSES.md`는 `tools/licenses`(Rust)가 만든다: `tools/licenses` 폴더에서 `cargo run --release`. `gpui/`의 `cargo metadata`(Windows용, 빌드·개발 전용 제외)와 `gpui/vendor/`의 라이선스 파일에서 뽑으며, 의존성을 바꾸면 다시 만들어 커밋한다. 만든 뒤에는 도구가 출력하는 "라이선스 종류" 목록에 GPL, AGPL, LGPL, MPL 같은 강한 조건이 섞이지 않았는지 본다.
