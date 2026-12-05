//! Windows 全局键盘钩子 `WH_KEYBOARD_LL`。
//!
//! 采用与 AutoHotkey（`#MenuMaskKey`）一致的「透传左 Alt + 菜单掩码键」方案：
//! - 左 Alt 按下/抬起原样透传给系统，不干扰游戏自由视角、Alt+左键、Alt+Tab 与热键录制；
//! - 命中映射键时，先发送未分配的掩码键 `0xE8` 取消菜单栏激活，再临时抬起 Alt、发送目标键并恢复 Alt；
//! - 所有合成事件都带 `dwExtraInfo` 标记，钩子据此跳过自身事件，避免递归改写。

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    VK_BACK, VK_DOWN, VK_END, VK_HOME, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_RCONTROL, VK_RIGHT,
    VK_RMENU, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, MSG, WH_KEYBOARD_LL,
};

use crate::alt_state::LeftAltState;

const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;
const LLKHF_INJECTED: u32 = 0x10;

const WHEEL_DELTA: i32 = 120;
/// 合成事件的标记，钩子见到它就原样放行（自身事件不二次改写）。
const MAGIC: usize = 0x4B4C_5941; // "KLYA"
/// 个别键盘/驱动上报通用 Alt 而不是左右 Alt
const VK_ALT_GENERIC: u8 = 0x12;
/// 菜单掩码键（Win32 未分配虚拟键码，同 PowerToys / AHK `#MenuMaskKey vkE8`）：
/// 在 Alt 临时抬起或最终松开前发送，阻止 Windows 把焦点切进窗口菜单栏，且不触发任何应用快捷键。
const VK_MENU_MASK: u16 = 0xE8;

