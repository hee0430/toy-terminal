//! 터미널 버퍼(스크롤백 + 화면)를 줄 단위로 읽는다. 검색과 텍스트 저장이 같이 쓴다.
//! 기존 앱(src/termExport.ts)의 규칙: 창 너비 때문에 꺾인 줄은 한 줄로 합치고, 끝의 빈 줄은 버린다.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

/// 화면 줄 하나
pub struct Row {
    /// 줄 번호. 0이 화면 맨 위, 스크롤백은 음수
    pub line: i32,
    /// (칸 번호, 글자). 넓은 글자의 뒤쪽 빈 칸은 뺀다.
    pub cells: Vec<(usize, char)>,
    /// 이 줄이 너비 때문에 다음 줄로 이어진다
    pub wrapped: bool,
}

/// 스크롤백부터 화면 맨 아래까지 모든 줄
pub fn rows<T: EventListener>(term: &Term<T>) -> Vec<Row> {
    let grid = term.grid();
    let cols = term.columns();
    let (top, bottom) = (grid.topmost_line().0, grid.bottommost_line().0);
    (top..=bottom)
        .map(|l| {
            let row = &grid[Line(l)];
            let cells = (0..cols).map(|c| (c, &row[Column(c)])).filter(|(_, cell)| !cell.flags.contains(Flags::WIDE_CHAR_SPACER)).map(|(c, cell)| (c, cell.c)).collect();
            let wrapped = cols > 0 && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
            Row { line: l, cells, wrapped }
        })
        .collect()
}

/// 버퍼 전체를 줄 목록으로. 줄 끝 공백은 지우고 꺾인 줄은 합치고, 끝의 빈 줄은 버린다.
pub fn lines<T: EventListener>(term: &Term<T>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut continuing = false;
    for row in rows(term) {
        let mut s: String = row.cells.iter().map(|c| c.1).collect();
        if !row.wrapped {
            s.truncate(s.trim_end().len());
        }
        if continuing {
            if let Some(last) = out.last_mut() {
                last.push_str(&s);
            }
        } else {
            out.push(s);
        }
        continuing = row.wrapped;
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

/// 줄 목록을 텍스트로. last가 숫자면 마지막 그 줄 수만(최소 1), None이면 전부.
pub fn join(lines: &[String], last: Option<usize>) -> String {
    let picked = match last {
        Some(n) => &lines[lines.len().saturating_sub(n.max(1))..],
        None => lines,
    };
    if picked.is_empty() { String::new() } else { picked.join("\n") + "\n" }
}

/// 파일 이름으로 못 쓰는 글자를 바꾼다
pub fn safe_file_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c }).collect();
    let t = t.trim();
    if t.is_empty() { "terminal".into() } else { t.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    struct Null;
    impl EventListener for Null {}

    struct D(usize, usize);
    impl Dimensions for D {
        fn total_lines(&self) -> usize {
            self.1
        }
        fn screen_lines(&self) -> usize {
            self.1
        }
        fn columns(&self) -> usize {
            self.0
        }
    }

    fn term_with(cols: usize, lines: usize, input: &str) -> Term<Null> {
        let mut term = Term::new(Config { scrolling_history: 100, ..Config::default() }, &D(cols, lines), Null);
        let mut p: Processor<StdSyncHandler> = Processor::new();
        p.advance(&mut term, input.as_bytes());
        term
    }

    #[test]
    fn 스크롤백과_화면을_모두_줄로_뽑고_끝_공백과_빈_줄은_버린다() {
        let term = term_with(20, 3, "one  \r\ntwo\r\nthree\r\nfour\r\n");
        assert_eq!(join(&lines(&term), None), "one\ntwo\nthree\nfour\n");
        // 마지막 N줄만
        assert_eq!(join(&lines(&term), Some(2)), "three\nfour\n");
        assert_eq!(join(&lines(&term), Some(0)), "four\n");
        assert_eq!(join(&lines(&term), Some(99)), "one\ntwo\nthree\nfour\n");
    }

    #[test]
    fn 너비에_꺾인_줄은_한_줄로_합친다() {
        let term = term_with(5, 4, "abcdefghij\r\nxyz\r\n");
        assert_eq!(join(&lines(&term), None), "abcdefghij\nxyz\n");
    }

    #[test]
    fn 한글도_글자_단위로_뽑는다() {
        let term = term_with(20, 3, "가나다 오류\r\n");
        assert_eq!(join(&lines(&term), None), "가나다 오류\n");
    }

    #[test]
    fn 빈_터미널은_빈_문자열() {
        assert_eq!(join(&lines(&term_with(10, 3, "")), None), "");
    }

    #[test]
    fn 파일_이름에_못_쓰는_글자는_바꾼다() {
        assert_eq!(safe_file_name("a/b:c*d"), "a_b_c_d");
        assert_eq!(safe_file_name("  "), "terminal");
        assert_eq!(safe_file_name("서버 1"), "서버 1");
    }
}
