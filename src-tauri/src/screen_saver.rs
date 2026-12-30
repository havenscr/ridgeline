/*
  ========================================================================
  WIDGET WALL DESKTOP - Hold the Windows screensaver back
  SPDX-License-Identifier: MIT
  ========================================================================

  Windows starts the screensaver after its idle time even when the monitors
  were just turned off, and drawing it wakes them. So while the Screens off mode
  runs (`wall2_power`), the screensaver is switched off for this session only:
  the user's saved choice in the registry is never written.

  A small file marks that it is held. If the app dies in between, the next start
  finds the file and switches the screensaver back on. One the user had off
  stays off.

  A screensaver that asks for the password is never held: it is what locks the PC
  while the user is away.
*/

/// What the logic needs from Windows, so the tests can stand in for it.
pub trait Os {
    /// Is the screensaver switched on right now? None when Windows does not say.
    fn active(&self) -> Option<bool>;
    /// Does it ask for the password on return? Then it locks the PC.
    fn locks(&self) -> bool;
    /// Switch it for this session only. True when Windows accepted it.
    fn set(&self, on: bool) -> bool;
    /// The user's saved choice.
    fn wanted(&self) -> bool;
    fn marked(&self) -> bool;
    /// Write or remove the mark. True when that worked.
    fn mark(&self, on: bool) -> bool;
}

/// True while this app is the one holding the screensaver back.
#[derive(Debug, Default)]
pub struct Hold(bool);

impl Hold {
    pub const fn new() -> Self {
        Hold(false)
    }

    /// Marked first, so there is no moment where a crash would leave it off for good.
    pub fn hold(&mut self, os: &impl Os) {
        if self.0 || os.active() != Some(true) || os.locks() || !os.mark(true) {
            return;
        }
        self.0 = os.set(false);
        if !self.0 {
            os.mark(false);
        }
    }

    /// Windows refuses while the PC is locked or saves power. Then it stays held (true), and the caller tries again.
    pub fn release(&mut self, os: &impl Os) -> bool {
        if self.0 && os.set(true) {
            self.0 = false;
            os.mark(false);
        }
        self.0
    }
}

/// At start: undo a hold that a crash left behind.
pub fn repair(os: &impl Os) {
    if os.marked() && (!os.wanted() || os.set(true)) {
        os.mark(false);
    }
}

#[cfg(windows)]
pub use sys::{hold, release, start};

#[cfg(windows)]
mod sys {
    use super::{Hold, Os};
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use windows::core::w;
    use windows::Win32::Foundation::{BOOL, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETSCREENSAVEACTIVE, SPI_GETSCREENSAVESECURE, SPI_SETSCREENSAVEACTIVE, SYSTEM_PARAMETERS_INFO_ACTION,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    const THIS_SESSION_ONLY: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);

    struct Windows(PathBuf);

