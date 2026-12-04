//! SSH 접속. 기존 앱(src-tauri/src/ssh.rs)에서 Tauri 의존을 걷어낸 것이다.
//! 화면과는 `UiMsg` 채널로만 주고받는다: 출력 바이트, 사용자에게 묻기(호스트 키·비밀번호), 종료.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use russh::ChannelMsg;
use russh::client::{self, Handle};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, decode_secret_key};
use serde::Deserialize;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

/// 접속 작업(비동기)이 화면에 보내는 메시지
pub enum UiMsg {
    /// 화면(터미널)에 그릴 바이트
    Output(Vec<u8>),
    /// 사용자에게 한 줄 입력을 받는다. 취소하면 None. secret이면 입력을 가린다.
    Ask { text: String, secret: bool, reply: oneshot::Sender<Option<String>> },
    /// 세션이 끝났다
    Closed,
    /// 인증과 셸 열기까지 끝나 접속이 성공했다
    Connected,
    /// 접속하지 못했다 (셸이 열리기 전의 실패)
    Failed(String),
    /// 처음 보는 서버이거나 지문이 달라졌다: 사용자에게 어떻게 할지 묻는다
    HostKey { host_id: String, algorithm: String, fingerprint: String, old: Option<String>, reply: oneshot::Sender<HostKeyAnswer> },
    /// 암호가 걸린 키 파일의 암호를 묻는다. 취소하면 None.
    KeyPass { name: String, reply: oneshot::Sender<Option<String>> },
}

/// 호스트 키 확인에 대한 사용자의 답
pub enum HostKeyAnswer {
    Cancel,
    /// 신뢰하고 지문을 저장한다 (달라진 경우엔 교체)
    Trust,
    /// 이번만 접속한다
    Once,
}

pub type Ui = std::sync::mpsc::Sender<UiMsg>;

/// 화면에 질문을 보내고 답을 기다린다.
pub async fn ask(ui: &Ui, text: String, secret: bool) -> Option<String> {
    let (tx, rx) = oneshot::channel();
    ui.send(UiMsg::Ask { text, secret, reply: tx }).ok()?;
    rx.await.ok().flatten()
}

/// 화면이 접속 작업에 보내는 입력
pub enum Input {
    Data(Vec<u8>),
    Resize(u16, u16),
    /// 이 접속 위에 SFTP 채널을 열어 달라는 요청
    Sftp(oneshot::Sender<Result<Arc<russh_sftp::client::SftpSession>, String>>),
}

async fn open_sftp(handle: &Handle<Client>) -> Result<Arc<russh_sftp::client::SftpSession>, String> {
    let channel = handle.channel_open_session().await.map_err(|e| e.to_string())?;
    channel.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
    Ok(Arc::new(russh_sftp::client::SftpSession::new(channel.into_stream()).await.map_err(|e| e.to_string())?))
}

/// 비동기 작업을 돌리는 공용 런타임 (GPUI 실행기와 별개)
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio 런타임"))
}

/// 서버가 열어 준 원격 포워딩(-R)의 서버 쪽 포트 → 이 PC에서 연결할 곳
type RemoteForwards = Arc<Mutex<HashMap<u32, (String, u16)>>>;

pub struct Client {
    ui: Ui,
    host: String,
    port: u16,
    remote_forwards: RemoteForwards,
}

impl client::Handler for Client {
    type Error = russh::Error;

    // 서버가 -R 포트로 들어온 연결을 넘겨 주면, 이 PC의 목적지에 연결해 양쪽을 이어 준다.
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = self.remote_forwards.lock().unwrap().get(&connected_port).cloned();
        let Some((host, port)) = target else {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        match tokio::net::TcpStream::connect((host.as_str(), port)).await {
            Ok(mut sock) => {
                reply.accept().await;
                let mut stream = channel.into_stream();
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                });
            }
            Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
        }
        Ok(())
    }

    // 지문을 저장된 값과 비교하고, 처음이거나 달라졌으면 화면에서 사용자에게 묻는다.
    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        use russh::keys::{HashAlg, PublicKeyOrCertificate as K};
        let (algorithm, fingerprint) = match key {
            K::PublicKey { key, .. } => (key.algorithm().to_string(), key.fingerprint(HashAlg::Sha256).to_string()),
            K::Certificate(c) => (c.algorithm().to_string(), c.public_key().fingerprint(HashAlg::Sha256).to_string()),
        };
        crate::hostkeys::verify(&self.ui, &self.host, self.port, algorithm, fingerprint)
            .await
            .map_err(|e| russh::Error::IO(std::io::Error::other(e)))
    }
}

