# Oink Android 键鼠共享（实验性）

把 Mac 上的键鼠共享给同一局域网或 adb 连接的 Android 设备。Android 端现在是一个**原生 Oink 协议节点**（`android/node`），可以直接被 Oink 桌面端发现、加入设备组并接收键鼠输入；也可以继续使用旧版 NDJSON 宿主做调试。

Android 端支持两种执行方式，二者不能同时运行：

- **root 模式**：辅助进程 `oink-injector` 通过 `/dev/uinput` 提供键盘/触摸屏（需 su，测试机为 Android 9 userdebug）；指针由 App 内的 `MouseInjector` 通过 `InputManager.injectInputEvent` 以 `SOURCE_MOUSE` 绝对坐标注入，箭头由无障碍悬浮窗绘制，和拖尾共用同一坐标。
- **免 root 无障碍模式**：无障碍服务 + 无障碍悬浮光标 + `dispatchGesture` 手势 + 无界面 Oink 输入法（发送按键/文本），不需要 root，也不需要额外的悬浮窗权限。

> 测试机：`5M72542005905851`，rk3288，Android 9（userdebug，`su` 可用，SELinux Permissive，1280×800，armeabi-v7a）。

## 架构

```
Mac Oink.app ──QUIC/TLS 47470 + 发现 47471──▶ oink-android-node (Android)
                                                  │ 本机 127.0.0.1:47820 NDJSON
                                                  ├─▶ oink-injector（root uinput：键盘/触摸）
                                                  ├─▶ MouseInjector（root app_process：绝对鼠标事件）
                                                  ├─▶ 悬浮光标/拖尾/投影标线服务（127.0.0.1:47840/47841/47842）
                                                  └─▶ Oink 无障碍服务 + 输入法（免 root）
```

- **`android/node`**：原生 Oink 节点（Rust），复用 `oink-agent` 的 `Node`/`ConfigModule` 和 `oink-network` 的发现、配对、QUIC 链路；注册一个 Android 输入后端，把 Oink 的输入事件转发给本机 47820 辅助进程。同时在 `127.0.0.1:47830` 提供控制桥（供 App 内的配对界面使用）。
- **`android/injector`**：root 辅助进程（uinput），监听 47820；设备名 `oink-virtual-keyboard` / `oink-virtual-touch`。指针不再走 uinput 鼠标，避免 Android 的指针加速导致拖尾、箭头和实际点击分离。
- **`MouseInjector`**：运行在 App APK 内的 `app_process` 守护进程（监听 47821），把节点坐标转换成 `SOURCE_MOUSE` 的 hover/按键/滚轮事件；因为使用绝对坐标，系统不会再施加指针加速。
- **悬浮光标服务**：`OinkTrailOverlayService` 同时接收拖尾帧（47840）、软件箭头坐标（47841）和布局投影标线帧（47842），它们使用同一坐标系；布局页点击设备画面时，设备端会用红色标线显示屏幕尺寸与范围。
- **无障碍服务与 Oink 输入法**：免 root 方式的 47820 执行端，随 APK 安装。
- **`android/host`**：旧版 Mac NDJSON 宿主，仅用于调试/备用，不参与原生 Oink 节点链路。

`android/protocol.md` 记录的是 **节点/旧宿主 ↔ 47820 辅助进程** 的本机协议；Mac Oink.app 与 Android 节点之间走 Oink 原生协议。

## 已实现与实测

输入能力（节点转发，47820 辅助进程执行）：

- 相对/绝对指针移动、左/右/中/侧键、滚轮、键盘按键、音量键、系统动作（back/home/recents 等）。
- 触摸板/鼠标手势：`swipe` 上下/左右 → 最近任务/Home/返回；捏合缩放；`smart_magnify`；旋转（两端忽略）。
- root 模式只有一个软件箭头：`MouseInjector` 注入鼠标事件，悬浮窗在相同坐标绘制箭头，拖尾也按该坐标绘制；点击/滚轮落点与箭头一致。
- 无障碍模式仍使用无障碍软件光标与手势；该模式没有 root，无法运行 `MouseInjector`。

Mac 侧集成：

- **自动发现**：Oink 原生发现（mDNS + UDP beacon，端口 47471）。实测该网络会丢弃 Android 发出的广播/多播，因此节点额外支持**向同网段逐地址单播 beacon**（`NetworkConfig::unicast_beacons`，Android 节点默认开启）；Mac 能发现并直连 Android 节点（QUIC 47470）。
- **配对**：标准 Oink 配对流程；本次测试中 Mac 与 Android 节点成功加入同一设备组（组内同时有 Mac、Windows 和 Android，显示 3 台在线）。
- **控制**：Mac Oink.app 能聚焦 Android 并把鼠标移动、左键/右键/滚轮注入到设备。root 模式下由 `MouseInjector` 以绝对坐标发送 `SOURCE_MOUSE` 事件，系统光标不再参与定位。
- **未验证**：本次测试时 Mac 处于锁屏状态（macOS secure input），无法捕获本机键盘按键，因此原生节点的键盘/文本注入未做端到端实测；键盘路径复用已在旧 NDJSON 方案中验证过的 47820 辅助进程与输入法。解锁 Mac 后应按“键盘输入”一节验证。
- **多设备**：设备组由 Oink 管理；切换焦点可使用 Oink 的指针推边/快捷键（默认 `MovePointerNext` 为关闭，可在 Oink 设置中开启或给单设备配置 `MovePointerTo` 快捷键）。旧宿主的 F7/F8 不再适用于原生节点。本次也在 `192.168.21.218`（Android 9，无 root 执行方式）安装新 APK，Mac 的“附近设备”中已发现 `rk3288 Android`（地址 `192.168.21.218:47470`）；该设备尚未加入设备组。

