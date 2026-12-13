//! BitSpring Video.
//!
//!     bitspring-video <file>             play
//!     bitspring-video <address>          play a video another program here is downloading
//!     bitspring-video --share <folder>   serve the folder's films to a television at home
//!     bitspring-video --displays         what each connected display can do
//!     bitspring-video --sound-outputs    the sound outputs there are, and their ids
//!     bitspring-video --info <file>      what the file is and how it would be shown
//!     bitspring-video --skips <file>     where its opening and credits are
//!     bitspring-video --loudness <file>  how loud it is, and how it would be evened out

use std::process::ExitCode;

use bsv_display::policy::{HdrMode, plan};
use bsv_engine::{Decoded, LogLevel, Loopback, Quality, Read, Source, VideoDecoder};

#[cfg(any(target_os = "macos", windows))]
use bitspring_video::app;
use bitspring_video::{launch, prefs, report};

/// The lines of [`USAGE`] on the loopback stream.
const STREAM_USAGE: &str = "  bitspring-video [options] http://127.0.0.1:<port>/...
                     a video that another program on this machine (BitSpring Torrent)
                     is still downloading, at the address it serves it from
";

const USAGE: &str = "\
BitSpring Video

Usage:
  bitspring-video [options] [file | folder | playlist] ...
  bitspring-video [options] http://127.0.0.1:<port>/...
                     a video that another program on this machine (BitSpring Torrent)
                     is still downloading, at the address it serves it from
  bitspring-video --share <folder> [--share <folder> ...]
                     serve these folders' films to the player on a television of the
                     home network, until stopped; a television is let in here, once
  bitspring-video --displays
  bitspring-video --sound-outputs
  bitspring-video --info <file>
  bitspring-video --skips <file>   where its opening and credits are, by its chapters
                                   or by the sound of the episodes beside it
  bitspring-video --loudness <file> how loud it is, and how much louder or quieter
                                   it is played to even it out with other files

Options:
  --hdr <mode>       auto (default), tonemap, passthrough, sdr
  --quality <q>      high (default), balanced, fast
  --start <seconds>  begin playing from this position
  --software         decode on the CPU instead of the video decoder
  --no-sound         play the picture only
  --settings <file>  keep settings in this file instead of the usual place
  --audio-delay <ms> hold the picture back by this much, for a TV or receiver that delays sound
  --render <opts>    extra libplacebo options, key=value,key=value
  --verbose          show renderer and decoder messages, and the clock once a second
  --script <steps>   timed commands for testing: 2:pause,4:pause,5:seek+10,6:volume-20,9:quit
                     (also: mute, hdr, fullscreen, panel, settings, queue, pin,
                     open <file>, add <file>, with | between several files, next,
                     previous, play <n> for the n-th file of the list counting from 0,
                     save <playlist>, size <w>x<h> for the window's size,
                     audio <n>, subs <n>, subs off, where <n> is a
                     track number from --info (subtitle files beside the video count
                     from 1000, sound files from 2000), and set <name> <value> for a
                     setting as named in its file)

Keys:
  Space              pause
  Left / Right       back / forward 5 seconds (with Shift: 1 minute)
  F, Enter, double-click   full screen
  I                  the signal panel
  S                  next subtitle track, then off
  A                  next sound track
  N / P              the next file of the folder or the playlist / the one before
  L                  the list of what plays next
  Cmd+O              open a file
  Cmd+,              settings
  Up / Down          volume
  M                  mute
  Cmd+Q              quit
";

