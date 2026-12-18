// What the interface knows: the player's state as the engine reports it, and the few bits of
// state that belong to the interface alone (are the controls showing, is the panel open).

import AppKit
import Foundation
import Observation
import SwiftUI

// MARK: - State sent by the engine (JSON, see `ui.rs`)

struct VideoInfo: Codable, Equatable {
    var codec: String
    var width: Int
    var height: Int
    var bitDepth: Int
    var fps: Double
    /// "BT.709", "Display P3", "BT.2020".
    var primaries: String
    /// "SDR", "PQ", "HLG".
    var transfer: String
    var masteringMin: Double?
    var masteringMax: Double?
    var maxCll: Double?
    /// "5", "8.1"; nil when the file is not Dolby Vision.
    var dolbyVision: String?
    /// What a Dolby Vision file is without its metadata ("HDR10", "HLG", "SDR"), when it can
    /// be played that way; nil otherwise.
    var baseLayer: String?
    var enhancementLayer: Bool
    var hardware: Bool
}

struct SignalInfo: Codable, Equatable {
    var dolbyVision: Bool
    var hdr10Plus: Bool
    /// Peak of the current scene from dynamic metadata, 0 when there is none.
    var scenePeak: Double
    /// The surface the system gave: "SDR", "PQ", "HLG".
    var outputTransfer: String
    var outputPrimaries: String
    var outputBits: Int
    var outputPeak: Double
    var passthrough: Bool
    /// The picture is SDR shown as HDR, its highlights raised: to `expandNow` cd/m² in this
    /// scene, of `outputPeak` at most.
    var expanded: Bool
    var expandNow: Double
    /// The picture on screen was doubled by the neural network before being fitted to the window.
    var upscaled: Bool
    /// The network was switched off for this video: the graphics card did not keep up with it.
    var upscalingSlow: Bool
    /// The video is interlaced; its fields are made whole before they are shown.
    var interlaced: Bool
    /// Frames in between: "off", "on", "unsuited" (not for this video), "slow" (given up),
    /// "unavailable" (the method does not run on this machine).
    var inBetween: String
    /// For "smooth": at every which refresh of the display a picture is drawn anew.
    var inBetweenEvery: Int
}

struct SoundInfo: Codable, Equatable {
    var codec: String
    var profile: String
    var layout: String
    var language: String
    var sampleRate: Int
    var channels: Int
    var device: String
    var deviceRate: Int
    var deviceChannels: Int
}

/// A sound or subtitle track the file offers.
struct TrackInfo: Codable, Equatable, Identifiable {
    /// The stream's number in the file.
    var id: Int
    var codec: String
    var profile: String
    /// ISO 639 code as the file gives it: "eng", "rus", "und".
    var language: String
    var title: String
    var layout: String
    var forced: Bool
    var hearingImpaired: Bool
    var pictures: Bool
}

/// How the picture is placed in the window.
struct PictureInfo: Codable, Equatable {
    /// Width over height it is shown at; 0 for its own.
    var shape: Double
    /// The shape it is cut down to; 0 for none.
    var cut: Double
    var fill: Bool
}

/// A small picture of the video, for over the seek bar.
struct ThumbnailInfo: Codable, Equatable {
    var at: Double
    var path: String
}

/// A chapter of the file.
struct ChapterInfo: Codable, Equatable {
    /// Seconds from the start.
    var start: Double
    /// Empty when the file gives it none.
    var title: String
}

struct DisplayInfo: Codable, Equatable {
    var name: String
    /// "on", "off" (supported but switched off in the system), "unsupported".
    var hdr: String
    var peak: Double
    var min: Double?
    /// Extended-range headroom the system is giving right now, 1 when none.
    var headroom: Double
    var peakKnown: Bool
}

