//! 전송 큐: 받을 파일을 큐에 넣으면 연결마다 하나씩 차례로 받는다.
//! 일시정지하면 받는 중인 파일을 멈추고 받은 만큼 남겨 두었다가, 재개하면 남은 부분부터 이어 받는다.
//! 전체 삭제는 받는 중인 파일을 중단하고 큐를 비운다 (덜 받은 로컬 파일도 지운다).
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Notify;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    Running,
    /// 일시정지로 멈춘 항목. 재개하면 받은 만큼 뒤부터 이어 받는다.
    Paused,
    Done,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: u64,
    /// 화면에 보일 이름 (원격 파일 이름)
    pub name: String,
    pub remote: String,
    pub local: PathBuf,
    /// 0이면 아직 모른다 (받기 시작할 때 서버에 묻는다)
    pub size: u64,
    pub done: u64,
    pub state: State,
}

#[derive(Default)]
pub struct Shared {
    pub items: Vec<Item>,
    pub paused: bool,
    next_id: u64,
    /// 전체 삭제할 때마다 올라간다. 받는 중이던 작업이 자기가 지워진 항목인지 알아보는 데 쓴다.
    epoch: u64,
}

impl Shared {
    pub fn add(&mut self, files: Vec<(String, String, PathBuf)>) {
        for (name, remote, local) in files {
            self.next_id += 1;
            self.items.push(Item { id: self.next_id, name, remote, local, size: 0, done: 0, state: State::Waiting });
        }
    }

    /// 다음에 받을 항목을 받는 중으로 바꿔 돌려준다. 일시정지 중이면 없다.
    fn pick_next(&mut self) -> Option<Item> {
        if self.paused {
            return None;
        }
        let it = self.items.iter_mut().find(|i| matches!(i.state, State::Waiting | State::Paused))?;
        it.state = State::Running;
        Some(it.clone())
    }

    pub fn clear(&mut self) {
        self.items.clear();
        // 비운 뒤에는 일시정지도 풀어 둔다 (안 그러면 재개만 켜진 채 남고, 새로 넣은 항목이 시작되지 않는다)
        self.paused = false;
        self.epoch += 1;
    }

    /// 화면을 계속 갱신해야 하는가 (받는 중이거나, 일시정지가 아닌데 기다리는 항목이 있다)
    pub fn busy(&self) -> bool {
        self.items.iter().any(|i| i.state == State::Running) || (!self.paused && self.items.iter().any(|i| matches!(i.state, State::Waiting | State::Paused)))
    }

    fn item_mut(&mut self, id: u64) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }
}

pub struct Queue {
    shared: Arc<Mutex<Shared>>,
    wake: Arc<Notify>,
    closed: Arc<AtomicBool>,
}

impl Queue {
    pub fn new(sftp: Arc<SftpSession>) -> Self {
        let q = Self { shared: Arc::new(Mutex::new(Shared::default())), wake: Arc::new(Notify::new()), closed: Arc::new(AtomicBool::new(false)) };
        crate::ssh::runtime().spawn(worker(sftp, q.shared.clone(), q.wake.clone(), q.closed.clone()));
        q
    }

    pub fn add(&self, files: Vec<(String, String, PathBuf)>) {
        self.shared.lock().unwrap().add(files);
        self.wake.notify_one();
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.lock().unwrap().paused = paused;
        self.wake.notify_one();
    }

    pub fn clear(&self) {
        self.shared.lock().unwrap().clear();
        self.wake.notify_one();
    }

    /// (전체 항목 수, 끝나지 않은 항목 수, 일시정지 여부). 항목이 수천 개여도 복제하지 않는다.
    pub fn summary(&self) -> (usize, usize, bool) {
        let s = self.shared.lock().unwrap();
        let unfinished = s.items.iter().filter(|i| matches!(i.state, State::Waiting | State::Running | State::Paused)).count();
        (s.items.len(), unfinished, s.paused)
    }

    /// 화면에 보이는 범위의 항목만 복제한다
    pub fn range(&self, r: std::ops::Range<usize>) -> Vec<Item> {
        let s = self.shared.lock().unwrap();
        let end = r.end.min(s.items.len());
        s.items.get(r.start.min(end)..end).map(|v| v.to_vec()).unwrap_or_default()
    }

    pub fn busy(&self) -> bool {
        self.shared.lock().unwrap().busy()
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }
}

enum Outcome {
    Finished,
    Paused,
    /// 전체 삭제로 중단됨
    Cleared,
}

