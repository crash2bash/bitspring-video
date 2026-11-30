//! A look at a film apart from playing it: how long it is, what kind of picture it holds, and
//! one frame of it. For where films are chosen: a television's screen of tiles, and the
//! computer that answers a television asking what its films look like (see `share`).

use std::path::Path;

use bsv_display::policy::SourceTransfer;
use bsv_engine::Still;
use serde::{Deserialize, Serialize};

/// What is told of a film.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Glance {
    /// Seconds; 0 when the file does not say.
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    /// "dolby-vision", "hdr10", "hlg" or "sdr": what the picture is made as.
    pub range: String,
    /// The brightest the picture gets, in cd/m², where the file says: by that a screen can
    /// be told beforehand whether the film will have to be brought down to fit it.
    #[serde(default)]
    pub peak: Option<f32>,
    /// The time the frame was taken at, in seconds.
    pub at: f64,
}

/// Where in a film a frame is taken when nobody says: past the opening of an episode and
/// the logos of a film, before much has happened.
pub fn usual_place(duration: f64) -> f64 {
    if duration > 0.0 {
        (duration * 0.12).min(420.0)
    } else {
        30.0
    }
}

/// Look at the film at `path`, and write the frame at `at` seconds (`None`: the usual place)
/// to `picture` as a PNG `width` pixels wide. The keyframe before that time is taken, which
/// is quick. The frame of an HDR film comes out as SDR.
pub fn look(path: &str, at: Option<f64>, width: u32, picture: &Path) -> Result<Glance, String> {
    let mut still = Still::open(path).map_err(|e| e.to_string())?;
    let info = still.info();
    let at = match at {
        Some(at) if at.is_finite() && at >= 0.0 => at,
        _ => usual_place(info.duration),
    };
    if let Some(folder) = picture.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    // Written beside and moved into place, so that a picture half written is never shown.
    let partial = picture.with_extension("part");
    let saved = still.save(at, Some(width.clamp(64, 1920)), false, &partial);
    // A time past the end of what the file really holds: its beginning will do.
    let saved = saved.or_else(|_| still.save(0.0, Some(width.clamp(64, 1920)), false, &partial));
    if let Err(e) = saved {
        let _ = std::fs::remove_file(&partial);
        return Err(e.to_string());
    }
    std::fs::rename(&partial, picture).map_err(|e| e.to_string())?;
    let range = if info.dolby_vision.is_some() {
        "dolby-vision"
    } else {
        match info.transfer {
            SourceTransfer::Pq => "hdr10",
            SourceTransfer::Hlg => "hlg",
            _ => "sdr",
        }
    };
    Ok(Glance {
        duration: info.duration,
        width: info.width,
        height: info.height,
        range: range.to_string(),
        peak: info
            .max_cll
            .filter(|nits| *nits > 0.0)
            .or(info.mastering_nits.map(|(_, most)| most))
            .filter(|nits| *nits > 0.0),
        at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With a real film: `BSV_GLANCE_FILE=<film> cargo test -p bitspring-video glance -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a film named in BSV_GLANCE_FILE"]
    fn a_real_film_is_looked_at() {
        let film = std::env::var("BSV_GLANCE_FILE").expect("BSV_GLANCE_FILE");
        let picture = std::env::temp_dir().join(format!("bsv-glance-{}.png", std::process::id()));
        let began = std::time::Instant::now();
        let glance = look(&film, None, 640, &picture).expect("a look");
        println!(
            "{glance:?} in {:?}, {} bytes at {}",
            began.elapsed(),
            std::fs::metadata(&picture).unwrap().len(),
            picture.display()
        );
        assert!(glance.width > 0 && glance.height > 0);
    }

    #[test]
    fn the_usual_place_is_early_but_past_the_start() {
        assert_eq!(usual_place(0.0), 30.0);
        assert!(
            (usual_place(1650.0) - 198.0).abs() < 0.01,
            "an episode: past its opening"
        );
        assert_eq!(
            usual_place(3.0 * 3600.0),
            420.0,
            "a long film: not half an hour in"
        );
    }
}
