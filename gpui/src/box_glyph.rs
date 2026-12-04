//! 박스 그리기(U+2500~257F)와 블록(U+2580~259F) 문자를 글꼴 대신 사각형으로 직접 그린다.
//! 기존 앱의 xterm.js가 같은 방식으로 그려서 칸마다 빈틈 없이 이어진다. 글꼴 글리프는 칸 크기와 어긋나 갈라져 보인다.
//! 좌표는 모두 화면 점(device pixel) 정수이고, 칸 경계는 이웃 칸과 같은 값으로 맞춘다.

/// (왼쪽, 위, 오른쪽, 아래) 화면 점 사각형
pub type Rect = (i32, i32, i32, i32);

/// 칸 하나의 그림: 사각형들과 글자색에 곱할 투명도 (음영 문자만 1보다 작다)
pub struct Drawing {
    pub rects: Vec<Rect>,
    pub alpha: f32,
}

/// (왼, 오른, 위, 아래) 선 굵기. 0 없음, 1 가는 선, 2 굵은 선, 3 이중선.
fn arms(ch: char) -> Option<(u8, u8, u8, u8)> {
    const T: [(u8, u8, u8, u8); 0x80] = box_table();
    let c = ch as u32;
    if !(0x2500..0x2580).contains(&c) {
        return None;
    }
    let a = T[(c - 0x2500) as usize];
    if a == (9, 9, 9, 9) { None } else { Some(a) }
}

