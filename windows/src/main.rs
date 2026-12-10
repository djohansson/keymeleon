//! Keymeleon for Windows: a tray app that sets the keyboard layout to match the physical
//! keyboard you are typing on, and keeps apps from bringing back their own remembered layout.
//!
//! How it works:
//! * Raw Input tells us which device every key press came from (even when we're in the background).
//! * When you switch layout by hand (Win+Space etc.), we remember "this keyboard → that layout".
//! * Next time keys come from that keyboard, or it gets plugged in (KVM switch), we switch for you.
//! * Keys injected by remote-desktop software such as Parsec count as their own "keyboard".
//!
//! Rust notes: calling the Windows API is `unsafe` (the compiler can't check C pointers), so the
//! unsafe parts are kept small. Everything stateful lives in `App`, reached through `with_app`.

#![windows_subsystem = "windows"] // no console window

use keymeleon::config;
use keymeleon::engine::{Action, Engine, Layout, INJECTED};
use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_GetProductString;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Globalization::{GetLocaleInfoW, LOCALE_SISO639LANGNAME};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardLayoutList, HKL};
use windows_sys::Win32::UI::Input::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const TIMER_POLL: usize = 1;
const ID_PAUSE: usize = 10;
const ID_OPEN_FOLDER: usize = 11;
const ID_EXIT: usize = 12;
const ID_LAYOUT_BASE: usize = 1000;
const ID_FORGET_BASE: usize = 2000;
const CLASS_NAME: &str = "KeymeleonWnd";
const INJECTED_NAME: &str = "Remote / injected input (Parsec, RDP, ...)";

/// Windows that mean "the user is choosing a layout in the shell" or are our own menu.
const SHELL_CLASSES: &[&str] = &[
    "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "NotifyIconOverflowWindow", "TopLevelWindowForOverflowXamlIsland",
    "Windows.UI.Core.CoreWindow", "XamlExplorerHostIslandWindow", "ForegroundStaging", "MultitaskingViewFrame",
    "#32768", CLASS_NAME,
];

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

// ------------------------------------------------------------------------------------------
// Small helpers

/// Rust strings are UTF-8; Windows wants NUL-terminated UTF-16.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Copy a string into a fixed-size UTF-16 field (truncating), as in NOTIFYICONDATAW.szTip.
fn copy_into(dst: &mut [u16], s: &str) {
    let src: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..src.len()].copy_from_slice(&src);
    dst[src.len()] = 0;
}

fn now() -> u64 {
    unsafe { GetTickCount64() }
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide(&buf[..n.max(0) as usize])
}

fn is_shell_window(hwnd: HWND) -> bool {
    let c = class_name(hwnd);
    SHELL_CLASSES.contains(&c.as_str())
}

fn layout_of_window(hwnd: HWND) -> Layout {
    unsafe {
        let tid = GetWindowThreadProcessId(hwnd, null_mut());
        GetKeyboardLayout(tid) as Layout
    }
}

fn installed_layouts() -> Vec<Layout> {
    unsafe {
        let n = GetKeyboardLayoutList(0, null_mut());
        let mut v: Vec<HKL> = vec![null_mut(); n.max(0) as usize];
        let got = GetKeyboardLayoutList(n, v.as_mut_ptr());
        v.truncate(got.max(0) as usize);
        v.into_iter().map(|h| h as Layout).collect()
    }
}

fn reg_string(root: HKEY, subkey: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut bytes = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(root, wide(subkey).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut bytes)
    };
    (r == ERROR_SUCCESS).then(|| from_wide(&buf))
}

const LAYOUTS_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Keyboard Layouts";