/// The preferences the settings panel shows and changes.
struct SettingsInfo: Codable, Equatable {
    /// The user's own figure for the display's peak, cd/m²; nil to believe the display.
    var displayPeak: Double?
    /// What the display itself reports.
    var reportedPeak: Double
    /// "high", "balanced", "fast".
    var quality: String
    /// "off", "subtle", "standard", "vivid": SDR shown as HDR on a display that is in HDR, its
    /// highlights raised and the rest of the picture left where it was graded.
    var autoHdr: String
    /// What the film playing is drawn at, when that is less than `quality`: the GPU kept
    /// missing refreshes of the display at what was chosen.
    var qualityNow: String?
    /// "off", "faithful", "restoring": a neural network doubles pictures smaller than the window.
    var upscaling: String
    /// "off", "fast", "neural": a frame is made between every two; and which this build can do.
    var interpolation: String
    var interpolations: [String]
    /// For "smooth": how far the pictures drawn between two follow the movement, 0 to 1.
    var smoothness: Double
    var hardwareDecoding: Bool
    /// In full screen the display runs at a whole multiple of the film's frame rate.
    var matchRefresh: Bool
    /// A file that is both Dolby Vision and a plain signal is played as Dolby Vision.
    var dolbyVision: Bool
    var subtitleScale: Double
    var subtitleNits: Double
    /// Plain text subtitles: "white" or "yellow", on an "outline" or a "box".
    var subtitleColor: String
    var subtitleBackground: String
    /// Percent of the picture's height above the bottom.
    var subtitleHeight: Double
    /// Text in the black bar below a picture wider than the window.
    var subtitleInBars: Bool
    /// The picture's brightness, contrast and saturation, -100 to 100, 0 as made.
    var pictureBrightness: Double
    var pictureContrast: Double
    var pictureSaturation: Double
    /// ISO 639 code, or empty for forced subtitles only.
    var subtitleLanguage: String
    /// ISO 639 code, or empty for the file's own choice.
    var audioLanguage: String
    /// Milliseconds the picture is held back.
    var audioDelay: Double
    /// When a file ends, the next one of its series or its playlist starts by itself.
    var autoNext: Bool
    /// Loud passages brought down towards the speech, for listening late or quietly.
    var nightMode: Bool
    /// Every file played at about the same loudness.
    var levelLoudness: Bool
    /// 5.1 folded down to stereo with the voices louder.
    var clearSpeech: Bool
    /// Every action and its key ("" for none), with the key it has unless changed.
    var keys: [KeyBinding]
    /// At an episode's opening and credits: "button", "auto" (skipped as they begin), "off".
    var skipSegments: String
    /// The sound output chosen, by its id; empty for the system's own. Its name is kept for
    /// while it is not connected.
    var soundDevice: String
    var soundDeviceName: String
    var soundDevices: [OutputDevice]
    /// What the system sends sound to now.
    var systemDevice: String?

    /// The chosen output is not among those connected.
    var soundDeviceMissing: Bool {
        !soundDevice.isEmpty && !soundDevices.contains { $0.id == soundDevice }
    }

    static let standard = SettingsInfo(
        displayPeak: nil, reportedPeak: 0, quality: "high", autoHdr: "off", qualityNow: nil, upscaling: "off", interpolation: "off", interpolations: [], smoothness: 1, hardwareDecoding: true, matchRefresh: false, dolbyVision: true,
        subtitleScale: 1,
        subtitleNits: 203, subtitleColor: "white", subtitleBackground: "outline", subtitleHeight: 0, subtitleInBars: true,
        pictureBrightness: 0, pictureContrast: 0, pictureSaturation: 0, subtitleLanguage: "", audioLanguage: "", audioDelay: 0, autoNext: true, nightMode: false,
        levelLoudness: true, clearSpeech: false, keys: [], skipSegments: "button", soundDevice: "", soundDeviceName: "", soundDevices: [], systemDevice: nil)
}

/// The opening or the credits playing now, which a button skips.
struct SkipInfo: Codable, Equatable {
    /// "opening" or "credits".
    var kind: String
    /// "skip" past it, or on to the "next" episode: nothing of this one is left after it.
    var action: String
    /// Whole seconds left of it.
    var left: Double
}

/// An action and the key that does it, by the key's name ("Space", "F", "Comma").
struct KeyBinding: Codable, Equatable {
    var action: String
    var key: String
    var usual: String
}

/// The sleep timer: playback stops after the file playing ("end") or at a time ("time").
struct SleepInfo: Codable, Equatable {
    var kind: String
    /// Whole seconds left.
    var left: Double
}

/// A sound output the system offers.
struct OutputDevice: Codable, Equatable {
    var id: String
    var name: String
}

/// One file of the queue.
struct QueueItem: Codable, Equatable {
    /// What to call it in the list: its name without what it shares with its neighbours.
    var label: String
    var name: String
    /// How far it has been watched: 1 to the end, a share while under way; nil if hardly.
    var progress: Double?
}

