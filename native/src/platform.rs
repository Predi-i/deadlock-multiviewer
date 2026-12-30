#[cfg(windows)]
pub fn clipboard_text() -> Option<String> {
    use std::{ptr, slice};
    use windows_sys::Win32::System::{
        DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return None;
        }
        let data = GetClipboardData(13); // CF_UNICODETEXT
        let mut result = None;
        if !data.is_null() {
            let size = (GlobalSize(data) / 2).min(512);
            let unicode = GlobalLock(data).cast::<u16>();
            if !unicode.is_null() {
                let values = slice::from_raw_parts(unicode, size);
                let length = values.iter().position(|&value| value == 0).unwrap_or(size);
                result = String::from_utf16(&values[..length])
                    .ok()
                    .map(|s| s.trim().to_owned());
                GlobalUnlock(data);
            }
        }
        CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
pub fn clipboard_text() -> Option<String> {
    None
}

#[cfg(windows)]
pub fn set_clipboard_text(text: &str) -> bool {
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::GlobalFree,
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        },
    };
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let bytes = wide.len() * 2;
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            CloseClipboard();
            return false;
        }
        let dst = GlobalLock(mem).cast::<u16>();
        if dst.is_null() {
            GlobalFree(mem);
            CloseClipboard();
            return false;
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        GlobalUnlock(mem);
        let ok = !SetClipboardData(13, mem).is_null(); // CF_UNICODETEXT
        if !ok {
            GlobalFree(mem);
        }
        CloseClipboard();
        ok
    }
}

#[cfg(not(windows))]
pub fn set_clipboard_text(_text: &str) -> bool {
    false
}

#[cfg(windows)]
pub fn startup_error(message: &str) {
    use std::ptr;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = crate::APP_NAME.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
pub fn startup_error(_: &str) {}

/// Low-CPU, sub-millisecond accurate sleeper backed by Windows High-Resolution Waitable Timer.
pub struct HighResSleeper {
    #[cfg(windows)]
    timer: isize,
}

impl Default for HighResSleeper {
    fn default() -> Self {
        Self::new()
    }
}

impl HighResSleeper {
    #[cfg(windows)]
    pub fn new() -> Self {
        use std::ptr;
        use windows_sys::Win32::System::Threading::{
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW,
        };
        const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
        let handle = unsafe {
            CreateWaitableTimerExW(
                ptr::null(),
                ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        Self {
            timer: handle as isize,
        }
    }

    #[cfg(not(windows))]
    pub fn new() -> Self {
        Self {}
    }

    pub fn sleep_until(&self, deadline: std::time::Instant) {
        use std::time::Instant;

        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let sleep_for = deadline.saturating_duration_since(now);
        // Sleep directly on the high-resolution waitable timer with zero CPU busy-spin
        // so we never burn a core spinning while Deadlock is running in the foreground.
        #[cfg(windows)]
        if self.timer != 0 {
            use std::ptr;
            use windows_sys::Win32::System::Threading::{
                INFINITE, SetWaitableTimer, WaitForSingleObject,
            };
            // Negative value = relative interval in 100-nanosecond ticks.
            let due_100ns = -((sleep_for.as_nanos() / 100).max(1) as i64);
            let ok = unsafe {
                SetWaitableTimer(
                    self.timer as _,
                    &due_100ns,
                    0,
                    None,
                    ptr::null(),
                    0,
                )
            };
            if ok != 0 {
                unsafe {
                    WaitForSingleObject(self.timer as _, INFINITE);
                }
                return;
            }
        }
        std::thread::sleep(sleep_for);
    }
}

#[cfg(windows)]
impl Drop for HighResSleeper {
    fn drop(&mut self) {
        if self.timer != 0 {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.timer as _);
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn pick_rehearsal_demo() -> anyhow::Result<Option<std::path::PathBuf>> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
            OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        Input::KeyboardAndMouse::GetActiveWindow,
    };

    let filter: Vec<u16> = "Deadlock replay (*.dem)\0*.dem\0\0".encode_utf16().collect();
    let title: Vec<u16> = "Open Deadlock replay (.dem)\0".encode_utf16().collect();
    let mut file = vec![0u16; 32_768];
    let mut options = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrTitle: title.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // These buffers are owned by this thread and outlive the modal picker.
    if unsafe {
        options.hwndOwner = GetActiveWindow();
        GetOpenFileNameW(&mut options)
    } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        anyhow::ensure!(code == 0, "Replay file dialog returned error {code}.");
        return Ok(None);
    }
    let end = file.iter().position(|&value| value == 0).unwrap_or(file.len());
    Ok(Some(OsString::from_wide(&file[..end]).into()))
}

#[cfg(windows)]
pub(crate) fn pick_audio_file() -> anyhow::Result<Option<std::path::PathBuf>> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
            OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        Input::KeyboardAndMouse::GetActiveWindow,
    };

    let filter: Vec<u16> = "Audio files (*.mp3;*.wav)\0*.mp3;*.wav\0All files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Select cue alert sound (.mp3 / .wav)\0".encode_utf16().collect();
    let mut file = vec![0u16; 32_768];
    let mut options = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrTitle: title.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    if unsafe {
        options.hwndOwner = GetActiveWindow();
        GetOpenFileNameW(&mut options)
    } == 0
    {
        let code = unsafe { CommDlgExtendedError() };
        anyhow::ensure!(code == 0, "Audio file dialog returned error {code}.");
        return Ok(None);
    }
    let end = file.iter().position(|&value| value == 0).unwrap_or(file.len());
    Ok(Some(OsString::from_wide(&file[..end]).into()))
}

