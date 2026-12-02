//! The window class the title registers for its own top-level window.
//!
//! On the console the runtime owns window classes; on the desktop the title
//! registers `sgaWindowClass` itself and treats a zero atom as a fatal error.
//! The second subsystem that asks for the same class gets
//! `ERROR_CLASS_ALREADY_EXISTS` back, which is a success in every way that
//! matters — the class from the first registration is the same class — but the
//! title's check only looks at the returned atom, so the launch asserts and
//! then walks into a null global.
//!
//! The hook reports the already-registered class as the atom the caller
//! expected, and journals both variants with the system's answer so a genuine
//! registration failure is still visible as such.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;

type RegisterClass = unsafe extern "system" fn(*const u8) -> u16;

static CALLS: AtomicU32 = AtomicU32::new(0);

fn real(name: &'static str, cell: &'static OnceLock<usize>) -> Option<RegisterClass> {
    let slot = *cell.get_or_init(|| crate::real::resolve("user32", name));
    if slot == 0 {
        None
    } else {
        Some(unsafe { std::mem::transmute_copy::<usize, RegisterClass>(&slot) })
    }
}

unsafe fn answer(tag: &str, rc: u16, error: u32) -> u16 {
    if CALLS.fetch_add(1, Ordering::Relaxed) < 64 {
        crate::raw_write("window", tag, [rc as usize, error as usize, 0, 0]);
    }
    if rc == 0 && error == ERROR_CLASS_ALREADY_EXISTS {
        // The class is there; the title only wants to know that it is.
        return 1;
    }
    rc
}

unsafe extern "system" fn register_class_ex_a(desc: *const u8) -> u16 {
    static REAL: OnceLock<usize> = OnceLock::new();
    let Some(f) = real("RegisterClassExA", &REAL) else {
        return 0;
    };
    let rc = f(desc);
    answer("RegisterClassExA", rc, crate::fwd::GetLastError())
}

unsafe extern "system" fn register_class_ex_w(desc: *const u8) -> u16 {
    static REAL: OnceLock<usize> = OnceLock::new();
    let Some(f) = real("RegisterClassExW", &REAL) else {
        return 0;
    };
    let rc = f(desc);
    answer("RegisterClassExW", rc, crate::fwd::GetLastError())
}

fn hooks() -> [(&'static str, usize); 2] {
    [
        (
            "RegisterClassExA",
            register_class_ex_a as *const () as usize,
        ),
        (
            "RegisterClassExW",
            register_class_ex_w as *const () as usize,
        ),
    ]
}

extern "system" fn watcher(_: *mut u8) -> u32 {
    unsafe {
        let image = crate::fwd::GetModuleHandleA(std::ptr::null());
        if image.is_null() {
            return 0;
        }
        let list = hooks();
        let n = crate::identity::patch_named(image, &list);
        crate::raw_write(
            "window",
            "hooks-installed",
            [image as usize, n, list.len(), 0],
        );
    }
    0
}

/// Install the window-class hooks once, on the first shimmed call.
pub fn ensure_started() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let start: extern "system" fn(*mut u8) -> u32 = watcher;
        crate::fwd::CreateThread(
            std::ptr::null_mut(),
            0,
            start,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
        );
    });
}