/// What plays after what: the videos of the open file's folder, or a playlist.
struct QueueInfo: Codable, Equatable {
    /// "folder" or "playlist".
    var kind: String
    /// The folder's name or the playlist's; empty for a list not saved yet.
    var name: String
    /// A playlist changed since it was read or saved.
    var unsaved: Bool
    var current: Int?
    /// Whether the next file starts by itself when this one ends.
    var continues: Bool
    var items: [QueueItem]
}

/// A file played lately.
struct RecentInfo: Codable, Equatable, Identifiable {
    var name: String
    var path: String
    /// Where it was stopped, 0 once watched to the end; and how long it is.
    var position: Double
    var duration: Double
    var id: String { path }
}

/// Films shared with the person's television (see `sharing.rs`).
struct SharingInfo: Codable, Equatable {
    /// The person wants it on; `serving` says whether it is.
    var on: Bool
    var serving: Bool
    /// What this Mac is listed as on a television.
    var name: String
    var folders: [SharedFolder]
    var televisions: [SharedTelevision]
    /// A television is asking to be let in.
    var asking: SharingAsking?
    /// A television is reading a film, or was a little while ago.
    var keepAwake: Bool
    var error: String?

    var watching: Bool { televisions.contains(where: \.watching) }
}

struct SharedFolder: Codable, Equatable {
    var name: String
    var path: String
    /// Not there now (its disk is not plugged in), so not served.
    var missing: Bool
}

struct SharedTelevision: Codable, Equatable {
    var id: String
    var name: String
    var watching: Bool
}

struct SharingAsking: Codable, Equatable {
    var name: String
    /// The code the television says it shows.
    var code: String
}

struct Status: Codable, Equatable {
    /// Name of the open file; nil when nothing is open.
    var file: String?
    /// Its whole path.
    var path: String?
    /// Files played lately, for when nothing is open.
    var recent: [RecentInfo]
    var error: String?
    var position: Double
    var duration: Double
    var paused: Bool
    var ended: Bool
    /// A video still being downloaded is waiting for data: it goes on by itself.
    var waiting: Bool
    /// Where this file was picked up from, for the few seconds the note about it shows.
    var resumedFrom: Double?
    var volume: Double
    var muted: Bool
    /// How fast it plays, 1 as made.
    var speed: Double
    /// Seconds subtitles are shown late (negative: early).
    var subtitleDelay: Double
    var picture: PictureInfo
    /// The latest small picture made for over the seek bar.
    var thumbnail: ThumbnailInfo?
    /// Frames saved so far, and the last one's file or why it could not be saved.
    var savedFrames: Int
    var savedFrame: String?
    var savedFrameError: String?
    var fullscreen: Bool
    /// "auto", "passthrough", "sdr".
    var mode: String
    var video: VideoInfo?
    var signal: SignalInfo?
    var sound: SoundInfo?
    var audioTracks: [TrackInfo]
    var subtitleTracks: [TrackInfo]
    /// The tracks in use, by `TrackInfo.id`; nil for none.
    var audioTrack: Int?
    var subtitleTrack: Int?
    /// A track of text shown at the top as well, in another language.
    var secondSubtitleTrack: Int?
    /// In order; empty when the file has fewer than two.
    var chapters: [ChapterInfo]
    /// The chapter playing, by its place in `chapters`.
    var chapter: Int?
    /// The opening or the credits playing, while the button to skip them is offered.
    var skip: SkipInfo?
    /// What was just skipped by itself ("opening", "credits"), while the way back is offered.
    var skipped: String?
    /// dB the file plays louder by (negative: quieter) to even it out with others, once
    /// measured; and whether it is being measured.
    var levelGain: Double?
    var levelMeasuring: Bool
    /// The sleep timer, while it runs.
    var sleep: SleepInfo?
    var display: DisplayInfo
    var settings: SettingsInfo
    var queue: QueueInfo?
    var sharing: SharingInfo?

    static let empty = Status(
        file: nil, path: nil, recent: [], error: nil, position: 0, duration: 0, paused: false, ended: false,
        waiting: false, resumedFrom: nil, volume: 1,
        muted: false, speed: 1, subtitleDelay: 0, picture: PictureInfo(shape: 0, cut: 0, fill: false),
        thumbnail: nil, savedFrames: 0, savedFrame: nil, savedFrameError: nil, fullscreen: false, mode: "auto", video: nil, signal: nil, sound: nil,
        audioTracks: [], subtitleTracks: [], audioTrack: nil, subtitleTrack: nil, secondSubtitleTrack: nil,
        chapters: [], chapter: nil, skip: nil, skipped: nil, levelGain: nil, levelMeasuring: false, sleep: nil,
        display: DisplayInfo(name: "", hdr: "unsupported", peak: 0, min: nil, headroom: 1, peakKnown: false),
        settings: .standard)
}