#[repr(C)]
struct KbdLlHookStruct {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

static ENABLED: OnceLock<Arc<AtomicBool>> = OnceLock::new();
static HOOK_OK: OnceLock<Arc<AtomicBool>> = OnceLock::new();
/// 右 Alt 正在充当 Shift（按下时吞掉原键并合成 Shift）。
static RALT_ACTIVE: AtomicBool = AtomicBool::new(false);
/// 左 Alt 透传状态机（记录是否命中过映射键，以决定松开时是否发送 Menu Mask Key）。
static ALT_STATE: LeftAltState = LeftAltState::new();
/// 仅用于自动化测试：允许处理非本程序合成的注入事件。
static ALLOW_INJECTED: AtomicBool = AtomicBool::new(false);
/// 仅用于调试：逐键记录 vk / 修饰键 / 动作（含放行）。
static DEBUG_KEYS: AtomicBool = AtomicBool::new(false);

/// 可选放行名单：前台窗口属于这些进程时完全不做任何映射（连 Alt+I/J/K/L 也不拦截）。
/// 名单来自 `config.json` 的 `passthroughApps`，文件改动会在 1 秒内自动生效。
static PASSTHROUGH: OnceLock<RwLock<Vec<String>>> = OnceLock::new();
static CONFIG_PATH: OnceLock<PathBuf> = OnceLock::new();
/// 上次检查 config.json 的时间（ms）与 mtime（秒）。
static CONFIG_CHECKED_MS: AtomicU64 = AtomicU64::new(0);
static CONFIG_MTIME: AtomicU64 = AtomicU64::new(0);
/// 前台窗口缓存，避免每个按键都开一次进程句柄。
static FRONT_HWND: AtomicI64 = AtomicI64::new(-1);
static FRONT_PASSTHROUGH: AtomicBool = AtomicBool::new(false);

pub fn start(enabled: Arc<AtomicBool>, hook_ok: Arc<AtomicBool>, config: Option<PathBuf>) {
    let _ = ENABLED.set(enabled);
    let _ = HOOK_OK.set(hook_ok);
    let _ = PASSTHROUGH.set(RwLock::new(Vec::new()));
    if let Some(path) = config {
        reload_config(&path);
        let _ = CONFIG_PATH.set(path);
    }
    ALLOW_INJECTED.store(
        std::env::var_os("KEYLAYER_ALLOW_INJECTED").is_some(),
        Ordering::Relaxed,
    );
    DEBUG_KEYS.store(
        std::env::var_os("KEYLAYER_DEBUG_KEYS").is_some(),
        Ordering::Relaxed,
    );
    std::thread::spawn(|| unsafe {
        loop {
            let hmod = GetModuleHandleW(std::ptr::null());
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(callback), hmod, 0);
            let ok = !hook.is_null();
            if let Some(flag) = HOOK_OK.get() {
                flag.store(ok, Ordering::Relaxed);
            }
            if !ok {
                debug_log("hook install failed, retrying");
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
            debug_log("hook installed");

            // 低级钩子必须由安装它的线程跑消息泵
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
                if r <= 0 {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            UnhookWindowsHookEx(hook);
            if let Some(flag) = HOOK_OK.get() {
                flag.store(false, Ordering::Relaxed);
            }
            debug_log("hook message loop ended, reinstalling");
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

fn next(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// 完全透传：释放右 Alt 替身 Shift 并清掉内部状态，左 Alt 本身已透传给系统无需补发。
unsafe fn release_and_pass(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if RALT_ACTIVE.swap(false, Ordering::Relaxed) {
        send(&[key_input(VK_SHIFT, true)]);
    }
    ALT_STATE.reset();
    next(code, wparam, lparam)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 前台窗口的进程是否在放行名单里。结果按窗口缓存，只在切换前台时重新解析。
fn passthrough_active() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        let key = hwnd as i64;
        if key != FRONT_HWND.load(Ordering::Relaxed) {
            maybe_reload_config();
            FRONT_HWND.store(key, Ordering::Relaxed);
            let name = process_name(hwnd);
            let hit = name
                .as_deref()
                .map(|n| {
                    PASSTHROUGH
                        .get()
                        .map(|l| l.read().map(|l| matches_list(n, &l)).unwrap_or(false))
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            FRONT_PASSTHROUGH.store(hit, Ordering::Relaxed);
            if hit {
                debug_log(&format!("passthrough app: {:?}", name));
            }
        }
        FRONT_PASSTHROUGH.load(Ordering::Relaxed)
    }
}

/// 进程名大小写不敏感的全等匹配（`clash-verge.exe`）。
fn matches_list(name: &str, list: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    list.iter().any(|p| lower == *p)
}

/// config.json 改动后 1 秒内生效；路径不存在或解析失败时保持上一份名单。
fn maybe_reload_config() {
    let Some(path) = CONFIG_PATH.get() else {
        return;
    };
    let now = now_ms();
    let last = CONFIG_CHECKED_MS.load(Ordering::Relaxed);
    if now.saturating_sub(last) < 1000 {
        return;
    }
    CONFIG_CHECKED_MS.store(now, Ordering::Relaxed);
    reload_config(path);
}

fn reload_config(path: &Path) {
    let mtime = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if mtime == CONFIG_MTIME.load(Ordering::Relaxed) {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        debug_log("config.json 解析失败，沿用上一份放行名单");
        return;
    };
    let list: Vec<String> = value
        .get("passthroughApps")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    CONFIG_MTIME.store(mtime, Ordering::Relaxed);
    if let Some(lock) = PASSTHROUGH.get() {
        if let Ok(mut w) = lock.write() {
            *w = list;
        }
    }
    // 名单变了，强制下一个按键重新判定前台进程
    FRONT_HWND.store(-1, Ordering::Relaxed);
    debug_log("passthrough list reloaded");
}

unsafe extern "system" fn callback(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return next(code, wparam, lparam);
    }
    let kb = &*(lparam as *const KbdLlHookStruct);
    if kb.extra == MAGIC {
        return next(code, wparam, lparam);
    }
    if (kb.flags & LLKHF_INJECTED) != 0 && !ALLOW_INJECTED.load(Ordering::Relaxed) {
        return next(code, wparam, lparam);
    }

    let msg = wparam as u32;
    let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    if !(is_down || is_up) {
        return next(code, wparam, lparam);
    }

    let enabled = ENABLED
        .get()
        .map(|e| e.load(Ordering::Relaxed))
        .unwrap_or(false);
    if !enabled || passthrough_active() {
        return release_and_pass(code, wparam, lparam);
    }

    let vk = kb.vk_code as u8;
    if vk == VK_RMENU as u8 {
        // AHK 33 行 RAlt::Shift：吞掉右 Alt，改成 Shift
        if is_down {
            if !RALT_ACTIVE.swap(true, Ordering::Relaxed) {
                send(&[key_input(VK_SHIFT, false)]);
            }
        } else if RALT_ACTIVE.swap(false, Ordering::Relaxed) {
            send(&[key_input(VK_SHIFT, true)]);
        }
        debug_log(if is_down {
            "RAlt down -> Shift down"
        } else {
            "RAlt up -> Shift up"
        });
        return 1;
    }

    // 左 Alt 原样透传给系统（同 AutoHotkey）：不暂扣、不吞键。
    // 若按住期间命中过映射键，在放行物理 Alt UP 前补发一次 Mask Key，防止激活窗口菜单栏。
    if vk == VK_LMENU as u8 || vk == VK_ALT_GENERIC {
        if is_down {
            ALT_STATE.on_alt_down();
        } else if ALT_STATE.on_alt_up() {
            send(&[key_input(VK_MENU_MASK, false), key_input(VK_MENU_MASK, true)]);
        }
        debug_log(&format!(
            "LAlt {} vk={vk} held={} consumed={}",
            if is_down { "down" } else { "up" },
            ALT_STATE.is_held(),
            ALT_STATE.is_consumed()
        ));
        return next(code, wparam, lparam);
    }

    let key = vk_to_key(vk);
    // 左 Alt 全程透传，因此 GetAsyncKeyState(VK_LMENU) 反映真实状态，顺带清理切窗残留
    let alt_held = ALT_STATE.sync_alt_down(key_down(VK_LMENU));
    let shift = key_down(VK_SHIFT);
    let ctrl_left = key_down(VK_LCONTROL);
    let ctrl_right = key_down(VK_RCONTROL);

    let mut mods: Vec<&str> = Vec::with_capacity(4);
    if alt_held {
        mods.push("alt");
    }
    if shift {
        mods.push("shift");
    }
    if ctrl_left || ctrl_right {
        mods.push("ctrl");
    }
    if ctrl_right {
        mods.push("rightCtrl");
    }

    // 白名单只在 delete-line 上生效，按需查询前台进程，避免每个按键都开进程句柄
    let front = if key == "d" {
        foreground_process_name()
    } else {
        None
    };

    let (action, keep_shift, _needs_command) =
        crate::remap(key, &mods, &[], false, front.as_deref(), enabled);

    if DEBUG_KEYS.load(Ordering::Relaxed) {
        debug_log(&format!(
            "event vk={vk} down={is_down} mods={mods:?} action={action}"
        ));
    }

    if action == "pass" {
        return next(code, wparam, lparam);
    }

    if is_down && alt_held {
        ALT_STATE.mark_consumed();
    }

    debug_log(&format!(
        "key={key} down={is_down} mods={mods:?} front={front:?} action={action} shift={keep_shift}"
    ));

    // 动作只在 keyDown 执行一次；配对 keyUp 吞掉，避免字母泄露
    if is_down {
        execute(&action, keep_shift, alt_held);
    }
    1
}

// Windows 虚拟键码 → 逻辑键名，由 spec/keybindings.json 生成
fn vk_to_key(vk: u8) -> &'static str {
    crate::generated::vk_to_key(vk)
}

fn key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn execute(action: &str, keep_shift: bool, alt_held: bool) {
    match action {
        "arrow-up" => press(VK_UP, keep_shift, alt_held),
        "arrow-down" => press(VK_DOWN, keep_shift, alt_held),
        "arrow-left" => press(VK_LEFT, keep_shift, alt_held),
        "arrow-right" => press(VK_RIGHT, keep_shift, alt_held),
        "line-start" => press(VK_HOME, keep_shift, alt_held),
        "line-end" => press(VK_END, keep_shift, alt_held),
        "delete-line" => delete_line(alt_held),
        "scroll-down" => wheel(false, -3, alt_held),
        "scroll-up" => wheel(false, 3, alt_held),
        "scroll-left" => wheel(true, -3, alt_held),
        "scroll-right" => wheel(true, 3, alt_held),
        // 动作名带的是 baidu/google，生成表按按键 b/g 索引
        "open-url:baidu" => open_url("b"),
        "open-url:google" => open_url("g"),
        _ => {}
    }
}

fn open_url(key: &str) {
    if let Some((_, _, url)) = crate::generated::URL_ACTIONS
        .iter()
        .find(|(k, _, _)| *k == key)
    {
        let _ = open::that(url);
    }
}

fn is_extended_key(vk: u16) -> bool {
    matches!(vk, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END)
}

fn key_input(vk: u16, up: bool) -> INPUT {
    let mut flags = if up { KEYEVENTF_KEYUP } else { 0 };
    if is_extended_key(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: MAGIC,
            },
        },
    }
}

fn wheel_input(horizontal: bool, amount: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                // 负数滚轮按补码写入 u32
                mouseData: (amount * WHEEL_DELTA) as u32,
                dwFlags: if horizontal {
                    MOUSEEVENTF_HWHEEL
                } else {
                    MOUSEEVENTF_WHEEL
                },
                time: 0,
                dwExtraInfo: MAGIC,
            },
        },
    }
}

fn send(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        let err = std::io::Error::last_os_error();
        debug_log(&format!(
            "SendInput sent {sent}/{} size={} err={err}",
            inputs.len(),
            std::mem::size_of::<INPUT>()
        ));
    }
}

