//! 无头 root 守护进程 `usque-proxyd`：在没有 Java/JNI 的 root 环境里运行 Usque
//! 的 WARP MASQUE 引擎，只开本地 SOCKS5 代理前端，供 sing-box 的 TUN 透明代理
//! 把它当作普通出站使用。
//!
//! 数据目录默认 `/data/adb/netproxy/usque`，其中保存：
//! - `warp-secret.json`：WARP 身份（0600，等价于 App 里 Keystore 托管的那份）
//! - `profile.json`：Usque Profile（serde JSON，可按需手改后重启）
//! - `status.json`：守护进程与引擎状态快照，供 action.sh / 模块脚本读取
//! - `usque-proxyd.pid`：进程号

use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use usque_core::{DirectDnsMode, Profile, WarpIdentity};
use usque_transport::{SocketHandle, SocketProtector};

use crate::{StartMode, NativeSnapshot};

/// 是否已经收到 SIGTERM/SIGINT/SIGHUP。
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

/// 默认数据目录。
pub const DEFAULT_DATA_DIR: &str = "/data/adb/netproxy/usque";

/// 默认本地 SOCKS5 监听地址（sing-box 出站指向这里）。
pub const DEFAULT_SOCKS_PORT: u16 = 10808;

const SECRET_FILE: &str = "warp-secret.json";
const PROFILE_FILE: &str = "profile.json";
const STATUS_FILE: &str = "status.json";
const PID_FILE: &str = "usque-proxyd.pid";

/// 无头保护器：root 进程自己持有全部 socket，没有 VpnService，无需 protect。
/// 网络代际只有一个本地计数器，网络变化由模块脚本通过重启守护进程表达。
pub struct HeadlessProtector {
    generation: crate::NetworkGeneration,
}

impl HeadlessProtector {
    pub(crate) fn new() -> Self {
        Self {
            generation: crate::NetworkGeneration::new(0),
        }
    }
}

#[async_trait::async_trait]
impl SocketProtector for HeadlessProtector {
    fn protect(&self, _socket: SocketHandle) -> Result<(), String> {
        Ok(())
    }

    fn network_generation(&self) -> Option<u64> {
        Some(self.generation.get())
    }
}

impl crate::RuntimeProtector for HeadlessProtector {
    fn refresh_network_generation(&self) -> Result<u64, String> {
        Ok(self.generation.get())
    }

    fn requires_vpn_protection(&self) -> bool {
        false
    }

    fn publish_network_generation(&self, generation: u64) {
        let _ = self.generation.publish(generation);
    }

    fn refresh_recovery_network(&self) {}
}

#[derive(Debug, Default)]
struct Options {
    data_dir: Option<PathBuf>,
    locale: Option<String>,
    license: Option<String>,
    force: bool,
    block: bool,
}

impl Options {
    fn data_dir(&self) -> PathBuf {
        if let Some(dir) = &self.data_dir {
            return dir.clone();
        }
        if let Ok(dir) = std::env::var("USQUEPROXY_DATA_DIR")
            && !dir.trim().is_empty()
        {
            return PathBuf::from(dir);
        }
        PathBuf::from(DEFAULT_DATA_DIR)
    }

    fn locale(&self) -> String {
        if let Some(locale) = &self.locale {
            return locale.clone();
        }
        if let Ok(locale) = std::env::var("USQUEPROXY_LOCALE")
            && !locale.trim().is_empty()
        {
            return locale;
        }
        "zh-CN".to_owned()
    }
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--data-dir" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--data-dir 缺少参数".to_owned())?;
                options.data_dir = Some(PathBuf::from(value));
            }
            "--locale" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--locale 缺少参数".to_owned())?;
                options.locale = Some(value.clone());
            }
            "--license" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--license 缺少参数".to_owned())?;
                options.license = Some(value.clone());
            }
            "--force" => options.force = true,
            "--block" => options.block = true,
            other if other.starts_with("--data-dir=") => {
                options.data_dir = Some(PathBuf::from(&other["--data-dir=".len()..]));
            }
            other => return Err(format!("未知参数：{other}")),
        }
        index += 1;
    }
    Ok(options)
}

fn usage() -> &'static str {
    "usque-proxyd —— Usque WARP 无头守护进程（WARP → 本地 SOCKS5）\n\
     \n\
     用法：\n\
     \x20 usque-proxyd run [--data-dir DIR] [--locale zh-CN] [--block]\n\
     \x20     启动守护进程：注册/读取 WARP 身份，启动引擎并监听 127.0.0.1:10808。\n\
     \x20     默认以 continuous 模式常驻；--block 时首次启动等待连接结果。\n\
     \x20 usque-proxyd register [--data-dir DIR] [--locale zh-CN] [--license KEY] [--force]\n\
     \x20     仅注册一份新的 WARP 身份并保存到 warp-secret.json。\n\
     \x20 usque-proxyd status [--data-dir DIR]\n\
     \x20     打印 status.json 与进程状态。\n\
     \x20 usque-proxyd stop [--data-dir DIR]\n\
     \x20     向运行中的守护进程发送 SIGTERM。\n\
     \x20 usque-proxyd version\n\
     \n\
     环境变量：USQUEPROXY_DATA_DIR（数据目录）、USQUEPROXY_LOCALE（注册语言）。\n"
}

