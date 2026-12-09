//! Optional, toggleable Windows debug console with an in-memory log buffer.
//!
//! Because `app.exe` uses `windows_subsystem = "windows"`, launching the app
//! shows no console window by default. Users can open/hide a debug console at
//! any time from the Settings / Import screen (or by passing `--console`), and
//! previously recorded log lines are immediately replayed into the console.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

const MAX_BUFFERED_LINES: usize = 250;

static LOG_BUFFER: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn buffer() -> &'static Mutex<VecDeque<String>> {
    LOG_BUFFER.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_BUFFERED_LINES)))
}

/// Record a diagnostic line into the ring buffer and mirror it to the debug
/// console if one is currently open.
pub fn log_line(msg: impl AsRef<str>) {
    let line = format!("[{}] {}", forge_core::tree::local_now_str(), msg.as_ref());
    if let Ok(mut buf) = buffer().lock() {
        if buf.len() >= MAX_BUFFERED_LINES {
            buf.pop_front();
        }
        buf.push_back(line.clone());
    }
    #[cfg(windows)]
    win::write_if_allocated(&line);
    #[cfg(not(windows))]
    eprintln!("{line}");
}

/// Show or hide the optional Windows debug console. Returns the new visibility.
pub fn set_visible(visible: bool) -> bool {
    #[cfg(windows)]
    {
        win::set_visible(visible)
    }
    #[cfg(not(windows))]
    {
        let _ = visible;
        false
    }
}

/// Returns whether the debug console is currently visible.
#[allow(dead_code)]
pub fn is_visible() -> bool {
    #[cfg(windows)]
    {
        win::is_visible()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod win {
    use super::buffer;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    const SW_HIDE: i32 = 0;
    const SW_SHOW: i32 = 5;
    const SC_CLOSE: u32 = 0xF060;
    const MF_BYCOMMAND: u32 = 0x0000;
    const STD_OUTPUT_HANDLE: u32 = (-11_i32) as u32;

    static CONSOLE_ALLOCATED: AtomicBool = AtomicBool::new(false);
    static CONSOLE_VISIBLE: AtomicBool = AtomicBool::new(false);

    #[link(name = "kernel32")]
    extern "system" {
        fn AllocConsole() -> i32;
        fn GetConsoleWindow() -> *mut c_void;
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn SetConsoleTitleW(lp_console_title: *const u16) -> i32;
        fn WriteConsoleW(
            h_console_output: *mut c_void,
            lp_buffer: *const u16,
            n_number_of_chars_to_write: u32,
            lp_number_of_chars_written: *mut u32,
            lp_reserved: *mut c_void,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn ShowWindow(hwnd: *mut c_void, n_cmd_show: i32) -> i32;
        fn GetSystemMenu(hwnd: *mut c_void, b_revert: i32) -> *mut c_void;
        fn DeleteMenu(hmenu: *mut c_void, u_position: u32, u_flags: u32) -> i32;
    }

    fn write_raw(line: &str) {
        let mut wide: Vec<u16> = line.encode_utf16().collect();
        wide.push(b'\r' as u16);
        wide.push(b'\n' as u16);
        // SAFETY: `GetStdHandle` and `WriteConsoleW` are standard Win32 calls;
        // `wide` lives across the call and its exact UTF-16 length is passed.
        unsafe {
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            if handle.is_null() || handle as isize == -1 {
                return;
            }
            let mut written: u32 = 0;
            let _ = WriteConsoleW(
                handle,
                wide.as_ptr(),
                wide.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            );
        }
    }

    pub fn write_if_allocated(line: &str) {
        if CONSOLE_ALLOCATED.load(Ordering::Acquire) {
            write_raw(line);
        }
    }

    pub fn is_visible() -> bool {
        CONSOLE_VISIBLE.load(Ordering::Acquire)
    }

    pub fn set_visible(visible: bool) -> bool {
        if visible {
            let newly_allocated = if !CONSOLE_ALLOCATED.load(Ordering::Acquire) {
                // SAFETY: Standard Win32 console allocation and window styling.
                unsafe {
                    let mut hwnd = GetConsoleWindow();
                    if hwnd.is_null() {
                        if AllocConsole() == 0 {
                            return false;
                        }
                        hwnd = GetConsoleWindow();
                    }
                    if !hwnd.is_null() {
                        // Disable the console [X] button so closing it cannot terminate the GUI.
                        let menu = GetSystemMenu(hwnd, 0);
                        if !menu.is_null() {
                            let _ = DeleteMenu(menu, SC_CLOSE, MF_BYCOMMAND);
                        }
                        let mut title: Vec<u16> =
                            "Grandmaster Forge — Debug Console".encode_utf16().collect();
                        title.push(0);
                        let _ = SetConsoleTitleW(title.as_ptr());
                    }
                }
                CONSOLE_ALLOCATED.store(true, Ordering::Release);
                true
            } else {
                false
            };

            // SAFETY: `GetConsoleWindow` + `ShowWindow` are standard Win32 calls.
            unsafe {
                let hwnd = GetConsoleWindow();
                if !hwnd.is_null() {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
            }
            CONSOLE_VISIBLE.store(true, Ordering::Release);

            if newly_allocated {
                write_raw(
                    "=== Grandmaster Forge Debug Console (use 'Hide Console' in app to close) ===",
                );
                if let Ok(buf) = buffer().lock() {
                    for line in buf.iter() {
                        write_raw(line);
                    }
                }
            }
            true
        } else {
            if CONSOLE_ALLOCATED.load(Ordering::Acquire) {
                // SAFETY: Hides the already-allocated console window without killing the process.
                unsafe {
                    let hwnd = GetConsoleWindow();
                    if !hwnd.is_null() {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
            }
            CONSOLE_VISIBLE.store(false, Ordering::Release);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_line_buffers_and_caps_entries() {
        log_line("console test entry");
        let buf = buffer().lock().expect("log buffer lock");
        assert!(buf.iter().any(|l| l.contains("console test entry")));
        assert!(buf.len() <= MAX_BUFFERED_LINES);
    }
}