// MARK: - What is being done to the picture

/// What the player requested and what it can verify about the output signal.
enum Treatment: Equatable {
    /// SDR shown as SDR.
    case asIs
    /// The reported peak fits the target range, or the source peak is unknown.
    case withinRange
    case unknownPeak
    /// The output transfer and primaries match the requested HDR passthrough.
    case passedThrough
    /// HDR brighter than the display: highlights are mapped into its range.
    case mapped(to: Double)
    /// HDR on a display that is showing SDR.
    case toSdr
    /// SDR shown as HDR: its highlights are raised, to this at most, and the rest left alone.
    case raised(to: Double)

    var needsMapping: Bool {
        switch self {
        case .asIs, .withinRange, .unknownPeak, .passedThrough: return false
        case .mapped, .toSdr, .raised: return true
        }
    }
}

extension Status {
    /// The chapter at this time, by its place in `chapters`. Like the player, a time just
    /// short of a chapter's start counts as in it.
    func chapter(at seconds: Double) -> Int? {
        chapters.lastIndex { $0.start <= seconds + 0.4 }
    }

    /// What to call the n-th chapter: its own title, with the plain numbered ones a file
    /// often carries ("Chapter 03") said in the interface's language.
    func chapterName(_ n: Int) -> String {
        let title = chapters[n].title.trimmingCharacters(in: .whitespaces)
        if let match = title.wholeMatch(of: #/(?i)chapter\s*0*(\d+)/#) {
            return L("Chapter {0}", match.1)
        }
        return title.isEmpty ? L("Chapter {0}", n + 1) : title
    }

    var isHdrSource: Bool { video.map { $0.transfer != "SDR" } ?? false }

    /// Brightest level the content claims, in cd/m².
    var contentPeak: Double? { video?.maxCll ?? video?.masteringMax }

    /// "Dolby Vision", "HDR10+", "HDR10", "HLG", "SDR".
    var formatName: String {
        guard let video else { return "" }
        if playsAsDolbyVision { return "Dolby Vision" }
        if signal?.hdr10Plus == true { return "HDR10+" }
        switch video.transfer {
        case "PQ": return "HDR10"
        case "HLG": return "HLG"
        default: return "SDR"
        }
    }

    /// The file is Dolby Vision and is shown as such, not as the plain signal it also is.
    var playsAsDolbyVision: Bool {
        guard let video, video.dolbyVision != nil else { return false }
        // What reached the screen, once something has; until then, what was asked for.
        return signal?.dolbyVision ?? (video.baseLayer == nil || settings.dolbyVision)
    }

    var treatment: Treatment? {
        guard let video, let signal else { return nil }
        if video.transfer == "SDR" { return signal.expanded ? .raised(to: signal.outputPeak) : .asIs }
        if signal.outputTransfer == "SDR" { return .toSdr }
        if signal.passthrough { return .passedThrough }
        guard let peak = contentPeak, peak > 0, signal.outputPeak > 0 else { return .unknownPeak }
        return peak > signal.outputPeak ? .mapped(to: signal.outputPeak) : .withinRange
    }
}

// MARK: - Interface state

@MainActor
final class PlayerModel: ObservableObject {
    // Keep the playhead observable on its own. Only the transport and mini
    // progress line need to redraw for a tick, even with a panel open.
    @Observable fileprivate final class Playhead {
        var seconds = 0.0
    }
    private let playhead = Playhead()
    private(set) var status = Status.empty
    @Published var controlsVisible = true
    /// The panel open at the top right, if any. One at a time.
    enum Panel { case none, signal, settings, queue, television }
    @Published var panel = Panel.none

    func toggle(_ wanted: Panel) {
        withAnimation(.smooth(duration: 0.4)) { panel = panel == wanted ? .none : wanted }
    }

    /// Change a preference ("subtitleScale", "1.2"). The player keeps it and puts it into effect.
    func set(_ key: String, _ value: String) {
        send("set \(key) \(value)")
    }
    @Published var dropTargeted = false
    /// The action whose new key the next key pressed is: the settings asked for it.
    @Published var capturingKey: String?
    /// A seek the user asked for that the engine has not caught up with yet.
    @Published var seekTarget: Double?
    @Published var showsRemaining = false