/// 二进制入口：返回进程退出码。
pub fn cli_main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("run").to_owned();
    if matches!(command.as_str(), "-h" | "--help" | "help") {
        print!("{}", usage());
        return 0;
    }
    if matches!(command.as_str(), "-V" | "--version" | "version") {
        println!("usque-proxyd {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let rest = if args.is_empty() || args[0].starts_with('-') {
        args.as_slice()
    } else {
        &args[1..]
    };
    let options = match parse_options(rest) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("usque-proxyd: {message}");
            return 2;
        }
    };
    match command.as_str() {
        "run" => cmd_run(&options),
        "register" => cmd_register(&options),
        "status" => cmd_status(&options),
        "stop" => cmd_stop(&options),
        other => {
            eprintln!("usque-proxyd: 未知子命令 {other}\n");
            print!("{}", usage());
            2
        }
    }
}

// ---------------------------------------------------------------- 身份与配置

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("无法创建目录 {}：{error}", dir.display()))?;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    Ok(())
}

fn write_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, content)
        .map_err(|error| format!("无法写入 {}：{error}", temporary.display()))?;
    let _ = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600));
    fs::rename(&temporary, path).map_err(|error| format!("无法替换 {}：{error}", path.display()))?;
    Ok(())
}

fn secret_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SECRET_FILE)
}

fn profile_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PROFILE_FILE)
}

fn read_secret(data_dir: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(secret_path(data_dir)).ok()?;
    let trimmed = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|_| bytes.as_slice())
        .unwrap_or(&[]);
    if trimmed.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

/// 调用 Usque 自带的 consumer 注册接口拿一份新的 WARP 身份。
fn register_identity(options: &Options) -> Result<Vec<u8>, String> {
    let locale = options.locale();
    let secret = match &options.license {
        Some(license) if !license.trim().is_empty() => {
            crate::register_consumer_warp_with_license(&locale, license, false)?
        }
        _ => crate::register_consumer_warp(&locale, false)?,
    };
    Ok(secret.as_bytes().to_vec())
}

fn load_or_register_identity(data_dir: &Path, options: &Options) -> Result<WarpIdentity, String> {
    let path = secret_path(data_dir);
    if !options.force
        && let Some(bytes) = read_secret(data_dir)
    {
        match crate::warp_identity_from_secret(&bytes) {
            Ok(identity) => return Ok(identity),
            Err(error) => {
                eprintln!("usque-proxyd: 已有 {} 无法解析（{error}），将重新注册", path.display());
            }
        }
    }
    let fresh = register_identity(options)?;
    // 先验证一遍再落盘，避免写入半截或坏数据
    let identity = crate::warp_identity_from_secret(&fresh)?;
    write_private_file(&path, &fresh)?;
    eprintln!("usque-proxyd: 已注册新的 WARP 身份 → {}", path.display());
    Ok(identity)
}

fn default_profile() -> Result<Profile, String> {
    let mut profile = Profile::default();
    profile.name = "UsqueProxy".to_owned();
    profile.frontends.tunnel = false;
    profile.frontends.socks5 = true;
    profile.frontends.http = false;
    profile.proxy.socks5_listeners = vec![SocketAddr::from(([127, 0, 0, 1], DEFAULT_SOCKS_PORT))];
    profile.proxy.http_listeners = Vec::new();
    profile.canonicalize_mode();
    profile
        .validate()
        .map_err(|error| format!("默认 profile 校验失败：{error}"))?;
    Ok(profile)
}

fn load_or_create_profile(data_dir: &Path) -> Result<Profile, String> {
    let path = profile_path(data_dir);
    if path.exists() {
        let text =
            fs::read_to_string(&path).map_err(|error| format!("无法读取 {}：{error}", path.display()))?;
        let mut profile: Profile = serde_json::from_str(&text)
            .map_err(|error| format!("{} 不是合法的 Profile JSON：{error}", path.display()))?;
        profile.canonicalize_mode();
        profile.validate().map_err(|error| format!("profile.json 校验失败：{error}"))?;
        return Ok(profile);
    }
    let profile = default_profile()?;
    let text = serde_json::to_string_pretty(&profile)
        .map_err(|error| format!("无法序列化默认 profile：{error}"))?;
    write_private_file(&path, text.as_bytes())?;
    Ok(profile)
}