#[cfg(not(windows))]
pub(crate) fn pick_audio_file() -> anyhow::Result<Option<std::path::PathBuf>> {
    Ok(None)
}

#[cfg(not(windows))]
pub(crate) fn pick_rehearsal_demo() -> anyhow::Result<Option<std::path::PathBuf>> {
    Ok(None)
}

/// Runs the native `.dem` picker off the Bevy main thread so live feeds and the bridge keep running.
pub(crate) fn pick_rehearsal_demo_async()
-> std::sync::mpsc::Receiver<anyhow::Result<Option<std::path::PathBuf>>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("demo-picker".to_owned())
        .spawn(move || {
            let _ = tx.send(pick_rehearsal_demo());
        });
    rx
}

/// Runs the native custom sound picker off the Bevy main thread so live feeds and the bridge keep running.
pub(crate) fn pick_audio_file_async()
-> std::sync::mpsc::Receiver<anyhow::Result<Option<std::path::PathBuf>>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("audio-picker".to_owned())
        .spawn(move || {
            let _ = tx.send(pick_audio_file());
        });
    rx
}

/// Opens a directory in Windows Explorer (best-effort).
#[cfg(windows)]
pub(crate) fn open_folder_in_explorer(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
}

#[cfg(not(windows))]
pub(crate) fn open_folder_in_explorer(_dir: &std::path::Path) {}

/// Returns true if the given Windows Virtual-Key code is currently held down globally,
/// even when Deadlock (or any other fullscreen app) has foreground focus.
#[cfg(windows)]
pub(crate) fn is_global_vk_down(vk: u16) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    if vk == 0 {
        return false;
    }
    unsafe { (GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000) != 0 }
}

#[cfg(not(windows))]
pub(crate) fn is_global_vk_down(_vk: u16) -> bool {
    false
}

/// Scans standard keyboard keys + extra mouse buttons (XButton1/XButton2/Middle)
/// for hotkey capture while rebinding. Excludes LMB/RMB so UI clicks don't rebind.
#[cfg(windows)]
pub(crate) fn poll_any_bindable_vk() -> Option<u16> {
    // Mouse Middle (0x04), XButton1 (0x05), XButton2 (0x06)
    for vk in [0x04u16, 0x05, 0x06] {
        if is_global_vk_down(vk) {
            return Some(vk);
        }
    }
    // Standard keyboard keys (Back..=F24, Oem keys, Numpad, Space, Tab, ISO <> key 0xE2)
    for vk in (0x08u16..=0xDF).chain(std::iter::once(0xE2u16)) {
        // Skip generic Shift/Ctrl/Alt wrappers in favor of specific keys, and skip L/R Win
        if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C) {
            continue;
        }
        if is_global_vk_down(vk) {
            return Some(vk);
        }
    }
    None
}

