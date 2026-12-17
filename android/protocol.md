# Oink Android 本机 47820 桥接协议（PoC v1）

> 传输范围：本文件描述的是 **Android 原生节点 / 旧版 NDJSON 宿主 ↔ 47820 辅助进程** 的桥接协议。
> Mac Oink.app 与 Android 原生节点（`android/node`）之间使用 Oink 原生协议（QUIC/TLS 47470、发现 47471），不是本文件。
> 旧版 `android/host` 仍可直接使用本协议，但仅建议用于调试/备用。

节点/宿主与 Android 辅助进程之间使用 **TCP + 每行一条 JSON（NDJSON，UTF-8）**。
默认端口：`47820`（root 注入进程 `oink-injector` 或 Android 无障碍服务默认监听本机/所有网卡，旧宿主可经 LAN 直连或 `adb forward tcp:47820 tcp:47820`；原生节点固定连接 `127.0.0.1:47820`）。
启用 token 时，连接后第一条消息必须是带 `token` 字段的 `hello`，否则连接被关闭。

方向约定：`{t:"move",dx,dy}` 的 `dx/dy` 为相对位移，单位为设备像素；
`{t:"scroll",dx,dy}` 的 `dx/dy` 为滚动量（格），**`dy > 0` 表示视图向文档顶部移动（传统滚轮向上）**，
**`dx > 0` 表示视图向文档左侧移动**，与 `oink-foundation` 的 `InputEvent::Scroll` 符号一致。

## 局域网自动发现（旧宿主 UDP 47820；原生节点使用 Oink 发现 47471）

旧版 NDJSON 宿主向 `255.255.255.255:47820` 及当前网段的定向广播地址发送（可辅以 /24 单播扫描）：

```json
{"t":"discover"}
```

设备（root 注入进程或无障碍服务）回复到发送方源端口：

```json
{"t":"oink","name":"Android 设备名","mode":"root","port":47820,"token_required":true,"id":"root:Android 设备名"}
```

- `mode`：`root` 或 `accessibility`。
- `token_required`：TCP 连接是否需要令牌。
- `id`：用于宿主去重/缓存令牌的稳定标识（无障碍模式为 `acc:<ANDROID_ID>`）。
- 发现响应不携带令牌；发现是明文广播，仅用于可信局域网。

## 宿主 → 设备

| 消息 | 说明 |
| --- | --- |
| `{"t":"hello","token":"123456"}` | 握手；`token` 可省略（设备未启用 token 时）；设备回复 `hello` |
| `{"t":"move","dx":0.0,"dy":1.0}` | 指针相对位移（设备像素，浮点） |
| `{"t":"button","b":"left","p":true}` | 鼠标按键：`left` / `right` / `middle` / `back` / `forward`，`p` 为按下/抬起 |
| `{"t":"scroll","dx":0.0,"dy":1.0}` | 滚动量（格，浮点） |
| `{"t":"key","k":4,"p":true}` | 键盘按键：`k` 为 USB HID Usage Page 0x07 的 usage id，`p` 为按下/抬起 |
| `{"t":"text","s":"Hello"}` | 输入文本（root 模式转为按键序列；无障碍模式通过输入法写入焦点输入框） |
| `{"t":"action","a":"back"}` | 系统动作：`back` / `home` / `recents` / `volume_up` / `volume_down`（无障碍模式另支持 `notifications` / `quicksettings` / `power` / `screenshot` / `mute`） |
| `{"t":"gesture","g":"swipe","axis":"vertical","phase":"ended","progress":-0.5,"velocity":0.0}` | 触控板/手势：`swipe`（`axis`: `horizontal` / `vertical` / `pinch`；`phase`: `began` / `changed` / `ended` / `cancelled`；`progress` 为 -1..1） |
| `{"t":"gesture","g":"magnify","phase":"ended","amount":0.3}` | 双指缩放；`amount` 正值放大、负值缩小 |
| `{"t":"gesture","g":"rotate","phase":"ended","degrees":30.0}` | 旋转手势（当前两端均忽略） |
| `{"t":"gesture","g":"smart_magnify"}` | 智能缩放：root 模式双击，无障碍模式双击光标处 |
| `{"t":"reset"}` | 释放所有已按下按键/按钮/触点，清理拖动状态 |
| `{"t":"ping"}` | 心跳；设备回复 `pong` |

手势语义（两端一致）：

- `swipe` `axis=vertical` 且 `phase=ended`：`progress < 0`（上滑）→ 最近任务/多任务；`progress > 0`（下滑）→ 主屏 Home。
- `swipe` `axis=horizontal` → 返回。
- `swipe` `axis=pinch` → 主屏 Home（root 模式另支持双指捏合缩放，无障碍模式支持 `magnify`）。
- `magnify`：`amount` 累计达到阈值或 `phase` 为 `ended`/`cancelled` 时执行双指捏合。

## 设备 → 宿主

| 消息 | 说明 |
| --- | --- |
| `{"t":"hello","ok":true,"mode":"root","name":"..."}` | 握手响应；`mode` 为 `root` 或 `accessibility`；`name` 为设备名；无障碍模式另带 `width/height` |
| `{"t":"error","msg":"..."}` | 无法处理的消息或执行失败（含 `unauthenticated` / `bad token` / `busy`） |
| `{"t":"pong"}` | 心跳响应（root 模式若带 `n` 会原样回显） |

## 两种执行模式

- **root（uinput）**：Android 端启动 `oink-injector` 原生辅助进程，通过 `/dev/uinput` 创建虚拟鼠标、虚拟键盘与虚拟触摸屏；
  所有事件（移动/按键/滚轮/文本/系统动作/手势）都由 Android 输入系统原生处理，系统自带鼠标指针。
  需要设备 root（本仓库测试机 `5M72542005905851` 为 userdebug，`su` 可用）。
- **accessibility**：不需要 root。用 `AccessibilityService.dispatchGesture` 模拟触摸（点击/长按/拖动/滑动滚动/双指缩放），
  用无障碍悬浮层（`TYPE_ACCESSIBILITY_OVERLAY`，无需额外悬浮窗权限）绘制软件光标；
  键盘按键与文本通过无界面 `InputMethodService`（Oink 输入法）发送到当前焦点输入框；
  系统动作 `back`/`home`/`recents` 等通过 `performGlobalAction` 执行。
  需要用户在系统设置中启用无障碍服务，并在输入法设置中启用/选择 Oink 输入法。
- 两种模式都占用 **TCP 47820 与 UDP 47820**，同一时间只能启用一种；切换前请先停止另一种。

## 屏幕尺寸与坐标

root 模式下指针由 Android 系统维护（相对移动），不依赖屏幕尺寸；无障碍模式在本地维护软件光标位置，
初始在屏幕中心，用屏幕真实像素尺寸（`RealMetrics`）计算边界裁剪与手势坐标。
