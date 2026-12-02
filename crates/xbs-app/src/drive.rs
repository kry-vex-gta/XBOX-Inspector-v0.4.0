//! The console drive letter the title hardcodes.
//!
//! The title builds every package path as `G:\…` — that is where a retail
//! console mounts the installed package. On a desktop nothing answers to that
//! letter, so before this module existed the launch only worked when somebody
//! had set up a `subst` by hand.
//!
//! The mapping is made here instead, for exactly as long as the launch lasts:
//! the drive is defined before the child starts and removed when the launch
//! returns, so nothing is left behind for the next session. A letter the user
//! already has in use is never taken away from them.

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "kernel32")]
    extern "system" {
        fn DefineDosDeviceW(flags: u32, name: *const u16, target: *const u16) -> i32;
        fn GetLogicalDrives() -> u32;
    }

    const DDD_RAW_TARGET_PATH: u32 = 0x0000_0001;
    const DDD_REMOVE_DEFINITION: u32 = 0x0000_0002;
    const DDD_EXACT_MATCH_ON_REMOVE: u32 = 0x0000_0004;

    fn wide(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    }

    /// A drive letter that exists while the value does.
    pub struct Drive {
        letter: Vec<u16>,
        target: Vec<u16>,
        defined: bool,
    }

    /// A drive letter resolves through an object-manager path, so the package
    /// directory is expressed as `\??\C:\…` even when it arrived in its
    /// `\\?\` form.
    fn raw_target(root: &Path) -> Vec<u16> {
        let text = root.display().to_string();
        let trimmed = text
            .strip_prefix(r"\\?\")
            .or_else(|| text.strip_prefix(r"\??\"))
            .unwrap_or(&text);
        wide(OsStr::new(&format!("\\??\\{trimmed}")))
    }

    impl Drive {
        /// Point `letter:` at `root`, unless the letter is already taken.
        pub fn mount(letter: char, root: &Path) -> Self {
            let mut name = wide(OsStr::new(&format!("{letter}:")));
            let bit = 1u32 << (letter.to_ascii_uppercase() as u32 - 'A' as u32);
            let target = raw_target(root);
            if unsafe { GetLogicalDrives() } & bit != 0 {
                // Somebody else owns this letter; their mapping wins.
                return Self {
                    letter: name,
                    target,
                    defined: false,
                };
            }
            let defined =
                unsafe { DefineDosDeviceW(DDD_RAW_TARGET_PATH, name.as_ptr(), target.as_ptr()) }
                    != 0;
            if !defined {
                name.clear();
            }
            Self {
                letter: name,
                target,
                defined,
            }
        }

        pub fn defined(&self) -> bool {
            self.defined
        }

        pub fn release(&mut self) {
            if !self.defined {
                return;
            }
            let flags = DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE;
            unsafe { DefineDosDeviceW(flags, self.letter.as_ptr(), self.target.as_ptr()) };
            self.defined = false;
        }
    }

    impl Drop for Drive {
        fn drop(&mut self) {
            self.release();
        }
    }
}

#[cfg(windows)]
pub use imp::Drive;

#[cfg(not(windows))]
pub struct Drive {
    defined: bool,
}

#[cfg(not(windows))]
impl Drive {
    pub fn mount(_letter: char, _root: &std::path::Path) -> Self {
        Self { defined: false }
    }

    pub fn defined(&self) -> bool {
        self.defined
    }

    pub fn release(&mut self) {}
}
