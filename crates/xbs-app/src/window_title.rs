//! Put the tool's own name on the window the title creates.
//!
//! Double-clicked inside a package, `Inspector.exe` launches the title; the
//! only window on screen is the title's, captioned with a development name
//! ("Americas"), so nothing shows that the launch came from this tool. The
//! caption is replaced with this tool's own name, and the console window is
//! renamed too.
//!
//! The replacement goes through the wide API on purpose. `SetWindowTextA`
//! takes the system ANSI code page, so a caption containing any character
//! outside it (the em dash this file used to append before the title's name)
//! arrives as the UTF-8 bytes of that character — visible to the user as two
//! stray glyphs beside the name. There is nothing to append either: the
//! title's own development name is not what the window is documenting, so the
//! caption is the tool's name and nothing else.

use std::sync::atomic::{AtomicU32, Ordering};

const CAPTION: &str = "XBOX-Inspector v0.4.0";

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(
        callback: Option<unsafe extern "system" fn(*mut u8, isize) -> i32>,
        lparam: isize,
    ) -> i32;
    fn GetWindowThreadProcessId(window: *mut u8, pid: *mut u32) -> u32;
    fn GetWindowTextW(window: *mut u8, text: *mut u16, max: i32) -> i32;
    fn SetWindowTextW(window: *mut u8, text: *const u16) -> i32;
    fn IsWindowVisible(window: *mut u8) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn SetConsoleTitleW(title: *const u16);
}

static TARGET: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn visit(window: *mut u8, _: isize) -> i32 {
    let target = TARGET.load(Ordering::Relaxed);
    if target == 0 || window.is_null() {
        return 1;
    }
    let mut owner = 0u32;
    unsafe { GetWindowThreadProcessId(window, &mut owner) };
    if owner != target || unsafe { IsWindowVisible(window) } == 0 {
        return 1;
    }
    let mut text = [0u16; 260];
    let n = unsafe { GetWindowTextW(window, text.as_mut_ptr(), 260) } as usize;
    let current = String::from_utf16_lossy(&text[..n.min(259)]);
    if current == CAPTION {
        return 1;
    }
    let wide: Vec<u16> = CAPTION.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { SetWindowTextW(window, wide.as_ptr()) };
    1
}

/// Rename the title's windows as they appear, for `seconds`.
pub fn retitle(pid: u32, seconds: u64) {
    TARGET.store(pid, Ordering::Relaxed);
    let wide: Vec<u16> = CAPTION.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { SetConsoleTitleW(wide.as_ptr()) };
    std::thread::spawn(move || {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < until {
            unsafe { EnumWindows(Some(visit), 0) };
            // The title can create and recaption its window at any point in
            // start-up; a short interval keeps the caption from showing the
            // development name for longer than a frame.
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        TARGET.store(0, Ordering::Relaxed);
    });
}