const fn box_table() -> [(u8, u8, u8, u8); 0x80] {
    // 9는 직접 그리지 않는 문자(대각선)
    let mut t = [(9u8, 9u8, 9u8, 9u8); 0x80];
    let rows: [(u8, u8, u8, u8); 0x50] = [
        (1, 1, 0, 0), (2, 2, 0, 0), (0, 0, 1, 1), (0, 0, 2, 2), // 2500 ─ ━ │ ┃
        (1, 1, 0, 0), (2, 2, 0, 0), (0, 0, 1, 1), (0, 0, 2, 2), // 2504 점선은 실선으로
        (1, 1, 0, 0), (2, 2, 0, 0), (0, 0, 1, 1), (0, 0, 2, 2), // 2508
        (0, 1, 0, 1), (0, 2, 0, 1), (0, 1, 0, 2), (0, 2, 0, 2), // 250C ┌
        (1, 0, 0, 1), (2, 0, 0, 1), (1, 0, 0, 2), (2, 0, 0, 2), // 2510 ┐
        (0, 1, 1, 0), (0, 2, 1, 0), (0, 1, 2, 0), (0, 2, 2, 0), // 2514 └
        (1, 0, 1, 0), (2, 0, 1, 0), (1, 0, 2, 0), (2, 0, 2, 0), // 2518 ┘
        (0, 1, 1, 1), (0, 2, 1, 1), (0, 1, 2, 1), (0, 1, 1, 2), // 251C ├
        (0, 1, 2, 2), (0, 2, 2, 1), (0, 2, 1, 2), (0, 2, 2, 2), // 2520
        (1, 0, 1, 1), (2, 0, 1, 1), (1, 0, 2, 1), (1, 0, 1, 2), // 2524 ┤
        (1, 0, 2, 2), (2, 0, 2, 1), (2, 0, 1, 2), (2, 0, 2, 2), // 2528
        (1, 1, 0, 1), (2, 1, 0, 1), (1, 2, 0, 1), (2, 2, 0, 1), // 252C ┬
        (1, 1, 0, 2), (2, 1, 0, 2), (1, 2, 0, 2), (2, 2, 0, 2), // 2530
        (1, 1, 1, 0), (2, 1, 1, 0), (1, 2, 1, 0), (2, 2, 1, 0), // 2534 ┴
        (1, 1, 2, 0), (2, 1, 2, 0), (1, 2, 2, 0), (2, 2, 2, 0), // 2538
        (1, 1, 1, 1), (2, 1, 1, 1), (1, 2, 1, 1), (2, 2, 1, 1), // 253C ┼
        (1, 1, 2, 1), (1, 1, 1, 2), (1, 1, 2, 2), (2, 1, 2, 1), // 2540
        (1, 2, 2, 1), (2, 1, 1, 2), (1, 2, 1, 2), (2, 2, 2, 1), // 2544
        (2, 2, 1, 2), (2, 1, 2, 2), (1, 2, 2, 2), (2, 2, 2, 2), // 2548
        (1, 1, 0, 0), (2, 2, 0, 0), (0, 0, 1, 1), (0, 0, 2, 2), // 254C 점선
    ];
    let mut i = 0;
    while i < rows.len() {
        t[i] = rows[i];
        i += 1;
    }
    let dbl: [(u8, u8, u8, u8); 0x1D] = [
        (3, 3, 0, 0), (0, 0, 3, 3), // 2550 ═ ║
        (0, 3, 0, 1), (0, 1, 0, 3), (0, 3, 0, 3), // 2552 ╒ ╓ ╔
        (3, 0, 0, 1), (1, 0, 0, 3), (3, 0, 0, 3), // 2555 ╕ ╖ ╗
        (0, 3, 1, 0), (0, 1, 3, 0), (0, 3, 3, 0), // 2558 ╘ ╙ ╚
        (3, 0, 1, 0), (1, 0, 3, 0), (3, 0, 3, 0), // 255B ╛ ╜ ╝
        (0, 3, 1, 1), (0, 1, 3, 3), (0, 3, 3, 3), // 255E ╞ ╟ ╠
        (3, 0, 1, 1), (1, 0, 3, 3), (3, 0, 3, 3), // 2561 ╡ ╢ ╣
        (3, 3, 0, 1), (1, 1, 0, 3), (3, 3, 0, 3), // 2564 ╤ ╥ ╦
        (3, 3, 1, 0), (1, 1, 3, 0), (3, 3, 3, 0), // 2567 ╧ ╨ ╩
        (3, 3, 1, 1), (1, 1, 3, 3), (3, 3, 3, 3), // 256A ╪ ╫ ╬
    ];
    let mut j = 0;
    while j < dbl.len() {
        t[0x50 + j] = dbl[j];
        j += 1;
    }
    // 둥근 모서리는 직각 모서리로
    t[0x6D] = (0, 1, 0, 1);
    t[0x6E] = (1, 0, 0, 1);
    t[0x6F] = (1, 0, 1, 0);
    t[0x70] = (0, 1, 1, 0);
    // 반쪽 선
    t[0x74] = (1, 0, 0, 0);
    t[0x75] = (0, 0, 1, 0);
    t[0x76] = (0, 1, 0, 0);
    t[0x77] = (0, 0, 0, 1);
    t[0x78] = (2, 0, 0, 0);
    t[0x79] = (0, 0, 2, 0);
    t[0x7A] = (0, 2, 0, 0);
    t[0x7B] = (0, 0, 0, 2);
    t[0x7C] = (1, 2, 0, 0);
    t[0x7D] = (0, 0, 1, 2);
    t[0x7E] = (2, 1, 0, 0);
    t[0x7F] = (0, 0, 2, 1);
    t
}

/// 가운데 선을 `center` 둘레에 놓은 선들의 구간 [시작, 끝). 이중선은 가는 선 두 줄 사이에 가는 선 한 줄만큼 띄운다.
fn lines(weight: u8, center: i32, light: i32) -> Vec<(i32, i32)> {
    match weight {
        1 => vec![(center - light / 2, center - light / 2 + light)],
        2 => {
            let t = light * 3;
            vec![(center - t / 2, center - t / 2 + t)]
        }
        3 => {
            let s = center - (light * 3) / 2;
            vec![(s, s + light), (s + 2 * light, s + 3 * light)]
        }
        _ => vec![],
    }
}