#[cfg(not(windows))]
pub(crate) fn poll_any_bindable_vk() -> Option<u16> {
    None
}

pub(crate) fn vk_display_name(vk: u16) -> String {
    match vk {
        0 => "Unbound".to_owned(),
        0x04 => "Mouse3".to_owned(),
        0x05 => "Mouse4".to_owned(),
        0x06 => "Mouse5".to_owned(),
        0x08 => "Backspace".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x14 => "CapsLock".to_owned(),
        0x1B => "Esc".to_owned(),
        0x20 => "Space".to_owned(),
        0x21 => "PgUp".to_owned(),
        0x22 => "PgDn".to_owned(),
        0x23 => "End".to_owned(),
        0x24 => "Home".to_owned(),
        0x25 => "Left".to_owned(),
        0x26 => "Up".to_owned(),
        0x27 => "Right".to_owned(),
        0x28 => "Down".to_owned(),
        0x2D => "Ins".to_owned(),
        0x2E => "Del".to_owned(),
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x6A => "Num*".to_owned(),
        0x6B => "Num+".to_owned(),
        0x6D => "Num-".to_owned(),
        0x6E => "Num.".to_owned(),
        0x6F => "Num/".to_owned(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0xA0 => "LShift".to_owned(),
        0xA1 => "RShift".to_owned(),
        0xA2 => "LCtrl".to_owned(),
        0xA3 => "RCtrl".to_owned(),
        0xA4 => "LAlt".to_owned(),
        0xA5 => "RAlt".to_owned(),
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        0xE2 => "<>".to_owned(),
        other => format!("Key(0x{other:02X})"),
    }
}

/// Non-blocking playback of `.mp3` or `.wav` via a single dedicated Windows `winmm.dll`
/// (`mciSendStringW`) worker thread with `volume` in `0..=100`. New cues immediately stop
/// any previous sound so long custom files cannot pile up or leak threads.
#[cfg(windows)]
pub(crate) fn play_sound_file(path: &std::path::Path, volume: u8) {
    if volume == 0 || !path.is_file() {
        return;
    }
    let sender = audio_worker();
    let _ = sender.try_send((path.to_path_buf(), volume.min(100)));
}

#[cfg(windows)]
fn audio_worker() -> &'static std::sync::mpsc::SyncSender<(std::path::PathBuf, u8)> {
    use std::sync::{OnceLock, mpsc};
    static TX: OnceLock<mpsc::SyncSender<(std::path::PathBuf, u8)>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<(std::path::PathBuf, u8)>(4);
        let _ = std::thread::Builder::new()
            .name("cue-audio".to_owned())
            .spawn(move || {
                use std::ptr;
                type MciSendStringW =
                    unsafe extern "system" fn(*const u16, *mut u16, u32, usize) -> u32;
                let Ok(lib) = (unsafe { libloading::Library::new("winmm.dll") }) else {
                    return;
                };
                let Ok(mci) = (unsafe { lib.get::<MciSendStringW>(b"mciSendStringW\0") }) else {
                    return;
                };
                let send = |cmd: &str| -> u32 {
                    let wide: Vec<u16> = cmd.encode_utf16().chain([0]).collect();
                    unsafe { mci(wide.as_ptr(), ptr::null_mut(), 0, 0) }
                };
                let alias = "dmv_cue_active";
                let mut opened_path: Option<std::path::PathBuf> = None;
                while let Ok(mut job) = rx.recv() {
                    // Drain any queued older requests and play only the latest cue.
                    while let Ok(newer) = rx.try_recv() {
                        job = newer;
                    }
                    let (path, volume) = job;
                    let mci_vol = (u32::from(volume) * 10).min(1000);
                    let mut ready = opened_path.as_ref() == Some(&path);
                    if ready {
                        let _ = send(&format!("stop {alias}"));
                        let _ = send(&format!("setaudio {alias} volume to {mci_vol}"));
                        if send(&format!("play {alias} from 0")) == 0 {
                            continue;
                        }
                        ready = false;
                    }
                    if !ready {
                        let _ = send(&format!("stop {alias}"));
                        let _ = send(&format!("close {alias}"));
                        opened_path = None;
                        let p_str = short_or_lossy_path(&path).replace('"', "");
                        let open_cmd = format!("open \"{p_str}\" type mpegvideo alias {alias}");
                        if send(&open_cmd) != 0 {
                            let open_fb = format!("open \"{p_str}\" alias {alias}");
                            if send(&open_fb) != 0 {
                                continue;
                            }
                        }
                        opened_path = Some(path);
                        let _ = send(&format!("setaudio {alias} volume to {mci_vol}"));
                        let _ = send(&format!("play {alias} from 0"));
                    }
                }
                let _ = send(&format!("close {alias}"));
            });
        tx
    })
}