/// 与 App 内 `start_proxy_engine` 相同的准入检查，只是换成无头启动入口。
fn start_headless_engine(profile: Profile, identity: WarpIdentity, geo_cache_dir: PathBuf) -> i32 {
    if !crate::vpngate::cancel_refresh() {
        return crate::START_PLATFORM_FAILURE;
    }
    let Ok(_provider_lease) = usque_core::proton_vpn::lifecycle_lease(&geo_cache_dir) else {
        return crate::START_PLATFORM_FAILURE;
    };
    if !usque_transport::ENCRYPTED_DIRECT_DNS_ENABLED
        && (profile.direct_dns.mode != DirectDnsMode::PhysicalSystem
            || profile.warp_dns.is_encrypted())
    {
        return crate::START_INVALID_PROFILE;
    }
    #[cfg(target_os = "android")]
    {
        let mode = StartMode {
            continuous: true,
            recovering: false,
        };
        crate::android_runtime::start_proxy_headless(mode, profile, identity, geo_cache_dir)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (profile, identity, geo_cache_dir);
        crate::START_PLATFORM_FAILURE
    }
}

// ---------------------------------------------------------------- 状态文件

#[derive(Serialize)]
struct StatusDocument<'a> {
    daemon: DaemonInfo,
    snapshot: &'a NativeSnapshot,
}

#[derive(Serialize)]
struct DaemonInfo {
    pid: u32,
    running: bool,
    updated_at: u64,
    data_dir: String,
    socks_listener: String,
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn read_pid(data_dir: &Path) -> Option<u32> {
    fs::read_to_string(data_dir.join(PID_FILE))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
}

fn write_status_file(data_dir: &Path, snapshot: &NativeSnapshot) {
    let pid = read_pid(data_dir).unwrap_or_else(std::process::id);
    let document = StatusDocument {
        daemon: DaemonInfo {
            pid,
            running: pid_alive(pid),
            updated_at: now_epoch(),
            data_dir: data_dir.display().to_string(),
            socks_listener: format!("127.0.0.1:{DEFAULT_SOCKS_PORT}"),
        },
        snapshot,
    };
    if let Ok(text) = serde_json::to_string_pretty(&document) {
        let status_path = data_dir.join(STATUS_FILE);
        let temporary = status_path.with_extension("tmp");
        if fs::write(&temporary, text.as_bytes()).is_ok() {
            let _ = fs::rename(&temporary, &status_path);
        }
    }
}

/// 引擎线程还活着（或正在连接/重连）的 phase 集合。
fn phase_is_alive(phase: &str) -> bool {
    matches!(
        phase,
        "preparing" | "connectingH2" | "connectingH3" | "connected" | "degraded" | "reconnecting"
    )
}

fn sleep_interruptible(total: Duration) {
    let step = Duration::from_millis(200);
    let mut slept = Duration::ZERO;
    while slept < total && !STOP_REQUESTED.load(Ordering::SeqCst) {
        std::thread::sleep(step.min(total - slept));
        slept += step;
    }
}

extern "C" fn handle_stop_signal(_signal: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    // SAFETY: handler 只写一个 AtomicBool，是 async-signal-safe 的操作。
    unsafe {
        let handler = handle_stop_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGHUP, handler);
    }
}

// ---------------------------------------------------------------- 子命令

fn cmd_register(options: &Options) -> i32 {
    let data_dir = options.data_dir();
    if let Err(message) = ensure_private_dir(&data_dir) {
        eprintln!("usque-proxyd: {message}");
        return 1;
    }
    match load_or_register_identity(&data_dir, options) {
        Ok(identity) => {
            println!(
                "已保存 WARP 身份：{}（IPv4 {} / IPv6 {}）",
                secret_path(&data_dir).display(),
                identity.assigned_ipv4,
                identity.assigned_ipv6
            );
            0
        }
        Err(message) => {
            eprintln!("usque-proxyd: 注册失败：{message}");
            1
        }
    }
}

