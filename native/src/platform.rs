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

/// Lower process CPU priority so a simultaneously running Deadlock client always wins P-cores.
#[cfg(windows)]
pub fn lower_process_priority() {
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass,
    };
    unsafe {
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}

#[cfg(not(windows))]
pub fn lower_process_priority() {}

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