async fn worker(sftp: Arc<SftpSession>, shared: Arc<Mutex<Shared>>, wake: Arc<Notify>, closed: Arc<AtomicBool>) {
    loop {
        if closed.load(Ordering::Relaxed) {
            return;
        }
        let picked = {
            let mut s = shared.lock().unwrap();
            let epoch = s.epoch;
            s.pick_next().map(|it| (it, epoch))
        };
        let Some((item, epoch)) = picked else {
            wake.notified().await;
            continue;
        };
        let res = run_one(&sftp, &shared, &item, epoch).await;
        let cleared = {
            let mut s = shared.lock().unwrap();
            if s.epoch != epoch {
                true
            } else {
                if let Some(it) = s.item_mut(item.id) {
                    it.state = match res {
                        Ok(Outcome::Finished) => State::Done,
                        Ok(Outcome::Paused) => State::Paused,
                        Ok(Outcome::Cleared) => State::Waiting,
                        Err(e) => State::Failed(e),
                    };
                }
                false
            }
        };
        if cleared {
            // 받는 도중 전체 삭제됐다. 덜 받은 파일을 지운다.
            let _ = tokio::fs::remove_file(&item.local).await;
        }
    }
}

/// 항목 하나를 받는다. 이어 받을 때는 로컬에 남은 만큼 뒤부터 시작한다.
async fn run_one(sftp: &SftpSession, shared: &Mutex<Shared>, item: &Item, epoch: u64) -> Result<Outcome, String> {
    let remote = &item.remote;
    let local: &Path = &item.local;
    let mut src = sftp.open(remote.clone()).await.map_err(|e| format!("{remote}: {e}"))?;
    if item.size == 0 {
        if let Ok(m) = sftp.metadata(remote.clone()).await {
            if let Some(it) = shared.lock().unwrap().item_mut(item.id) {
                it.size = m.size.unwrap_or(0);
            }
        }
    }
    // 이어 받기: 로컬에 실제로 남은 길이를 기준으로 한다
    let mut done = if item.done > 0 { tokio::fs::metadata(local).await.map(|m| m.len()).unwrap_or(0) } else { 0 };
    if done > 0 {
        src.seek(SeekFrom::Start(done)).await.map_err(|e| format!("{remote}: {e}"))?;
    }
    let mut dst = if done > 0 {
        tokio::fs::OpenOptions::new().append(true).open(local).await
    } else {
        tokio::fs::File::create(local).await
    }
    .map_err(|e| format!("{}: {e}", local.display()))?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let stop = {
            let s = shared.lock().unwrap();
            if s.epoch != epoch {
                Some(Outcome::Cleared)
            } else if s.paused {
                Some(Outcome::Paused)
            } else {
                None
            }
        };
        if let Some(outcome) = stop {
            dst.flush().await.map_err(|e| e.to_string())?;
            return Ok(outcome);
        }
        let n = src.read(&mut buf).await.map_err(|e| format!("{remote}: {e}"))?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await.map_err(|e| format!("{}: {e}", local.display()))?;
        done += n as u64;
        if let Some(it) = shared.lock().unwrap().item_mut(item.id) {
            it.done = done;
        }
    }
    dst.flush().await.map_err(|e| e.to_string())?;
    Ok(Outcome::Finished)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(n: usize) -> Vec<(String, String, PathBuf)> {
        (0..n).map(|i| (format!("f{i}"), format!("/r/f{i}"), PathBuf::from(format!("f{i}")))).collect()
    }

    #[test]
    fn 들어온_순서대로_하나씩_받는다() {
        let mut s = Shared::default();
        s.add(files(2));
        let a = s.pick_next().unwrap();
        assert_eq!(a.name, "f0");
        assert_eq!(s.items[0].state, State::Running);
        // 받는 중인 항목은 다시 뽑히지 않고 다음 것이 나온다
        assert_eq!(s.pick_next().unwrap().name, "f1");
        assert!(s.pick_next().is_none());
    }

    #[test]
    fn 일시정지_중에는_새로_받지_않고_재개하면_멈춘_항목부터() {
        let mut s = Shared::default();
        s.add(files(2));
        s.paused = true;
        assert!(s.pick_next().is_none());
        assert!(!s.busy());
        s.items[0].state = State::Paused;
        s.paused = false;
        assert!(s.busy());
        assert_eq!(s.pick_next().unwrap().name, "f0");
    }

    #[test]
    fn 전체_삭제는_큐를_비우고_세대를_올린다() {
        let mut s = Shared::default();
        s.add(files(3));
        let epoch = s.epoch;
        s.paused = true;
        s.clear();
        assert!(s.items.is_empty());
        assert_eq!(s.epoch, epoch + 1);
        assert!(!s.paused);
        assert!(!s.busy());
    }
}