/// 칸 [x0,x1)x[y0,y1) 안의 문자 `ch`를 그릴 사각형들. 직접 그리지 않는 문자는 None (글꼴로 그린다).
/// `light`는 가는 선의 두께(화면 점, 1 이상).
pub fn draw(ch: char, x0: i32, y0: i32, x1: i32, y1: i32, light: i32) -> Option<Drawing> {
    let c = ch as u32;
    if (0x2580..0x25A0).contains(&c) {
        return block(c, x0, y0, x1, y1);
    }
    let (l, r, u, d) = arms(ch)?;
    let light = light.max(1);
    let cx = x0 + (x1 - x0) / 2;
    let cy = y0 + (y1 - y0) / 2;
    let h_lines = |w: u8| lines(w, cy, light); // 가로선은 y 구간
    let v_lines = |w: u8| lines(w, cx, light); // 세로선은 x 구간
    let (lh, rh, uv, dv) = (h_lines(l), h_lines(r), v_lines(u), v_lines(d));
    let mut rects = Vec::new();

    let perp_v: Vec<(i32, i32)> = uv.iter().chain(dv.iter()).copied().collect();
    let perp_h: Vec<(i32, i32)> = lh.iter().chain(rh.iter()).copied().collect();
    // 가로 팔: 선의 위치(위/아래/가운데)에 따라 같은 쪽에 세로 팔이 있으면 그 선에 닿게, 없으면 모서리 끝까지 지나가게
    let same_h = |a: i32, b: i32| {
        let mid2 = a + b; // 중심의 2배
        if mid2 < 2 * cy { !uv.is_empty() } else if mid2 > 2 * cy { !dv.is_empty() } else { !uv.is_empty() || !dv.is_empty() }
    };
    let same_v = |a: i32, b: i32| {
        let mid2 = a + b;
        if mid2 < 2 * cx { !lh.is_empty() } else if mid2 > 2 * cx { !rh.is_empty() } else { !lh.is_empty() || !rh.is_empty() }
    };
    for &(a, b) in &lh {
        let end = if perp_v.is_empty() { cx } else if same_h(a, b) { perp_v.iter().map(|p| p.1).min().unwrap() } else { perp_v.iter().map(|p| p.1).max().unwrap() };
        rects.push((x0, a, end, b));
    }
    for &(a, b) in &rh {
        let start = if perp_v.is_empty() { cx } else if same_h(a, b) { perp_v.iter().map(|p| p.0).max().unwrap() } else { perp_v.iter().map(|p| p.0).min().unwrap() };
        rects.push((start, a, x1, b));
    }
    for &(a, b) in &uv {
        let end = if perp_h.is_empty() { cy } else if same_v(a, b) { perp_h.iter().map(|p| p.1).min().unwrap() } else { perp_h.iter().map(|p| p.1).max().unwrap() };
        rects.push((a, y0, b, end));
    }
    for &(a, b) in &dv {
        let start = if perp_h.is_empty() { cy } else if same_v(a, b) { perp_h.iter().map(|p| p.0).max().unwrap() } else { perp_h.iter().map(|p| p.0).min().unwrap() };
        rects.push((a, start, b, y1));
    }
    Some(Drawing { rects, alpha: 1.0 })
}