struct Args {
    paths: Vec<String>,
    displays: bool,
    outputs: bool,
    info: bool,
    skips: bool,
    loudness: bool,
    hardware: Option<bool>,
    mode: Option<HdrMode>,
    quality: Option<Quality>,
    renderer_options: String,
    start: Option<f64>,
    sound: bool,
    audio_delay: Option<f64>,
    settings: Option<String>,
    script: String,
    log: LogLevel,
    /// Folders to serve to the person's television instead of playing anything.
    share: Vec<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        paths: Vec::new(),
        displays: false,
        outputs: false,
        info: false,
        skips: false,
        loudness: false,
        hardware: None,
        mode: None,
        quality: None,
        renderer_options: String::new(),
        start: None,
        sound: true,
        audio_delay: None,
        settings: None,
        script: String::new(),
        log: LogLevel::Warning,
        share: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--displays" => args.displays = true,
            "--sound-outputs" => args.outputs = true,
            "--info" => args.info = true,
            "--skips" => args.skips = true,
            "--loudness" => args.loudness = true,
            "--software" => args.hardware = Some(false),
            "--settings" => args.settings = Some(value("--settings")?),
            "--share" => args.share.push(value("--share")?),
            "--no-sound" => args.sound = false,
            "--audio-delay" => {
                let ms: f64 = value("--audio-delay")?
                    .parse()
                    .map_err(|_| "--audio-delay needs milliseconds".to_string())?;
                args.audio_delay = Some(ms / 1000.0);
            }
            "--verbose" => args.log = LogLevel::Info,
            "--debug" => args.log = LogLevel::Debug,
            "--hdr" => {
                args.mode = Some(match value("--hdr")?.as_str() {
                    "auto" => HdrMode::Auto,
                    "tonemap" => HdrMode::ToneMap,
                    "passthrough" => HdrMode::Passthrough,
                    "sdr" => HdrMode::Sdr,
                    other => return Err(format!("unknown HDR mode \"{other}\"")),
                })
            }
            "--quality" => {
                args.quality = Some(match value("--quality")?.as_str() {
                    "high" => Quality::High,
                    "balanced" => Quality::Balanced,
                    "fast" => Quality::Fast,
                    other => return Err(format!("unknown quality \"{other}\"")),
                })
            }
            "--render" => args.renderer_options = value("--render")?,
            "--script" => args.script = value("--script")?,
            "--start" => {
                args.start = Some(
                    value("--start")?
                        .parse()
                        .map_err(|_| "--start needs a number of seconds".to_string())?,
                )
            }
            "-h" | "--help" => return Err(String::new()),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            path => args.paths.push(path.to_string()),
        }
    }
    Ok(args)
}

/// The id is what `soundDevice` in the settings file holds.
fn print_outputs() {
    let (all, system) = bitspring_video::sound_devices();
    if all.is_empty() {
        println!("No sound outputs.");
    }
    for device in &all {
        let mark = if system.as_ref() == Some(&device.name) {
            "  (the system's)"
        } else {
            ""
        };
        println!("{}{mark}\n  {}", device.name, device.id);
    }
}

fn print_displays() -> Result<(), String> {
    let displays = bsv_display::displays().map_err(|e| e.to_string())?;
    if displays.is_empty() {
        return Err("no display found".into());
    }
    for d in &displays {
        // What it would be run at for a film, where its rate can be changed.
        let rates = bitspring_video::refresh::describe_display(d.id).unwrap_or_default();
        println!("{}{rates}", report::display(d));
    }
    Ok(())
}

/// Serve folders of this computer to the person's television, until stopped (Ctrl-C). A
/// television that asks to be let in is put to the person here, in the terminal.
fn share(args: &Args) -> Result<(), String> {
    use bitspring_video::share::Share;
    use std::io::{BufRead, Write};

    let preferences = args
        .settings
        .as_deref()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(prefs::Preferences::default_path);
    let store = preferences.with_file_name("shared.json");
    let folders: Vec<std::path::PathBuf> =
        args.share.iter().map(std::path::PathBuf::from).collect();
    let approve = |name: &str, code: &str| -> bool {
        print!(
            "\nA television called \"{name}\" asks to watch these folders. It shows the code {code}.\n\
             Let it in, if that is the code on its screen? [y/N] "
        );
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().lock().read_line(&mut answer);
        let yes = matches!(
            answer.trim().to_lowercase().as_str(),
            "y" | "yes" | "д" | "да"
        );
        println!("{}", if yes { "Let in." } else { "Refused." });
        yes
    };
    let name = bitspring_video::share::computer_name();
    let share =
        Share::start(&name, &folders, &store, Box::new(approve)).map_err(|e| e.to_string())?;
    if share.folders().is_empty() {
        return Err("none of the folders to share exists".into());
    }
    println!("Serving, as \"{name}\":");
    for (listed, path) in share.folders() {
        println!("  {listed}  ({})", path.display());
    }
    let known = share.televisions();
    if !known.is_empty() {
        let names: Vec<String> = known.into_iter().map(|t| t.name).collect();
        println!("Let in before: {}", names.join(", "));
    }
    println!("A television on this network running BitSpring Video finds this computer by itself.");
    for address in bitspring_video::share::addresses() {
        println!("  (it is at {address}, port {})", share.port());
    }
    println!(
        "Only videos and the subtitle and sound files beside them are served, and nothing is written."
    );
    println!("The network's traffic is not encrypted: for a home network. Ctrl-C stops it.");
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}