fn cmd_run(options: &Options) -> i32 {
    let data_dir = options.data_dir();
    if let Err(message) = ensure_private_dir(&data_dir) {
        eprintln!("usque-proxyd: {message}");
        return 1;
    }
    let geo_cache_dir = data_dir.join("cache");
    if let Err(message) = ensure_private_dir(&geo_cache_dir) {
        eprintln!("usque-proxyd: {message}");
        return 1;
    }
    crate::record_config_dir(&geo_cache_dir);

    let pid_path = data_dir.join(PID_FILE);
    if let Some(existing) = read_pid(&data_dir)
        && existing != std::process::id()
        && pid_alive(existing)
    {
        eprintln!("usque-proxyd: 已有守护进程在运行（pid {existing}）");
        return 1;
    }
    let _ = fs::write(&pid_path, format!("{}\n", std::process::id()));
    install_signal_handlers();

    // 首次启动前尽量把身份准备好；失败也不退出，交给主循环带退避重试。
    if read_secret(&data_dir).is_none()
        && let Err(message) = load_or_register_identity(&data_dir, options)
    {
        eprintln!("usque-proxyd: 暂时无法注册 WARP 身份：{message}（稍后重试）");
    }
    if let Err(message) = load_or_create_profile(&data_dir) {
        eprintln!("usque-proxyd: {message}");
        let _ = fs::remove_file(&pid_path);
        return 1;
    }

    eprintln!(
        "usque-proxyd: 启动，数据目录 {}，SOCKS5 127.0.0.1:{}",
        data_dir.display(),
        DEFAULT_SOCKS_PORT
    );

    let mut backoff = Duration::from_secs(2);
    let max_backoff = Duration::from_secs(60);
    let mut next_attempt = Instant::now();

    while !STOP_REQUESTED.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now >= next_attempt {
            let snapshot = crate::engine_snapshot();
            if !phase_is_alive(&snapshot.phase) {
                // 上一轮失败留下的 ENGINE 槽位可能还没回收。
                if snapshot.phase == "error" {
                    crate::stop_engine();
                    sleep_interruptible(Duration::from_millis(200));
                }
                if STOP_REQUESTED.load(Ordering::SeqCst) {
                    break;
                }
                match load_or_register_identity(&data_dir, &Options {
                    data_dir: Some(data_dir.clone()),
                    locale: options.locale.clone(),
                    license: options.license.clone(),
                    force: false,
                    block: false,
                })
                .and_then(|identity| {
                    let mut profile = load_or_create_profile(&data_dir)?;
                    let _ = crate::endpoint_subscriptions::hydrate_profile_in_dir(
                        &geo_cache_dir,
                        None,
                        &mut profile,
                    );
                    Ok((profile, identity))
                }) {
                    Ok((profile, identity)) => {
                        let code = start_headless_engine(profile, identity, geo_cache_dir.clone());
                        if code == crate::START_OK {
                            eprintln!("usque-proxyd: 引擎已启动");
                            backoff = Duration::from_secs(2);
                            next_attempt = Instant::now() + Duration::from_secs(1);
                        } else {
                            eprintln!("usque-proxyd: 引擎启动失败 code={code}，{backoff:?} 后重试");
                            next_attempt = Instant::now() + backoff;
                            backoff = (backoff * 2).min(max_backoff);
                        }
                    }
                    Err(message) => {
                        eprintln!("usque-proxyd: {message}；{backoff:?} 后重试");
                        next_attempt = Instant::now() + backoff;
                        backoff = (backoff * 2).min(max_backoff);
                    }
                }
            } else {
                next_attempt = Instant::now() + Duration::from_secs(1);
            }
        }
        let snapshot = crate::engine_snapshot();
        write_status_file(&data_dir, &snapshot);
        sleep_interruptible(Duration::from_millis(500));
    }

    eprintln!("usque-proxyd: 收到退出信号，停止引擎…");
    crate::stop_engine();
    let _ = fs::remove_file(&pid_path);
    let final_snapshot = crate::engine_snapshot();
    write_status_file(&data_dir, &final_snapshot);
    0
}

fn cmd_status(options: &Options) -> i32 {
    let data_dir = options.data_dir();
    let pid = read_pid(&data_dir);
    let alive = pid.is_some_and(pid_alive);
    println!(
        "usque-proxyd: {}（pid {}）",
        if alive { "运行中" } else { "未运行" },
        pid.map(|value| value.to_string())
            .unwrap_or_else(|| "-".to_owned())
    );
    let status_path = data_dir.join(STATUS_FILE);
    match fs::read_to_string(&status_path) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(_) => {
            println!("尚无 {}（守护进程可能还没跑起来）", status_path.display());
            if alive { 0 } else { 1 }
        }
    }
}

fn cmd_stop(options: &Options) -> i32 {
    let data_dir = options.data_dir();
    let Some(pid) = read_pid(&data_dir) else {
        println!("usque-proxyd: 没有找到 pid 文件，未运行");
        return 0;
    };
    if !pid_alive(pid) {
        println!("usque-proxyd: pid {pid} 已不存在");
        let _ = fs::remove_file(data_dir.join(PID_FILE));
        return 0;
    }
    // SAFETY: 向指定 pid 发送 SIGTERM，无内存安全影响。
    let result = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    if result != 0 {
        eprintln!("usque-proxyd: 无法向 pid {pid} 发送 SIGTERM");
        return 1;
    }
    for _ in 0..50 {
        if !pid_alive(pid) {
            println!("usque-proxyd: 已停止 pid {pid}");
            return 0;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("usque-proxyd: pid {pid} 10 秒内没有退出");
    1
}