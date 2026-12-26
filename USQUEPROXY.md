# UsqueProxy —— NetProxy（sing-box root 模块）+ Usque（WARP MASQUE）

把两个上游合成一个可直接刷入的 root 模块：

- **模块外壳 / 管理器**： [NetProxy](https://github.com/NetProxy-Project/NetProxy) v9.2.0（包名 `com.fanjv.netproxy`，基于 sing-box 的 TUN 透明代理 + Kotlin 管理器 APK）
- **WARP 内核**： [usque-app](https://github.com/GeorgeXie2333/usque-app) v0.4.1（Rust MASQUE/WARP 实现）

上游 README 仍保留在根的 `README.md`（原样不动，方便以后同步上游）。

## 这个仓库相对上游改了什么

| 位置 | 改动 |
| --- | --- |
| `usque/crates/usque-android/src/proxyd.rs` | 新增 `usque-proxyd` 无头守护进程（注册 WARP 身份、启动引擎、本地 SOCKS5） |
| `usque/crates/usque-android/src/bin/usque-proxyd.rs` | 新 bin 入口 |
| `usque/crates/usque-android/src/lib.rs` | 新增 `RuntimeProtector` 抽象（Android VpnService 与无头共用）+ `pub mod proxyd` |
| `usque/crates/usque-android/src/android_runtime.rs` | 引擎保护器改为 `Arc<dyn RuntimeProtector>`；新增 `start_proxy_headless`（跳过 JNI 端点引脚刷新器） |
| `usque/crates/usque-android/Cargo.toml` | 声明 `[[bin]] usque-proxyd` |
| `src/packaging/android/service.sh` | 开机先起 `bin/usque-proxyd`，再起 `bin/netproxyd` |
| `src/packaging/android/uninstall.sh` | 卸载时先 `usque-proxyd stop` |
| `src/packaging/android/customize.sh` | `EXECUTABLE_FILES` / `validate_stage` / chmod / chcon 纳入 `bin/usque-proxyd` |
| `src/packaging/android/module.prop` | 改名 `UsqueProxy (NetProxy + Usque WARP)`，`updateJson` 指向本仓库 |
| `src/defaults/data/catalog/default/provider.json` | 默认本地分组新增 `Usque WARP` 节点（socks5 → `127.0.0.1:10808`） |
| `src/defaults/data/catalog/default/meta.json` | `node_count: 1`、`revision: 1`（否则空分组会被隐藏） |
| `.github/workflows/usqueproxy.yml` | 唯一的构建工作流：一条流水线产出模块 zip + 管理器 APK |
| `tools/sync-upstream.sh`、`.upstream.json` | 上游升级同步工具与当前基线 |
| `.github/workflows/upstream-sync-check.yml` | 每周检查上游新 tag，能自动合并就开 PR，冲突则开 Issue |

上游的 `.github/workflows/*` 已删除（否则 push 会触发上游自己的发布/验证流程并因缺少密钥或签名证书断言而失败）。

## 工作原理

```
开机 service.sh
  ├─ bin/usque-proxyd run           # 无头守护进程：WARP MASQUE → 本地 SOCKS5 127.0.0.1:10808
  │     ├─ 首次运行：调用 Usque consumer 注册接口拿 WARP 身份 → /data/adb/netproxy/usque/warp-secret.json (0600)
  │     ├─ Profile：/data/adb/netproxy/usque/profile.json（默认仅 socks5 前端，监听 127.0.0.1:10808）
  │     └─ 状态：/data/adb/netproxy/usque/status.json（引擎快照 + pid，每 0.5s 刷新）
  └─ bin/netproxyd                  # NetProxy 宿主：管理 sing-box、目录、API、管理器
        └─ bin/sing-box             # TUN 入站 → 出站选择器 Proxy / urltest Auto
               └─ 节点 "Usque WARP"  （provider.json：socks5 127.0.0.1:10808 → usque-proxyd → WARP）
```

- 管理器里「节点」列表会多出一个本地节点 **Usque WARP**；`Proxy` 选择器与 `Auto` 自动测速都通过 `use_all_providers` 自动纳入它。
- 想切到 WARP：管理器里把节点/选择器选到 `Usque WARP`（或让 `Auto` 测速选它）；想直连就选 `direct`。
- 手动查看状态：`su -c '/data/adb/modules/netproxy/bin/usque-proxyd status'`
- 手动重启守护进程：`su -c '/data/adb/modules/netproxy/bin/usque-proxyd stop'`，随后 `service.sh` 或重启设备会再次拉起（也可以 `run`）。

## 数据目录（升级、卸载均保留）

`/data/adb/netproxy/usque/`

| 文件 | 说明 |
| --- | --- |
| `warp-secret.json` | WARP 身份（等同 App 里 Keystore 托管的那份），权限 0600；删除后守护进程会自动重新注册 |
| `profile.json` | Usque `Profile` 的 serde JSON；首次运行自动生成。可改端口/传输等，改完重启守护进程生效 |
| `status.json` | 状态快照（`phase`、流量、出口 IP、pid 等） |
| `usque-proxyd.pid` | 进程号 |
| `cache/` | Geo 缓存/租约目录（与 App 的 geo_cache_dir 等价） |

## 编译（GitHub Actions）

工作流：`.github/workflows/usqueproxy.yml`（push main / PR / 手动 / tag `v*` 触发）

一条 job 依次产出：

1. `bin/usque-proxyd` —— Rust 1.97.1 + NDK r29 交叉编译 `aarch64-linux-android`（release）
2. `bin/sing-box` —— `.github/scripts/build-core.mjs android`（Go + NDK 30，官方脚本）
3. `bin/netproxyd` —— Go CGO + Android NDK（官方 `ci_verify.sh` 同款命令）
4. `NetProxy.apk` —— Gradle `:android:assembleRelease` + `:android-platform:assembleDex`，用仓库 Secrets 里的密钥签名
5. `NetProxy_v9.2.0_<提交数>_android_arm64.zip` —— 用官方 `package-module.sh` 打 XZ 模块包，再追加 `NetProxy.apk` 与 `bin/android-platform.dex`

产物在 Actions 运行页面的 Artifacts 里；推送 `v*` tag 时会自动发 GitHub Release 并附 `update.json`（模块自更新清单）。

### 仓库 Secrets（已配置）

| Secret | 说明 |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | 签名密钥库（PKCS12/JKS）的 base64 |
| `ANDROID_KEYSTORE_PASSWORD` | 密钥库密码 |
| `ANDROID_KEY_ALIAS` | 别名 |
| `ANDROID_KEY_PASSWORD` | 私钥密码 |

本地密钥库副本在本仓库同级的项目目录：`usqueproxy-signing.jks` 与 `usqueproxy-signing.password.txt`（**不要提交到仓库**）。换密钥需要同步更新这 4 个 Secrets。

## 上游升级怎么办

仓库里维护一条只放“上游原样源码”的 `upstream` 分支，`main` 分支 = `upstream` + 我们的改造。`.upstream.json` 记录当前基线（现在是 `NetProxy v9.2.0` / `usque-app v0.4.1`）。

手动同步：

```bash
bash tools/sync-upstream.sh
```

脚本会：

1. 用 `git ls-remote` 取两个上游的最新正式 tag（跳过 `-beta` 之类预发布）；
2. 把 `NetProxy@tag` 解到仓库根、`usque-app@tag` 解到 `usque/`，去掉上游 `.github/workflows`（保留我们的），更新 `.upstream.json`，提交到 `upstream` 分支；
3. 把 `upstream` 合并进当前分支。

如果上游改到了我们也改过的文件（`customize.sh` / `service.sh` / `uninstall.sh` / `module.prop` / `usque-android` 的那几个文件 / `provider.json` / `meta.json`），git 会报冲突——按注释里“我们的改动”一侧合并即可，通常只是把新增行补进去。

自动检查：`.github/workflows/upstream-sync-check.yml` 每周一跑一次（也可手动 `workflow_dispatch`）。有新版本且能干净合并 → 自动推 `upstream-sync/<日期>` 分支并开 PR；有冲突 → 自动开 Issue 提醒，等人工执行 `tools/sync-upstream.sh` 处理。

## 已知限制（v1）

- 模块包里**不含** `webroot/`（KernelSU WebUI 面板的 Wasm 产物）：它需要 Kotlin/Wasm + binaryen 的额外构建，体积大、耗时长；管理器 APK 才是主 UI。若需要，可以把上游 `.github/actions/build-web` 的步骤加进工作流再调用 `complete-module.sh`。
- `usque-proxyd` 随开机启动常驻；即使管理器里把核心停掉，它仍保持 WARP 会话（空闲时几乎无流量）。不想用 WARP 时在管理器里别选 `Usque WARP` 节点即可。
- 网络切换（Wi‑Fi ↔ 蜂窝）时 `usque-proxyd` 没有收到 Android `onNetworkChanged` 回调，由引擎自身的重连逻辑兜底；若遇到连不上，`usque-proxyd stop` 后重启即可。
- `module.prop` 的 `id` 仍是 `netproxy`，所以本模块会直接覆盖/升级官方 NetProxy 模块并共用 `/data/adb/netproxy` 数据目录（这是有意为之，方便保留原有配置）。