    /// Sends a command to the engine ("toggle-pause", "seek-to 12.5", ...).
    var send: (String) -> Void = { _ in }
    /// Called when the controls appear or disappear, to fade the window's own buttons with them.
    var onControlsVisibility: (Bool) -> Void = { _ in }

    /// The pieces of glass the pointer is over. While there is one, the controls stay.
    private var hovered: Set<String> = []
    private var hovering: Bool { !hovered.isEmpty }

    func hover(_ piece: String, _ inside: Bool) {
        if inside {
            hovered.insert(piece)
        } else {
            hovered.remove(piece)
            if hovered.isEmpty { scheduleHide() }
        }
    }
    /// Keep the controls up regardless (for screenshots and tests).
    var pinned = false

    private var hideTimer: Timer?
    private var seekTimer: Timer?

    /// Where the seek bar should stand: the requested position until playback gets there.
    var shownPosition: Double { seekTarget ?? playhead.seconds }

    /// The window is small, in a corner, above everything: the player as a picture in a picture.
    @Published var mini = false
    /// The window stays above other windows.
    @Published var onTop = false

    /// A line said for a moment above the controls: what a key just changed.
    @Published var note: String?
    private var noteTimer: Timer?

    private func say(_ text: String) {
        withAnimation(.smooth(duration: 0.25)) { note = text }
        noteTimer?.invalidate()
        noteTimer = Timer.scheduledTimer(withTimeInterval: 1.6, repeats: false) { [weak self] _ in
            Task { @MainActor in withAnimation(.smooth(duration: 0.4)) { self?.note = nil } }
        }
    }

    /// Small pictures over the seek bar, by their file, once read.
    private var thumbnails: [String: NSImage] = [:]
    private var thumbnailAsked: (at: Double, when: Date) = (-1, .distantPast)

    /// The pointer is over the seek bar at `seconds` (nil: it left). A small picture of that
    /// moment is asked for, a few times a second at most and only once it has moved on.
    func pointing(at seconds: Double?) {
        guard let seconds, status.duration > 0 else { return }
        let step = max(status.duration / 300, 1)
        if abs(seconds - thumbnailAsked.at) < step / 2 || Date().timeIntervalSince(thumbnailAsked.when) < 0.08 {
            return
        }
        thumbnailAsked = (seconds, Date())
        send("thumbnail \(seconds)")
    }

    /// The latest small picture made, if there is one yet.
    var thumbnail: NSImage? {
        guard let path = status.thumbnail?.path else { return nil }
        if let image = thumbnails[path] { return image }
        guard let image = NSImage(contentsOfFile: path) else { return nil }
        if thumbnails.count > 400 { thumbnails.removeAll() }
        thumbnails[path] = image
        return image
    }

    func update(_ new: Status) {
        if new.file != status.file { thumbnails.removeAll(); thumbnailAsked = (-1, .distantPast) }
        // The system's own list of recent files (the Dock's menu) hears of each one opened.
        if let path = new.path, path != status.path {
            NSDocumentController.shared.noteNewRecentDocumentURL(URL(fileURLWithPath: path))
        }
        if let target = seekTarget, abs(new.position - target) < 1.0 { seekTarget = nil }
        // Changed while the same file plays: by a key, a menu, the system's controls.
        if new.file != nil, new.file == status.file {
            if new.speed != status.speed { say(speedNote(new.speed)) }
            if new.subtitleDelay != status.subtitleDelay { say(subtitleDelayNote(new.subtitleDelay)) }
            if new.settings.nightMode != status.settings.nightMode {
                say(new.settings.nightMode ? L("Night sound on") : L("Night sound off"))
            }
            if new.savedFrames != status.savedFrames {
                say(new.savedFrameError == nil
                    ? L("Frame saved to Pictures")
                    : L("The frame could not be saved"))
            }
        }
        let wasPlaying = isPlaying
        // A television asks to be let in: the question is put where it cannot be missed,
        // whatever the window was showing, and the Dock says that something is wanted.
        if new.sharing?.asking != nil, status.sharing?.asking == nil {
            if mini { send("mini") }
            withAnimation(.smooth(duration: 0.4)) { panel = .television }
            reveal()
            NSApp.requestUserAttention(.informationalRequest)
        }
        var previous = status
        previous.position = new.position
        if previous != new { objectWillChange.send() }
        status = new
        if playhead.seconds != new.position { playhead.seconds = new.position }
        if status.file == nil {
            if panel == .signal || panel == .queue { panel = .none }
            hovered.removeAll()
        }
        if isPlaying != wasPlaying { isPlaying ? scheduleHide() : reveal() }
        keepAwake(isPlaying)
        keepServing(status.sharing?.keepAwake == true)
    }

