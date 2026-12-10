**한국어** | [English](README.en.md)

# ToyTerm

Windows용 SSH/로컬 셸 터미널입니다. 여러 서버를 탭과 분할 화면으로 열고, SFTP로 파일을 주고받고, 필요하면 AI 도우미에게 물어볼 수 있습니다. (Tauri + xterm.js + Rust)

## 다운로드

**[최신 버전 받기 (Releases)](https://github.com/hee0430/toy-terminal/releases/latest)**

| 파일 | 설명 |
| --- | --- |
| `ToyTerm_<버전>_x64-setup.exe` | 설치 파일 |
| `ToyTerm_<버전>_x64_portable.exe` | 설치 없이 바로 실행 |

**Windows**

* Windows 10/11 (64비트)용입니다.
* 설치형은 시작할 때 새 버전을 확인하고 업데이트할지 물어봅니다. 포터블 실행 파일은 자동 업데이트가 없으니 새 파일을 받아 쓰세요.
* 코드 서명이 없어서 Windows SmartScreen이 "알 수 없는 게시자" 경고를 띄울 수 있습니다. "추가 정보 → 실행"을 누르면 됩니다.

![ToyTerm 화면](docs/images/main.png)

## 주요 기능

**접속과 세션**

* SSH와 로컬 셸 탭 (PowerShell 7, Windows PowerShell, cmd, 관리자 권한)
* 폴더로 정리하는 세션 목록, 끌어서 옮기기
* 이 PC의 `~/.ssh/config`를 "로컬 세션" 폴더에 읽기 전용으로 표시
* 비밀번호 저장: 마스터 비밀번호로 암호화 (Argon2id + AES-256-GCM)
* 키 파일 인증, 키 암호는 필요할 때만 입력
* 포트 포워딩(로컬/원격), 연결 유지(keepalive) 설정
* 끊어진 세션 다시 연결

**화면**

* 분할 화면(최대 4개, 경계를 끌어 크기 조절)과 동시 입력
* 탭 이름 바꾸기, 끌어서 순서 바꾸기, 다른 탭에 새 출력이 오면 파란 점
* 터미널 내 검색(Ctrl+F), 스크롤백 줄 수 설정, Ctrl+마우스 휠로 글꼴 크기 조절
* 색상 구성 900여 개, 다크/화이트 모드, 글꼴 선택(JetBrains Mono, Cascadia Mono 포함)
* 한국어, 영어

**파일과 도우미**

* SFTP 패널: 업로드(탐색기에서 드래그), 다운로드(탐색기·바탕화면으로 드래그), 전송 큐(일시정지·재개), 폴더 다운로드, 파일 편집
* AI 도우미: OpenAI 호환 서버를 연결해 질문하고 명령을 제안받습니다. SSH 탭에서는 명령 실행도 켤 수 있고, 읽기 전용 명령만 자동 실행하며 나머지는 승인을 받습니다.
  * 질문과 터미널 내용은 사용자가 지정한 서버로 전송됩니다. 처음 연결하는 서버 주소마다 동의를 받습니다.
  * API 키는 `settings.json`에 평문으로 저장됩니다. 직접 운영하는 서버에서 쓰는 것을 전제로 합니다.

## 저장되는 파일

실행 파일과 같은 폴더에 저장됩니다.

| 파일 | 내용 |
| --- | --- |
| `profiles.json` | 세션 목록 (비밀번호는 들어 있지 않음) |
| `settings.json` | 설정 |
| `known_hosts.json` | 접속한 서버의 지문 |
| `secrets.json` | 마스터 비밀번호로 암호화한 저장 비밀번호 |
| `logs/` | AI 기록, 명령 실행 감사 기록 |

**다른 PC로 옮길 때**: 설정 > 일반의 "데이터 폴더 열기"로 이 폴더를 열어 `profiles.json`, `settings.json`, `secrets.json`, `known_hosts.json`을 새 PC의 같은 위치로 복사하세요. 저장한 비밀번호는 기존 마스터 비밀번호로 풀립니다. 키 파일 인증을 쓰는 세션은 키 파일도 새 PC의 같은 경로에 두어야 하고, `settings.json`에는 AI 도우미 API 키가 평문으로 들어 있으니 전달할 때 주의하세요.

마스터 비밀번호는 어디에도 저장되지 않습니다. 잊으면 저장된 비밀번호를 복구할 수 없고, 설정 > 일반에서 전체 삭제 후 새로 정해야 합니다.

## 개발

앱은 두 가지가 폴더별로 나뉘어 있습니다.

| 폴더 | 앱 | 비고 |
| --- | --- | --- |
| `gpui/` | 새 앱 (순수 Rust, GPUI) | Windows. 1.1.0부터의 릴리즈 |
| `tauri/` | 기존 앱 (Tauri + xterm.js) | macOS 빌드와 AI 도우미가 여기에 있음 |

**gpui** (Rust와 MSVC 툴체인 필요)

```powershell
cd gpui
cargo run --release                  # 실행
.\installer\publish.ps1 -Notes "..." # 빌드, 서명, GitHub 릴리즈 올리기 (서명 키 암호를 먼저 묻는다)
```

gpui의 의존성(Zed의 GPUI 포함)은 `gpui/vendor/`에 소스째 보관되어 있어서, GitHub나 crates.io에 접속하지 않아도 빌드됩니다 (`gpui/.cargo/config.toml`이 이 폴더를 가리킵니다). `vendor/`의 파일은 내용이 한 글자만 바뀌어도 빌드가 실패하므로 직접 고치지 마세요.

의존성을 바꿀 때(보안 패치로 라이브러리를 올리거나 새로 추가할 때)는 `gpui` 폴더에서 다음 순서로 합니다.

```powershell
cargo install cargo-vendor-filterer   # 한 번만
cargo update -p 라이브러리이름        # 특정 라이브러리만 올리기 (Cargo.toml을 고쳤다면 생략)
Move-Item .cargo\config.toml ..\config.toml.bak   # 새로 받는 동안만 vendor 설정을 치운다
Remove-Item -Recurse -Force vendor
cargo vendor-filterer --platform=x86_64-pc-windows-msvc --exclude-crate-path='*#tests' --exclude-crate-path='*#benches' vendor
Move-Item ..\config.toml.bak .cargo\config.toml
```

`cargo-vendor-filterer`는 Windows 빌드에 쓰이지 않는 크레이트를 빈 껍데기로 바꿔서 파일 수를 줄입니다 (껍데기도 폴더는 있어야 cargo가 해석합니다). `examples`는 지우지 마세요: 일부 크레이트(winnow)가 문서에 포함해서 빌드가 실패합니다. 바꾼 뒤에는 `cargo build --release --offline`이 되는지 확인하고 `vendor/` 변경을 함께 커밋하세요.

**tauri** (Node.js, Rust, MSVC 툴체인, WebView2 필요)

```bash
cd tauri
npm install
npm run tauri dev      # 개발 모드로 실행
npm test               # 프런트 단위 테스트
npm run i18n:check     # 화면 문구 키 검사
npm run release        # 설치 파일과 portable 실행 파일을 release/ 에 만든다
```

Rust 테스트는 `tauri/src-tauri` 폴더에서 `cargo test --bin toyterm`으로 돌립니다. 키 파일 읽기 테스트는 `ssh-keygen`이 필요합니다.

## 라이선스

[MIT License](LICENSE)입니다. 누구나 자유롭게 사용, 수정, 배포할 수 있고, 상업적 이용도 허용됩니다.

포함된 오픈소스 라이브러리의 라이선스는 [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md), 글꼴·아이콘·색상 구성의 고지는 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)에 있습니다.
