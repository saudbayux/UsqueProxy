//! usque-proxyd：Usque WARP 无头 root 守护进程（WARP → 本地 SOCKS5）。

#[cfg(target_os = "android")]
fn main() {
    std::process::exit(usque_android::proxyd::cli_main());
}

#[cfg(not(target_os = "android"))]
fn main() {
    eprintln!("usque-proxyd 只面向 Android（aarch64-linux-android）目标编译。");
    std::process::exit(1);
}