/// 临时松开左 Alt 之前先插一次 Mask Key，防止 Windows 激活菜单栏把随后的方向键/Home 吃掉。
fn push_mask_and_release_alt(inputs: &mut Vec<INPUT>) {
    inputs.push(key_input(VK_MENU_MASK, false));
    inputs.push(key_input(VK_MENU_MASK, true));
    inputs.push(key_input(VK_LMENU, true));
}

/// 合成一次按键。触发用的 Alt 先用 Mask Key 屏蔽菜单栏并临时抬起，发完目标键后再恢复按下态。
fn press(vk: u16, keep_shift: bool, alt_held: bool) {
    let mut inputs: Vec<INPUT> = Vec::with_capacity(8);
    if alt_held {
        push_mask_and_release_alt(&mut inputs);
    }
    let add_shift = keep_shift && !key_down(VK_SHIFT);
    if add_shift {
        inputs.push(key_input(VK_SHIFT, false));
    }
    inputs.push(key_input(vk, false));
    inputs.push(key_input(vk, true));
    if add_shift {
        inputs.push(key_input(VK_SHIFT, true));
    }
    if alt_held {
        inputs.push(key_input(VK_LMENU, false));
    }
    send(&inputs);
}

/// 来自 AHK 脚本 67 行：{Home}+{End}+{Right}{BS}{Home}
fn delete_line(alt_held: bool) {
    let add_shift = !key_down(VK_SHIFT);
    let mut inputs: Vec<INPUT> = Vec::with_capacity(16);
    if alt_held {
        push_mask_and_release_alt(&mut inputs);
    }
    inputs.push(key_input(VK_HOME, false));
    inputs.push(key_input(VK_HOME, true));
    if add_shift {
        inputs.push(key_input(VK_SHIFT, false));
    }
    inputs.push(key_input(VK_END, false));
    inputs.push(key_input(VK_END, true));
    inputs.push(key_input(VK_RIGHT, false));
    inputs.push(key_input(VK_RIGHT, true));
    if add_shift {
        inputs.push(key_input(VK_SHIFT, true));
    }
    inputs.push(key_input(VK_BACK, false));
    inputs.push(key_input(VK_BACK, true));
    inputs.push(key_input(VK_HOME, false));
    inputs.push(key_input(VK_HOME, true));
    if alt_held {
        inputs.push(key_input(VK_LMENU, false));
    }
    send(&inputs);
}