    fn ask(what: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<bool> {
        let mut on = BOOL(0);
        unsafe { SystemParametersInfoW(what, 0, Some(&mut on as *mut BOOL as *mut _), THIS_SESSION_ONLY) }.ok()?;
        Some(on.as_bool())
    }

    impl Os for Windows {
        fn active(&self) -> Option<bool> {
            ask(SPI_GETSCREENSAVEACTIVE)
        }
        fn locks(&self) -> bool {
            ask(SPI_GETSCREENSAVESECURE) != Some(false) // not sure: leave it alone
        }
        fn set(&self, on: bool) -> bool {
            unsafe { SystemParametersInfoW(SPI_SETSCREENSAVEACTIVE, on.into(), None, THIS_SESSION_ONLY) }.is_ok()
        }
        fn wanted(&self) -> bool {
            let mut text = [0u16; 8];
            let mut size = std::mem::size_of_val(&text) as u32;
            let read = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    w!("Control Panel\\Desktop"),
                    w!("ScreenSaveActive"),
                    RRF_RT_REG_SZ,
                    None,
                    Some(text.as_mut_ptr() as *mut _),
                    Some(&mut size),
                )
            };
            read == ERROR_SUCCESS && text[0] == u16::from(b'1')
        }
        fn marked(&self) -> bool {
            self.0.exists()
        }
        fn mark(&self, on: bool) -> bool {
            if on { std::fs::write(&self.0, "") } else { std::fs::remove_file(&self.0) }.is_ok()
        }
    }

    static OS: OnceLock<Windows> = OnceLock::new();
    static HOLD: Mutex<Hold> = Mutex::new(Hold::new());

    /// Once at app start, with the folder for the mark. Without it nothing is ever held.
    pub fn start(dir: PathBuf) {
        super::repair(OS.get_or_init(|| Windows(dir.join("screensaver-held"))));
    }

    pub fn hold() {
        if let Some(os) = OS.get() {
            HOLD.lock().unwrap_or_else(|e| e.into_inner()).hold(os);
        }
    }

    /// True while Windows still refuses. Does nothing when nothing is held.
    pub fn release() -> bool {
        OS.get().is_some_and(|os| HOLD.lock().unwrap_or_else(|e| e.into_inner()).release(os))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Real Windows calls: the saved choice must survive a hold. Changes the session for a moment.
        #[test]
        #[ignore = "switches this PC's screensaver off and on again"]
        fn a_real_hold_leaves_the_saved_choice_alone() {
            let os = Windows(std::env::temp_dir().join("ridgeline-test-screensaver-held"));
            let (before, wanted) = (os.active(), os.wanted());
            let mut hold = Hold::new();
            hold.hold(&os);
            let held = (os.active(), os.wanted(), os.marked());
            hold.release(&os);
            assert_eq!((os.active(), os.wanted(), os.marked()), (before, wanted, false));
            let holds = before == Some(true) && !os.locks();
            assert_eq!(held, (if holds { Some(false) } else { before }, wanted, holds));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        on: Cell<bool>,
        wanted: bool,
        marked: Cell<bool>,
        obeys: Cell<bool>,
        locks: bool,
        can_write: bool,
    }

    fn pc(on: bool) -> Fake {
        Fake { on: Cell::new(on), wanted: on, marked: Cell::new(false), obeys: Cell::new(true), locks: false, can_write: true }
    }

    impl Os for Fake {
        fn active(&self) -> Option<bool> {
            Some(self.on.get())
        }
        fn locks(&self) -> bool {
            self.locks
        }
        fn set(&self, on: bool) -> bool {
            assert!(on || self.marked.get(), "switched off without a mark");
            if self.obeys.get() {
                self.on.set(on);
            }
            self.obeys.get()
        }
        fn wanted(&self) -> bool {
            self.wanted
        }
        fn marked(&self) -> bool {
            self.marked.get()
        }
        fn mark(&self, on: bool) -> bool {
            if self.can_write {
                self.marked.set(on);
            }
            self.can_write
        }
    }

    #[test]
    fn held_while_the_mode_runs_and_back_after() {
        let (os, mut hold) = (pc(true), Hold::new());
        hold.hold(&os);
        hold.hold(&os);
        assert!(!os.on.get() && os.marked.get());
        hold.release(&os);
        assert!(os.on.get() && !os.marked.get());
    }

    #[test]
    fn a_screensaver_that_was_off_stays_off() {
        let (os, mut hold) = (pc(false), Hold::new());
        hold.hold(&os);
        hold.release(&os);
        assert!(!os.on.get() && !os.marked.get());
    }

    #[test]
    fn release_without_a_hold_does_nothing() {
        let os = pc(false);
        Hold::new().release(&os);
        assert!(!os.on.get());
    }

    #[test]
    fn a_refused_release_stays_held_and_works_later() {
        let (os, mut hold) = (pc(true), Hold::new());
        hold.hold(&os);
        os.obeys.set(false); // the PC is locked
        assert!(hold.release(&os) && !os.on.get() && os.marked.get());
        os.obeys.set(true);
        assert!(!hold.release(&os) && os.on.get() && !os.marked.get());
    }

    #[test]
    fn a_screensaver_that_locks_the_pc_is_never_held() {
        let (os, mut hold) = (Fake { locks: true, ..pc(true) }, Hold::new());
        hold.hold(&os);
        assert!(os.on.get() && !os.marked.get());
    }

    #[test]
    fn a_crash_is_repaired_at_the_next_start() {
        let os = pc(true);
        Hold::new().hold(&os); // and the app is gone
        repair(&os);
        assert!(os.on.get() && !os.marked.get());
    }

    #[test]
    fn repair_respects_a_screensaver_switched_off_since() {
        let os = Fake { wanted: false, marked: Cell::new(true), ..pc(false) };
        repair(&os);
        assert!(!os.on.get() && !os.marked.get());
    }

    #[test]
    fn nothing_changes_when_the_mark_cannot_be_written_or_windows_refuses() {
        let (no_disk, refuses) = (Fake { can_write: false, ..pc(true) }, Fake { obeys: Cell::new(false), ..pc(true) });
        let (mut a, mut b) = (Hold::new(), Hold::new());
        a.hold(&no_disk);
        b.hold(&refuses);
        assert!(no_disk.on.get() && refuses.on.get() && !refuses.marked.get());
    }
}
