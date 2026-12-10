[한국어](README.md) | **English**

# ToyTerm

An SSH/local shell terminal for Windows. Open multiple servers in tabs and split panes, transfer files over SFTP, and ask an AI assistant when you need help. (Tauri + xterm.js + Rust)

## Download

**[Get the latest version (Releases)](https://github.com/hee0430/toy-terminal/releases/latest)**

| File | Description |
| --- | --- |
| `ToyTerm_<version>_x64-setup.exe` | Installer |
| `ToyTerm_<version>_x64_portable.exe` | Run directly, no installation |

**Windows**

* For Windows 10/11 (64-bit).
* The installed version checks for new versions at startup and asks whether to update. The portable executable has no auto-update, so download the new file yourself.
* The app is not code-signed, so Windows SmartScreen may show an "unknown publisher" warning. Click "More info → Run anyway".

![ToyTerm screenshot](docs/images/main.png)

## Features

**Connections and sessions**

* SSH and local shell tabs (PowerShell 7, Windows PowerShell, cmd, administrator mode)
* Session list organized in folders, with drag and drop
* This PC's `~/.ssh/config` is shown read-only in a "Local sessions" folder
* Password storage: encrypted with a master password (Argon2id + AES-256-GCM)
* Key file authentication; the key passphrase is asked only when needed
* Port forwarding (local/remote) and keepalive settings
* Reconnect dropped sessions

**Display**

* Split panes (up to 4, drag the borders to resize) and synchronized input
* Rename tabs, drag to reorder, blue dot when a background tab gets new output
* In-terminal search (Ctrl+F), scrollback line setting, font size with Ctrl+mouse wheel
* About 900 color schemes, dark/light mode, font choice (including JetBrains Mono, Cascadia Mono)
* Korean and English

**Files and assistant**

* SFTP panel: upload (drag from Explorer), download (drag to Explorer or the desktop), transfer queue (pause/resume), folder download, file editing
* AI assistant: connect an OpenAI-compatible server to ask questions and get command suggestions. On SSH tabs you can also enable command execution; only read-only commands run automatically and everything else asks for approval.
  * Your questions and terminal content are sent to the server you specify. You are asked for consent for each new server address.
  * The API key is stored in plain text in `settings.json`. It is meant for use with a server you operate yourself.

## Stored files

Files are saved in the same folder as the executable.

| File | Contents |
| --- | --- |
| `profiles.json` | Session list (contains no passwords) |
| `settings.json` | Settings |
| `known_hosts.json` | Fingerprints of servers you have connected to |
| `secrets.json` | Saved passwords encrypted with the master password |
| `logs/` | AI history and command execution audit log |

**Moving to another PC**: Open this folder with "Open data folder" in Settings > General, and copy `profiles.json`, `settings.json`, `secrets.json`, and `known_hosts.json` to the same location on the new PC. Saved passwords unlock with your existing master password. Sessions that use key file authentication also need the key file at the same path on the new PC, and `settings.json` contains the AI assistant API key in plain text, so be careful when passing it along.

The master password is not stored anywhere. If you forget it, the saved passwords cannot be recovered; you must delete everything in Settings > General and set a new one.

## Development

There are two apps, each in its own folder.

| Folder | App | Notes |
| --- | --- | --- |
| `gpui/` | New app (pure Rust, GPUI) | Windows. Releases from 1.1.0 |
| `tauri/` | Original app (Tauri + xterm.js) | The macOS build and the AI assistant live here |

**gpui** (requires Rust and the MSVC toolchain)

```powershell
cd gpui
cargo run --release                  # run
.\installer\publish.ps1 -Notes "..." # build, sign, and publish a GitHub release (asks for the signing key password first)
```

The gpui dependencies (including Zed's GPUI) are kept as source in `gpui/vendor/`, so the build works without access to GitHub or crates.io (`gpui/.cargo/config.toml` points to this folder). Do not edit files in `vendor/`: changing even one character makes the build fail.

To change dependencies (upgrading a library for a security fix, or adding one), run these in the `gpui` folder:

```powershell
cargo install cargo-vendor-filterer   # once
cargo update -p library-name         # upgrade one library (skip if you edited Cargo.toml)
Move-Item .cargo\config.toml ..\config.toml.bak   # move the vendor config aside while fetching
Remove-Item -Recurse -Force vendor
cargo vendor-filterer --platform=x86_64-pc-windows-msvc --exclude-crate-path='*#tests' --exclude-crate-path='*#benches' vendor
Move-Item ..\config.toml.bak .cargo\config.toml
```

`cargo-vendor-filterer` replaces crates that the Windows build does not use with empty stubs to cut the file count (the stub folders must exist for cargo to resolve). Do not exclude `examples`: some crates (winnow) include them in docs and the build fails. After the change, confirm `cargo build --release --offline` works and commit the `vendor/` changes together.

**tauri** (requires Node.js, Rust, the MSVC toolchain, and WebView2)

```bash
cd tauri
npm install
npm run tauri dev      # run in development mode
npm test               # frontend unit tests
npm run i18n:check     # check UI message keys
npm run release        # build the installer and portable executable into release/
```

Run Rust tests from the `tauri/src-tauri` folder with `cargo test --bin toyterm`. The key file reading tests require `ssh-keygen`.

## License

[MIT License](LICENSE). Anyone may freely use, modify, and distribute it, including for commercial purposes.

Licenses of the bundled open source libraries are in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). Notices for fonts, icons, and color schemes are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