    var isPlaying: Bool { status.file != nil && !status.paused && !status.ended }

    /// Held while a film plays: nobody touches the keyboard for two hours, and without this
    /// the display dims and the Mac goes to sleep in the middle of it. Let go on pause and at
    /// the end, so that a paused film does not keep the screen on all night.
    private var awake: NSObjectProtocol?

    private func keepAwake(_ wanted: Bool) {
        if wanted, awake == nil {
            awake = ProcessInfo.processInfo.beginActivity(
                options: [.idleDisplaySleepDisabled, .idleSystemSleepDisabled],
                reason: "Playing a film")
        } else if !wanted, let held = awake {
            ProcessInfo.processInfo.endActivity(held)
            awake = nil
        }
    }

    /// Held while a television reads a film from this Mac, and a little after: the Mac going
    /// to sleep would stop the film in another room. The display may sleep; nobody is here.
    private var serving: NSObjectProtocol?

    private func keepServing(_ wanted: Bool) {
        if wanted, serving == nil {
            serving = ProcessInfo.processInfo.beginActivity(
                options: [.idleSystemSleepDisabled],
                reason: "A television is watching a film from this Mac")
        } else if !wanted, let held = serving {
            ProcessInfo.processInfo.endActivity(held)
            serving = nil
        }
    }

    func seek(to seconds: Double) {
        let target = max(0, min(seconds, status.duration))
        seekTarget = target
        send("seek-to \(target)")
        seekTimer?.invalidate()
        seekTimer = Timer.scheduledTimer(withTimeInterval: 2.5, repeats: false) { [weak self] _ in
            Task { @MainActor in self?.seekTarget = nil }
        }
    }

    /// Step to the next subtitle track, ending with "off"; and the same for sound, without the off.
    func cycleSubtitles() {
        let ids = status.subtitleTracks.map(\.id)
        guard !ids.isEmpty else { return }
        if let current = status.subtitleTrack, let at = ids.firstIndex(of: current) {
            send(at + 1 < ids.count ? "subtitle-track \(ids[at + 1])" : "subtitle-track off")
        } else {
            send("subtitle-track \(ids[0])")
        }
    }

    /// Move a file of the queue. Shown at once, without waiting for the player to say so.
    func moveInQueue(from: Int, to: Int) {
        if var queue = status.queue, queue.items.indices.contains(from), queue.items.indices.contains(to) {
            let playing = queue.current.map { queue.items[$0] }
            queue.items.insert(queue.items.remove(at: from), at: to)
            if let playing { queue.current = queue.items.firstIndex(of: playing) }
            status.queue = queue
        }
        send("queue-move \(from) \(to)")
    }

    func cycleSound() {
        let ids = status.audioTracks.map(\.id)
        guard ids.count > 1, let current = status.audioTrack, let at = ids.firstIndex(of: current) else { return }
        send("audio-track \(ids[(at + 1) % ids.count])")
    }

    /// The pointer moved or a key was pressed: show the controls and restart the countdown.
    func reveal() {
        if !controlsVisible {
            withAnimation(.smooth(duration: 0.3)) { controlsVisible = true }
            onControlsVisibility(true)
        }
        scheduleHide()
    }

    private func scheduleHide() {
        hideTimer?.invalidate()
        hideTimer = Timer.scheduledTimer(withTimeInterval: 2.6, repeats: false) { [weak self] _ in
            Task { @MainActor in self?.hideIfIdle() }
        }
    }

    private func hideIfIdle() {
        // While paused, or with the pointer on a control or the panel open, the controls stay.
        guard isPlaying, !hovering, panel == .none, !pinned, controlsVisible else { return }
        hovered.removeAll()
        withAnimation(.smooth(duration: 0.5)) { controlsVisible = false }
        onControlsVisibility(false)
        NSCursor.setHiddenUntilMouseMoves(true)
    }
}