/// Uses Win32 `GetShortPathNameW` (when available on the volume) so legacy MCI drivers
/// handle non-ANSI Unicode characters and long paths cleanly.
#[cfg(windows)]
fn short_or_lossy_path(path: &std::path::Path) -> String {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    type GetShortPathNameW = unsafe extern "system" fn(*const u16, *mut u16, u32) -> u32;
    if let Ok(k32) = unsafe { libloading::Library::new("kernel32.dll") }
        && let Ok(func) = unsafe { k32.get::<GetShortPathNameW>(b"GetShortPathNameW\0") }
    {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut buf = vec![0u16; 1024];
        let len = unsafe { func(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len > 0 && len < buf.len() {
            return std::ffi::OsString::from_wide(&buf[..len])
                .to_string_lossy()
                .into_owned();
        }
    }
    path.to_string_lossy().into_owned()
}

#[cfg(not(windows))]
pub(crate) fn play_sound_file(_path: &std::path::Path, _volume: u8) {}

/// Returns true if the logical primary (`right = false`) or secondary (`right = true`)
/// mouse button is physically pressed, respecting Windows left-handed button swap.
#[cfg(windows)]
pub(crate) fn is_logical_mouse_button_down(right: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 };
    let vk = if right ^ swapped { 0x02u16 } else { 0x01u16 };
    is_global_vk_down(vk)
}

#[cfg(not(windows))]
pub(crate) fn is_logical_mouse_button_down(_right: bool) -> bool {
    false
}

#[cfg(windows)]
mod no_activate {
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{
            CallWindowProcW, DefWindowProcW, EnumWindows, GWLP_WNDPROC, GetCursorPos,
            GetWindowInfo, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, HTCLIENT,
            IsWindowVisible, MA_NOACTIVATE, SetWindowLongPtrW, WINDOWINFO, WM_MOUSEACTIVATE,
            WNDPROC,
        },
    };

    static SUBCLASSED_HWND: AtomicIsize = AtomicIsize::new(0);
    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);
    static ENABLED: AtomicBool = AtomicBool::new(false);
    static HEADER_BOTTOM_PX: AtomicI32 = AtomicI32::new(48);

    struct FindWindowCtx {
        pid: u32,
        title: Vec<u16>,
        found: HWND,
    }

    unsafe extern "system" fn enum_window_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        let ctx = unsafe { &mut *(lparam as *mut FindWindowCtx) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid != ctx.pid {
            return 1;
        }
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut buf = [0u16; 128];
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len > 0 && &buf[..len as usize] == ctx.title.as_slice() {
            ctx.found = hwnd;
            return 0;
        }
        1
    }

    unsafe extern "system" fn grid_no_activate_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_MOUSEACTIVATE && ENABLED.load(Ordering::Relaxed) {
            let hit_test = (lparam as usize & 0xFFFF) as u32;
            if hit_test == HTCLIENT {
                let mut pt = POINT { x: 0, y: 0 };
                let mut wi = WINDOWINFO {
                    cbSize: std::mem::size_of::<WINDOWINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetCursorPos(&mut pt) != 0 && GetWindowInfo(hwnd, &mut wi) != 0 } {
                    let client_y = pt.y - wi.rcClient.top;
                    if client_y >= HEADER_BOTTOM_PX.load(Ordering::Relaxed) {
                        return MA_NOACTIVATE as LRESULT;
                    }
                }
            }
        }
        let prev = ORIG_WNDPROC.load(Ordering::Acquire);
        if prev != 0 {
            let orig: WNDPROC = Some(unsafe {
                std::mem::transmute::<
                    isize,
                    unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                >(prev)
            });
            return unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) };
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub(crate) fn install(window_title: &str) -> bool {
        if SUBCLASSED_HWND.load(Ordering::Acquire) != 0 {
            return true;
        }
        let mut ctx = FindWindowCtx {
            pid: unsafe { GetCurrentProcessId() },
            title: window_title.encode_utf16().collect(),
            found: std::ptr::null_mut(),
        };
        unsafe {
            EnumWindows(Some(enum_window_cb), &mut ctx as *mut FindWindowCtx as LPARAM);
        }
        if ctx.found.is_null() {
            return false;
        }
        let new_proc = grid_no_activate_wndproc as *const () as isize;
        let current = unsafe { GetWindowLongPtrW(ctx.found, GWLP_WNDPROC) };
        if current == 0 || current == new_proc {
            return current == new_proc;
        }
        ORIG_WNDPROC.store(current, Ordering::Release);
        let prev = unsafe { SetWindowLongPtrW(ctx.found, GWLP_WNDPROC, new_proc) };
        if prev == 0 {
            ORIG_WNDPROC.store(0, Ordering::Release);
            return false;
        }
        ORIG_WNDPROC.store(prev, Ordering::Release);
        SUBCLASSED_HWND.store(ctx.found as isize, Ordering::Release);
        apply_window_icon(ctx.found);
        true
    }

    fn apply_window_icon(hwnd: HWND) {
        const IMAGE_ICON: u32 = 1;
        const LR_DEFAULTCOLOR: u32 = 0x0000_0000;
        const LR_SHARED: u32 = 0x0000_8000;
        const WM_SETICON: u32 = 0x0080;
        const ICON_SMALL: WPARAM = 0;
        const ICON_BIG: WPARAM = 1;
        const SM_CXICON: i32 = 11;
        const SM_CYICON: i32 = 12;
        const SM_CXSMICON: i32 = 49;
        const SM_CYSMICON: i32 = 50;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleW(lp_module_name: *const u16) -> *mut core::ffi::c_void;
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetSystemMetrics(n_index: i32) -> i32;
            fn LoadImageW(
                h_inst: *mut core::ffi::c_void,
                name: *const u16,
                img_type: u32,
                cx: i32,
                cy: i32,
                fu_load: u32,
            ) -> *mut core::ffi::c_void;
            fn SendMessageW(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
        }

        unsafe {
            let hinst = GetModuleHandleW(std::ptr::null());
            if hinst.is_null() {
                return;
            }
            let res_id = 1usize as *const u16;
            let big = LoadImageW(
                hinst,
                res_id,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXICON),
                GetSystemMetrics(SM_CYICON),
                LR_DEFAULTCOLOR | LR_SHARED,
            );
            if !big.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG, big as LPARAM);
            }
            let small = LoadImageW(
                hinst,
                res_id,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR | LR_SHARED,
            );
            if !small.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small as LPARAM);
            }
        }
    }

    pub(crate) fn update(enabled: bool, header_bottom_px: i32) {
        HEADER_BOTTOM_PX.store(header_bottom_px.max(0), Ordering::Relaxed);
        ENABLED.store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn hwnd() -> HWND {
        SUBCLASSED_HWND.load(Ordering::Acquire) as HWND
    }
}