fn print_info(path: &str, args: &Args) -> Result<(), String> {
    // A file, or a video still being downloaded at an address on this machine: that one may
    // take as long to answer as its beginning takes to arrive.
    // The App Store's build takes no such address (see `stream::to_play`).
    let address = Loopback::parse(path).filter(|_| !cfg!(feature = "app-store"));
    let mut source = match address {
        Some(address) => Source::open_stream(&address, || false),
        None => Source::open(path),
    }
    .map_err(|e| e.to_string())?;
    for track in source.tracks() {
        println!("Track {}: {}", track.index, report::track(&track));
    }
    if !source.has_video() {
        return Err("the file has no video".into());
    }
    let mut decoder =
        VideoDecoder::open(&source, args.hardware.unwrap_or(true)).map_err(|e| e.to_string())?;
    // Decode up to the first frame: some HDR metadata is only inside the video bitstream.
    'first_frame: loop {
        match source.read().map_err(|e| e.to_string())? {
            Read::Video(packet) => {
                decoder.send(Some(packet)).map_err(|e| e.to_string())?;
                if let Ok(Decoded::Some(_)) = decoder.receive() {
                    break 'first_frame;
                }
            }
            Read::Audio(_) | Read::Subtitle(_) | Read::SecondSubtitle(_) => {}
            Read::End => break 'first_frame,
        }
    }
    let info = decoder.info();
    println!("Video:   {}", report::media(&info));
    for (n, chapter) in bitspring_video::chapters::tidy(source.chapters(), info.duration)
        .iter()
        .enumerate()
    {
        println!("Chapter {}: {}", n + 1, report::chapter(chapter));
    }
    let displays = bsv_display::displays().map_err(|e| e.to_string())?;
    for d in &displays {
        let output = plan(d, &info.source(), args.mode.unwrap_or_default());
        let signal = match output.signal {
            bsv_display::policy::Signal::Hdr10 if output.passthrough => {
                "HDR10, source metadata passed through".to_string()
            }
            bsv_display::policy::Signal::Hdr10 => {
                format!("HDR10, mapped to {:.0} cd/m²", output.peak_nits)
            }
            bsv_display::policy::Signal::Sdr(p) => format!("SDR, {}", report::primaries(p)),
        };
        println!("On {}: {signal}", d.name);
        for a in &output.advice {
            println!("  Note: {}", report::advice(a));
        }
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    bsv_engine::log_to_stderr_up_to(args.log);

    if args.displays {
        return print_displays();
    }
    if args.outputs {
        print_outputs();
        return Ok(());
    }
    if args.info {
        let Some(path) = args.paths.first().cloned() else {
            return Err("--info needs a file".into());
        };
        return print_info(&path, &args);
    }
    if !args.share.is_empty() {
        return share(&args);
    }

    #[cfg(any(target_os = "macos", windows))]
    if args.loudness {
        let Some(path) = args.paths.first().cloned() else {
            return Err("--loudness needs a file".into());
        };
        println!("{}", bitspring_video::levels::examine(&path)?);
        return Ok(());
    }
    #[cfg(any(target_os = "macos", windows))]
    if args.skips {
        let Some(path) = args.paths.first().cloned() else {
            return Err("--skips needs a file".into());
        };
        let preferences = args
            .settings
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(prefs::Preferences::default_path);
        let cache = prefs::Preferences::print_cache(&preferences);
        for line in bitspring_video::skips::examine(std::path::Path::new(&path), &cache)? {
            println!("{line}");
        }
        return Ok(());
    }

    let script = if args.script.is_empty() {
        Vec::new()
    } else {
        launch::parse_script(&args.script)?
    };
    let settings = launch::Settings {
        paths: args.paths,
        preferences: args
            .settings
            .map(std::path::PathBuf::from)
            .unwrap_or_else(prefs::Preferences::default_path),
        hardware: args.hardware,
        mode: args.mode,
        quality: args.quality,
        audio_delay: args.audio_delay,
        renderer_options: args.renderer_options,
        start: args.start,
        sound: args.sound,
        diagnostics: args.log >= LogLevel::Info,
        script,
    };
    #[cfg(any(target_os = "macos", windows))]
    let result = app::run(settings);
    #[cfg(not(any(target_os = "macos", windows)))]
    let result = {
        let _ = settings;
        Err("playback on this system is not built yet".into())
    };
    result
}

/// Inside an application bundle, use the Vulkan driver that ships in it rather than whatever
/// the machine happens to have installed.
#[cfg(target_os = "macos")]
fn use_bundled_vulkan_driver() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(contents) = exe.parent().and_then(|macos| macos.parent()) else {
        return;
    };
    let driver = contents.join("Resources/vulkan/icd.d/MoltenVK_icd.json");
    if driver.exists() {
        // SAFETY: the very start of `main`, before any other thread exists.
        unsafe {
            std::env::set_var("VK_DRIVER_FILES", &driver);
            std::env::set_var("VK_ICD_FILENAMES", &driver);
        }
    }
}

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    use_bundled_vulkan_driver();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.is_empty() => {
            if cfg!(feature = "app-store") {
                // That build plays no torrent's download (see `stream::to_play`).
                print!("{}", USAGE.replace(STREAM_USAGE, ""));
            } else {
                print!("{USAGE}");
            }
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("bitspring-video: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_store_build_finds_the_stream_lines_to_leave_out() {
        assert!(super::USAGE.contains(super::STREAM_USAGE));
    }
}
