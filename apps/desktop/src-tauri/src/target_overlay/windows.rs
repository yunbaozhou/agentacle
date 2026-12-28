//! Foreground tracking and non-activating placement in physical screen pixels.

use super::Frame;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
#[repr(C)]
pub(super) struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[link(name = "user32")]
extern "system" {
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn IsIconic(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn GetDpiForWindow(hwnd: isize) -> u32;
    fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn QueryFullProcessImageNameW(handle: isize, flags: u32, name: *mut u16, len: *mut u32) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

pub(super) fn foreground() -> Option<isize> {
    unsafe {
        let hwnd = GetForegroundWindow();
        (hwnd != 0 && IsIconic(hwnd) == 0 && IsWindowVisible(hwnd) != 0).then_some(hwnd)
    }
}

pub(super) fn matches(hwnd: isize, exe: &str) -> bool {
    let mut pid = 0;
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
        let process = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        if process == 0 {
            return false;
        }
        let ok = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return false;
        }
    }
    String::from_utf16_lossy(&name[..len as usize])
        .rsplit('\\')
        .next()
        .is_some_and(|file| file.eq_ignore_ascii_case(exe))
}

pub(super) fn bounds(hwnd: isize) -> Option<(Rect, u32)> {
    let mut rect = Rect::default();
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        (dpi != 0 && GetWindowRect(hwnd, &mut rect) != 0).then_some((rect, dpi))
    }
}

// HWND_TOP with SWP_NOACTIVATE can leave a background process's window behind
// the foreground app. Only track() may show the pet, while its client is active.
pub(super) fn position(hwnd: isize, frame: Option<Frame>) -> bool {
    const HWND_TOPMOST: isize = -1;
    const NO_ACTIVATE: u32 = 0x0010;
    const SHOW: u32 = 0x0040;
    const HIDE_NO_MOVE_SIZE_OR_Z: u32 = 0x0080 | 0x0001 | 0x0002 | 0x0004;
    unsafe {
        match frame {
            Some(f) => {
                SetWindowPos(hwnd, HWND_TOPMOST, f.x, f.y, f.width, f.height, NO_ACTIVATE | SHOW) != 0
            }
            None => SetWindowPos(hwnd, 0, 0, 0, 0, 0, NO_ACTIVATE | HIDE_NO_MOVE_SIZE_OR_Z) != 0,
        }
    }
}