/// Returns the refresh rate (Hz) of the display currently hosting the main window,
/// or `None` if unavailable. Used to avoid VSync + software sleeper harmonic halving
/// (e.g. dropping to 30 FPS on a 60 Hz monitor under `PresentMode::Fifo`).
#[cfg(windows)]
pub(crate) fn window_monitor_refresh_hz() -> Option<u32> {
    let hwnd = no_activate::hwnd();
    if hwnd.is_null() {
        return None;
    }
    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const ENUM_CURRENT_SETTINGS: u32 = u32::MAX;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    struct MonitorInfoExW {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
        sz_device: [u16; 32],
    }
    #[repr(C)]
    struct DevModeW {
        dm_device_name: [u16; 32],
        dm_spec_version: u16,
        dm_driver_version: u16,
        dm_size: u16,
        dm_driver_extra: u16,
        dm_fields: u32,
        _pad_union: [u8; 16],
        dm_color: i16,
        dm_duplex: i16,
        dm_y_resolution: i16,
        dm_tt_option: i16,
        dm_collate: i16,
        dm_form_name: [u16; 32],
        dm_log_pixels: u16,
        dm_bits_per_pel: u32,
        dm_pels_width: u32,
        dm_pels_height: u32,
        dm_display_flags: u32,
        dm_display_frequency: u32,
        _tail: [u32; 8],
    }

    const _: () = assert!(std::mem::size_of::<DevModeW>() == 220);

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MonitorFromWindow(hwnd: *mut core::ffi::c_void, dw_flags: u32) -> *mut core::ffi::c_void;
        fn GetMonitorInfoW(hmonitor: *mut core::ffi::c_void, lpmi: *mut MonitorInfoExW) -> i32;
        fn EnumDisplaySettingsW(
            lpsz_device_name: *const u16,
            i_mode_num: u32,
            lp_dev_mode: *mut DevModeW,
        ) -> i32;
    }

    unsafe {
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.is_null() {
            return None;
        }
        let mut info: MonitorInfoExW = std::mem::zeroed();
        info.cb_size = std::mem::size_of::<MonitorInfoExW>() as u32;
        if GetMonitorInfoW(hmon, &mut info) == 0 {
            return None;
        }
        let mut dm: DevModeW = std::mem::zeroed();
        dm.dm_size = std::mem::size_of::<DevModeW>() as u16;
        if EnumDisplaySettingsW(info.sz_device.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) == 0 {
            return None;
        }
        (dm.dm_display_frequency >= 24 && dm.dm_display_frequency <= 1000)
            .then_some(dm.dm_display_frequency)
    }
}

