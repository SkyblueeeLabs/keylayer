# KeyLayer for Windows（Tauri v2）

用 Tauri v2（Rust + WebView2）重写的 Windows 版，**按 `spec/keybindings.json` 的行为规格重建**，不是给原来的 `KeyMap.exe` 套壳。这样不再内嵌 GPLv2 的 AutoHotkey 解释器，可以干净地按 MIT 授权；托盘弹窗界面也能和 macOS 版保持同一套视觉。

> **状态：已编译、已打包、核心键位已在 Windows 11 真机验证**（Rust 1.99 / Tauri 2.12 / MSVC）。0.1.1 起左 Alt 改为「透传 + Menu Mask Key」，Alt 相关手感需按新方案复测（见下文「真机验证记录」）。未自动化或仍需手动确认的项单独列出。

## 前置

- Windows 10/11 x64，WebView2 Runtime（Win11 通常已内置）
- Node.js 20+（仅用于 Tauri CLI）
- Rust stable + MSVC Build Tools（`rustup` 默认 toolchain）
- Tauri v2 的系统依赖：见 <https://v2.tauri.app/start/prerequisites/>

## 构建

```bash
cd windows
npm install
npm run dev        # 开发：Tauri 内置 dev server 直接读项目根 ui/，改 HTML 热重载
npm run build      # 产出 release exe + NSIS / MSI 安装包
npm run build -- --no-bundle   # 只编译 exe，不打包安装器（CI 用）
```

纯逻辑测试：

```bash
node spec/verify.mjs                 # 共享规格 40 项（Node 参考实现，跨平台）
cd windows/src-tauri && cargo test   # Rust 复用同一份 40 项用例 + alt_state 单测 + 生成表检查
```

## 已实现

| 能力 | 实现位置 |
| --- | --- |
| 11 条 Alt 映射（方向 / 行首行尾 / 删整行 / 四向滚轮） | `src/hook.rs` + 生成的 `generated.rs` |
| 右 Alt → Shift（AHK 33 行） | `hook.rs`：吞掉 RAlt，合成 Shift 按下/抬起 |
| 右 Ctrl + B/G 打开网址（AHK 95-100 行） | `hook.rs`：`GetAsyncKeyState(VK_RCONTROL)` 区分左右 |
| VS Code 内 `Alt+D` 放行（AHK 63-68 行） | `hook.rs`：`GetForegroundWindow` + `QueryFullProcessImageNameW` |
| Alt+Shift 保留选区 | `hook.rs`：不重复注入已按下的 Shift |
| 左 Alt 透传 + 菜单栏抑制 | `alt_state.rs`（`LeftAltState`）+ `hook.rs`：命中映射键时发 Menu Mask Key `0xE8` |
| 托盘面板 | `lib.rs`：按托盘位置 / 显示器边界定位、失焦收起、点击防抖、透明无边框、按内容自适应高度 |
| 启用状态持久化 | `%APPDATA%\com.skyblueee.keylayer\state.json` |
| 前台进程放行名单 | `hook.rs`：`passthroughApps`，命中后整键透传（让指定应用完全不做映射，如游戏里想用原生 Alt 组合） |
| 开机自启 | 官方 `tauri-plugin-autostart`（HKCU Run） |
| 钩子失败自动重试 | `hook.rs` 安装循环 |

### 三个关键实现细节

1. **透传 Alt + Menu Mask Key。** 左 Alt 按下 / 抬起都原样透传给系统，不再暂扣，所以游戏自由视角、`Alt+左键`、`Alt+Tab`、热键录制框都保持 Windows 原生手感，也不会因漏掉 Alt 抬起而全局卡死。只有在按住 Alt 期间**命中过映射键**时，才在临时抬起 Alt / 最终松开前插入一次未分配的掩码键 `0xE8`（同 AutoHotkey `#MenuMaskKey`、PowerToys），阻止 Windows 激活窗口菜单栏把随后的方向键 / Home 吃掉。状态由 `alt_state.rs` 的 `LeftAltState` 维护，并用 `GetAsyncKeyState(VK_LMENU)` 对账清理高权限切窗后的残留。

2. **扩展键标志。** `Home/End/方向键` 属于扩展键，注入时必须带 `KEYEVENTF_EXTENDEDKEY`；否则删整行只会删掉换行符，不会删掉整行。已用原生按键序列对照验证。

