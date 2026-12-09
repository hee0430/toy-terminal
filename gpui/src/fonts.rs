//! 앱에 넣어 둔 글꼴 (SIL OFL 1.1, 라이선스는 assets/fonts). 시작할 때 한 번 등록한다.
//! 터미널 글꼴(JetBrains Mono, Cascadia Mono)은 어느 PC에서나 쓸 수 있고,
//! 아이콘 글꼴(Font Awesome)은 프로필 아이콘에 쓴다 (`icons.rs`).
//! D2Coding은 터미널 글꼴 목록에서 뺐고(`]`가 다르게 보임), 세로 탭 글자의 한글 윤곽선(`UI_FONT`)에만 쓴다.
use std::borrow::Cow;

use gpui::App;

/// 세로 탭 글자를 그릴 때 윤곽선을 읽는 글꼴 (한글과 영문이 모두 있다)
pub const UI_FONT: &[u8] = include_bytes!("../assets/fonts/d2coding-regular.ttf");

const FONTS: [&[u8]; 9] = [
    include_bytes!("../assets/fonts/d2coding-regular.ttf"),
    include_bytes!("../assets/fonts/d2coding-bold.ttf"),
    include_bytes!("../assets/fonts/jetbrains-mono-regular.ttf"),
    include_bytes!("../assets/fonts/jetbrains-mono-bold.ttf"),
    include_bytes!("../assets/fonts/cascadia-mono-regular.ttf"),
    include_bytes!("../assets/fonts/cascadia-mono-bold.ttf"),
    include_bytes!("../assets/fonts/fa-solid-900.ttf"),
    include_bytes!("../assets/fonts/fa-regular-400.ttf"),
    include_bytes!("../assets/fonts/fa-brands-400.ttf"),
];

pub fn register(cx: &mut App) {
    let _ = cx.text_system().add_fonts(FONTS.iter().map(|f| Cow::Borrowed(*f)).collect());
}