fn block(c: u32, x0: i32, y0: i32, x1: i32, y1: i32) -> Option<Drawing> {
    let (w, h) = (x1 - x0, y1 - y0);
    let xm = x0 + (w + 1) / 2;
    let ym = y0 + (h + 1) / 2;
    let frac = |n: i32, total: i32| (total * n + 4) / 8; // n/8 지점, 반올림
    let one = |r: Rect| Some(Drawing { rects: vec![r], alpha: 1.0 });
    match c {
        0x2580 => one((x0, y0, x1, ym)),                                  // ▀
        0x2581..=0x2587 => one((x0, y1 - frac((c - 0x2580) as i32, h), x1, y1)), // ▁~▇ 아래에서 n/8
        0x2588 => one((x0, y0, x1, y1)),                                  // █
        0x2589..=0x258F => one((x0, y0, x0 + frac((0x2590 - c) as i32, w), y1)), // ▉~▏ 왼쪽에서 (8-n)/8
        0x2590 => one((xm, y0, x1, y1)),                                  // ▐
        0x2591 => Some(Drawing { rects: vec![(x0, y0, x1, y1)], alpha: 0.25 }), // ░
        0x2592 => Some(Drawing { rects: vec![(x0, y0, x1, y1)], alpha: 0.5 }),  // ▒
        0x2593 => Some(Drawing { rects: vec![(x0, y0, x1, y1)], alpha: 0.75 }), // ▓
        0x2594 => one((x0, y0, x1, y0 + frac(1, h).max(1))),              // ▔
        0x2595 => one((x1 - frac(1, w).max(1), y0, x1, y1)),              // ▕
        0x2596..=0x259F => {
            // 사분면: 비트 1=왼위, 2=오른위, 4=왼아래, 8=오른아래
            let mask = match c {
                0x2596 => 4,
                0x2597 => 8,
                0x2598 => 1,
                0x2599 => 1 | 4 | 8,
                0x259A => 1 | 8,
                0x259B => 1 | 2 | 4,
                0x259C => 1 | 2 | 8,
                0x259D => 2,
                0x259E => 2 | 4,
                _ => 2 | 4 | 8, // 259F
            };
            let mut rects = Vec::new();
            if mask & 1 != 0 { rects.push((x0, y0, xm, ym)); }
            if mask & 2 != 0 { rects.push((xm, y0, x1, ym)); }
            if mask & 4 != 0 { rects.push((x0, ym, xm, y1)); }
            if mask & 8 != 0 { rects.push((xm, ym, x1, y1)); }
            Some(Drawing { rects, alpha: 1.0 })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(d: &Drawing) -> i32 {
        d.rects.iter().map(|r| (r.2 - r.0) * (r.3 - r.1)).sum()
    }

    #[test]
    fn 전체_블록은_칸을_다_채운다() {
        let d = draw('█', 10, 20, 20, 38, 1).unwrap();
        assert_eq!(d.rects, vec![(10, 20, 20, 38)]);
    }

    #[test]
    fn 아래_반_블록은_칸의_아래_절반() {
        let d = draw('▄', 0, 0, 10, 18, 1).unwrap();
        assert_eq!(d.rects, vec![(0, 9, 10, 18)]);
    }

    #[test]
    fn 이중선_세로는_두_줄이고_가는_선_두께만큼_떨어진다() {
        let d = draw('║', 0, 0, 10, 18, 1).unwrap();
        // 위 팔 두 줄 + 아래 팔 두 줄이 가운데(9)에서 이어진다
        assert_eq!(d.rects.len(), 4);
        let (a, b) = (d.rects[0], d.rects[1]);
        assert_eq!((a.1, a.3, b.1, b.3), (0, 9, 0, 9));
        assert_eq!(b.0 - a.2, 1);
        assert!(d.rects[2..].iter().all(|r| r.1 == 9 && r.3 == 18));
    }

    #[test]
    fn 이웃_칸의_가로선은_칸_경계에서_이어진다() {
        let a = draw('─', 0, 0, 10, 18, 1).unwrap();
        let b = draw('─', 10, 0, 20, 18, 1).unwrap();
        assert_eq!((a.rects[0].0, a.rects[0].2), (0, 5));
        assert_eq!((a.rects[1].0, a.rects[1].2), (5, 10));
        assert_eq!(a.rects[0].1, b.rects[0].1);
        assert_eq!(b.rects[0].0, 10);
    }

    #[test]
    fn 이중선_모서리는_바깥_선이_모서리까지_가고_안쪽_선은_안쪽에서_시작한다() {
        // ╔: 오른쪽 이중선과 아래쪽 이중선
        let d = draw('╔', 0, 0, 10, 18, 1).unwrap();
        // 가로 두 줄(오른쪽 팔)과 세로 두 줄(아래 팔) = 사각형 4개
        assert_eq!(d.rects.len(), 4);
        let outer_h = d.rects.iter().find(|r| r.2 == 10 && r.3 - r.1 == 1 && r.1 < 9).unwrap();
        let inner_h = d.rects.iter().find(|r| r.2 == 10 && r.3 - r.1 == 1 && r.1 >= 9).unwrap();
        assert!(outer_h.0 < inner_h.0);
    }

    #[test]
    fn 글꼴로_그릴_문자는_None() {
        assert!(draw('a', 0, 0, 10, 18, 1).is_none());
        assert!(draw('╱', 0, 0, 10, 18, 1).is_none());
    }

    #[test]
    fn 모든_박스_문자는_칸_안에서만_그린다() {
        for c in 0x2500u32..0x2580 {
            let Some(ch) = char::from_u32(c) else { continue };
            if let Some(d) = draw(ch, 0, 0, 10, 18, 1) {
                for r in &d.rects {
                    assert!(r.0 >= 0 && r.1 >= 0 && r.2 <= 10 && r.3 <= 18 && r.0 < r.2 && r.1 < r.3, "{ch} {r:?}");
                }
                assert!(area(&d) > 0);
            }
        }
    }
}