/// Find the registry id ("KLID", e.g. 0000041D) behind a layout handle, to get its display name.
fn klid_for(hkl: Layout) -> Option<String> {
    let hi = ((hkl as usize) >> 16) & 0xFFFF;
    if hi & 0xF000 != 0xF000 {
        return Some(format!("{:08X}", hi));
    }
    // Variant layouts (like US-International) are identified by a "Layout Id": search for it.
    let wanted = hi & 0x0FFF;
    unsafe {
        let mut key: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(LAYOUTS_KEY).as_ptr(), 0, KEY_READ, &mut key) != ERROR_SUCCESS {
            return None;
        }
        let mut found = None;
        for i in 0.. {
            let mut name = [0u16; 64];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(key, i, name.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut()) != ERROR_SUCCESS {
                break;
            }
            let klid = from_wide(&name);
            if let Some(id) = reg_string(key, &klid, "Layout Id") {
                if usize::from_str_radix(&id, 16).ok() == Some(wanted) {
                    found = Some(klid);
                    break;
                }
            }
        }
        RegCloseKey(key);
        found
    }
}

fn layout_name(hkl: Layout) -> String {
    klid_for(hkl)
        .and_then(|k| reg_string(HKEY_LOCAL_MACHINE, &format!(r"{}\{}", LAYOUTS_KEY, k), "Layout Text"))
        .unwrap_or_else(|| format!("Layout {:08X}", hkl as u32))
}

/// Two-letter language code for the tray icon, e.g. "SV" or "EN".
fn layout_label(hkl: Layout) -> String {
    let lang = (hkl as usize & 0xFFFF) as u32;
    let mut buf = [0u16; 9];
    let n = unsafe { GetLocaleInfoW(lang, LOCALE_SISO639LANGNAME, buf.as_mut_ptr(), buf.len() as i32) };
    if n > 0 { from_wide(&buf).to_uppercase() } else { "??".into() }
}

fn raw_device_path(h: HANDLE) -> Option<String> {
    unsafe {
        let mut size = 0u32;
        GetRawInputDeviceInfoW(h, RIDI_DEVICENAME, null_mut(), &mut size);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u16; size as usize];
        if GetRawInputDeviceInfoW(h, RIDI_DEVICENAME, buf.as_mut_ptr().cast(), &mut size) == u32::MAX {
            return None;
        }
        Some(from_wide(&buf))
    }
}

fn hid_product_name(path: &str) -> Option<String> {
    unsafe {
        let f = CreateFileW(wide(path).as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut());
        if f == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut buf = [0u16; 127];
        let ok = HidD_GetProductString(f, buf.as_mut_ptr().cast(), (buf.len() * 2) as u32);
        CloseHandle(f);
        let name = from_wide(&buf).trim().to_string();
        (ok != 0 && !name.is_empty()).then_some(name)
    }
}

/// Draw a 32×32 tray icon showing a short label like "SV" on a coloured square.
fn make_icon(label: &str, paused: bool) -> HICON {
    let bg: u32 = if paused {
        0x707070
    } else {
        // Pick a stable colour per label (0xRRGGBB).
        const PALETTE: [u32; 5] = [0x1F6FB2, 0xC2410C, 0x15803D, 0x7E22CE, 0xB91C1C];
        PALETTE[label.bytes().map(|b| b as usize).sum::<usize>() % PALETTE.len()]
    };
    unsafe {
        let hdc = CreateCompatibleDC(null_mut());
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = 32;
        bmi.bmiHeader.biHeight = -32; // negative = top-down rows
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut core::ffi::c_void = null_mut();
        let color = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let old = SelectObject(hdc, color);
        // A slice is a bounds-checked view over memory; here: the bitmap's 1024 pixels.
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, 32 * 32);
        pixels.fill(bg);

        let font = CreateFontW(-20, 0, 0, 0, FW_BOLD as i32, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32, (DEFAULT_PITCH | FF_SWISS) as u32, wide("Segoe UI").as_ptr());
        let old_font = SelectObject(hdc, font);
        SetTextColor(hdc, 0x00FFFFFF);
        SetBkMode(hdc, TRANSPARENT as i32);
        let mut text: Vec<u16> = label.encode_utf16().collect();
        let mut rect = RECT { left: 0, top: 0, right: 32, bottom: 32 };
        DrawTextW(hdc, text.as_mut_ptr(), text.len() as i32, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        GdiFlush();
        for p in pixels.iter_mut() {
            *p |= 0xFF00_0000; // GDI leaves alpha at 0: make every pixel opaque
        }

        SelectObject(hdc, old_font);
        SelectObject(hdc, old);
        let mask = CreateBitmap(32, 32, 1, 1, null());
        let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(font);
        DeleteObject(mask);
        DeleteObject(color);
        DeleteDC(hdc);
        icon
    }
}

