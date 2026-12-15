//! 배포 파일에 실제로 들어가는 제3자 라이브러리의 라이선스 목록과 전문을 THIRD_PARTY_LICENSES.md로 만든다.
//! MIT/BSD/Apache 같은 라이선스는 코드를 넣어 배포할 때 저작권 문구와 라이선스 전문을 함께 주도록 요구한다.
//!
//! `gpui/`에서 `cargo metadata`로 Windows용 실행 파일에 링크되는(빌드·개발 전용 제외) 의존성만 모은다.
//! 라이선스 전문은 각 크레이트 폴더(`gpui/vendor/`) 맨 위의 LICENSE/COPYING/NOTICE 파일에서 읽는다.
//! 같은 전문은 한 번만 쓰고 그 전문을 쓰는 패키지를 나열한다.
//!
//!   cd tools/licenses && cargo run --release
//!
//! 의존성을 바꾸면 다시 만들어 THIRD_PARTY_LICENSES.md를 커밋한다.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

struct Pkg {
    name: String,
    version: String,
    license: String,
    repo: String,
    texts: Vec<String>,
}

/// 파일 이름이 license/licence/copying/notice/unlicense로 시작하고 바로 뒤가 끝이거나 `-` `.` `_`인가
fn is_license_file(name: &str) -> bool {
    let n = name.to_lowercase();
    ["license", "licence", "copying", "notice", "unlicense"].iter().any(|p| match n.strip_prefix(p) {
        Some(rest) => rest.is_empty() || rest.starts_with(['-', '.', '_']),
        None => false,
    })
}

/// 폴더 맨 위의 라이선스·고지 파일 내용 (이름순)
fn license_texts(dir: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir) else { return vec![] };
    let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok()).filter(|e| e.path().is_file() && is_license_file(&e.file_name().to_string_lossy())).map(|e| e.path()).collect();
    files.sort();
    files
        .iter()
        .filter_map(|p| fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n").trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn collect(root: &Path) -> Result<Vec<Pkg>, String> {
    let gpui = root.join("gpui");
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--locked", "--offline", "--filter-platform", "x86_64-pc-windows-msvc"])
        .current_dir(&gpui)
        .output()
        .map_err(|e| format!("cargo를 실행할 수 없습니다: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata 실패:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    let meta: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let by_id: HashMap<&str, &Value> = meta["packages"].as_array().ok_or("packages 없음")?.iter().filter_map(|p| p["id"].as_str().map(|id| (id, p))).collect();
    let nodes: HashMap<&str, &Value> = meta["resolve"]["nodes"].as_array().ok_or("resolve 없음")?.iter().filter_map(|n| n["id"].as_str().map(|id| (id, n))).collect();
    let root_id = meta["resolve"]["root"].as_str().ok_or("루트 패키지를 알 수 없습니다")?;

    // 루트에서 일반(링크되는) 의존성만 따라간다. dep_kinds의 kind가 null이면 일반 의존성이다.
    let mut seen: HashSet<&str> = HashSet::new();
    let mut stack = vec![root_id];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(id) else { continue };
        for d in node["deps"].as_array().into_iter().flatten() {
            let normal = d["dep_kinds"].as_array().into_iter().flatten().any(|k| k["kind"].is_null());
            if let (true, Some(pkg)) = (normal, d["pkg"].as_str()) {
                stack.push(pkg);
            }
        }
    }

    let mut pkgs = Vec::new();
    for id in seen {
        if id == root_id {
            continue;
        }
        let Some(p) = by_id.get(id) else { continue };
        let license = match (p["license"].as_str(), p["license_file"].as_str()) {
            (Some(l), _) if !l.is_empty() => l.to_string(),
            (_, Some(f)) => format!("(파일: {f})"),
            _ => "표기 없음".to_string(),
        };
        let dir = Path::new(p["manifest_path"].as_str().unwrap_or("")).parent().map(Path::to_path_buf).unwrap_or_default();
        pkgs.push(Pkg { name: s(p, "name"), version: s(p, "version"), license, repo: s(p, "repository"), texts: license_texts(&dir) });
    }
    pkgs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)).then_with(|| a.version.cmp(&b.version)));
    Ok(pkgs)
}