#[derive(Clone, Default)]
pub struct SshParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<String>,
    /// 개인키 파일 경로 (비밀번호 대신 사용)
    pub key_path: Option<String>,
    pub passphrase: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub forwards: Vec<Forward>,
    /// 연결 유지 신호 간격(초). 0이면 보내지 않는다
    pub keepalive_secs: u64,
}

/// 포트 포워딩 한 건. remote=false는 -L(이 PC에서 열고 서버 쪽 목적지로), true는 -R(서버에서 열고 이 PC 쪽 목적지로).
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Forward {
    pub remote: bool,
    pub listen_port: u16,
    pub host: String,
    pub port: u16,
    /// -L만: true면 모든 주소(0.0.0.0)에서 접속을 받는다. 기본은 이 PC(127.0.0.1)에서만.
    #[serde(default)]
    pub all: bool,
}

/// -L: 127.0.0.1(all이면 0.0.0.0)에서 기다리다가 들어온 연결마다 서버를 거쳐 목적지로 이어 준다.
/// 포트가 이미 사용 중이면(같은 프로필을 여러 번 연 경우 등) 접속을 막지 않고 None으로 건너뛴다. 그 밖의 오류는 실패.
async fn start_local_forward(handle: Arc<Handle<Client>>, f: &Forward) -> Result<Option<tokio::task::JoinHandle<()>>, String> {
    let bind_addr = if f.all { "0.0.0.0" } else { "127.0.0.1" };
    let listener = match tokio::net::TcpListener::bind((bind_addr, f.listen_port)).await {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return Ok(None),
        Err(e) => return Err(format!("로컬 포트 {}을(를) 열 수 없습니다: {e}", f.listen_port)),
    };
    let (host, port) = (f.host.clone(), f.port);
    Ok(Some(tokio::spawn(async move {
        loop {
            let Ok((mut sock, peer)) = listener.accept().await else { break };
            let (handle, host) = (handle.clone(), host.clone());
            tokio::spawn(async move {
                let Ok(channel) = handle.channel_open_direct_tcpip(host, port as u32, peer.ip().to_string(), peer.port() as u32).await else { return };
                let mut stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
            });
        }
    })))
}

/// 접속하고 셸을 연 뒤, 세션이 끝날 때까지 입출력을 중계한다. 끝나면 `UiMsg::Closed`를 보낸다.
pub async fn run(params: SshParams, ui: Ui, mut rx: UnboundedReceiver<Input>) {
    let connected = std::sync::atomic::AtomicBool::new(false);
    if let Err(e) = run_inner(&params, &ui, &mut rx, &connected).await {
        if !connected.load(std::sync::atomic::Ordering::SeqCst) {
            // 셸이 열리기 전의 실패는 탭을 만들지 않고 알리기만 한다
            let _ = ui.send(UiMsg::Failed(e));
            return;
        }
        let _ = ui.send(UiMsg::Output(format!("\r\n\x1b[31m{e}\x1b[0m\r\n").into_bytes()));
    }
    let _ = ui.send(UiMsg::Closed);
}

async fn run_inner(params: &SshParams, ui: &Ui, rx: &mut UnboundedReceiver<Input>, connected: &std::sync::atomic::AtomicBool) -> Result<(), String> {
    let remote_forwards: RemoteForwards = Arc::new(Mutex::new(HashMap::new()));
    let handle = connect(ui, params, remote_forwards.clone()).await.map_err(|e| format!("{e:#}"))?;
    let handle = Arc::new(handle);

    // 포워딩을 먼저 연다. 하나라도 실패하면 접속 전체를 실패로 알린다 (이미 연 것은 아래 guard가 멈춘다).
    let mut guard = AbortOnDrop(Vec::new());
    let mut skipped_ports = Vec::new();
    for f in &params.forwards {
        if f.remote {
            handle
                .tcpip_forward("127.0.0.1", f.listen_port as u32)
                .await
                .map_err(|e| format!("서버가 원격 포트 {} 포워딩을 거절했습니다: {e}", f.listen_port))?;
            remote_forwards.lock().unwrap().insert(f.listen_port as u32, (f.host.clone(), f.port));
        } else {
            match start_local_forward(handle.clone(), f).await? {
                Some(t) => guard.0.push(t),
                None => skipped_ports.push(f.listen_port),
            }
        }
    }

    let mut channel = handle.channel_open_session().await.map_err(|e| e.to_string())?;
    channel
        .request_pty(true, "xterm-256color", params.cols as u32, params.rows as u32, 0, 0, &[])
        .await
        .map_err(|e| e.to_string())?;
    channel.request_shell(true).await.map_err(|e| e.to_string())?;
    connected.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = ui.send(UiMsg::Connected);

    if !skipped_ports.is_empty() {
        let ports = skipped_ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
        let _ = ui.send(UiMsg::Output(format!("\x1b[33m[ToyTerm] 로컬 포트 {ports}이(가) 이미 사용 중이라 포워딩을 건너뛰었습니다.\x1b[0m\r\n").into_bytes()));
    }

    loop {
        tokio::select! {
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Data { data }) => { let _ = ui.send(UiMsg::Output(data.to_vec())); }
                Some(ChannelMsg::ExtendedData { data, .. }) => { let _ = ui.send(UiMsg::Output(data.to_vec())); }
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                _ => {}
            },
            input = rx.recv() => match input {
                Some(Input::Data(d)) => { if channel.data_bytes(d).await.is_err() { break; } }
                Some(Input::Resize(c, r)) => { let _ = channel.window_change(c as u32, r as u32, 0, 0).await; }
                Some(Input::Sftp(reply)) => {
                    let handle = handle.clone();
                    tokio::spawn(async move { let _ = reply.send(open_sftp(&handle).await); });
                }
                // 탭이 닫혀서 보내는 쪽이 사라졌다.
                None => { let _ = channel.close().await; break; }
            },
        }
    }
    Ok(())
}