// ------------------------------------------------------------------------------------------
// Application state

struct App {
    hwnd: HWND,
    engine: Engine,
    /// Raw-input device handle → (stable key, friendly name). Handles are only valid per session.
    devices: HashMap<isize, (String, String)>,
    names: HashMap<String, String>,
    icon: HICON,
    icon_label: String,
    /// The window that had focus before our menu opened, so explicit choices go to it.
    menu_target: HWND,
    last_fg: HWND,
    /// The keyboard used most recently, also from before a restart (saved to disk).
    last_device: Option<String>,
}

thread_local! {
    // RefCell = runtime-checked mutable borrow. Everything runs on the single UI thread.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` with the app state. Window procedures can be re-entered (e.g. while a menu is open);
/// in that case we simply skip the event instead of panicking.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

impl App {
    fn device(&mut self, h: HANDLE) -> (String, String) {
        if h.is_null() {
            return (INJECTED.into(), INJECTED_NAME.into());
        }
        if let Some(d) = self.devices.get(&(h as isize)) {
            return d.clone();
        }
        let path = raw_device_path(h).unwrap_or_default();
        let key = config::device_key(&path);
        let name = hid_product_name(&config::hid_path_for(&path)).unwrap_or_else(|| {
            if key.starts_with("ACPI") { "Built-in keyboard".into() } else { format!("Keyboard {}", key) }
        });
        self.devices.insert(h as isize, (key.clone(), name.clone()));
        self.names.insert(key.clone(), name.clone());
        (key, name)
    }

    fn name_of(&self, key: &str) -> String {
        self.names.get(key).cloned()
            .or_else(|| self.engine.mappings.get(key).map(|m| m.name.clone()))
            .unwrap_or_else(|| key.to_string())
    }

    /// Save the keyboard in use whenever it changes.
    fn remember_device(&mut self) {
        let Some(d) = &self.engine.current_device else { return };
        if self.last_device.as_ref() == Some(d) {
            return;
        }
        config::save_last(d, &self.name_of(d));
        self.last_device = Some(d.clone());
    }

    fn apply(&mut self, action: Option<Action>) {
        self.remember_device();
        match action {
            Some(Action::Switch(layout)) => unsafe {
                let target = if self.menu_target.is_null() { GetForegroundWindow() } else { self.menu_target };
                PostMessageW(target, WM_INPUTLANGCHANGEREQUEST, 0, layout);
            },
            Some(Action::Learned { device, layout }) => {
                let name = self.name_of(&device);
                if let Some(m) = self.engine.mappings.get_mut(&device) {
                    m.name = name.clone();
                }
                config::save(&self.engine.mappings);
                self.balloon("Keyboard layout remembered", &format!("{} → {}", name, layout_name(layout)));
            }
            None => {}
        }
        self.refresh_tray();
    }

    fn tray_data(&self) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        nid
    }

    fn refresh_tray(&mut self) {
        let label = if self.engine.paused { "||".to_string() } else { self.engine.desired.map(layout_label).unwrap_or("--".into()) };
        if label == self.icon_label {
            return;
        }
        let old = self.icon;
        self.icon = make_icon(&label, self.engine.paused);
        self.icon_label = label;
        let mut nid = self.tray_data();
        nid.uFlags = NIF_ICON | NIF_TIP;
        nid.hIcon = self.icon;
        let layout = self.engine.desired.map(layout_name).unwrap_or("unknown".into());
        let tip = if self.engine.paused { "Keymeleon (paused)".into() } else { format!("Keymeleon: {}", layout) };
        copy_into(&mut nid.szTip, &tip);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
            if !old.is_null() {
                DestroyIcon(old);
            }
        }
    }

    fn add_tray(&mut self) {
        self.icon_label.clear();
        self.icon = make_icon("--", false);
        let mut nid = self.tray_data();
        nid.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = self.icon;
        copy_into(&mut nid.szTip, "Keymeleon");
        unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        self.refresh_tray();
    }

    fn balloon(&self, title: &str, text: &str) {
        let mut nid = self.tray_data();
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
        copy_into(&mut nid.szInfoTitle, title);
        copy_into(&mut nid.szInfo, text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }
}

