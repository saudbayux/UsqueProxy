# UsqueProxy —— NetProxy root 模块 + Usque 完整界面（终极版）

把两个上游合成一个可直接刷入的 root 模块 + 一个真正的 Usque 界面应用：

- **root 模块底座**：[NetProxy](https://github.com/NetProxy-Project/NetProxy) v9.2.0（模块 id 仍是 `netproxy`，`com.fanjv.netproxy`；`netproxyd` + sing-box TUN 透明代理）
- **界面与连接引擎**：[usque-app](https://github.com/GeorgeXie2333/usque-app) v0.4.1 的官方 Flutter 应用，**从本仓库源码构建**为 `UsqueProxy.apk`（包名 `com.usqueproxy.app`，可与官方 Usque 共存），账号、出口地区（默认 / 按国家 / 指定节点）、链式代理、Proton VPN / VPN Gate 辅助节点、订阅与更新检查等全部功能原样保留。

旧版 NetProxy 的 Kotlin 管理器界面**已不再打包**（模块 zip 里只有 `UsqueProxy.apk`，安装模块时自动 `pm install -r` 装上）。

## 两种用法（都走 Usque 界面）

**模式 A：Usque 自己当 VPN（最简单，推荐先用这个）**
刷入模块并重启 → 打开桌面上的 **UsqueProxy**（就是 Usque 的界面）→ 右上角切换账号、首页「出口」里选 WARP / 链式代理 / 国家 / 指定节点 → 首页点连接。Usque 自己的 VpnService 建隧道，全功能直接可用。此时不要启动 NetProxy 核心（模块默认 `auto_start=false`，开机不会起 TUN，不会冲突）。

**模式 B：NetProxy 的 sing-box TUN 分流 + Usque 做出口引擎**
1. 在 UsqueProxy 设置里把前端设为**仅 SOCKS5 代理**（关闭 TUN 隧道）并点连接 → Usque 引擎监听 `127.0.0.1:1080`；
2. 在 KernelSU / Magisk 里点本模块的「操作」按钮（`action.sh` → `netproxyd` 的模块操作）启动 NetProxy 核心；想开机自启可把 `/data/adb/netproxy/config/netproxy.json` 的 `auto_start` 改为 `true`；
3. 此时 sing-box 的 TUN 入站按规则分流，默认节点 **Usque WARP**（`src/defaults/data/catalog/default/provider.json`，socks5 → `127.0.0.1:1080`）把流量交给 Usque 引擎发出。

## 这个仓库相对上游改了什么

| 位置 | 改动 |
| --- | --- |
| `.github/workflows/usqueproxy.yml` | 唯一构建工作流：编译 Usque Flutter APK（钉定 Flutter 3.44.7 + Rust 1.97.1 + NDK 29.0.14206865 + cmake 3.22.1，仓库密钥签名，applicationId 覆盖为 `com.usqueproxy.app`）→ sing-box → netproxyd → platform dex → 打模块 zip（stored 追加 `UsqueProxy.apk` / `bin/android-platform.dex` / `module.prop`） |
| `usque/apps/usque_gui/android/app/src/main/AndroidManifest.xml` | 应用显示名 `Usque` → `UsqueProxy`（其余源码未动） |
| `src/packaging/android/customize.sh` | 内置并自动安装 `UsqueProxy.apk`（原 `NetProxy.apk` 逻辑），不再要求/安装旧管理器 |
| `src/packaging/android/service.sh` / `uninstall.sh` | 回到只起停 `netproxyd`（不再有 usque-proxyd 后台进程） |
| `src/defaults/data/catalog/default/provider.json` | 默认节点 `Usque WARP` → socks5 `127.0.0.1:1080`（Usque 默认 SOCKS5 端口） |
| `src/packaging/android/module.prop` | 名称/描述改为「NetProxy + Usque」，`updateJson` 指向本仓库 |
| `usque/` 其余代码 | 与上游 usque-app v0.4.1 逐字节一致（v1 的 `usque-proxyd` 无头守护进程及对 `usque-android` 的全部改动已还原删除，原生库 `libusque_android.so` 就是上游代码编出来的） |
| `tools/sync-upstream.sh`、`.upstream.json` | 上游同步工具与基线（NetProxy v9.2.0 / usque-app v0.4.1） |
| `.github/workflows/upstream-sync-check.yml` | 每周检查上游新 tag，能自动合并就开 PR，冲突则开 Issue |

上游的 `.github/workflows/*` 已删除（否则 push 会触发上游自己的发布/验证流程并因缺少密钥或签名断言而失败）。

## 工作原理（模式 B）

```
开机 service.sh → bin/netproxyd（NetProxy 宿主，auto_start=false 时核心不启 TUN）
打开 UsqueProxy（Usque 界面）：账号 / 出口 / 链式代理 / 辅助节点 → 连接（代理模式，仅 SOCKS5）
    → Usque 引擎（libusque_android.so）：WARP MASQUE 会话 → 本地 SOCKS5 127.0.0.1:1080
内核启动后：bin/sing-box TUN 入站 → 出站选择器 Proxy / urltest Auto
    └─ 节点 "Usque WARP"（socks5 127.0.0.1:1080 → Usque 引擎 → 出口国家/链式代理）
```

## 编译（GitHub Actions）

工作流 `.github/workflows/usqueproxy.yml`（push main / PR / 手动 / tag `v*` 触发），一条 job：

1. `UsqueProxy.apk` —— Flutter 3.44.7（commit `84fc5cbb…`）+ JDK 17 + Rust 1.97.1（Gradle 经 `pwsh tool/build_android_rust.ps1` 编 `libusque_android.so`）+ NDK 29.0.14206865 + cmake 3.22.1；`flutter build apk --release --target-platform android-arm64`，环境变量 `USQUE_ANDROID_KEYSTORE/STORE_PASSWORD/KEY_ALIAS/KEY_PASSWORD` 用仓库 Secrets 签名（`USQUE_ANDROID_ABI=arm64-v8a`、`USQUE_ANDROID_APPLICATION_ID=com.usqueproxy.app`）；构建后用 `aapt2`/`apksigner` 断言包名、标签、arm64、签名。
2. `bin/sing-box` —— `.github/scripts/build-core.mjs android`（Go + NDK 30）
3. `bin/netproxyd` —— Go CGO + Android NDK（官方 `ci_verify.sh` 同款命令）
4. `bin/android-platform.dex` —— Gradle `:android-platform:assembleDex`
5. `UsqueProxy_v9.2.0_<提交数>_android_arm64.zip` —— 7z XZ 主载荷 + stored 追加 `module.prop` / `UsqueProxy.apk` / `bin/android-platform.dex`
6. 产物：模块 zip + `UsqueProxy_0.4.1_<短sha>_arm64.apk`；推 `v*` tag 自动发 Release 并附 `update.json`

### 仓库 Secrets（已配置）

| Secret | 说明 |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | 签名密钥库（PKCS12/JKS）的 base64 |
| `ANDROID_KEYSTORE_PASSWORD` | 密钥库密码 |
| `ANDROID_KEY_ALIAS` | 别名 |
| `ANDROID_KEY_PASSWORD` | 私钥密码 |

本地密钥库副本在项目目录：`usqueproxy-signing.jks` 与 `usqueproxy-signing.password.txt`（**不要提交到仓库**）。换密钥需同步更新 4 个 Secrets。

## 上游升级怎么办

`upstream` 分支只放“上游原样源码”，`main` = `upstream` + 我们的改造；`.upstream.json` 记录基线。手动同步 `bash tools/sync-upstream.sh`（取最新正式 tag → 解到仓库根和 `usque/` → 去掉上游 workflows → 提交并合并）；每周由 `upstream-sync-check.yml` 自动检查，能合就开 PR，冲突开 Issue。

## 已知限制

- 模块包里不含 `webroot/`（KernelSU WebUI 面板）；UsqueProxy APK 是唯一界面。
- Usque 应用内的「检查更新」还指向上游 usque-app 的发布，更新装的是官方 Usque（`io.github.georgexie2333.usque`），不会替换本应用的 `com.usqueproxy.app`；要更新本模块/本应用请用 GitHub Release 或模块自更新。
- 模式 B 下 `netproxyd` 核心目前只能通过 KernelSU/Magisk 的模块操作按钮（`action.sh`）或 `auto_start=true` 启停，没有旧管理器里的图形开关。
- `module.prop` 的 `id` 仍是 `netproxy`，会覆盖/升级官方 NetProxy 模块并共用 `/data/adb/netproxy` 数据目录。