fn render(pkgs: &[Pkg]) -> String {
    // 전문 -> 그 전문을 쓰는 패키지들 (처음 나온 순서 유지)
    let mut order: Vec<&str> = Vec::new();
    let mut by_text: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut no_text: Vec<&Pkg> = Vec::new();
    for (i, p) in pkgs.iter().enumerate() {
        if p.texts.is_empty() {
            no_text.push(p);
        }
        for t in &p.texts {
            by_text.entry(t.as_str()).or_insert_with(|| {
                order.push(t.as_str());
                vec![]
            });
            by_text.get_mut(t.as_str()).unwrap().push(i);
        }
    }
    let mut lic_order: Vec<&str> = Vec::new();
    let mut lic_count: HashMap<&str, usize> = HashMap::new();
    for p in pkgs {
        if !lic_count.contains_key(p.license.as_str()) {
            lic_order.push(p.license.as_str());
        }
        *lic_count.entry(p.license.as_str()).or_insert(0) += 1;
    }
    lic_order.sort_by(|a, b| lic_count[b].cmp(&lic_count[a])); // 안정 정렬: 같은 개수는 처음 나온 순서

    let label = |p: &Pkg| format!("{} {}", p.name, p.version);
    let mut o: Vec<String> = Vec::new();
    o.push("# 제3자 라이선스 전문".into());
    o.push(String::new());
    o.push("이 파일은 `tools/licenses`(`cd tools/licenses && cargo run --release`)가 만든 것으로, 직접 고치지 않습니다.".into());
    o.push("ToyTerm 설치 파일과 실행 파일에 포함되는 라이브러리의 라이선스 목록과 전문입니다. 글꼴, Font Awesome, 색상 구성의 고지는 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)에 있습니다.".into());
    o.push(String::new());
    o.push(format!("총 {}개", pkgs.len()));
    o.push(String::new());
    o.push("## 라이선스 종류".into());
    o.push(String::new());
    for l in &lic_order {
        o.push(format!("- {}: {}개", l, lic_count[l]));
    }
    o.push(String::new());
    o.push("## 패키지 목록".into());
    o.push(String::new());
    o.push("| 이름 | 버전 | 라이선스 |".into());
    o.push("| --- | --- | --- |".into());
    for p in pkgs {
        o.push(format!("| {} | {} | {} |", p.name, p.version, p.license.replace('|', "\\|")));
    }
    if !no_text.is_empty() {
        o.push(String::new());
        o.push("## 라이선스 파일이 따로 없는 패키지".into());
        o.push(String::new());
        o.push("패키지 정보(Cargo.toml)의 라이선스 표기만 있는 경우입니다. 해당 라이선스의 표준 전문을 따릅니다.".into());
        o.push(String::new());
        for p in &no_text {
            let repo = if p.repo.is_empty() { String::new() } else { format!(" ({})", p.repo) };
            o.push(format!("- {}: {}{}", label(p), p.license, repo));
        }
    }
    // MPL-2.0은 실행 파일로 배포할 때 소스 코드를 받을 수 있는 곳을 알려 주도록 요구한다 (수정하지 않은 원본을 쓴다).
    let mpl: Vec<&Pkg> = pkgs.iter().filter(|p| p.license.contains("MPL")).collect();
    if !mpl.is_empty() {
        o.push(String::new());
        o.push("## MPL-2.0 패키지의 소스 코드".into());
        o.push(String::new());
        o.push("아래 패키지는 Mozilla Public License 2.0입니다. 수정하지 않은 원본 그대로 사용하며, 소스 코드는 다음 주소에서 받을 수 있습니다. 라이선스 전문: https://www.mozilla.org/MPL/2.0/".into());
        o.push(String::new());
        for p in mpl {
            let repo = if p.repo.is_empty() { String::new() } else { format!(" ({})", p.repo) };
            o.push(format!("- {}: https://crates.io/crates/{}/{}{}", label(p), p.name, p.version, repo));
        }
    }
    o.push(String::new());
    o.push("## 라이선스 전문".into());
    o.push(String::new());
    order.sort_by(|a, b| by_text[b].len().cmp(&by_text[a].len())); // 안정 정렬
    for (n, text) in order.iter().enumerate() {
        let users: Vec<&Pkg> = by_text[text].iter().map(|&i| &pkgs[i]).collect();
        let head = users.iter().take(8).map(|p| label(p)).collect::<Vec<_>>().join(", ");
        let more = if users.len() > 8 { format!(" 외 {}개", users.len() - 8) } else { String::new() };
        o.push(format!("### {}. {}{}", n + 1, head, more));
        o.push(String::new());
        if users.len() > 8 {
            o.push(format!("<details><summary>이 전문을 쓰는 패키지 {}개</summary>", users.len()));
            o.push(String::new());
            o.push(users.iter().map(|p| label(p)).collect::<Vec<_>>().join(", "));
            o.push(String::new());
            o.push("</details>".into());
            o.push(String::new());
        }
        o.push("```text".into());
        o.push((*text).to_string());
        o.push("```".into());
        o.push(String::new());
    }
    o.join("\n")
}

fn main() {
    // tools/licenses에서 실행하든 저장소 루트에서 실행하든 같은 결과가 되게, 이 크레이트 위치에서 저장소 루트를 찾는다.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let pkgs = match collect(&root) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let out = root.join("THIRD_PARTY_LICENSES.md");
    if let Err(e) = fs::write(&out, render(&pkgs)) {
        eprintln!("{}을(를) 쓸 수 없습니다: {e}", out.display());
        std::process::exit(1);
    }
    let no_text = pkgs.iter().filter(|p| p.texts.is_empty()).count();
    let distinct: HashSet<&String> = pkgs.iter().flat_map(|p| p.texts.iter()).collect();
    println!("패키지 {}개, 서로 다른 전문 {}개, 라이선스 파일 없음 {}개", pkgs.len(), distinct.len(), no_text);
    let mut count: Vec<(String, usize)> = Vec::new();
    for p in &pkgs {
        match count.iter_mut().find(|(l, _)| *l == p.license) {
            Some(c) => c.1 += 1,
            None => count.push((p.license.clone(), 1)),
        }
    }
    count.sort_by(|a, b| b.1.cmp(&a.1));
    println!("라이선스 종류:");
    for (l, c) in count {
        println!("  {c}\t{l}");
    }
}