已验证的免 root 能力（旧 NDJSON 宿主 + 本机 47820，节点转发后复用同一实现）：无障碍悬浮光标、点击/滑动、系统动作、Oink 输入法文本输入。

## 快速使用

### 1. 构建原生节点与 APK

需要 Android SDK（compileSdk 36、build-tools 36.1.0）、NDK 28、JDK 17+、Rust（含 `armv7-linux-androideabi` target）、Gradle 8.14，以及 Android SDK 的 cmake。

```bash
# 在仓库根目录
export ANDROID_HOME="$HOME/Library/Android/sdk"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
export ANDROID_NDK_ROOT="$ANDROID_NDK_HOME"
export CMAKE="$ANDROID_HOME/cmake/4.1.2/bin/cmake"
export PATH="$ANDROID_HOME/cmake/4.1.2/bin:$HOME/.cargo/bin:$PATH"
export CC_armv7_linux_androideabi="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/darwin-x86_64/bin/armv7a-linux-androideabi28-clang"
export CXX_armv7_linux_androideabi="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/darwin-x86_64/bin/armv7a-linux-androideabi28-clang++"
export AR_armv7_linux_androideabi="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/darwin-x86_64/bin/llvm-ar"
export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="$CC_armv7_linux_androideabi"

# 原生 Oink 节点（armv7）
cargo build -p oink-android-node --release --target armv7-linux-androideabi

# root 辅助进程（armv7）
cargo build --manifest-path android/injector/Cargo.toml --release --target armv7-linux-androideabi

# APK（syncNode / syncInjector 会把两个二进制同步进 assets）
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
export PATH="$JAVA_HOME/bin:$PATH"
GRADLE="$HOME/.gradle/wrapper/dists/gradle-8.14-all/4bmgcv63xdomst206aaeipacr/gradle-8.14/bin/gradle"
"$GRADLE" -p android assembleDebug
```

产物：`android/app/build/outputs/apk/debug/app-debug.apk`，包名 `com.oink.android`。

### 2. 安装并启动 Android 端

```bash
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
```

1. 打开 App，在令牌框设置至少 4 位令牌（原生节点控制令牌与 47820 辅助进程令牌共用它）。
2. 先启动一种执行方式：
   - **root**：点击 **启动 root 共享**，确认状态里注入进程运行（PID …）。
   - **免 root**：启用 **Oink 无障碍键鼠** 和 **Oink 键鼠输入法** 并选择为当前输入法；状态应显示无障碍服务已启用 / 当前输入法 Oink。
3. 再点击 **启动 Oink 原生节点**。状态显示“Oink 原生节点已启动”；日志在 App 的 `files/oink-node.log`。
4. 可选：点击 **配对新设备** 打开 App 内配对界面（`OinkPairingActivity`，通过 `127.0.0.1:47830` 控制桥工作）。

> 节点会自动寻找本机 47820 辅助进程；root 注入进程或无障碍服务需先运行。更换执行模式前先停止节点/辅助进程，避免端口冲突。

### 3. Mac 端

使用包含本仓库修正的 Oink 桌面端（见下一节“Mac 端修正”）。

1. 确保 Mac 和 Android 在同一 Wi-Fi/AP、同一网段（见网络排查）。
2. 打开 Oink；在“附近设备/发现”中应出现 Android 节点（名称形如 `rk3288 Android`）。
3. 发起配对，按界面提示完成配对码/接受；节点会加入设备组。也可以在 Android App 的“配对新设备”里发起。
4. 聚焦 Android：把 Mac 光标移到屏幕边缘（本次测试中移到最左侧推边即可切换），或在 Oink 设置里配置 `MovePointerTo` 快捷键。切到 Android 后移动鼠标、点击即可。
5. 切回 Mac：使用 Oink 的“把指针召回本机”动作（API `return_pointer_home`）或对应快捷键；`lock_focus_to` 用于锁定焦点，目标为本机时不会切换当前焦点。

### 4. 键盘输入

Oink 捕获 Mac 本机键盘事件后转发为按键；节点再交给 47820 辅助进程：

- root 模式：注入为虚拟键盘事件，任何获得输入焦点的应用都能接收。
- 免 root 模式：需要先在 Android 上点中一个输入框，再由 Oink 输入法发送按键/文本；密码框、部分应用/游戏可能不接受 IME 注入。

**注意**：macOS 锁屏、密码输入框、安全输入（secure input）会阻止 Oink 捕获本机键盘；这不是 Android 端问题。测试时需解锁 Mac 并关闭 secure input。

