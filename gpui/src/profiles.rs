//! 프로필(접속 목록) 모델과 profiles.json 읽기·쓰기. 파일 형식은 기존 앱과 같다:
//! 최상위는 `{ "id": "root", "type": "folder", ... "children": [...] }`.
//! 모르는 필드는 `extra`에 그대로 보관해서, 기존 앱이 쓰는 항목(아이콘 등)이 저장할 때 사라지지 않게 한다.

use serde::{Deserialize, Serialize};

use crate::ssh::Forward;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Node {
    Profile(Profile),
    Folder(Folder),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub children: Vec<Node>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// "pwsh" | "powershell" | "cmd" | "wsl" | "shell" | "ssh"
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distro: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_key: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwards: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Profile {
    pub fn new(name: &str, kind: &str) -> Self {
        Profile { id: new_id(), name: name.into(), kind: kind.into(), ..Default::default() }
    }

    /// 아이콘. 모르는 형식의 값은 없는 것으로 보되, 저장할 때 지워지지 않게 원본은 `extra`에 그대로 둔다.
    pub fn icon(&self) -> Option<crate::icons::Icon> {
        self.extra.get("icon").and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    pub fn set_icon(&mut self, icon: Option<crate::icons::Icon>) {
        match icon.and_then(|i| serde_json::to_value(i).ok()) {
            Some(v) => self.extra.insert("icon".into(), v),
            None => self.extra.remove("icon"),
        };
    }

    pub fn is_ssh(&self) -> bool {
        self.kind == "ssh"
    }

    /// 키 파일로 인증하는가. 없으면 key_path 유무로 판단한다 (구버전 호환).
    pub fn uses_key(&self) -> bool {
        self.use_key.unwrap_or_else(|| self.key_path.as_deref().is_some_and(|k| !k.is_empty()))
    }

    /// 로컬 셸 종류에 맞는 (실행 파일, 인자)
    /// 로컬 셸의 실행 파일과 인자. WSL 배포판 이름은 글자·숫자·`. _ -`만 64자까지 허용한다 (기존과 같다).
    pub fn local_command(&self) -> Result<(String, Vec<String>), String> {
        Ok(match self.kind.as_str() {
            "pwsh" => ("pwsh.exe".into(), vec![]),
            "cmd" => ("cmd.exe".into(), vec![]),
            "wsl" => {
                let mut args = Vec::new();
                if let Some(d) = self.distro.as_deref().filter(|d| !d.is_empty()) {
                    let ok = !d.starts_with('-') && d.len() <= 64 && d.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
                    if !ok {
                        return Err("올바르지 않은 WSL 배포판 이름입니다".into());
                    }
                    args.extend(["-d".to_string(), d.to_string()]);
                }
                args.extend(["--cd".to_string(), "~".to_string()]);
                ("wsl.exe".into(), args)
            }
            "shell" => (std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()), vec!["-l".into()]),
            _ => ("powershell.exe".into(), vec![]),
        })
    }

    /// 저장된 포워딩 줄들을 읽는다. 잘못된 줄은 건너뛴다.
    pub fn parsed_forwards(&self) -> Vec<Forward> {
        self.forwards.iter().flatten().filter_map(|l| parse_forward(l)).collect()
    }
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}-{:x}", nanos, N.fetch_add(1, Ordering::Relaxed))
}

