//! Decide what to send to the display for a given video.
//!
//! The rule the player follows: the picture is mapped to what the display can really show, in
//! the player, using every piece of metadata the file carries. A display reached over HDMI as
//! HDR10 never sees Dolby Vision or HDR10+ dynamic metadata, so only the player can apply it.

use crate::expand::{self, AutoHdr, Expand};
use crate::{Display, HdrStatus, LuminanceSource, OsReport};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primaries {
    Bt709,
    DisplayP3,
    Bt2020,
}

/// How the source encodes light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceTransfer {
    Sdr,
    Pq,
    Hlg,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub primaries: Primaries,
    pub transfer: SourceTransfer,
    /// Brightest level the content claims (MaxCLL, else the mastering display's peak), cd/m².
    pub peak_nits: Option<f32>,
    pub dolby_vision: bool,
}

impl Source {
    pub fn is_hdr(&self) -> bool {
        self.transfer != SourceTransfer::Sdr
    }
}

/// The user's choice of who maps HDR to the display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HdrMode {
    /// The player decides: currently the same as [`HdrMode::ToneMap`].
    #[default]
    Auto,
    /// The player maps to the display's range and sends a signal that fits it.
    ToneMap,
    /// Request the source's HDR range. The system controls final presentation.
    Passthrough,
    /// Always send SDR, even to an HDR display.
    Sdr,
}

impl HdrMode {
    pub fn next(self) -> HdrMode {
        match self {
            HdrMode::Auto => HdrMode::ToneMap,
            HdrMode::ToneMap => HdrMode::Passthrough,
            HdrMode::Passthrough => HdrMode::Sdr,
            HdrMode::Sdr => HdrMode::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HdrMode::Auto => "auto",
            HdrMode::ToneMap => "tone-map in player",
            HdrMode::Passthrough => "passthrough",
            HdrMode::Sdr => "SDR",
        }
    }
}

/// The signal sent to the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// SDR, sRGB-encoded, in these primaries. The operating system maps it to the panel.
    Sdr(Primaries),
    /// HDR10: BT.2020 primaries, PQ.
    Hdr10,
}

/// Something the user should know or can fix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Advice {
    /// The display takes HDR but the system has it switched off.
    EnableHdrInSystem,
    /// No luminance data for this display: its peak is a guess.
    DisplayPeakUnknown,
    /// The content is brighter than the display; highlights are being compressed.
    Compressing {
        content_nits: f32,
        display_nits: f32,
    },
    /// An HDR video on a display that cannot show HDR at all.
    HdrOnSdrDisplay,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub signal: Signal,
    /// HDR peak and optional target black point, cd/m².
    pub peak_nits: f32,
    pub min_nits: Option<f32>,
    /// Use the source's HDR range instead of mapping it to the display peak.
    pub passthrough: bool,
    /// An SDR picture sent as HDR, its highlights raised: `peak_nits` is then the most any
    /// of them is raised to.
    pub expand: Option<Expand>,
    /// SDR to be made HDR by NVIDIA's driver, for a display of this many cd/m². What the
    /// other fields say holds while the driver does not do it.
    pub rtx_nits: Option<f32>,
    pub advice: Vec<Advice>,
}

/// The peak macOS takes HLG to, cd/m²: BT.2100's nominal one.
const HLG_PEAK_ON_MAC: f32 = 1000.0;

