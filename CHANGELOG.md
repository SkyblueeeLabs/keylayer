# 更新日志

本项目遵循[语义化版本](https://semver.org/lang/zh-CN/)：`主版本.次版本.修订号`。对外可见的行为变化记录在此，纯内部重构/文档调整在对应条目下注明。

## [0.1.1] - 2026-12-05

自 `0.1.0` 以来的修正版本。重点是让三处「打字/操作被打断」的体验回归正常：macOS 的丢键与全屏面板、Windows 的 Alt 被占用。

### 修复

**macOS**
- 修复普通字母（`m` / `n` 等）被「幽灵修饰键」吞掉：`ModifierState` 增加实时系统 flags 对账。在密码框（Secure Input）、锁屏唤醒或系统授权弹窗期间会漏掉 `flagsChanged` 抬起事件，导致状态残留为按下；现在按键到达时会用真实 flags 强制清理。
- 合成事件带 `KLYA` 标记，事件 tap 见到自身注入的事件直接放行，避免二次处理。
- 修复全屏空间下点击菜单栏图标面板不显示：面板补 `.nonactivatingPanel` / `.fullScreenAuxiliary` 集合行为、`orderFrontRegardless()`，并实现 `applicationShouldHandleReopen`。
- 主动请求「输入监控」授权，并在面板上分项提示缺失的权限。

**Windows**
- 重构左 Alt 处理：由「暂扣 / 吞掉 Alt」改为**透传左 Alt + Menu Mask Key（`0xE8`）**，与 AutoHotkey `#MenuMaskKey` 一致。修复游戏自由视角与 `Alt+左键`、Clash 等热键录制框、`Alt+Tab` 切进管理员权限窗口时 Alt 被占用、连发 / 卡死的问题。
- 新增 `alt_state.rs` 独立状态机（含单元测试），并用 `GetAsyncKeyState(VK_LMENU)` 实时对账，清理高权限切窗后残留的 Alt 状态。

### 变更
- Windows 前台进程放行名单 `passthroughApps`：命中后整键透传。配合 Alt 已改为透传，该名单从「修复 Alt 被吞」降级为「让指定应用完全不做映射」的可选项。
- Windows 产物统一命名为 `KeyLayer.exe`。

### 构建
- macOS 改用独立签名钥匙串（`keylayer-signing.keychain-db`）固定签名身份，重建后不再丢失 TCC 授权；新增 `scripts/setup-signing.sh`（一次性建立）与 `scripts/reauthorize.sh`（ad-hoc 回退时清记录）。构建全流程约 96s → 8.4s。
- 补齐脚本可执行位。

### 已知限制（未变）
- 原脚本的输入法状态浮窗、中键手势、Win 键组合、`F8` / `F10`、热字符串、`>^f` 复制翻译等仍未移植，详见 `spec/keybindings.json` 的 `scriptCoverage`。
- Windows 对外分发仍需 Authenticode 代码签名，否则 SmartScreen 拦截；macOS 为本地自签名、未公证，首次打开需右键 → 打开。
- `Alt+H/Y` 在 VS Code 内仍一律映射为滚轮（未实现原脚本的 VS Code 分支）。

## [0.1.0] - 2026-11-11

首个发布版本。
- macOS（Swift + `CGEventTap`，菜单栏应用）与 Windows（Rust + Tauri v2 + `WH_KEYBOARD_LL`，托盘）双端。
- 单一真相源 `spec/keybindings.json`：`Alt/⌥` + `i j k l` 方向、`u o` 行首行尾、`d` 删整行、`h y n m` 四向滚动、右 Alt → Shift、右 Ctrl + B/G 打开百度/Google，`Alt+Shift` 保留选区；40 项共享回归用例在 Node / Rust / Swift 三处对齐。
