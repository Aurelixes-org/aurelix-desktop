fn main() {
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    if matches!(target.as_str(), "windows" | "linux") {
        tauri_build::build()
    }
}