3. **托盘 Click 会发两次。** Windows 下 `TrayIconEvent::Click` 在按下和抬起时各发一次（`button_state` 区分）。只处理抬起，否则一次点击会把面板「打开又关掉」——表现为闪一下。另加 400ms 显示宽限期，避免点击托盘时系统短暂抢焦点导致误收起。

## Alt 透传、菜单栏抑制与放行名单

0.1.1 起采用与 AutoHotkey `#MenuMaskKey` 一致的方案：**左 Alt 始终原样透传**，从不暂扣或吞掉。因此游戏自由视角、`Alt+左键`、Clash 等热键录制框、`Alt+Tab` 切进管理员窗口都保持原生手感，也不会因为漏掉某次 Alt 抬起而全局卡死。

代价是：应用一旦看到 Alt，就可能把随后合成的方向键当成菜单模式处理而失效。解决办法不是收回 Alt，而是在**命中映射键**时插一个无害的「掩码键」`0xE8` 来抑制菜单栏激活，流程是：

1. 按住 Alt 期间按下映射键（如 `Alt+I`）；
2. 先发一次 `0xE8` 掩码键（未分配的虚拟键码，不触发任何应用快捷键），取消菜单栏聚焦；
3. 临时抬起 Alt → 发送目标键（方向 / Home / End / 滚轮）→ 恢复 Alt 按下；
4. 若本次按住 Alt 期间命中过映射键，物理松开 Alt 前再补一次掩码键。

所以**单纯按 Alt 或 `Alt+非映射键`（`Alt+Tab`、`Alt+左键` 等）完全不发掩码键**，系统菜单栏行为保持不变；只有真正用 `Alt+I/J/K/L…` 时才抑制菜单栏。

### 放行名单（可选）

绝大多数场景已不需要放行名单（Alt 本就透传）。仍保留 `passthroughApps`，用于「某应用里希望**完全不触发**任何映射」的情况（例如想在游戏里也用 Alt 原生组合）：

配置文件 `%APPDATA%\com.skyblueee.keylayer\config.json`（首次运行自动生成，改完 1 秒内热加载，无需重启）：

```json
{ "passthroughApps": ["clash-verge.exe", "Clash for Windows.exe"] }
```

- 匹配规则：进程文件名**全等**、大小写不敏感（`clash-verge.exe`，不是通配符）。
- 命中后钩子一个键都不拦，全部原样透传。
- 浏览器这类每天要打字的地方不要加，否则映射在那边整体失效。
- 一次性录制也可以直接在托盘面板里停用映射，录完再打开。

## 真机验证记录（2026-11-11，0.1.0 旧 Alt 方案）

> 下表为 0.1.0「暂扣 Alt」方案下的实测结果。0.1.1 已改为「透传 Alt + Menu Mask Key」，**Alt 相关手感（游戏、`Alt+左键`、热键录制、菜单栏是否被抑制）需按新方案重新真机复测**；其余非 Alt 项（映射键位、右 Alt→Shift、右 Ctrl 打开网址、托盘行为等）仍适用。

| 用例 | 方法 | 结果 |
| --- | --- | --- |
| `Alt+U/O` 行首 / 行尾 | 记事本 + WinForms TextBox | 通过 |
| `Alt+I/K` 上 / 下 | 同上 | 通过 |
| `Alt+D` 删整行 | 同上，中间行 | 通过（含换行） |
| `Shift+Alt+U` 保留选区 | WinForms 选区宽度断言 | 通过（SEL=10,3） |
| 右 Alt + `1` → `!` | 记事本输入 | 通过 |
| 右 Ctrl + B 打开百度 | 注入右 Ctrl+B；日志 `open-url:baidu`，系统拉起 Chrome 新窗口 | 通过 |
| 右 Ctrl 左右区分 | `KEYLAYER_DEBUG_KEYS`：右 Ctrl+A 为 `[ctrl,rightCtrl]`，左 Ctrl+B 不含 `rightCtrl` | 通过 |
| `Alt+Tab` / `Alt+F4` | 记事本窗口切换 / 关闭 | 通过 |
| 托盘单击开 / 关 | 向 `tray_icon_app` 窗口回放 `WM_LBUTTONUP`：第一次显示并保持，第二次隐藏；单独 `WM_LBUTTONDOWN` 不切换 | 通过 |
| 面板开关关闭后不再映射 | 关闭开关后重放按键 + 日志 | 通过（无 action 记录） |
| 启用状态重启保留 | 关闭 → 重启 → UIA 读取开关 | 通过（`{"enabled":false}`） |
| 开机自启开 / 关 | UIA 点击 + 检查 HKCU Run | 通过（写入 / 删除 `KeyLayer` 值） |
| 共享用例 | `cargo test` / `npm run check` | 全通过（含 `alt_state` 单测）、40/40 |

