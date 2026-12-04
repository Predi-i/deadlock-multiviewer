#[cfg(windows)]
pub fn take(slot: u8) -> Result<(), &'static str> {
    use std::{mem::size_of, ptr, thread, time::Duration};
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
            SendInput, VK_F1, VK_HOME, VK_INSERT,
        },
        WindowsAndMessaging::{
            FindWindowW, GetForegroundWindow, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
        },
    };

    let title: Vec<u16> = "Deadlock\0".encode_utf16().collect();
    let window = unsafe { FindWindowW(ptr::null(), title.as_ptr()) };
    if window.is_null() {
        return Err("Open Deadlock in spectator mode before taking a camera");
    }
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        if GetForegroundWindow() != window {
            SetForegroundWindow(window);
            thread::sleep(Duration::from_millis(45));
        }
        if GetForegroundWindow() != window {
            return Err("Windows could not focus Deadlock");
        }
        let keys = [
            VK_F1,
            VK_F1 + 1,
            VK_F1 + 2,
            VK_F1 + 3,
            VK_F1 + 4,
            VK_HOME,
            VK_F1 + 7,
            VK_F1 + 8,
            VK_F1 + 9,
            VK_F1 + 10,
            VK_F1 + 11,
            VK_INSERT,
        ];
        let key = keys[usize::from(slot - 1)];
        let extended = if matches!(key, VK_HOME | VK_INSERT) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
        let inputs = [0, KEYEVENTF_KEYUP].map(|flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: flags | extended,
                    ..std::mem::zeroed()
                },
            },
        });
        if SendInput(2, inputs.as_ptr(), size_of::<INPUT>() as i32) != 2 {
            return Err("Windows rejected the spectator hotkey");
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn take(_: u8) -> Result<(), &'static str> {
    Err("Spectator hotkeys require Windows")
}

#[cfg(windows)]
pub fn copy_setup() -> Result<(), &'static str> {
    use std::{
        io::Write,
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let binds = include_str!("../spectator.cfg")
        .lines()
        .collect::<Vec<_>>()
        .join("; ");
    let mut process = Command::new("clip.exe")
        .creation_flags(0x0800_0000)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| "Could not open the Windows clipboard")?;
    process
        .stdin
        .take()
        .ok_or("Could not open the Windows clipboard")?
        .write_all(binds.as_bytes())
        .map_err(|_| "Could not copy spectator bindings")?;
    if process.wait().is_ok_and(|status| status.success()) {
        Ok(())
    } else {
        Err("Could not copy spectator bindings")
    }
}

#[cfg(windows)]
pub fn match_from_clipboard() -> Option<String> {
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
            let size = (GlobalSize(data) / 2).min(128);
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
        result.filter(|s| !s.is_empty() && s.len() <= 15 && s.bytes().all(|b| b.is_ascii_digit()))
    }
}

#[cfg(not(windows))]
pub fn copy_setup() -> Result<(), &'static str> {
    Err("Clipboard setup requires Windows")
}

#[cfg(not(windows))]
pub fn match_from_clipboard() -> Option<String> {
    None
}

#[cfg(windows)]
pub fn startup_error(message: &str) {
    use std::ptr;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "Deadlock Director".encode_utf16().chain([0]).collect();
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