#[cfg(all(test, windows))]
fn primary_monitor_refresh_hz_for_test() -> Option<u32> {
    const ENUM_CURRENT_SETTINGS: u32 = u32::MAX;
    #[repr(C)]
    struct DevModeW {
        dm_device_name: [u16; 32],
        dm_spec_version: u16,
        dm_driver_version: u16,
        dm_size: u16,
        dm_driver_extra: u16,
        dm_fields: u32,
        _pad_union: [u8; 16],
        dm_color: i16,
        dm_duplex: i16,
        dm_y_resolution: i16,
        dm_tt_option: i16,
        dm_collate: i16,
        dm_form_name: [u16; 32],
        dm_log_pixels: u16,
        dm_bits_per_pel: u32,
        dm_pels_width: u32,
        dm_pels_height: u32,
        dm_display_flags: u32,
        dm_display_frequency: u32,
        _tail: [u32; 8],
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumDisplaySettingsW(
            lpsz_device_name: *const u16,
            i_mode_num: u32,
            lp_dev_mode: *mut DevModeW,
        ) -> i32;
    }
    unsafe {
        let mut dm: DevModeW = std::mem::zeroed();
        dm.dm_size = std::mem::size_of::<DevModeW>() as u16;
        (EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) != 0
            && dm.dm_display_frequency >= 24)
            .then_some(dm.dm_display_frequency)
    }
}

#[cfg(not(windows))]
pub(crate) fn window_monitor_refresh_hz() -> Option<u32> {
    None
}