/// 포워딩 태스크는 세션이 끝나면 함께 멈춘다.
struct AbortOnDrop(Vec<tokio::task::JoinHandle<()>>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        for t in &self.0 {
            t.abort();
        }
    }
}

/// `~`와 `~\` 로 시작하는 경로를 홈 디렉터리로 확장한다.
fn expand_home(p: &str) -> std::path::PathBuf {
    if p == "~" || p.starts_with("~/") || p.starts_with("~\\") {
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            return std::path::PathBuf::from(home).join(p[1..].trim_start_matches(['/', '\\']));
        }
    }
    std::path::PathBuf::from(p)
}

/// 개인키 파일을 읽고, 사용자가 원인을 알 수 있는 한글 오류로 바꿔 돌려준다.
pub fn load_key(path: &str, passphrase: Option<&str>) -> Result<PrivateKey, String> {
    let path = expand_home(path);
    let text = std::fs::read_to_string(&path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("키 파일을 찾을 수 없습니다: {}", path.display()),
        std::io::ErrorKind::InvalidData => "텍스트 형식의 개인키가 아닙니다 (PEM 또는 OpenSSH 형식이 필요합니다)".to_string(),
        _ => format!("키 파일을 읽을 수 없습니다 ({e}): {}", path.display()),
    })?;

    if text.starts_with("PuTTY-User-Key-File") {
        return Err("PuTTY .ppk 형식은 지원하지 않습니다. PuTTYgen의 'Conversions > Export OpenSSH key'로 변환하세요".into());
    }
    if !text.contains("PRIVATE KEY") {
        let t = text.trim_start();
        return Err(if t.starts_with("ssh-") || t.starts_with("ecdsa-") {
            "공개키(.pub) 파일입니다. 개인키 파일을 선택하세요".into()
        } else {
            "개인키 형식이 아닙니다 ('-----BEGIN ... PRIVATE KEY-----' 로 시작해야 합니다)".into()
        });
    }

    decode_secret_key(&text, passphrase).map_err(|e| match e {
        russh::keys::Error::KeyIsEncrypted => KEY_ENCRYPTED.to_string(),
        russh::keys::Error::UnsupportedKeyType { key_type_string, .. } => format!("지원하지 않는 키 종류입니다: {key_type_string}"),
        e if passphrase.is_some() => format!("키를 읽지 못했습니다. 키 암호가 틀렸거나 지원하지 않는 암호화 방식일 수 있습니다 ({e})"),
        e => format!("키를 읽지 못했습니다. 파일이 손상되었거나 지원하지 않는 형식입니다 ({e})"),
    })
}

/// 키 암호 입력을 취소하면 오류가 아니라 조용히 중단한다 (상태줄에 실패 문구를 띄우지 않는다)
pub const KEY_CANCELED: &str = "키 암호 입력을 취소했습니다";

const KEY_ENCRYPTED: &str = "키가 암호화되어 있습니다. 키 암호를 입력하세요";

