//! 셸이 프롬프트마다 보내는 현재 폴더 알림(OSC 7, `ESC ] 7 ; file://호스트/경로 BEL`)을 출력에서 골라낸다.
//! 출력은 조각조각 오므로 끝나지 않은 알림은 다음 조각까지 들고 있는다.

const START: &[u8] = b"\x1b]7;";
/// 알림 하나의 최대 길이. 이보다 길면 알림이 아닌 것으로 보고 버린다.
const MAX: usize = 4096;

#[derive(Default)]
pub struct Osc7 {
    buf: Vec<u8>,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `file://호스트/경로`에서 경로만 꺼내 %XX를 풀어 준다 (잘못된 %는 그대로 둔다)
fn parse(data: &[u8]) -> Option<String> {
    let rest = data.strip_prefix(b"file://")?;
    let slash = rest.iter().position(|b| *b == b'/')?;
    let raw = &rest[slash..];
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if raw[i] == b'%' && i + 2 < raw.len() && hex(raw[i + 1]).is_some() && hex(raw[i + 2]).is_some() {
            out.push((hex(raw[i + 1]).unwrap() * 16 + hex(raw[i + 2]).unwrap()) as u8);
            i += 3;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// 출력에서 첫 위치 알림이 시작되는 자리 (없으면 None)
pub fn first_start(bytes: &[u8]) -> Option<usize> {
    find(bytes, START)
}

impl Osc7 {
    /// 새 출력 조각을 넣고, 이번에 완성된 경로들을 순서대로 돌려준다.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut found = Vec::new();
        loop {
            let Some(start) = find(&self.buf, START) else {
                // 시작 표시의 앞부분(ESC ] 7)이 조각 끝에 걸쳐 있을 수 있어 끝 3바이트만 남긴다
                let keep = self.buf.len().saturating_sub(START.len() - 1);
                self.buf.drain(..keep);
                break;
            };
            let body = start + START.len();
            let end = self.buf[body..].iter().position(|b| *b == 0x07).map(|p| (p, 1)).or_else(|| find(&self.buf[body..], b"\x1b\\").map(|p| (p, 2)));
            match end {
                Some((p, term)) => {
                    if let Some(path) = parse(&self.buf[body..body + p]) {
                        found.push(path);
                    }
                    self.buf.drain(..body + p + term);
                }
                None => {
                    self.buf.drain(..start);
                    if self.buf.len() > MAX {
                        self.buf.clear();
                    }
                    break;
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 첫_알림의_시작_자리를_찾는다() {
        assert_eq!(first_start(b"abc\r\n\x1b]7;file://h/p\x07$ "), Some(5));
        assert_eq!(first_start(b"no notice here"), None);
        assert_eq!(first_start(b"\x1b]7"), None, "시작 표시가 덜 왔으면 아직 없음");
    }

    #[test]
    fn 알림에서_경로를_꺼낸다() {
        let mut o = Osc7::default();
        assert_eq!(o.push(b"ls\r\n\x1b]7;file://host/home/me\x07$ "), vec!["/home/me"]);
    }

    #[test]
    fn 조각으로_나뉘어도_이어_붙인다() {
        let mut o = Osc7::default();
        assert!(o.push(b"abc\x1b]7;file://h").is_empty());
        assert!(o.push(b"ost/var/lo").is_empty());
        assert_eq!(o.push(b"g\x1b\\rest"), vec!["/var/log"]);
        // 시작 표시 자체가 조각 사이에 걸린 경우
        assert!(o.push(b"x\x1b]").is_empty());
        assert_eq!(o.push(b"7;file:///tmp\x07"), vec!["/tmp"]);
    }

    #[test]
    fn 퍼센트_인코딩을_푼다() {
        let mut o = Osc7::default();
        assert_eq!(o.push("\x1b]7;file://h/a%20b/%ED%95%9C\x07".as_bytes()), vec!["/a b/한"]);
        // 잘못된 %는 원문 그대로
        assert_eq!(o.push(b"\x1b]7;file://h/100%\x07"), vec!["/100%"]);
        assert_eq!(o.push(b"\x1b]7;file://h/a%zz\x07"), vec!["/a%zz"]);
    }

    #[test]
    fn 알림이_아닌_것과_여러_개() {
        let mut o = Osc7::default();
        assert!(o.push(b"\x1b]7;notfile\x07").is_empty());
        assert_eq!(o.push(b"\x1b]7;file://h/a\x07\x1b]7;file://h/b\x07"), vec!["/a", "/b"]);
    }
}