// ------------------------------------------------------------------------------------------
// Event handlers

unsafe fn on_raw_input(lparam: LPARAM) {
    let mut raw: RAWINPUT = zeroed();
    let mut size = size_of::<RAWINPUT>() as u32;
    let got = GetRawInputData(lparam as HRAWINPUT, RID_INPUT, (&mut raw as *mut RAWINPUT).cast(), &mut size, size_of::<RAWINPUTHEADER>() as u32);
    if got == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD {
        return;
    }
    let kb = raw.data.keyboard;
    if (kb.Flags as u32 & RI_KEY_BREAK) != 0 || kb.VKey == 0xFF {
        return; // key release or fake key: only real key presses count
    }
    let device = raw.header.hDevice;
    with_app(|app| {
        let (key, _) = app.device(device);
        let action = app.engine.on_key(&key, now());
        app.apply(action);
    });
}

fn on_device_arrival(h: HANDLE) {
    with_app(|app| {
        let (key, _) = app.device(h);
        let action = app.engine.on_device_arrival(&key, now());
        app.apply(action);
    });
}

fn on_poll() {
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() {
        return;
    }
    let layout = layout_of_window(fg);
    let shell = is_shell_window(fg);
    with_app(|app| {
        let changed = fg != app.last_fg;
        app.last_fg = fg;
        let action = app.engine.on_poll(layout, changed, shell, now());
        app.apply(action);
    });
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    if hwnd.is_null() {
        return;
    }
    let layout = layout_of_window(hwnd);
    let shell = is_shell_window(hwnd);
    with_app(|app| {
        let action = app.engine.on_foreground_changed(shell, layout, now());
        app.apply(action);
    });
}

/// What each menu command id refers to; built together with the menu.
struct MenuModel {
    layouts: Vec<Layout>,
    learned: Vec<String>,
    device: Option<String>,
}

