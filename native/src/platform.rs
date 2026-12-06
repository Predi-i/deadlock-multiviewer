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
