//! A display's refresh rate changed for a while, and put back.
//!
//! On the Mac the change is made for this program only: the system itself puts the display
//! back when the program is gone, however it went, so a crash leaves nothing changed. Only
//! the rate is touched. The modes offered are those of the size and scaling the display
//! is at now, and the mode it was in is kept to go back to.

use crate::Error;

/// The rates one display can run at without changing anything else, and the means to
/// change to one of them. Dropped, it puts the display back as it found it.
pub struct RateSwitch {
    display: u64,
    usual: f64,
    rates: Vec<f64>,
    now: Option<f64>,
    #[cfg(target_os = "macos")]
    system: mac::Modes,
}

impl RateSwitch {
    /// Read what the display with this id (see [`crate::Display::id`]) can run at.
    pub fn new(display: u64) -> Result<RateSwitch, Error> {
        #[cfg(target_os = "macos")]
        {
            let system = mac::Modes::read(display as u32)?;
            Ok(RateSwitch {
                display,
                usual: system.usual_rate(),
                rates: system.rates(),
                now: None,
                system,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = display;
            Err(Error::Unsupported)
        }
    }

    pub fn display(&self) -> u64 {
        self.display
    }

    /// The rate the display was found at, which it goes back to.
    pub fn usual(&self) -> f64 {
        self.usual
    }

    /// Every rate it has at its present size, slowest first.
    pub fn rates(&self) -> &[f64] {
        &self.rates
    }

    /// The rate it was changed to, while it is.
    pub fn now(&self) -> Option<f64> {
        self.now
    }

    /// Run the display at `rate`, one of [`rates`](Self::rates). Returns the rate it then
    /// really runs at, as far as the system can tell: a mode is not always what it is
    /// called.
    pub fn set(&mut self, rate: f64) -> Result<f64, Error> {
        #[cfg(target_os = "macos")]
        {
            let measured = self.system.set(rate)?;
            self.now = Some(rate);
            Ok(measured)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = rate;
            Err(Error::Unsupported)
        }
    }

    /// Put the display back at the rate it was found at. Returns whether it had been
    /// changed.
    pub fn restore(&mut self) -> bool {
        let changed = self.now.take().is_some();
        #[cfg(target_os = "macos")]
        if changed {
            self.system.restore();
        }
        changed
    }
}

impl Drop for RateSwitch {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::ptr;

    use crate::Error;

    type CfRef = *const c_void;
    type Mode = *mut c_void;

    /// `CVTime`: a refresh lasts `value / scale` seconds.
    #[repr(C)]
    struct Period {
        value: i64,
        scale: i32,
        flags: i32,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        static kCGDisplayShowDuplicateLowResolutionModes: CfRef;
        fn CGDisplayCopyDisplayMode(display: u32) -> Mode;
        fn CGDisplayCopyAllDisplayModes(display: u32, options: CfRef) -> CfRef;
        fn CGDisplayModeGetWidth(mode: Mode) -> usize;
        fn CGDisplayModeGetHeight(mode: Mode) -> usize;
        fn CGDisplayModeGetPixelWidth(mode: Mode) -> usize;
        fn CGDisplayModeGetPixelHeight(mode: Mode) -> usize;
        fn CGDisplayModeGetRefreshRate(mode: Mode) -> f64;
        fn CGDisplayModeGetIOFlags(mode: Mode) -> u32;
        fn CGDisplayModeGetIODisplayModeID(mode: Mode) -> i32;
        fn CGDisplayModeIsUsableForDesktopGUI(mode: Mode) -> bool;
        fn CGDisplayModeRetain(mode: Mode) -> Mode;
        fn CGDisplayModeRelease(mode: Mode);
        fn CGBeginDisplayConfiguration(config: *mut *mut c_void) -> i32;
        fn CGConfigureDisplayWithDisplayMode(
            config: *mut c_void,
            display: u32,
            mode: Mode,
            options: CfRef,
        ) -> i32;
        fn CGCompleteDisplayConfiguration(config: *mut c_void, option: u32) -> i32;
        fn CGCancelDisplayConfiguration(config: *mut c_void) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: CfRef;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDictionaryCreate(
            alloc: CfRef,
            keys: *const CfRef,
            values: *const CfRef,
            count: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CfRef;
        fn CFArrayGetCount(array: CfRef) -> isize;
        fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
        fn CFRelease(cf: CfRef);
    }

    #[link(name = "CoreVideo", kind = "framework")]
    unsafe extern "C" {
        fn CVDisplayLinkCreateWithCGDisplay(display: u32, link: *mut *mut c_void) -> i32;
        fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(link: *mut c_void) -> Period;
        fn CVDisplayLinkRelease(link: *mut c_void);
    }

    /// `kCGConfigureForAppOnly`: the change lasts for as long as this program runs.
    const FOR_THIS_PROGRAM: u32 = 0;
    /// `kDisplayModeInterlacedFlag` and `kDisplayModeStretchedFlag`: what a mode of the
    /// same size can still differ in, besides its rate.
    const SCANNED_OR_STRETCHED: u32 = 0x40 | 0x800;
    /// `kDisplayModeSafeFlag`: the display is known to take the mode.
    const SAFE: u32 = 0x2;

    /// The modes of one display that differ from the one it is in by their rate alone.
    pub struct Modes {
        display: u32,
        /// The mode it was found in, kept to go back to.
        usual: Mode,
        usual_rate: f64,
        /// Each rate with the mode that has it: one of each rate, slowest first.
        modes: Vec<(f64, Mode)>,
        /// The mode it was last put in, by the system's number for it.
        set: Option<i32>,
    }

    impl Modes {
        pub fn read(display: u32) -> Result<Modes, Error> {
            // SAFETY: plain calls into CoreGraphics; every mode kept is retained here and
            // released when `Modes` is dropped, and the array is released before returning.
            unsafe {
                let usual = CGDisplayCopyDisplayMode(display);
                if usual.is_null() {
                    return Err(Error::Os("the display has no mode to read".into()));
                }
                // What the system calls the mode's rate is a rounded figure, and nothing
                // at all for a built-in panel that varies its rate: what the display is
                // refreshing at is the better figure for the mode it is in.
                let called = CGDisplayModeGetRefreshRate(usual);
                let usual_rate = measured(display).unwrap_or(called);
                let mut found = Modes {
                    display,
                    usual,
                    usual_rate,
                    modes: Vec::new(),
                    set: None,
                };
                if usual_rate <= 1.0 {
                    return Ok(found);
                }

                // Modes of a scaled size ("looks like 1920 x 1080" on a 4K panel) are left
                // out of the list unless asked for.
                let keys = [kCGDisplayShowDuplicateLowResolutionModes];
                let values = [kCFBooleanTrue];
                let options = CFDictionaryCreate(
                    ptr::null(),
                    keys.as_ptr(),
                    values.as_ptr(),
                    1,
                    &raw const kCFTypeDictionaryKeyCallBacks,
                    &raw const kCFTypeDictionaryValueCallBacks,
                );
                let all = CGDisplayCopyAllDisplayModes(display, options);
                if !options.is_null() {
                    CFRelease(options);
                }
                if all.is_null() {
                    return Ok(found);
                }
                let same = |mode: Mode| {
                    CGDisplayModeGetWidth(mode) == CGDisplayModeGetWidth(usual)
                        && CGDisplayModeGetHeight(mode) == CGDisplayModeGetHeight(usual)
                        && CGDisplayModeGetPixelWidth(mode) == CGDisplayModeGetPixelWidth(usual)
                        && CGDisplayModeGetPixelHeight(mode) == CGDisplayModeGetPixelHeight(usual)
                        && (CGDisplayModeGetIOFlags(mode) ^ CGDisplayModeGetIOFlags(usual))
                            & SCANNED_OR_STRETCHED
                            == 0
                        && CGDisplayModeGetIOFlags(mode) & SAFE != 0
                        && CGDisplayModeIsUsableForDesktopGUI(mode)
                };
                for i in 0..CFArrayGetCount(all) {
                    let mode = CFArrayGetValueAtIndex(all, i) as Mode;
                    let rate = CGDisplayModeGetRefreshRate(mode);
                    if rate <= 1.0 || !same(mode) {
                        continue;
                    }
                    // The mode it is in already is not offered a second time under the
                    // rounded figure: it stands in the list at the rate it really has.
                    let usual_again = (rate - called).abs() < 0.0005;
                    let known = |r: f64| found.modes.iter().any(|(k, _)| (k - r).abs() < 0.0005);
                    if usual_again || known(rate) {
                        continue;
                    }
                    found.modes.push((rate, CGDisplayModeRetain(mode)));
                }
                CFRelease(all);
                // Nor under the figure measured, where that is another mode's as well.
                found.modes.retain(|&(rate, mode)| {
                    let again = (rate - usual_rate).abs() < 0.0005;
                    if again {
                        CGDisplayModeRelease(mode);
                    }
                    !again
                });
                found
                    .modes
                    .push((usual_rate, CGDisplayModeRetain(found.usual)));
                found.modes.sort_by(|a, b| a.0.total_cmp(&b.0));
                Ok(found)
            }
        }

        pub fn usual_rate(&self) -> f64 {
            self.usual_rate
        }

        pub fn rates(&self) -> Vec<f64> {
            self.modes.iter().map(|(rate, _)| *rate).collect()
        }

        /// Put the display in the mode that has `rate`, and say what it then runs at.
        pub fn set(&mut self, rate: f64) -> Result<f64, Error> {
            let Some(&(_, mode)) = self.modes.iter().find(|(r, _)| (r - rate).abs() < 0.0005)
            else {
                return Err(Error::Os(format!("the display has no mode at {rate} Hz")));
            };
            self.configure(mode)?;
            // SAFETY: `mode` is one of ours, retained.
            self.set = Some(unsafe { CGDisplayModeGetIODisplayModeID(mode) });
            Ok(measured(self.display).unwrap_or(rate))
        }

        /// Back to the mode it was found in, unless it has been put in another since by
        /// someone else (the system's settings): that choice is theirs, and is left.
        pub fn restore(&mut self) {
            let Some(set) = self.set.take() else { return };
            // SAFETY: the mode copied is released again here.
            let still_ours = unsafe {
                let now = CGDisplayCopyDisplayMode(self.display);
                if now.is_null() {
                    false
                } else {
                    let id = CGDisplayModeGetIODisplayModeID(now);
                    CGDisplayModeRelease(now);
                    id == set
                }
            };
            if still_ours {
                // Nothing to be done about a display that will not go back, or that has
                // been unplugged: the system puts it right when this program ends.
                let _ = self.configure(self.usual);
            }
        }

        fn configure(&self, mode: Mode) -> Result<(), Error> {
            let failed =
                |what: &str, code: i32| Error::Os(format!("{what} (CoreGraphics error {code})"));
            // SAFETY: a configuration begun is either completed or cancelled; `mode` is
            // retained by `self`.
            unsafe {
                let mut config = ptr::null_mut();
                let begun = CGBeginDisplayConfiguration(&mut config);
                if begun != 0 {
                    return Err(failed(
                        "the display's configuration cannot be changed",
                        begun,
                    ));
                }
                let asked =
                    CGConfigureDisplayWithDisplayMode(config, self.display, mode, ptr::null());
                if asked != 0 {
                    CGCancelDisplayConfiguration(config);
                    return Err(failed("the display does not take the mode", asked));
                }
                let done = CGCompleteDisplayConfiguration(config, FOR_THIS_PROGRAM);
                if done != 0 {
                    return Err(failed("the display did not change its mode", done));
                }
            }
            Ok(())
        }
    }

    impl Drop for Modes {
        fn drop(&mut self) {
            self.restore();
            // SAFETY: each was retained (or copied) in `read`, and is released once.
            unsafe {
                for (_, mode) in self.modes.drain(..) {
                    CGDisplayModeRelease(mode);
                }
                CGDisplayModeRelease(self.usual);
            }
        }
    }

    /// How many times a second the display refreshes in the mode it is in, from the length
    /// of one refresh as the system's display link gives it: 119.88 where the mode itself
    /// is called 120.
    pub fn measured(display: u32) -> Option<f64> {
        // SAFETY: the link is created, read and released here.
        unsafe {
            let mut link = ptr::null_mut();
            if CVDisplayLinkCreateWithCGDisplay(display, &mut link) != 0 || link.is_null() {
                return None;
            }
            let period = CVDisplayLinkGetNominalOutputVideoRefreshPeriod(link);
            CVDisplayLinkRelease(link);
            // Flag 1 is `kCVTimeIsIndefinite`.
            let known = period.flags & 1 == 0 && period.value > 0 && period.scale > 0;
            known.then(|| period.scale as f64 / period.value as f64)
        }
    }
}
