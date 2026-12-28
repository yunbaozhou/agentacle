//! A classic Windows console can be focused by its own live session marker.
//! ConPTY hosts expose a hidden proxy handle, not the user's terminal tab.
pub struct TerminalSession {
    pub id: String,
    #[cfg(windows)]
    hwnd: isize,
}

impl TerminalSession {
    pub fn register() -> Self {
        let id = format!(
            "cli-session-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        );
        #[cfg(windows)]
        {
            let hwnd = unsafe { GetConsoleWindow() };
            if hwnd != 0 && unsafe { IsWindowVisible(hwnd) } != 0 {
                let key = format!("{id}-{hwnd}");
                if unsafe { SetPropW(hwnd, wide(&key).as_ptr(), 1) } != 0 {
                    return Self { id: key, hwnd };
                }
            }
            Self { id, hwnd: 0 }
        }
        #[cfg(not(windows))]
        Self { id }
    }

    pub fn is_live(id: &str) -> bool {
        #[cfg(windows)]
        return Self::live_window(id).is_some();
        #[cfg(not(windows))]
        {
            let _ = id;
            false
        }
    }

    #[cfg(windows)]
    fn live_window(id: &str) -> Option<isize> {
        let rest = id.strip_prefix("cli-session-")?;
        if rest.len() > 65 || !rest.bytes().all(|b| b == b'-' || b.is_ascii_digit()) {
            return None;
        }
        let hwnd = rest.split('-').nth(2)?.parse::<isize>().ok()?;
        // Do not reuse a window handle after the original console closed.
        unsafe {
            (GetPropW(hwnd, wide(id).as_ptr()) == 1 && IsWindowVisible(hwnd) != 0).then_some(hwnd)
        }
    }

    #[cfg(windows)]
    pub fn focus(id: &str) -> bool {
        let Some(hwnd) = Self::live_window(id) else {
            return false;
        };
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, 9);
            }
            SetForegroundWindow(hwnd) != 0
        }
    }
    #[cfg(not(windows))]
    pub fn focus(_: &str) -> bool {
        false
    }
}

#[cfg(windows)]
fn wide(id: &str) -> Vec<u16> {
    id.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
impl Drop for TerminalSession {
    fn drop(&mut self) {
        if self.hwnd != 0 {
            unsafe {
                RemovePropW(self.hwnd, wide(&self.id).as_ptr());
            }
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetConsoleWindow() -> isize;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn SetPropW(hwnd: isize, name: *const u16, value: isize) -> i32;
    fn RemovePropW(hwnd: isize, name: *const u16) -> isize;
    fn GetPropW(hwnd: isize, name: *const u16) -> isize;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn ShowWindowAsync(hwnd: isize, command: i32) -> i32;
}