## Mac 端修正（重要）

本次调试中，Mac Oink.app 在配对后出现配对流程卡住、链路反复握手失败，日志为：

```
profile handoff deferred before group projection error=Profile join: pre-join catalog unavailable
```

原因：配对合并会产生待应用的 layout profile 投影；旧代码在源设备组的 profile catalog 缺失时直接报错并每 50ms 重试，导致配置握手一直无法完成。仓库已在 `crates/oink-agent/src/layout_profiles/join.rs` 增加回退：源 catalog 不存在时使用 `awaiting_catalog(...)`，允许待应用合并继续等待/完成。请用包含此修复的 Oink 构建；**不要直接替换已安装、已签名 Oink.app 内的二进制**（会破坏 Developer ID 签名和 TCC/通知权限），应重新构建/升级应用。

当时还对本机 `~/Library/Application Support/Oink/pairing-recovery.cbor` 中一次失败的待处理投影做了备份与数据修复；修复后原始 Oink.app 已能正常启动并看到 Android。正常使用不需要手动编辑该文件；若再次遇到启动错误 `start configuration owner: group state unreadable ...`，请先升级到含上述修复的构建。

## 旧版 NDJSON 宿主（调试/备用）

`android/host` 仍可直接连接 47820 辅助进程，绕过 Oink 协议，适合定位辅助进程问题：

```bash
cargo build --release --manifest-path android/host/Cargo.toml
HOST=android/host/target/release/oink-kbshare-host

$HOST --addr 192.168.21.x:47820 --token 123456
$HOST --discover                    # UDP 47820 广播 + 本机 /24 逐地址单播
$HOST --adb                         # 自动枚举在线 adb 设备并建端口转发
```

旧宿主保留 F7 切换设备、F8 接管/交还本机键鼠。平台格式与错误语义见 [protocol.md](protocol.md)。

## 网络排查

本次实测（已修复前）：

- 5M 设备曾关联私有 AP **SkyWalker50-936a**（BSSID `bc:cd:99:89:93:6d`），拿到 `192.168.12.175/24`、网关 `192.168.12.1`；Mac 在公司 Wi-Fi **xiazhiTech** 的 `192.168.21.163/24`、网关 `192.168.21.254`。公司网络只有 21/51 网段，12.x 不属于公司网络，因此发现/互访失败。该设备保存的网络里同时有 `xiazhiTech` 和 `SkyWalker50-936a`；后来已经在设备上切换到 `xiazhiTech`，地址变为 `192.168.21.62/24`。
- 另一台 Android（`3M72210006286187`）在 `xiazhiTech` 下是 `192.168.21.218/24`。
- 该 AP/网络会丢弃 Android 发起的广播和多播（`ip neigh` 的定向广播、mDNS 多播都到不了 Mac），但 Android ↔ Mac 的**单播 UDP** 正常。因此原生节点开启单播 beacon 进行发现；旧宿主也做 /24 逐地址单播兜底。
- 若设备仍有 12.x / 51.x 的旧地址，在 Android 的 Wi-Fi 设置里手动切换到与 Mac 相同的 SSID/AP，或“忘记”那个私有热点后重连；按需关闭 AP 客户端隔离。Android 9 没有可直接切换的 `cmd wifi connect-network`。

排查命令：

```bash
# 设备
adb shell ip addr show wlan0
adb shell ip route
adb shell dumpsys wifi | grep -m3 -E "SSID|BSSID"

# Mac
ipconfig getifaddr en1
networksetup -getairportnetwork en1
```

确认两端都在 21.x（或 51.x）同一子网后，Mac 应能直连节点（QUIC 47470）；如果 AP 隔离导致无法互访，可使用 adb port forward 或切换到允许互访的 AP。

## 构建说明

- `android/app` 默认 `minSdk 24`、`targetSdk 28`，以兼容 Android 9 测试机和 `su`/无障碍注入。
- `syncNode` 会把 `target/armv7-linux-androideabi/release/oink-android-node` 同步进 APK assets；`syncInjector` 同理同步 `oink-injector`。只改其中一个二进制时确保先构建对应目标。
- 原生节点启动时 App 会显式设置 `HOME` 和 `XDG_*` 到应用私有目录；不要依赖 Android 进程的默认 HOME。
- 工作区在会生成 macOS AppleDouble（`._*`）元数据的磁盘上时，Gradle 构建任务会清理 `src/main` 下的这些文件；提交前也应清理仓库里的 `._*`。

## 已知限制

- 同一设备同一时间只能启用 root 或无障碍一种执行方式；47820 一次只接受一个连接。
- 免 root 模式依赖无障碍服务和 Oink 输入法；键盘输入需要输入框焦点，部分应用会阻止 IME 注入。
- 原生节点登录/配对依赖 Oink 的 QUIC/TLS 与设备组；测试环境中此网络会拦截 Android 多播，已用单播 beacon 绕过，但其他网络若拦截单播 UDP 仍需排查。
- 本次 Android 端原生节点的键盘/文本注入未在 Mac 锁屏状态下完成端到端验证；请在解锁 Mac、关闭 secure input 后测试。