unsafe fn show_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    let model = with_app(|app| {
        app.menu_target = GetForegroundWindow();
        // Before the first key press after a restart, fall back to the keyboard used last time.
        let current = app.engine.current_device.clone();
        let device = current.clone().or_else(|| app.last_device.clone());
        let mapped = device.as_ref().and_then(|d| app.engine.mappings.get(d)).map(|m| m.layout);
        let header = match (&current, &device) {
            (Some(d), _) => format!("Typing on: {}", app.name_of(d)),
            (None, Some(d)) => format!("Last used: {}", app.name_of(d)),
            (None, None) => "Press a key so I can see your keyboard".into(),
        };
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&header).as_ptr());

        let layouts = installed_layouts();
        let sub = CreatePopupMenu();
        for (i, &l) in layouts.iter().enumerate() {
            let flags = MF_STRING | if mapped == Some(l) { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(sub, flags, ID_LAYOUT_BASE + i, wide(&layout_name(l)).as_ptr());
        }
        let grey = if device.is_none() { MF_GRAYED } else { 0 };
        AppendMenuW(menu, MF_POPUP | grey, sub as usize, wide("Layout for this keyboard").as_ptr());

        let mut learned: Vec<String> = app.engine.mappings.keys().cloned().collect();
        learned.sort();
        let sub2 = CreatePopupMenu();
        if learned.is_empty() {
            AppendMenuW(sub2, MF_STRING | MF_GRAYED, 0, wide("Nothing yet: switch layout once per keyboard").as_ptr());
        }
        for (i, k) in learned.iter().enumerate() {
            let m = &app.engine.mappings[k];
            let text = format!("Forget {} → {}", m.name, layout_name(m.layout));
            AppendMenuW(sub2, MF_STRING, ID_FORGET_BASE + i, wide(&text).as_ptr());
        }
        AppendMenuW(menu, MF_POPUP, sub2 as usize, wide("Remembered keyboards").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        let paused = if app.engine.paused { MF_CHECKED } else { MF_UNCHECKED };
        AppendMenuW(menu, MF_STRING | paused, ID_PAUSE, wide("Pause").as_ptr());
        AppendMenuW(menu, MF_STRING, ID_OPEN_FOLDER, wide("Open settings folder").as_ptr());
        AppendMenuW(menu, MF_STRING, ID_EXIT, wide("Exit").as_ptr());
        MenuModel { layouts, learned, device }
    });
    let Some(model) = model else { return };

    // The borrow on APP is released here, so events can still be handled while the menu is open.
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, null()) as usize;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);

    if cmd == ID_EXIT {
        DestroyWindow(hwnd); // outside with_app, so WM_DESTROY can remove the tray icon
        return;
    }
    with_app(|app| {
        match cmd {
            ID_PAUSE => app.engine.paused = !app.engine.paused,
            ID_OPEN_FOLDER => {
                let dir = config::config_dir();
                let _ = std::fs::create_dir_all(&dir);
                ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&dir.to_string_lossy()).as_ptr(), null(), null(), SW_SHOWNORMAL);
            }
            c if (ID_LAYOUT_BASE..ID_LAYOUT_BASE + model.layouts.len()).contains(&c) => {
                if let Some(d) = &model.device {
                    let layout = model.layouts[c - ID_LAYOUT_BASE];
                    let action = app.engine.assign(d, app.name_of(d), layout, now());
                    config::save(&app.engine.mappings);
                    app.apply(action);
                }
            }
            c if (ID_FORGET_BASE..ID_FORGET_BASE + model.learned.len()).contains(&c) => {
                app.engine.mappings.remove(&model.learned[c - ID_FORGET_BASE]);
                config::save(&app.engine.mappings);
            }
            _ => {}
        }
        app.menu_target = null_mut();
        app.refresh_tray();
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT => {
            on_raw_input(lparam);
            DefWindowProcW(hwnd, msg, wparam, lparam) // required so Windows can clean up the input
        }
        WM_INPUT_DEVICE_CHANGE => {
            if wparam as u32 == GIDC_ARRIVAL {
                on_device_arrival(lparam as HANDLE);
            }
            0
        }
        WM_TIMER => {
            on_poll();
            0
        }
        WM_TRAY => {
            let event = (lparam & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                show_menu(hwnd);
            }
            0
        }
        WM_DESTROY => {
            with_app(|app| {
                let nid = app.tray_data();
                Shell_NotifyIconW(NIM_DELETE, &nid);
            });
            PostQuitMessage(0);
            0
        }
        // Explorer restarted: our tray icon is gone, add it again.
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            with_app(|app| app.add_tray());
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    unsafe {
        // Only one copy may run.
        CreateMutexW(null(), TRUE, wide(r"Local\KeymeleonSingleInstance").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }

        // Draw the menu at the monitor's real DPI; otherwise Windows stretches a 96-DPI bitmap
        // and it looks blurry. Must happen before any window is created.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinstance = GetModuleHandleW(null());
        let class = wide(CLASS_NAME);
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinstance, lpszClassName: class.as_ptr(), ..zeroed() };
        RegisterClassW(&wc);
        // A normal but never-shown window: it receives raw input, timer and tray messages.
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide("Keymeleon").as_ptr(), 0, 0, 0, 0, 0,
            null_mut(), null_mut(), hinstance, null());
        TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);

        let mut names = HashMap::from([(INJECTED.to_string(), INJECTED_NAME.to_string())]);
        let last = config::load_last();
        if let Some((key, name)) = &last {
            names.entry(key.clone()).or_insert_with(|| name.clone());
        }
        APP.with(|cell| {
            *cell.borrow_mut() = Some(App {
                hwnd,
                engine: Engine::new(config::load(), now()),
                devices: HashMap::new(),
                names,
                last_device: last.map(|(key, _)| key),
                icon: null_mut(),
                icon_label: String::new(),
                menu_target: null_mut(),
                last_fg: null_mut(),
            })
        });
        with_app(|app| app.add_tray());

        // Keyboards (usage page 1, usage 6), also while in the background, plus plug/unplug events.
        let rid = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY, hwndTarget: hwnd };
        RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32);
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(on_foreground), 0, 0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        SetTimer(hwnd, TIMER_POLL, 250, None);

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