/// Subclasses the primary window on Windows so clicks in the camera grid return
/// `MA_NOACTIVATE` and switch Deadlock cameras without stealing foreground focus.
/// Must be called from the main UI thread.
#[cfg(windows)]
pub(crate) fn install_grid_no_activate(window_title: &str) -> bool {
    no_activate::install(window_title)
}

#[cfg(not(windows))]
pub(crate) fn install_grid_no_activate(_window_title: &str) -> bool {
    true
}

#[cfg(windows)]
pub(crate) fn set_grid_no_activate(enabled: bool, header_bottom_px: i32) {
    no_activate::update(enabled, header_bottom_px);
}

#[cfg(not(windows))]
pub(crate) fn set_grid_no_activate(_enabled: bool, _header_bottom_px: i32) {}

#[cfg(windows)]
fn is_process_running_by_names(targets: &[&str]) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> HANDLE;
        fn Process32FirstW(h_snapshot: HANDLE, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: HANDLE, lppe: *mut ProcessEntry32W) -> i32;
    }

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: ProcessEntry32W = std::mem::zeroed();
        entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut found = false;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.sz_exe_file.len());
                let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]);
                if targets.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

/// Opts the process out of Windows 11 Efficiency Mode / EcoQoS background throttling
/// so Multiviewer keeps steady frame pacing on a secondary monitor while Deadlock is focused.
#[cfg(windows)]
pub(crate) fn disable_background_power_throttling() {
    const PROCESS_POWER_THROTTLING: u32 = 4;
    const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
    const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;

    #[repr(C)]
    struct ProcessPowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn SetProcessInformation(
            h_process: *mut core::ffi::c_void,
            process_information_class: u32,
            process_information: *const core::ffi::c_void,
            process_information_size: u32,
        ) -> i32;
    }

    let state = ProcessPowerThrottlingState {
        version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        control_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        state_mask: 0,
    };
    unsafe {
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            PROCESS_POWER_THROTTLING,
            (&state as *const ProcessPowerThrottlingState).cast(),
            std::mem::size_of::<ProcessPowerThrottlingState>() as u32,
        );
    }
}

#[cfg(not(windows))]
pub(crate) fn disable_background_power_throttling() {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GpuSchedulingPriority {
    Normal,
    Boosted,
}

/// Adjusts the process WDDM GPU scheduling priority class via `gdi32!D3DKMTSetProcessSchedulingPriorityClass`.
///
/// Under Windows 10/11 HAGS (`HwSchMode = 2`), a foreground game saturating the GPU at 99%
/// starves normal-priority background windows on a second monitor down to 5–7 FPS.
/// Elevating our capped 60 FPS preview process to `REALTIME` (with graceful fallback to
/// `HIGH` / `ABOVE_NORMAL`) lets the GPU scheduler grant our brief preview slices reliably
/// while leaving the vast majority of the GPU for Deadlock. Must be called after the GPU
/// device is initialized (`dxgkrnl` rejects pre-device calls with `STATUS_INVALID_PARAMETER`).
#[cfg(windows)]
pub(crate) fn set_gpu_scheduling_priority(target: GpuSchedulingPriority) -> Option<u32> {
    const D3DKMT_NORMAL: u32 = 2;
    const D3DKMT_ABOVE_NORMAL: u32 = 3;
    const D3DKMT_HIGH: u32 = 4;
    const D3DKMT_REALTIME: u32 = 5;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn D3DKMTSetProcessSchedulingPriorityClass(
            h_process: *mut core::ffi::c_void,
            priority: u32,
        ) -> u32;
    }

    let candidates: &[u32] = match target {
        GpuSchedulingPriority::Normal => &[D3DKMT_NORMAL],
        GpuSchedulingPriority::Boosted => &[D3DKMT_REALTIME, D3DKMT_HIGH, D3DKMT_ABOVE_NORMAL],
    };
    let proc_handle = unsafe { GetCurrentProcess() };
    for &class in candidates {
        let status = unsafe { D3DKMTSetProcessSchedulingPriorityClass(proc_handle, class) };
        if status == 0 {
            return Some(class);
        }
    }
    None
}