pub fn default_tree() -> Folder {
    let local = Folder {
        id: new_id(),
        name: "Local".into(),
        open: true,
        children: vec![
            Node::Profile(Profile::new("Windows PowerShell", "powershell")),
            Node::Profile(Profile::new("cmd", "cmd")),
        ],
    };
    Folder { id: "root".into(), name: String::new(), open: true, children: vec![Node::Folder(local)] }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DropPos {
    Before,
    After,
    Inside,
    /// 열린 폴더의 맨 앞
    First,
}

fn node_id(n: &Node) -> &str {
    match n {
        Node::Profile(p) => &p.id,
        Node::Folder(f) => &f.id,
    }
}

impl Folder {
    /// id로 찾는다 (자기 자신 포함하지 않음). 앱은 쓰지 않고 시험에서만 쓴다.
    #[cfg(test)]
    pub fn find_profile(&self, id: &str) -> Option<&Profile> {
        self.children.iter().find_map(|n| match n {
            Node::Profile(p) if p.id == id => Some(p),
            Node::Folder(f) => f.find_profile(id),
            _ => None,
        })
    }

    /// 받은 아이콘 파일을 쓰는 프로필 수 (파일 이름별)
    pub fn icon_usage(&self) -> std::collections::HashMap<String, usize> {
        let mut m = std::collections::HashMap::new();
        self.walk_profiles(&mut |p| {
            if let Some(crate::icons::Icon::File { file }) = p.icon() {
                *m.entry(file).or_insert(0) += 1;
            }
        });
        m
    }

    fn walk_profiles(&self, f: &mut impl FnMut(&Profile)) {
        for n in &self.children {
            match n {
                Node::Profile(p) => f(p),
                Node::Folder(c) => c.walk_profiles(f),
            }
        }
    }

    /// 이 파일을 아이콘으로 쓰던 프로필을 기본 아이콘으로 되돌린다. 바꾼 게 있으면 true
    pub fn release_icon(&mut self, file: &str) -> bool {
        let mut changed = false;
        for n in &mut self.children {
            match n {
                Node::Profile(p) if matches!(p.icon(), Some(crate::icons::Icon::File { file: f }) if f == file) => {
                    p.set_icon(None);
                    changed = true;
                }
                Node::Folder(c) => changed |= c.release_icon(file),
                _ => {}
            }
        }
        changed
    }

    pub fn find_folder_mut(&mut self, id: &str) -> Option<&mut Folder> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter_mut().find_map(|n| match n {
            Node::Folder(f) => f.find_folder_mut(id),
            _ => None,
        })
    }

    /// 프로필을 같은 id 자리에서 바꾼다. 없으면 false
    pub fn replace_profile(&mut self, p: &Profile) -> bool {
        for n in &mut self.children {
            match n {
                Node::Profile(q) if q.id == p.id => {
                    *q = p.clone();
                    return true;
                }
                Node::Folder(f) => {
                    if f.replace_profile(p) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// id의 항목(프로필 또는 폴더)을 지운다. 지웠으면 true
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.children.len();
        self.children.retain(|n| match n {
            Node::Profile(p) => p.id != id,
            Node::Folder(f) => f.id != id,
        });
        if self.children.len() != before {
            return true;
        }
        self.children.iter_mut().any(|n| match n {
            Node::Folder(f) => f.remove(id),
            _ => false,
        })
    }

    fn contains(&self, id: &str) -> bool {
        self.children.iter().any(|n| match n {
            Node::Profile(p) => p.id == id,
            Node::Folder(f) => f.id == id || f.contains(id),
        })
    }

    fn take(&mut self, id: &str) -> Option<Node> {
        if let Some(i) = self.children.iter().position(|n| node_id(n) == id) {
            return Some(self.children.remove(i));
        }
        self.children.iter_mut().find_map(|n| match n {
            Node::Folder(f) => f.take(id),
            _ => None,
        })
    }

    fn insert_rel(&mut self, target: &str, node: Node, pos: DropPos) -> Result<(), Node> {
        if let Some(i) = self.children.iter().position(|n| node_id(n) == target) {
            match (pos, &mut self.children[i]) {
                (DropPos::Inside, Node::Folder(f)) => {
                    f.open = true;
                    f.children.push(node);
                }
                (DropPos::First, Node::Folder(f)) => {
                    f.open = true;
                    f.children.insert(0, node);
                }
                (DropPos::After, _) => self.children.insert(i + 1, node),
                _ => self.children.insert(i, node),
            }
            return Ok(());
        }
        let mut node = node;
        for n in &mut self.children {
            if let Node::Folder(f) = n {
                match f.insert_rel(target, node, pos) {
                    Ok(()) => return Ok(()),
                    Err(back) => node = back,
                }
            }
        }
        Err(node)
    }

    /// `id` 항목을 `target`의 앞/뒤/안으로 옮긴다. 자기 자신이나 자기 하위 폴더 안으로는 옮기지 않는다.
    pub fn move_node(&mut self, id: &str, target: &str, pos: DropPos) -> bool {
        if id == target || id == "root" {
            return false;
        }
        // 폴더를 자기 하위로 옮길 수 없다
        if self.find_folder_mut(id).is_some_and(|f| f.contains(target)) {
            return false;
        }
        let Some(node) = self.take(id) else { return false };
        // 트리의 빈 곳: 루트 맨 끝
        if target == "root" {
            self.children.push(node);
            return true;
        }
        match self.insert_rel(target, node, pos) {
            Ok(()) => true,
            Err(node) => {
                // 대상이 없으면 맨 뒤에 되돌린다
                self.children.push(node);
                false
            }
        }
    }

    /// 화면에 그릴 순서대로 (깊이, 항목) 목록. 닫힌 폴더의 내용은 건너뛴다.
    pub fn visible_rows(&self) -> Vec<(usize, &Node)> {
        fn walk<'a>(f: &'a Folder, depth: usize, out: &mut Vec<(usize, &'a Node)>) {
            for n in &f.children {
                out.push((depth, n));
                if let Node::Folder(c) = n {
                    if c.open {
                        walk(c, depth + 1, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(self, 0, &mut out);
        out
    }
}

fn path() -> Result<std::path::PathBuf, String> {
    crate::paths::data_path("profiles.json")
}

/// 파일이 없으면 기본 트리. 깨진 파일은 오류로 돌려준다 (조용히 덮어쓰면 목록을 잃는다).
pub fn load() -> Result<Folder, String> {
    match std::fs::read_to_string(path()?) {
        Ok(s) => match serde_json::from_str::<Node>(&s) {
            Ok(Node::Folder(f)) => Ok(f),
            Ok(_) => Err("profiles.json의 최상위가 폴더가 아닙니다".into()),
            Err(e) => Err(format!("profiles.json 형식이 올바르지 않습니다: {e}")),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(default_tree()),
        Err(e) => Err(format!("profiles.json을 읽을 수 없습니다: {e}")),
    }
}

pub fn save(root: &Folder) -> Result<(), String> {
    let json = serde_json::to_string_pretty(&Node::Folder(root.clone())).map_err(|e| e.to_string())?;
    let p = path()?;
    let tmp = p.with_extension("json.tmp");
    let werr = |e: std::io::Error| format!("프로필을 저장할 수 없습니다 ({}): {e}", p.display());
    std::fs::write(&tmp, json).map_err(werr)?;
    std::fs::rename(&tmp, &p).map_err(werr)
}

// ---- 포트 포워딩 한 줄 문법 (ssh와 같다) ----
//   -L 8080:localhost:80           이 PC의 8080 → (서버에서 본) localhost:80, 이 PC에서만 접속 가능
//   -L 0.0.0.0:8080:localhost:80   같은 네트워크의 다른 PC도 접속 가능
//   -R 9000:localhost:3000         서버의 9000 → (이 PC에서 본) localhost:3000

fn valid_port(s: &str) -> Option<u16> {
    s.parse::<u16>().ok().filter(|p| *p >= 1)
}

/// 한 줄을 읽는다. 형식이 틀리면 None.
pub fn parse_forward(line: &str) -> Option<Forward> {
    let line = line.trim();
    let (flag, rest) = line.split_once(char::is_whitespace)?;
    let remote = match flag {
        "-L" => false,
        "-R" => true,
        _ => return None,
    };
    let parts: Vec<&str> = rest.trim().split(':').collect();
    let (bind, listen, host, port) = match parts.as_slice() {
        [l, h, p] => (None, *l, *h, *p),
        [b, l, h, p] => (Some(*b), *l, *h, *p),
        _ => return None,
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    // 0.0.0.0, *, 127.0.0.1, localhost 말고 특정 NIC 주소는 지원하지 않는다
    let all = match bind {
        None | Some("127.0.0.1") | Some("localhost") => false,
        Some("0.0.0.0") | Some("*") => true,
        Some(_) => return None,
    };
    Some(Forward { remote, listen_port: valid_port(listen)?, host: host.into(), port: valid_port(port)?, all: !remote && all })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Folder {
        let p = |id: &str| Node::Profile(Profile { id: id.into(), name: id.into(), ..Default::default() });
        let f = |id: &str, c: Vec<Node>| Node::Folder(Folder { id: id.into(), name: id.into(), open: true, children: c });
        Folder { id: "root".into(), name: String::new(), open: true, children: vec![f("A", vec![p("a1"), f("B", vec![p("b1")])]), p("x")] }
    }

    fn ids(f: &Folder) -> Vec<String> {
        f.visible_rows().iter().map(|(d, n)| format!("{}{}", d, node_id(n))).collect()
    }

    #[test]
    fn 이동은_앞_뒤_안으로_옮기고_자기_하위로는_막는다() {
        let mut t = tree();
        assert!(t.move_node("x", "a1", DropPos::Before));
        assert_eq!(ids(&t), ["0A", "1x", "1a1", "1B", "2b1"]);
        assert!(t.move_node("a1", "b1", DropPos::After));
        assert_eq!(ids(&t), ["0A", "1x", "1B", "2b1", "2a1"]);
        assert!(t.move_node("x", "B", DropPos::Inside));
        assert_eq!(ids(&t), ["0A", "1B", "2b1", "2a1", "2x"]);
        // 폴더를 자기 하위 폴더 안으로, 자기 자신 안으로
        assert!(!t.move_node("A", "B", DropPos::Inside));
        assert!(!t.move_node("A", "b1", DropPos::Before));
        assert!(!t.move_node("A", "A", DropPos::After));
        assert_eq!(ids(&t), ["0A", "1B", "2b1", "2a1", "2x"]);
    }

    #[test]
    fn 포워딩_줄을_읽는다() {
        let f = parse_forward("-L 8080:localhost:80").unwrap();
        assert_eq!(f, Forward { remote: false, listen_port: 8080, host: "localhost".into(), port: 80, all: false });
        let f = parse_forward("-L 0.0.0.0:8080:db:5432").unwrap();
        assert!(f.all && f.host == "db");
        let f = parse_forward("-R 9000:localhost:3000").unwrap();
        assert!(f.remote && f.listen_port == 9000);
    }

    #[test]
    fn 틀린_포워딩은_거절한다() {
        for bad in ["", "-X 1:a:2", "-L 8080", "-L 0:a:2", "-L 70000:a:2", "-L 10.0.0.5:8080:a:2", "-L 8080::80", "8080:a:80"] {
            assert!(parse_forward(bad).is_none(), "{bad:?}");
        }
    }

    const SAMPLE: &str = r#"{
      "id": "root", "type": "folder", "name": "", "open": true,
      "children": [
        { "id": "f1", "type": "folder", "name": "서버", "open": false, "children": [
          { "id": "p1", "type": "profile", "name": "웹", "kind": "ssh", "host": "a.example", "port": 2222, "user": "me",
            "key_path": "~/.ssh/id", "forwards": ["-L 8080:localhost:80"], "icon": { "type": "emoji", "value": "🔐" } }
        ] },
        { "id": "p2", "type": "profile", "name": "cmd", "kind": "cmd" }
      ]
    }"#;

    #[test]
    fn 기존_앱이_저장한_파일을_읽고_모르는_필드를_보존한다() {
        let Node::Folder(root) = serde_json::from_str::<Node>(SAMPLE).unwrap() else { panic!() };
        let p = root.find_profile("p1").unwrap();
        assert_eq!(p.host.as_deref(), Some("a.example"));
        assert_eq!(p.port, Some(2222));
        assert!(p.uses_key());
        assert_eq!(p.parsed_forwards().len(), 1);
        // 아이콘은 모르는 필드지만 그대로 남는다
        let out = serde_json::to_string(&Node::Folder(root.clone())).unwrap();
        assert!(out.contains("emoji"), "{out}");
        assert_eq!(serde_json::from_str::<Node>(&out).unwrap(), Node::Folder(root));
    }

    #[test]
    fn 인증_방식은_use_key가_우선이고_없으면_키_경로로_판단한다() {
        let mut p = Profile::new("x", "ssh");
        assert!(!p.uses_key());
        p.key_path = Some("k".into());
        assert!(p.uses_key());
        p.use_key = Some(false);
        assert!(!p.uses_key());
    }

    #[test]
    fn 아이콘은_기존_앱_형식으로_읽고_쓰고_모르는_형식은_없는_것으로_본다() {
        use crate::icons::Icon;
        let mut p = Profile::new("x", "ssh");
        assert_eq!(p.icon(), None);
        p.set_icon(Some(Icon::Fa { name: "fas fa-desktop".into() }));
        assert_eq!(serde_json::to_value(&p).unwrap()["icon"], serde_json::json!({"type": "fa", "name": "fas fa-desktop"}));
        p.set_icon(Some(Icon::File { file: "a.png".into() }));
        assert_eq!(serde_json::to_value(&p).unwrap()["icon"], serde_json::json!({"type": "file", "file": "a.png"}));
        p.extra.insert("icon".into(), serde_json::json!({"type": "emoji"}));
        assert_eq!(p.icon(), None);
        p.set_icon(None);
        assert!(!p.extra.contains_key("icon"));
    }

    #[test]
    fn 트리_편집() {
        let Node::Folder(mut root) = serde_json::from_str::<Node>(SAMPLE).unwrap() else { panic!() };
        // 닫힌 폴더의 내용은 보이지 않는다
        assert_eq!(root.visible_rows().len(), 2);
        root.find_folder_mut("f1").unwrap().open = true;
        assert_eq!(root.visible_rows().len(), 3);
        let mut p = root.find_profile("p1").unwrap().clone();
        p.name = "바뀜".into();
        assert!(root.replace_profile(&p));
        assert_eq!(root.find_profile("p1").unwrap().name, "바뀜");
        assert!(root.remove("p1"));
        assert!(root.find_profile("p1").is_none());
        assert!(!root.remove("없음"));
    }

    #[test]
    fn 로컬_셸_명령() {
        assert_eq!(Profile::new("a", "cmd").local_command().unwrap().0, "cmd.exe");
        let mut w = Profile::new("w", "wsl");
        w.distro = Some("Ubuntu".into());
        assert_eq!(w.local_command().unwrap().1, ["-d", "Ubuntu", "--cd", "~"]);
        for bad in ["a b", "a;b", "-d", "a/b", &"a".repeat(65)] {
            w.distro = Some(bad.to_string());
            assert!(w.local_command().is_err(), "{bad:?}");
        }
    }

    /// 실제 데이터 폴더(TOYTERM_REAL_DATA)가 주어졌을 때만: 기존 앱이 저장한 파일을 읽을 수 있는지 확인한다.
    #[test]
    fn 실제_profiles_파일을_읽는다() {
        let Some(dir) = std::env::var_os("TOYTERM_REAL_DATA") else { return };
        // SAFETY: 이 테스트 파일에서 환경변수를 바꾸는 테스트는 이것뿐이다
        unsafe { std::env::set_var("TOYTERM_DATA", dir) };
        let r = crate::profiles::load().map(|r| r.children.len());
        assert!(r.is_ok(), "{r:?}");
        println!("profiles.json: {r:?}");
    }
}