pub fn plan(display: &Display, source: &Source, mode: HdrMode) -> Output {
    let sdr_primaries = if display.wide_gamut && source.primaries != Primaries::Bt709 {
        Primaries::DisplayP3
    } else {
        Primaries::Bt709
    };
    let sdr = |advice: Vec<Advice>| Output {
        signal: Signal::Sdr(sdr_primaries),
        peak_nits: 0.0,
        // On a Mac in HDR mode the reported black level is evidence of
        // deep blacks, not an SDR calibration. Use BT.1886's ideal-black
        // limit only for those displays. Zero means "unspecified" in
        // libplacebo, so use its smallest positive black instead.
        min_nits: (matches!(display.os, crate::OsReport::MacOs { .. })
            && display.hdr == HdrStatus::Active
            && !source.is_hdr()
            && display
                .luminance
                .min_nits
                .is_some_and(|v| (0.0..=0.001).contains(&v)))
        .then_some(1e-6),
        passthrough: false,
        expand: None,
        rtx_nits: None,
        advice,
    };

    if !source.is_hdr() {
        // SDR stays SDR even on an HDR display: stretching it is not what was graded.
        return sdr(Vec::new());
    }
    if mode == HdrMode::Sdr {
        return sdr(Vec::new());
    }
    match display.hdr {
        HdrStatus::Unsupported => return sdr(vec![Advice::HdrOnSdrDisplay]),
        HdrStatus::Disabled => return sdr(vec![Advice::EnableHdrInSystem]),
        HdrStatus::Active => {}
    }

    let lum = display.luminance;
    let mut advice = Vec::new();
    if lum.source == LuminanceSource::Assumed {
        advice.push(Advice::DisplayPeakUnknown);
    }
    let passthrough = mode == HdrMode::Passthrough;
    if !passthrough && let Some(content) = source.peak_nits {
        // A few percent over is inside the tolerance of the metadata itself.
        if content > lum.peak_nits * 1.05 {
            advice.push(Advice::Compressing {
                content_nits: content,
                display_nits: lum.peak_nits,
            });
        }
    }
    // HLG has no peak of its own. The renderer gives it the output's, and with the peak
    // goes HLG's contrast (BT.2100's system gamma: 1.2 at 1000 cd/m², more above it). macOS
    // shows HLG as for 1000 cd/m² on any display, and so does HLG passed on to it; mapped
    // here for a brighter display it came out brighter than both. Measured on a display of
    // 1317 cd/m², 1.0 = the system's white, HLG levels of 50%, 75% and 100%: QuickTime
    // Player 0.539, 1.006 and 2.006; mapped for 1317 cd/m² 0.579, 1.103 and 2.255.
    let hlg_as_the_mac_shows_it = source.transfer == SourceTransfer::Hlg
        && !passthrough
        && matches!(display.os, crate::OsReport::MacOs { .. });
    let peak_nits = if hlg_as_the_mac_shows_it {
        lum.peak_nits.min(HLG_PEAK_ON_MAC)
    } else {
        lum.peak_nits
    };
    Output {
        signal: Signal::Hdr10,
        peak_nits,
        min_nits: lum.min_nits,
        passthrough,
        expand: None,
        rtx_nits: None,
        advice,
    }
}

/// [`plan`], for a user who may want SDR shown as HDR.
///
/// SDR is graded for a display that stops at white, and [`plan`] shows it that way. Asked to,
/// the player gives its highlights the room an HDR display has above white, and nothing else
/// of the picture moves: see [`crate::expand`]. It does so only where that room exists and the
/// system is already sending HDR.
pub fn plan_with(display: &Display, source: &Source, mode: HdrMode, auto_hdr: AutoHdr) -> Output {
    let output = plan(display, source, mode);
    let Some(white) = sdr_white_to_raise(display, mode, auto_hdr).filter(|_| !source.is_hdr())
    else {
        return output;
    };
    let lum = display.luminance;
    Output {
        signal: Signal::Hdr10,
        peak_nits: (white * auto_hdr.most()).min(lum.peak_nits),
        min_nits: lum.min_nits,
        // The display is not left to map this: there is no metadata of the source's to send.
        passthrough: false,
        expand: Some(Expand {
            white_nits: white,
            knee: expand::KNEE,
        }),
        rtx_nits: (auto_hdr == AutoHdr::Rtx).then_some(lum.peak_nits),
        advice: output.advice,
    }
}

/// Whether an SDR video would be raised on this display with these settings: asked before a
/// video is opened, where how it is decoded depends on the answer.
pub fn raises_sdr(display: &Display, mode: HdrMode, auto_hdr: AutoHdr) -> bool {
    sdr_white_to_raise(display, mode, auto_hdr).is_some()
}