/// 滚轮前同样先屏蔽菜单栏并临时松开 Alt，避免浏览器把 Alt+滚轮当成缩放/自定义快捷键。
fn wheel(horizontal: bool, amount: i32, alt_held: bool) {
    let mut inputs: Vec<INPUT> = Vec::with_capacity(5);
    if alt_held {
        push_mask_and_release_alt(&mut inputs);
    }
    inputs.push(wheel_input(horizontal, amount));
    if alt_held {
        inputs.push(key_input(VK_LMENU, false));
    }
    send(&inputs);
}

/// 前台窗口的进程文件名，例如 `Code.exe`；用于 VS Code 白名单。
fn foreground_process_name() -> Option<String> {
    unsafe { process_name(GetForegroundWindow()) }
}

/// 指定窗口所属进程的文件名，例如 `clash-verge.exe`。
unsafe fn process_name(hwnd: HWND) -> Option<String> {
    if hwnd.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 {
        return None;
    }
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if handle.is_null() {
        return None;
    }
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
    CloseHandle(handle);
    if ok == 0 || len == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    path.rsplit(['\\', '/']).next().map(|s| s.to_string())
}

fn debug_log(msg: &str) {
    let Some(path) = std::env::var_os("KEYLAYER_DEBUG_LOG") else {
        return;
    };
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "[{:?}] {}", std::process::id(), msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn passthrough_match_is_case_insensitive() {
        let l = list(&["clash-verge.exe"]);
        assert!(matches_list("Clash-Verge.EXE", &l));
        assert!(matches_list("clash-verge.exe", &l));
        assert!(!matches_list("Clash.exe", &l));
        assert!(!matches_list("Code.exe", &list(&[])));
    }
}