## 调试开关（仅本机测试用）

| 环境变量 | 作用 |
| --- | --- |
| `KEYLAYER_DEBUG_LOG=<路径>` | 把安装、Alt 状态、命中动作写到指定文件 |
| `KEYLAYER_DEBUG_KEYS=1` | 逐键记录 vk / 修饰键 / 动作（含放行），用于核对左右 Ctrl／Alt 与白名单 |
| `KEYLAYER_ALLOW_INJECTED=1` | 允许处理其他程序合成的按键，便于自动化回放（默认忽略，防递归/防误触） |
| `KEYLAYER_SHOW_PANEL=1` | 启动即显示面板，便于截图 / UI 自动化 |

本程序的合成事件都带 `dwExtraInfo` 标记，即使打开 `ALLOW_INJECTED` 也不会二次改写自己。

## 尚未覆盖 / 需要继续

| 项 | 说明 |
| --- | --- |
| 右 Ctrl+G 打开 Google | 与 B 共用同一段代码，仅 B 做了外部浏览器实测；Google 在部分地区不可达 |
| VS Code 运行时白名单 | 进程名获取已验证（日志显示 `Notepad.exe`），未在真实 VS Code 内逐键复测 |
| 失焦自动收起 | 依赖真实前台焦点，自动化环境拿不到可靠焦点；托盘开/关本身已回放验证，收起行为需手动点验 |
| 高完整性级别窗口 | 低级钩子在以管理员运行的前台窗口上可能收不到事件；左 Alt 已透传，切回普通窗口时用 `GetAsyncKeyState` 对账清理残留 |
| 多显示器 / 混合 DPI | 定位按物理坐标 + 当前显示器边界夹取；混合 DPI 下建议实机再点一次 |
| `Alt+H/Y` 在 VS Code 内 | 原脚本有 VS Code 分支，骨架仍一律映射为滚轮 |
| 代码签名 | 对外分发需要 Authenticode 证书，否则 SmartScreen 会拦 |

## 键位覆盖

完整对照见 `spec/keybindings.json` 的 `scriptCoverage`（16 条规则逐条标注 `status`）：

- **已复刻并接通**：`!i/k/j/l/u/o`、`!n/!m`、`!h/!y`（滚轮）、`$!d`（含 VS Code 白名单）、`RAlt::Shift`、`>^b/>^g`。
- **有意改了触发键**：原脚本 `^!`（Ctrl+Alt）做选中，改为 **Alt+Shift** 保留选区。
- **完全未复刻**：`CapsLock→Esc`（建议走系统修饰键设置）、F8 窗口置顶、F10、Alt+Tab 鼠标移动、Win 组合 4 条、`>^f` 复制翻译、热字符串 `:::tabc::`、中键手势、光标处输入法提示、`!h/!y` 的 VS Code 分支。

## 与 macOS 版的关系

- 两端共用 `spec/keybindings.json`：映射表、动作语义、应用白名单、40 项回归用例。
- `spec/verify.mjs` 是可执行参考实现；Rust 与 Swift 都应与之对齐。
- 界面 `ui/index.html` 复刻了 macOS 版的键帽网格与配色（蓝＝方向、橙＝动作、绿＝滚轮、紫＝修饰键）。
- macOS 版是已完成并实测的参考；Windows 版的合成事件、菜单模式、DPI 等平台差异已在上文单独处理。

## 授权

`windows/` 与 `spec/` 属于根目录 [MIT License](../LICENSE) 覆盖范围。本目录**不包含**任何 AutoHotkey 脚本代码或 `KeyMap.exe` 二进制；实现是按行为规格重新编写的。历史文件的授权状态见 [`original/README.md`](../original/README.md)。
