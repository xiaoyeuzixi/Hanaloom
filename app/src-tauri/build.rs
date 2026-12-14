fn main() {
    // 图标内容更新时重新编译 Windows 图标资源。
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build();
}