async fn connect(ui: &Ui, p: &SshParams, remote_forwards: RemoteForwards) -> anyhow::Result<Handle<Client>> {
    // 키 파일 문제는 네트워크 접속 전에 먼저 알려준다. 암호화된 키인데 암호가 없으면 화면에서 묻는다.
    let key = match p.key_path.as_deref().filter(|s| !s.is_empty()) {
        Some(path) => {
            let mut passphrase = p.passphrase.clone().filter(|s| !s.is_empty());
            // 암호가 필요하거나 틀리면 취소할 때까지 다시 묻는다 (기존 앱과 같다)
            let key = loop {
                match load_key(path, passphrase.as_deref()) {
                    Err(e) if e == KEY_ENCRYPTED || e.contains("암호가 틀렸") => {
                        let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
                        let (tx, rx) = oneshot::channel();
                        ui.send(UiMsg::KeyPass { name, reply: tx }).map_err(|_| anyhow::anyhow!("접속을 취소했습니다"))?;
                        match rx.await.ok().flatten() {
                            // 빈 값이면 암호 없이 다시 시도해 다시 묻는다
                            Some(pass) => passphrase = Some(pass).filter(|s| !s.is_empty()),
                            None => anyhow::bail!(KEY_CANCELED),
                        }
                    }
                    other => break other,
                }
            };
            Some(key.map_err(anyhow::Error::msg)?)
        }
        None => None,
    };

    // 서버가 조용한 채로 간격이 지나면 확인 신호를 보낸다. 공유기·방화벽이 놀고 있는 연결을 끊는 것을 막고,
    // 3번 응답이 없으면 연결을 닫아서 탭이 먹통으로 남지 않고 '세션 종료됨'으로 바뀐다.
    let keepalive_interval = (p.keepalive_secs > 0).then(|| std::time::Duration::from_secs(p.keepalive_secs));
    let config = Arc::new(client::Config { keepalive_interval, keepalive_max: 3, ..Default::default() });
    let handler = Client { ui: ui.clone(), host: p.host.clone(), port: p.port, remote_forwards };
    let mut session = client::connect(config, (p.host.as_str(), p.port), handler).await.map_err(|e| match e {
        russh::Error::UnknownKey => anyhow::anyhow!("서버 지문을 신뢰하지 않아 접속을 취소했습니다"),
        e => anyhow::Error::from(e),
    })?;

    let ok = if let Some(key) = key {
        let hash = session.best_supported_rsa_hash().await?.flatten();
        session.authenticate_publickey(&p.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await?.success()
    } else {
        let password = match p.password.clone() {
            Some(pw) => pw,
            None => ask(ui, format!("{}@{} 비밀번호: ", p.user, p.host), true)
                .await
                .ok_or_else(|| anyhow::anyhow!("비밀번호를 입력하지 않아 접속을 취소했습니다"))?,
        };
        session.authenticate_password(&p.user, password).await?.success()
    };
    anyhow::ensure!(ok, "인증 실패 (사용자명/비밀번호/키 확인)");
    Ok(session)
}

pub type InputTx = UnboundedSender<Input>;

#[cfg(test)]
mod tests {
    use super::load_key;
    use std::path::PathBuf;
    use std::process::Command;

    /// ssh-keygen으로 실제 키 파일을 만든다. extra: ["-t","rsa","-m","PEM"] 같은 옵션
    fn keygen(name: &str, extra: &[&str], pass: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("toyterm-gpui-keytest");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("pub"));
        let st = Command::new("ssh-keygen").args(["-q", "-N", pass, "-f"]).arg(&path).args(extra).status().expect("ssh-keygen 실행 불가");
        assert!(st.success(), "ssh-keygen 실패: {name}");
        path
    }

    fn ok(p: &PathBuf, pass: Option<&str>) {
        load_key(p.to_str().unwrap(), pass).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    }

    #[test]
    fn openssh_ed25519() {
        ok(&keygen("ed", &["-t", "ed25519"], ""), None);
    }

    #[test]
    fn pem_rsa_pkcs1() {
        let p = keygen("rsa_pem", &["-t", "rsa", "-b", "2048", "-m", "PEM"], "");
        assert!(std::fs::read_to_string(&p).unwrap().contains("BEGIN RSA PRIVATE KEY"));
        ok(&p, None);
    }

    #[test]
    fn encrypted_openssh() {
        let p = keygen("ed_enc", &["-t", "ed25519"], "secret");
        ok(&p, Some("secret"));
        let none = load_key(p.to_str().unwrap(), None).unwrap_err();
        assert!(none.contains("암호"), "{none}");
        let wrong = load_key(p.to_str().unwrap(), Some("nope")).unwrap_err();
        assert!(wrong.contains("암호가 틀렸"), "{wrong}");
    }

    #[test]
    fn friendly_errors() {
        let p = keygen("for_pub", &["-t", "ed25519"], "");
        let pubf = p.with_extension("pub");
        assert!(load_key(pubf.to_str().unwrap(), None).unwrap_err().contains("공개키"));
        assert!(load_key("C:/no/such/key.pem", None).unwrap_err().contains("찾을 수 없습니다"));
        let ppk = std::env::temp_dir().join("toyterm-gpui-keytest").join("x.ppk");
        std::fs::write(&ppk, "PuTTY-User-Key-File-3: ssh-rsa\n").unwrap();
        assert!(load_key(ppk.to_str().unwrap(), None).unwrap_err().contains("ppk"));
    }
}