/// Where SDR white is put when SDR is raised on this display, cd/m²; `None` when it is not.
fn sdr_white_to_raise(display: &Display, mode: HdrMode, auto_hdr: AutoHdr) -> Option<f32> {
    if auto_hdr == AutoHdr::Off || mode == HdrMode::Sdr || display.hdr != HdrStatus::Active {
        return None;
    }
    // Where the system puts SDR white on this display, so that the picture below the knee
    // is as bright as it would have been.
    let white = match display.os {
        OsReport::Windows {
            sdr_white_nits: Some(white),
            ..
        } if white > 0.0 => white,
        // The Mac counts light in multiples of its own white, and puts 203 cd/m² of a PQ
        // signal exactly there while the window's layer carries the signal's HDR metadata,
        // as ours does (bsv_metal_prepare_layer): measured in a capture of the window, a
        // patch sent at 203 read 1.005 of the system's white, and a grey ramp sat where it
        // does as SDR. Without the metadata it is 100 that sits there, and a raised picture
        // comes out at twice the light: the two go together.
        _ => expand::WHITE,
    };
    (display.luminance.peak_nits >= white * expand::LEAST_ROOM).then_some(white)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Luminance, OsReport};

    fn display(hdr: HdrStatus, wide_gamut: bool, peak: f32, source: LuminanceSource) -> Display {
        Display {
            id: 1,
            name: "Test".into(),
            builtin: false,
            connection: None,
            width: 3840,
            height: 2160,
            refresh_hz: 120.0,
            wide_gamut,
            hdr,
            luminance: Luminance {
                peak_nits: peak,
                min_nits: Some(0.0005),
                max_frame_avg_nits: None,
                source,
            },
            edid: None,
            os: OsReport::Unknown,
        }
    }

    const UHD_BLURAY: Source = Source {
        primaries: Primaries::Bt2020,
        transfer: SourceTransfer::Pq,
        peak_nits: Some(4000.0),
        dolby_vision: false,
    };
    const BLURAY: Source = Source {
        primaries: Primaries::Bt709,
        transfer: SourceTransfer::Sdr,
        peak_nits: None,
        dolby_vision: false,
    };

    #[test]
    fn deep_black_is_for_sdr_on_active_mac_displays_only() {
        let mut d = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        let black = |d: &Display| plan(d, &BLURAY, HdrMode::Auto).min_nits;
        assert_eq!(black(&d), None);
        d.os = OsReport::MacOs {
            edr_now: 6.58,
            edr_potential: 13.16,
            edr_reference: 0.0,
            color_profile: String::new(),
        };
        assert_eq!(black(&d), Some(1e-6));
        assert_eq!(
            plan(&d, &UHD_BLURAY, HdrMode::Auto).min_nits,
            d.luminance.min_nits
        );
        assert_eq!(plan(&d, &UHD_BLURAY, HdrMode::Sdr).min_nits, None);
        d.hdr = HdrStatus::Disabled;
        assert_eq!(black(&d), None);
        d.hdr = HdrStatus::Active;
        for min in [None, Some(0.01), Some(-1.0), Some(f32::NAN)] {
            d.luminance.min_nits = min;
            assert_eq!(black(&d), None);
        }
    }

    #[test]
    fn rtx_has_the_whole_display_and_falls_back_to_the_standard_raising() {
        let d = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        let rtx = plan_with(&d, &BLURAY, HdrMode::Auto, AutoHdr::Rtx);
        assert_eq!(rtx.signal, Signal::Hdr10);
        assert_eq!(rtx.rtx_nits, Some(1316.0));
        let standard = plan_with(&d, &BLURAY, HdrMode::Auto, AutoHdr::Standard);
        assert_eq!(standard.rtx_nits, None);
        assert_eq!(
            Output {
                rtx_nits: None,
                ..rtx
            },
            standard
        );
        // HDR is HDR already, and an SDR display has no room for any.
        let hdr = plan_with(&d, &UHD_BLURAY, HdrMode::Auto, AutoHdr::Rtx);
        assert_eq!(hdr.rtx_nits, None);
        let off = display(HdrStatus::Disabled, true, 1316.0, LuminanceSource::Edid);
        let out = plan_with(&off, &BLURAY, HdrMode::Auto, AutoHdr::Rtx);
        assert_eq!((out.rtx_nits, out.expand), (None, None));
    }

    #[test]
    fn hdr_on_an_active_hdr_display_is_mapped_to_its_peak() {
        let d = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        let out = plan(&d, &UHD_BLURAY, HdrMode::Auto);
        assert_eq!(out.signal, Signal::Hdr10);
        assert_eq!(out.peak_nits, 1316.0);
        assert!(!out.passthrough);
        assert_eq!(
            out.advice,
            vec![Advice::Compressing {
                content_nits: 4000.0,
                display_nits: 1316.0
            }]
        );
    }

    #[test]
    fn hlg_on_the_mac_is_mapped_for_a_thousand_and_no_more() {
        let hlg = Source {
            transfer: SourceTransfer::Hlg,
            peak_nits: None,
            ..UHD_BLURAY
        };
        let mac = OsReport::MacOs {
            edr_now: 6.58,
            edr_potential: 13.16,
            edr_reference: 0.0,
            color_profile: String::new(),
        };
        let mut d = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        // Elsewhere HLG follows the display, as BT.2100 has it.
        assert_eq!(plan(&d, &hlg, HdrMode::Auto).peak_nits, 1316.0);
        d.os = mac.clone();
        assert_eq!(plan(&d, &hlg, HdrMode::Auto).peak_nits, 1000.0);
        assert_eq!(plan(&d, &hlg, HdrMode::ToneMap).peak_nits, 1000.0);
        // PQ has a peak of its own, and HLG passed on is the system's to show.
        assert_eq!(plan(&d, &UHD_BLURAY, HdrMode::Auto).peak_nits, 1316.0);
        assert_eq!(plan(&d, &hlg, HdrMode::Passthrough).peak_nits, 1316.0);
        // A display that stops short of a thousand is not asked for more.
        let mut dim = display(HdrStatus::Active, true, 600.0, LuminanceSource::Edid);
        dim.os = mac;
        assert_eq!(plan(&dim, &hlg, HdrMode::Auto).peak_nits, 600.0);
    }

    #[test]
    fn content_within_the_display_range_needs_no_advice() {
        let d = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        let src = Source {
            peak_nits: Some(1000.0),
            ..UHD_BLURAY
        };
        assert!(plan(&d, &src, HdrMode::Auto).advice.is_empty());
    }

    #[test]
    fn hdr_switched_off_in_the_system_falls_back_to_sdr_and_says_so() {
        let d = display(HdrStatus::Disabled, true, 1316.0, LuminanceSource::Edid);
        let out = plan(&d, &UHD_BLURAY, HdrMode::Auto);
        assert_eq!(out.signal, Signal::Sdr(Primaries::DisplayP3));
        assert_eq!(out.advice, vec![Advice::EnableHdrInSystem]);
    }

    #[test]
    fn sdr_is_never_inflated() {
        let d = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        let out = plan(&d, &BLURAY, HdrMode::Auto);
        assert_eq!(out.signal, Signal::Sdr(Primaries::Bt709));
        assert!(out.advice.is_empty());
    }

    #[test]
    fn on_the_mac_sdr_white_is_hdrs_reference_white() {
        let mut d = display(HdrStatus::Active, true, 1317.0, LuminanceSource::Edid);
        d.os = OsReport::MacOs {
            edr_now: 1.2,
            edr_potential: 13.17,
            edr_reference: 0.0,
            color_profile: "PG32UCDP".into(),
        };
        let out = plan_with(&d, &BLURAY, HdrMode::Auto, AutoHdr::Standard);
        assert_eq!(out.expand.map(|e| e.white_nits), Some(203.0));
        assert_eq!(out.peak_nits, 609.0);
    }

    #[test]
    fn sdr_asked_for_as_hdr_has_its_highlights_raised_and_nothing_else() {
        let d = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        let out = plan_with(&d, &BLURAY, HdrMode::Auto, AutoHdr::Standard);
        assert_eq!(out.signal, Signal::Hdr10);
        assert_eq!(out.peak_nits, 609.0);
        assert!(!out.passthrough);
        assert_eq!(
            out.expand,
            Some(Expand {
                white_nits: 203.0,
                knee: expand::KNEE
            })
        );
        // Even where HDR itself is left to the display.
        assert!(!plan_with(&d, &BLURAY, HdrMode::Passthrough, AutoHdr::Standard).passthrough);
    }

    #[test]
    fn highlights_are_raised_no_further_than_the_display_goes() {
        let d = display(HdrStatus::Active, true, 450.0, LuminanceSource::Edid);
        let out = plan_with(&d, &BLURAY, HdrMode::Auto, AutoHdr::Vivid);
        assert_eq!(out.peak_nits, 450.0);
    }

    #[test]
    fn sdr_white_is_where_the_system_puts_it() {
        let mut d = display(HdrStatus::Active, true, 1000.0, LuminanceSource::Os);
        d.os = OsReport::Windows {
            hdr10_desktop: true,
            sdr_white_nits: Some(280.0),
            bits_per_color: 10,
        };
        let out = plan_with(&d, &BLURAY, HdrMode::Auto, AutoHdr::Subtle);
        assert_eq!(out.expand.map(|e| e.white_nits), Some(280.0));
        assert_eq!(out.peak_nits, 560.0);
    }

    #[test]
    fn sdr_stays_sdr_where_raising_it_has_no_place() {
        let on = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        let plain = plan(&on, &BLURAY, HdrMode::Auto);
        // Not asked for.
        assert_eq!(plan_with(&on, &BLURAY, HdrMode::Auto, AutoHdr::Off), plain);
        // The user wants SDR sent.
        assert_eq!(
            plan_with(&on, &BLURAY, HdrMode::Sdr, AutoHdr::Vivid),
            plan(&on, &BLURAY, HdrMode::Sdr)
        );
        // HDR is switched off in the system, or the display has none.
        for hdr in [HdrStatus::Disabled, HdrStatus::Unsupported] {
            let d = display(hdr, true, 1316.0, LuminanceSource::Edid);
            let out = plan_with(&d, &BLURAY, HdrMode::Auto, AutoHdr::Vivid);
            assert_eq!(out.signal, Signal::Sdr(Primaries::Bt709));
            assert_eq!(out.expand, None);
        }
        // The display has too little above white.
        let dim = display(HdrStatus::Active, true, 280.0, LuminanceSource::Edid);
        assert_eq!(
            plan_with(&dim, &BLURAY, HdrMode::Auto, AutoHdr::Vivid).expand,
            None
        );
    }

    #[test]
    fn hdr_is_never_raised() {
        let d = display(HdrStatus::Active, true, 1316.0, LuminanceSource::Edid);
        assert_eq!(
            plan_with(&d, &UHD_BLURAY, HdrMode::Auto, AutoHdr::Vivid),
            plan(&d, &UHD_BLURAY, HdrMode::Auto)
        );
    }

    #[test]
    fn passthrough_keeps_the_source_metadata() {
        let d = display(HdrStatus::Active, true, 600.0, LuminanceSource::Edid);
        let out = plan(&d, &UHD_BLURAY, HdrMode::Passthrough);
        assert!(out.passthrough);
        assert!(out.advice.is_empty());
    }

    #[test]
    fn an_unknown_peak_is_reported() {
        let d = display(HdrStatus::Active, false, 1000.0, LuminanceSource::Assumed);
        let src = Source {
            peak_nits: Some(1000.0),
            ..UHD_BLURAY
        };
        assert_eq!(
            plan(&d, &src, HdrMode::Auto).advice,
            vec![Advice::DisplayPeakUnknown]
        );
    }

    #[test]
    fn forced_sdr_on_a_narrow_gamut_display() {
        let d = display(HdrStatus::Active, false, 1000.0, LuminanceSource::Edid);
        assert_eq!(
            plan(&d, &UHD_BLURAY, HdrMode::Sdr).signal,
            Signal::Sdr(Primaries::Bt709)
        );
    }
}
