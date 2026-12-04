fn main() {
    // exe 아이콘: GPUI가 리소스 1번을 창·작업표시줄 아이콘으로 쓴다
    #[cfg(windows)]
    let _ = embed_resource::compile("icon.rc", embed_resource::NONE);
    println!("cargo:rerun-if-changed=icon.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
}