#[cfg(not(windows))]
pub(crate) fn set_gpu_scheduling_priority(_target: GpuSchedulingPriority) -> Option<u32> {
    None
}

pub(crate) fn gpu_priority_label(class: Option<u32>) -> &'static str {
    match class {
        Some(0) => "idle",
        Some(1) => "below_normal",
        Some(2) => "normal",
        Some(3) => "above_normal",
        Some(4) => "high",
        Some(5) => "realtime",
        Some(_) => "custom",
        None => "default",
    }
}

/// Returns true if the Deadlock game client (`deadlock.exe` / legacy `project8.exe`) is running.
#[cfg(windows)]
pub(crate) fn is_deadlock_running() -> bool {
    is_process_running_by_names(&["deadlock.exe", "project8.exe"])
}

#[cfg(not(windows))]
pub(crate) fn is_deadlock_running() -> bool {
    false
}

/// Returns the per-user writable data directory (`%LOCALAPPDATA%\DeadlockMultiviewer`),
/// or the executable's own directory when portable mode (`portable.txt` next to the `.exe`)
/// is explicitly enabled.
pub(crate) fn user_data_dir() -> std::path::PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    resolve_user_data_dir(
        exe_dir.as_deref(),
        std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).as_deref(),
    )
}

fn resolve_user_data_dir(
    exe_dir: Option<&std::path::Path>,
    local_app_data: Option<&std::path::Path>,
) -> std::path::PathBuf {
    if let Some(dir) = exe_dir
        && (dir.join("portable.txt").is_file() || dir.join(".portable").is_file())
    {
        return dir.to_path_buf();
    }
    if let Some(local) = local_app_data
        && !local.as_os_str().is_empty()
    {
        return local.join("DeadlockMultiviewer");
    }
    exe_dir
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// Opens an `https://` or `http://` URL in the user's default browser.
#[cfg(windows)]
pub(crate) fn open_url(url: &str) -> bool {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return false;
    }
    use std::ptr;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }
    let op: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = url.encode_utf16().chain([0]).collect();
    let res = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    res > 32
}

#[cfg(not(windows))]
pub(crate) fn open_url(_url: &str) -> bool {
    false
}

#[cfg(all(test, windows))]
mod process_tests {
    use super::*;

    #[test]
    fn toolhelp_process_check_finds_current_exe_and_rejects_nonexistent() {
        let current = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .expect("current exe name");
        assert!(is_process_running_by_names(&[current.as_str()]));
        assert!(!is_process_running_by_names(&[
            "definitely_not_a_real_process_dmv_99999.exe"
        ]));
    }

    #[test]
    fn user_data_dir_defaults_to_localappdata_and_honors_portable_marker() {
        let base = std::env::temp_dir().join(format!("dmv_data_dir_{}", std::process::id()));
        let exe_dir = base.join("app");
        let local = base.join("local");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&local).unwrap();

        assert_eq!(
            resolve_user_data_dir(Some(&exe_dir), Some(&local)),
            local.join("DeadlockMultiviewer")
        );

        std::fs::write(exe_dir.join("portable.txt"), b"").unwrap();
        assert_eq!(resolve_user_data_dir(Some(&exe_dir), Some(&local)), exe_dir);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn enum_display_settings_reads_valid_refresh_rate() {
        let hz = primary_monitor_refresh_hz_for_test().expect("primary display Hz");
        assert!((24..=1000).contains(&hz), "unexpected Hz: {hz}");
    }

    #[test]
    fn power_throttling_opt_out_and_gpu_priority_do_not_panic() {
        disable_background_power_throttling();
        let class = set_gpu_scheduling_priority(GpuSchedulingPriority::Normal);
        assert!(class.is_none() || class == Some(2));
        assert_eq!(gpu_priority_label(Some(5)), "realtime");
        assert_eq!(gpu_priority_label(Some(2)), "normal");
        assert_eq!(gpu_priority_label(None), "default");
    }
}
