// The player's controls: three pieces of system glass floating over the picture.
//
//   top left      the file's name; opens another file
//   top right     the signal lens: what the video is and what is being done to it;
//                 opens into the signal panel with the light ruler
//   bottom        transport: play, time, seek, volume, full screen
//
// One rule carries over from the BitSpring audio player: colour means the signal and nothing
// else. Brass when the picture reaches the screen as it was mastered, violet when it is being
// changed to fit the display. Everything you can press is porcelain.

import AppKit
import SwiftUI

// MARK: - Tokens

extension Color {
    init(hex: UInt32) {
        self.init(
            .sRGB,
            red: Double((hex >> 16) & 0xFF) / 255,
            green: Double((hex >> 8) & 0xFF) / 255,
            blue: Double(hex & 0xFF) / 255)
    }

    static let porcelain = Color(hex: 0xE8EDEA)
    static let brass = Color(hex: 0xC9A45C)
    static let violet = Color(hex: 0x8C7AE6)
    static let alarm = Color(hex: 0xE5625E)
    static let slate = Color(hex: 0x121D23)
    /// Secondary text. Kept as dimmed porcelain so it holds up over any picture.
    static let quiet = Color.porcelain.opacity(0.66)
}

extension Font {
    /// Numbers: condensed and fixed-width, so times do not twitch as they count.
    static func figures(_ size: CGFloat, weight: Font.Weight = .medium) -> Font {
        .system(size: size, weight: weight).monospacedDigit().width(.condensed)
    }
}

/// The one glass used everywhere: the system's, toned towards slate so that porcelain text
/// stays readable over the brightest highlights and the panel itself never glares.
func playerGlass(interactive: Bool = false) -> Glass {
    Glass.regular.tint(Color.slate.opacity(0.38)).interactive(interactive)
}

extension Treatment {
    var color: Color { untouched ? .brass : .violet }
}

enum Layout {
    /// Gap above the top row of glass.
    static let topInset: CGFloat = 8
    /// Height of the capsules in the top row.
    static let topHeight: CGFloat = 36
}

// MARK: - Words

/// The system's first language, unless `BSV_LANG` names another (for trying a translation).
private let russian = (ProcessInfo.processInfo.environment["BSV_LANG"] ?? Locale.preferredLanguages.first ?? "en")
    .hasPrefix("ru")

func L(_ en: String, _ ru: String) -> String { russian ? ru : en }

let nitsUnit = L("cd/m²", "кд/м²")

/// A number with at most `places` decimals and no trailing zeros.
func trimmed(_ value: Double, places: Int = 3) -> String {
    String(format: "%.\(places)f", value)
        .replacingOccurrences(of: "\\.?0+$", with: "", options: .regularExpression)
}

/// "1×", "1.25×".
func speedName(_ speed: Double) -> String { trimmed(speed, places: 2) + "×" }

func speedNote(_ speed: Double) -> String {
    speed == 1 ? L("Normal speed", "Обычная скорость") : L("Speed \(speedName(speed))", "Скорость \(speedName(speed))")
}

/// "Subtitles 0.3 s later".
func subtitleDelayNote(_ delay: Double) -> String {
    let amount = trimmed(abs(delay), places: 1)
    if delay > 0 { return L("Subtitles \(amount) s later", "Субтитры позже на \(amount) с") }
    if delay < 0 { return L("Subtitles \(amount) s earlier", "Субтитры раньше на \(amount) с") }
    return L("Subtitles on time", "Субтитры без сдвига")
}

func nits(_ value: Double) -> String {
    if value >= 10 { return String(format: "%.0f", value) }
    if value >= 0.1 { return trimmed(value, places: 2) }
    return trimmed(value, places: 4)
}

/// Codec names the way they are written on a box, not the way FFmpeg spells them.
func codecName(_ raw: String) -> String {
    switch raw.lowercased() {
    case "h264": return "H.264"
    case "hevc": return "HEVC"
    case "av1": return "AV1"
    case "vp9": return "VP9"
    case "vvc": return "VVC"
    case "mpeg2video": return "MPEG-2"
    case "eac3": return "E-AC-3"
    case "ac3": return "AC-3"
    case "truehd": return "TrueHD"
    case "dts": return "DTS"
    case "aac": return "AAC"
    case "flac": return "FLAC"
    case "opus": return "Opus"
    case "vorbis": return "Vorbis"
    case "mp3": return "MP3"
    default: return raw.hasPrefix("pcm_") ? "PCM" : raw.uppercased()
    }
}

/// "English", "Русский": the language a track is in, from the code the file carries.
func languageName(_ code: String) -> String? {
    guard !code.isEmpty, code != "und" else { return nil }
    // Files often use the older bibliographic codes, which the system does not know.
    let modern = [
        "ger": "de", "fre": "fr", "chi": "zh", "cze": "cs", "dut": "nl", "gre": "el", "rum": "ro",
        "per": "fa", "slo": "sk", "ice": "is", "mac": "mk", "may": "ms", "arm": "hy", "baq": "eu",
        "bur": "my", "geo": "ka", "tib": "bo", "wel": "cy", "alb": "sq",
    ]
    let locale = Locale(identifier: russian ? "ru" : "en")
    guard let name = locale.localizedString(forLanguageCode: modern[code] ?? code) else { return code }
    return name.prefix(1).uppercased() + name.dropFirst()
}

extension TrackInfo {
    /// How a sound track reads in the menu: "English, Surround, E-AC-3 5.1".
    var soundLabel: String {
        var parts: [String] = []
        if let language = languageName(language) { parts.append(language) }
        if !title.isEmpty { parts.append(title) }
        var format = codecName(codec)
        if profile.contains("Atmos") { format += " Atmos" }
        if profile.contains("HD MA") { format += "-HD MA" }
        let speakers = layout.replacingOccurrences(of: "\\(.*\\)", with: "", options: .regularExpression)
        parts.append(speakers.isEmpty ? format : "\(format) \(speakers)")
        return parts.joined(separator: ", ")
    }

    /// How a subtitle track reads in the menu: "Russian, forced".
    var subtitleLabel: String {
        var parts: [String] = []
        // A file beside the video has a name and no number of its own.
        if let language = languageName(language) {
            parts.append(language)
        } else if id < 1000 || title.isEmpty {
            parts.append(L("Track \(id)", "Дорожка \(id)"))
        }
        if !title.isEmpty { parts.append(title) }
        if forced { parts.append(L("forced", "форсированные")) }
        if hearingImpaired { parts.append(L("for the hard of hearing", "для слабослышащих")) }
        return parts.joined(separator: ", ")
    }
}

func kilohertz(_ rate: Int) -> String {
    trimmed(Double(rate) / 1000, places: 1) + L(" kHz", " кГц")
}

func clock(_ seconds: Double) -> String {
    let s = Int(max(0, seconds.rounded(.down)))
    return s >= 3600
        ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60)
        : String(format: "%d:%02d", s / 60, s % 60)
}

extension Treatment {
    /// The two or three words next to the format name in the lens.
    var short: String {
        switch self {
        case .asIs: return L("as is", "как есть")
        case .asMastered: return L("as mastered", "как задумано")
        case .passedThrough: return L("passed through", "без обработки")
        case .mapped(let peak): return L("mapped to \(nits(peak)) \(nitsUnit)", "сведено к \(nits(peak)) \(nitsUnit)")
        case .toSdr: return L("mapped down to SDR", "сведено в SDR")
        case .raised(let peak): return L("highlights up to \(nits(peak)) \(nitsUnit)", "света до \(nits(peak)) \(nitsUnit)")
        }
    }
}

// MARK: - Root

struct PlayerOverlay: View {
    @ObservedObject var model: PlayerModel
    @Namespace private var glass

    var body: some View {
        ZStack {
            // The picture itself: drag it to move the window, double-click for full screen.
            Color.clear
                .contentShape(Rectangle())
                .gesture(WindowDragGesture())
                .onTapGesture(count: 2) { model.send("toggle-fullscreen") }

            // With the settings open, a click on the picture puts them away and does nothing
            // else: the second click of a double-click finds them already closed. The same
            // for the television's panel.
            if model.panel == .settings || model.panel == .television {
                Color.clear
                    .contentShape(Rectangle())
                    .gesture(WindowDragGesture())
                    .onTapGesture { model.toggle(model.panel) }
            }

            if model.status.file == nil {
                EmptyState(model: model)
                // Settings are within reach before anything is open, and so is the television.
                GlassEffectContainer(spacing: 18) {
                    HStack(alignment: .top, spacing: 12) {
                        TelevisionCorner(model: model, glass: glass)
                        SettingsCorner(model: model, glass: glass)
                    }
                    .padding(.trailing, 20)
                    .padding(.top, Layout.topInset)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                }
            } else if model.mini {
                // Small, the window holds only what a glance needs.
                if model.controlsVisible { MiniControls(model: model).transition(.opacity) }
            } else if model.controlsVisible {
                controls.transition(.opacity)
            }

            // The film was picked up where it was left: say so for a moment, and offer its
            // beginning. It stands just above the transport bar, whether or not that shows.
            if let note = model.note {
                // What a key just changed, in the same place.
                Text(note)
                    .font(.system(size: 13, weight: .medium))
                    .padding(.horizontal, 16)
                    .frame(height: 38)
                    .glassEffect(playerGlass(), in: .capsule)
                    .padding(.bottom, 22 + 56 + 12)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                    .allowsHitTesting(false)
                    .transition(.opacity)
            } else if model.status.waiting {
                // A video still being downloaded has not got this far yet. Nothing to press:
                // it goes on by itself.
                HStack(spacing: 9) {
                    ProgressView().controlSize(.small)
                    Text(L("Waiting for the download", "Ждём загрузку"))
                        .font(.system(size: 13, weight: .medium))
                }
                .padding(.horizontal, 16)
                .frame(height: 38)
                .glassEffect(playerGlass(), in: .capsule)
                .padding(.bottom, 22 + 56 + 12)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                .allowsHitTesting(false)
                .transition(.opacity)
            } else if let kind = model.status.skipped {
                SkippedNote(kind: kind) { model.send("skip-back") }
                    .padding(.bottom, 22 + 56 + 12)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                    .transition(.opacity)
            } else if let from = model.status.resumedFrom {
                ResumeNote(from: from) { model.send("seek-to 0") }
                    .padding(.bottom, 22 + 56 + 12)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                    .transition(.opacity)
            }

            // An opening or credits are playing: the one solid thing over the picture, in the
            // corner the eye goes to when a scene is over. It stays whether or not the controls do.
            if let skip = model.status.skip, !model.mini {
                SkipButton(skip: skip) { model.send("skip-segment") }
                    .padding(.trailing, 24)
                    .padding(.bottom, 22 + 56 + 12)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                    .transition(.opacity)
            }

            if model.dropTargeted {
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(Color.porcelain.opacity(0.8), style: StrokeStyle(lineWidth: 2, dash: [10, 8]))
                    .padding(14)
                    .allowsHitTesting(false)
            }
        }
        .ignoresSafeArea()
        .animation(.smooth(duration: 0.35), value: model.status.resumedFrom != nil)
        .animation(.smooth(duration: 0.35), value: model.status.skip?.kind)
        .animation(.smooth(duration: 0.35), value: model.status.skipped)
        .animation(.smooth(duration: 0.35), value: model.status.waiting)
        .environment(\.colorScheme, .dark)
        .foregroundStyle(Color.porcelain)
        .onDrop(of: [.fileURL], isTargeted: $model.dropTargeted) { providers in
            guard !providers.isEmpty else { return false }
            droppedPaths(providers) { model.send("open " + $0.joined(separator: "\n")) }
            return true
        }
    }

    private var controls: some View {
        GeometryReader { geometry in
            let width = geometry.size.width
            let panel = model.panel
            // The window's own close, minimise and zoom buttons sit top left unless in full screen.
            let leading: CGFloat = model.status.fullscreen ? 20 : 92
            // An open panel is 372 wide. In a window too narrow for it and everything else,
            // the lens on the other side steps out until the panel closes.
            let wide = panel == .settings || panel == .television
            let showsSignal = model.status.video != nil
                && !(panel == .queue && width < 800) && !(wide && width < 980)
            let showsQueue = !(panel == .signal && width < 740) && !(wide && width < 750)
            // A window shaped to a vertical video can be narrower than one can be dragged to:
            // there the row keeps symbols only, and the name gives way to the list, which
            // shows it too.
            let tight = width < 460
            let hasQueue = model.status.queue != nil

            GlassEffectContainer(spacing: 18) {
                VStack(spacing: 0) {
                    HStack(alignment: .top, spacing: 12) {
                        // The list opens in the place of the file's name: it says the same and more.
                        if panel != .queue && !(tight && showsQueue && hasQueue) {
                            // The name takes what the row has left, and is cut short where
                            // that is not enough.
                            TitleCapsule(model: model)
                                .onHover { model.hover("title", $0) }
                                .layoutPriority(1)
                        }
                        if showsQueue {
                            QueueCorner(model: model, glass: glass, listHeight: geometry.size.height - 330, short: tight)
                                .onHover { model.hover("queue", $0) }
                        }
                        Spacer(minLength: 0)
                        TelevisionCorner(model: model, glass: glass)
                            .onHover { model.hover("television", $0) }
                        SettingsCorner(model: model, glass: glass)
                            .onHover { model.hover("settings", $0) }
                        if panel == .signal {
                            SignalPanel(model: model)
                                .glassEffect(playerGlass(), in: .rect(cornerRadius: 24, style: .continuous))
                                .glassEffectID("signal", in: glass)
                                .onHover { model.hover("signal", $0) }
                        } else if showsSignal {
                            SignalLens(model: model, detail: tight ? .dot : width < 720 ? .format : .full)
                                .fixedSize()
                                .glassEffect(playerGlass(interactive: true), in: .capsule)
                                .glassEffectID("signal", in: glass)
                                .onHover { model.hover("signal", $0) }
                        }
                    }
                    .padding(.leading, leading)
                    .padding(.trailing, 20)
                    .padding(.top, Layout.topInset)

                    Spacer(minLength: 0)

                    Transport(model: model)
                        .onHover { model.hover("transport", $0) }
                        .frame(maxWidth: 820)
                        .padding(.horizontal, 24)
                        .padding(.bottom, 22)
                }
                .frame(width: width)
            }
        }
    }
}

// MARK: - Small, in a corner

/// The controls of the small window: playing or paused in the middle, the way back to the
/// big window, and how far the film has gone.
private struct MiniControls: View {
    @ObservedObject var model: PlayerModel

    var body: some View {
        let status = model.status
        ZStack {
            Button {
                model.send(status.ended ? "seek-to 0" : "toggle-pause")
            } label: {
                Image(systemName: status.ended ? "arrow.counterclockwise" : (status.paused ? "play.fill" : "pause.fill"))
                    .font(.system(size: 17, weight: .bold))
                    .foregroundStyle(Color.slate)
                    .frame(width: 44, height: 44)
                    .background(Circle().fill(status.treatment?.color ?? .porcelain))
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .onHover { model.hover("mini-play", $0) }

            Button {
                model.send("mini")
            } label: {
                Image(systemName: "arrow.up.left.and.arrow.down.right")
                    .font(.system(size: 12, weight: .semibold))
                    .frame(width: 30, height: 30)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .glassEffect(playerGlass(interactive: true), in: .circle)
            .help(L("Back to the big window (⌃⌘P)", "Обратно в большое окно (⌃⌘P)"))
            .onHover { model.hover("mini-back", $0) }
            .padding(10)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)

            // How far it has gone: a line along the bottom edge, in the signal's colour.
            GeometryReader { geometry in
                let fraction = status.duration > 0 ? min(max(model.shownPosition / status.duration, 0), 1) : 0
                Rectangle()
                    .fill(status.treatment?.color ?? .porcelain)
                    .frame(width: geometry.size.width * fraction, height: 3)
                    .frame(maxHeight: .infinity, alignment: .bottom)
            }
            .allowsHitTesting(false)
        }
    }
}

// MARK: - Resume note

/// "Picked up from 10:06", with a way back to the beginning.
private struct ResumeNote: View {
    let from: Double
    let restart: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Text(L("Picked up from \(clock(from))", "Продолжено с \(clock(from))"))
                .font(.system(size: 13))
                .foregroundStyle(Color.quiet)
            Button(action: restart) {
                Text(L("From the start", "С начала"))
                    .font(.system(size: 13, weight: .medium))
                    .padding(.horizontal, 12)
                    .frame(height: 26)
                    .background(Capsule().fill(Color.black.opacity(0.22)))
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
        }
        .padding(.leading, 16)
        .padding(.trailing, 6)
        .frame(height: 38)
        .glassEffect(playerGlass(interactive: true), in: .capsule)
    }
}

// MARK: - Openings and credits

/// "Skip opening 1:12": what is left of it, and the way past it.
private struct SkipButton: View {
    let skip: SkipInfo
    let press: () -> Void

    private var title: String {
        if skip.action == "next" { return L("Next episode", "Следующая серия") }
        return skip.kind == "opening"
            ? L("Skip opening", "Пропустить заставку")
            : L("Skip credits", "Пропустить титры")
    }

    var body: some View {
        Button(action: press) {
            HStack(spacing: 10) {
                Image(systemName: skip.action == "next" ? "forward.end.fill" : "forward.fill")
                    .font(.system(size: 12, weight: .bold))
                Text(title)
                    .font(.system(size: 14, weight: .semibold))
                if skip.action == "skip" && skip.left >= 1 {
                    Text(clock(skip.left))
                        .font(.system(size: 13, weight: .medium).monospacedDigit())
                        .opacity(0.5)
                }
            }
            .foregroundStyle(Color.slate)
            .padding(.horizontal, 18)
            .frame(height: 40)
            .background(Capsule().fill(Color.porcelain))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .shadow(color: .black.opacity(0.35), radius: 12, y: 4)
    }
}

/// "Opening skipped", with a way back to it.
private struct SkippedNote: View {
    let kind: String
    let back: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Text(kind == "opening"
                ? L("Opening skipped", "Заставка пропущена")
                : L("Credits skipped", "Титры пропущены"))
                .font(.system(size: 13))
                .foregroundStyle(Color.quiet)
            Button(action: back) {
                Text(L("Watch it", "Смотреть"))
                    .font(.system(size: 13, weight: .medium))
                    .padding(.horizontal, 12)
                    .frame(height: 26)
                    .background(Capsule().fill(Color.black.opacity(0.22)))
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
        }
        .padding(.leading, 16)
        .padding(.trailing, 6)
        .frame(height: 38)
        .glassEffect(playerGlass(interactive: true), in: .capsule)
    }
}

// MARK: - Title

private struct TitleCapsule: View {
    @ObservedObject var model: PlayerModel

    var body: some View {
        Button {
            model.send("open-dialog")
        } label: {
            Hug(limit: 420) {
                HStack(spacing: 8) {
                    Image(systemName: "folder")
                        .font(.system(size: 13, weight: .medium))
                    Text(model.status.file ?? "")
                        .font(.system(size: 13, weight: .medium))
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                .padding(.horizontal, 14)
            }
            .frame(height: 36)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .glassEffect(playerGlass(interactive: true), in: .capsule)
        .help(L("Open another video, a folder or a playlist", "Открыть другое видео, папку или плейлист"))
    }
}

/// As wide as what is in it wants to be, up to a limit, and narrower when offered less.
struct Hug: SwiftUI.Layout {
    var limit: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: LayoutSubviews, cache: inout ()) -> CGSize {
        guard let view = subviews.first else { return .zero }
        let wanted = view.sizeThatFits(.unspecified)
        return CGSize(width: min(wanted.width, limit, proposal.width ?? .infinity), height: wanted.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: LayoutSubviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

// MARK: - Signal lens and panel

private struct SignalLens: View {
    @ObservedObject var model: PlayerModel
    /// How much it says: in a narrow window the format alone, in the narrowest only its
    /// colour. What is done with the picture is a click away.
    enum Detail { case full, format, dot }
    var detail = Detail.full

    var body: some View {
        Button {
            model.toggle(.signal)
        } label: {
            HStack(spacing: 8) {
                SignalDot(treatment: model.status.treatment)
                if detail != .dot {
                    Text(model.status.formatName)
                        .font(.system(size: 13, weight: .semibold))
                }
                if detail == .full, let treatment = model.status.treatment {
                    Text(treatment.short)
                        .font(.system(size: 13))
                        .foregroundStyle(Color.quiet)
                }
            }
            .padding(.horizontal, 14)
            .frame(height: 36)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .help(L("How the picture is being shown", "Как показывается картинка"))
    }
}

private struct SignalDot: View {
    let treatment: Treatment?

    var body: some View {
        Circle()
            .fill(treatment?.color ?? Color.quiet)
            .frame(width: 8, height: 8)
    }
}

private struct SignalPanel: View {
    @ObservedObject var model: PlayerModel

    private var status: Status { model.status }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Button {
                model.toggle(.signal)
            } label: {
                HStack(spacing: 8) {
                    SignalDot(treatment: status.treatment)
                    Text(headline)
                        .font(.system(size: 15, weight: .semibold))
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.up")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Color.quiet)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Text(explanation)
                .font(.system(size: 13))
                .foregroundStyle(Color.quiet)
                .fixedSize(horizontal: false, vertical: true)

            if status.isHdrSource {
                LightRuler(status: status)
            }

            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 6) {
                ForEach(rows, id: \.0) { row in
                    GridRow {
                        Text(row.0)
                            .foregroundStyle(Color.quiet)
                            .gridColumnAlignment(.leading)
                        Text(row.1)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            .font(.system(size: 12))

            // A file that carries two versions of the picture: Dolby Vision, and the plain
            // signal its base layer is.
            if let base = status.video?.baseLayer {
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("Play as", "Показывать как"))
                        .font(.system(size: 12))
                        .foregroundStyle(Color.quiet)
                    Choice(
                        options: [("1", "Dolby Vision"), ("0", base)],
                        selected: status.settings.dolbyVision ? "1" : "0",
                        onSelect: { model.set("dolbyVision", $0) })
                }
            }

            // SDR on a display that is in HDR: its highlights may be given the room above white.
            // Not offered where the player would not do it: HDR set to "SDR always", or a
            // display without half as much again above SDR's 203 cd/m² (policy.rs).
            if status.video != nil, !status.isHdrSource, status.display.hdr == "on",
               status.mode != "sdr", status.display.peak >= 305 {
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("Highlights on this HDR display", "Света на этом HDR-дисплее"))
                        .font(.system(size: 12))
                        .foregroundStyle(Color.quiet)
                    Choice(
                        options: [
                            ("off", L("As graded", "Как есть")),
                            ("subtle", L("Subtle", "Мягко")),
                            ("standard", L("Raised", "Заметно")),
                            ("vivid", L("Vivid", "Ярко")),
                        ],
                        selected: status.settings.autoHdr,
                        onSelect: { model.set("autoHdr", $0) })
                }
            }

            if status.isHdrSource {
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("Who fits HDR to the screen", "Кто подгоняет HDR под экран"))
                        .font(.system(size: 12))
                        .foregroundStyle(Color.quiet)
                    Choice(
                        options: [
                            ("auto", L("The player", "Плеер")),
                            ("passthrough", L("The display", "Дисплей")),
                            ("sdr", L("Nobody: SDR", "Никто: SDR")),
                        ],
                        selected: status.mode == "tonemap" ? "auto" : status.mode,
                        onSelect: { model.send("mode \($0)") })
                }
            }
        }
        .padding(16)
        .frame(width: 372, alignment: .leading)
    }

    private var headline: String {
        guard let treatment = status.treatment else { return status.formatName }
        return "\(status.formatName), \(treatment.short)"
    }

    /// One or two sentences saying, in numbers, why the picture is treated the way it is.
    private var explanation: String {
        let display = status.display
        let peak = status.contentPeak.map(nits)
        switch status.treatment {
        case .none:
            return L("Waiting for the first frame.", "Ждём первый кадр.")
        case .asIs:
            return L(
                "An SDR video is shown as SDR. Nothing is stretched to look like HDR.",
                "SDR-видео показывается как SDR. Ничего не растягивается под HDR.")
        case .asMastered:
            if let peak {
                return L(
                    "The video goes up to \(peak) \(nitsUnit), this display to \(nits(display.peak)). Every level is shown as it was graded.",
                    "Видео доходит до \(peak) \(nitsUnit), дисплей до \(nits(display.peak)). Каждый уровень показан так, как его выставили при цветокоррекции.")
            }
            return L(
                "The video fits within this display's \(nits(display.peak)) \(nitsUnit).",
                "Видео укладывается в \(nits(display.peak)) \(nitsUnit) этого дисплея.")
        case .passedThrough:
            return L(
                "The video and its own metadata are sent on unchanged. Mapping to the screen is left to the display.",
                "Видео и его метаданные передаются без изменений. Сведение под экран делает сам дисплей.")
        case .mapped(let to):
            return L(
                "The video goes up to \(peak ?? "?") \(nitsUnit), this display to \(nits(to)). Highlights above that are compressed scene by scene; everything below stays where it was graded.",
                "Видео доходит до \(peak ?? "?") \(nitsUnit), дисплей до \(nits(to)). Света выше этого сжимаются по сценам; всё, что ниже, остаётся на своём месте.")
        case .raised(let to):
            let now = status.signal?.expandNow ?? 0
            if now > 0, now < to * 0.95 {
                return L(
                    "An SDR video on an HDR display. Its highlights are raised, in this scene to \(nits(now)) \(nitsUnit) of \(nits(to)) at most: less where much of the picture is bright. Everything below them is where it was graded.",
                    "SDR-видео на HDR-дисплее. Света подняты, в этой сцене до \(nits(now)) \(nitsUnit) из \(nits(to)) возможных: меньше там, где яркого в кадре много. Всё, что ниже, остаётся на своём месте.")
            }
            return L(
                "An SDR video on an HDR display. Its highlights are raised to as much as \(nits(to)) \(nitsUnit); everything below them is where it was graded.",
                "SDR-видео на HDR-дисплее. Света подняты до \(nits(to)) \(nitsUnit); всё, что ниже, остаётся на своём месте.")
        case .toSdr:
            if display.hdr == "off" {
                return L(
                    "HDR is switched off for \(display.name), so the picture is mapped down to SDR. Turn it on in System Settings, Displays.",
                    "HDR для \(display.name) выключен в системе, поэтому картинка сводится в SDR. Включите его в Системных настройках, раздел «Дисплеи».")
            }
            if status.mode == "sdr" {
                return L("You chose SDR output: the HDR picture is mapped down.", "Выбран вывод в SDR: HDR-картинка сводится вниз.")
            }
            return L(
                "\(display.name) shows SDR only, so the HDR picture is mapped down.",
                "\(display.name) показывает только SDR, поэтому HDR-картинка сводится вниз.")
        }
    }

    /// What is being done about frames in between, when anything was asked.
    private func motionRow(fps: Double) -> String? {
        let neural = status.settings.interpolation == "neural"
        switch status.signal?.inBetween {
        case "on":
            let doubled = fps > 0 ? ", " + trimmed(fps * 2) + L(" fps", " кадр/с") : ""
            return neural
                ? L("Frames added in between by a neural network (RIFE)", "Промежуточные кадры от нейросети (RIFE)") + doubled
                : L("Frames added in between by the system", "Промежуточные кадры от системы") + doubled
        case "unsuited":
            return neural
                ? L("No frames in between: only for 8-bit video at up to 30 fps",
                    "Промежуточных кадров нет: только для 8-битного видео до 30 кадр/с")
                : L("No frames in between: only for 8-bit video up to 1080p and 30 fps",
                    "Промежуточных кадров нет: только для 8-битного видео до 1080p и 30 кадр/с")
        case "slow":
            return L("Frames in between given up: this Mac cannot make them in time",
                     "Промежуточные кадры отключены: этот Mac не успевает их делать")
        case "unavailable":
            return L("No frames in between: the neural network did not start on this Mac",
                     "Промежуточных кадров нет: нейросеть не запустилась на этом Mac")
        default:
            return nil
        }
    }

    private var rows: [(String, String)] {
        var out: [(String, String)] = []
        if let v = status.video {
            let fps = v.fps > 0 ? ", " + trimmed(v.fps) + L(" fps", " кадр/с") : ""
            out.append((
                L("Video", "Видео"),
                "\(codecName(v.codec)), \(v.width) × \(v.height), \(v.bitDepth) " + L("bit", "бит") + fps))

            var colour = "\(v.primaries) \(v.transfer)"
            if let min = v.masteringMin, let max = v.masteringMax {
                colour += L(", mastered for \(nits(min))–\(nits(max)) \(nitsUnit)", ", мастер \(nits(min))–\(nits(max)) \(nitsUnit)")
            }
            if let profile = v.dolbyVision {
                colour += L(", Dolby Vision profile \(profile)", ", Dolby Vision, профиль \(profile)")
                if !status.playsAsDolbyVision {
                    colour += L(" (not used)", " (не используется)")
                } else if v.enhancementLayer {
                    colour += L(" (base layer only)", " (только базовый слой)")
                }
            }
            out.append((L("Colour", "Цвет"), colour))
            out.append((
                L("Decoding", "Декодер"),
                v.hardware ? L("The Mac's video decoder", "Аппаратный декодер Mac") : L("Software", "Программный")))
            if status.signal?.upscaled == true {
                let size = "\(v.width * 2) × \(v.height * 2)"
                out.append((
                    L("Scaling", "Масштаб"),
                    L("Doubled to \(size) by a neural network", "Удвоено до \(size) нейросетью")))
            } else if status.signal?.upscalingSlow == true {
                out.append((
                    L("Scaling", "Масштаб"),
                    L("Without the neural network for this video: the graphics card did not keep up with it",
                      "Без нейросети для этого видео: видеокарта за ней не успевала")))
            }
            if let motion = motionRow(fps: v.fps) {
                out.append((L("Motion", "Движение"), motion))
            }
            if status.signal?.interlaced == true {
                out.append((L("Fields", "Поля"), L("Interlaced, made whole", "Чересстрочное, поля склеены")))
            }
        }
        if let s = status.signal {
            var text = "\(s.outputPrimaries) \(s.outputTransfer), \(s.outputBits) " + L("bit", "бит")
            if s.outputTransfer != "SDR" && s.outputPeak > 0 {
                text += L(", up to \(nits(s.outputPeak)) \(nitsUnit)", ", до \(nits(s.outputPeak)) \(nitsUnit)")
            }
            out.append((L("Output", "Вывод"), text))
        }
        let d = status.display
        if !d.name.isEmpty {
            var text = d.name
            switch d.hdr {
            case "on":
                text += L(", HDR on", ", HDR включён")
                if d.headroom > 1.05 {
                    text += L(
                        ", \(trimmed(d.headroom, places: 1))× above white in use",
                        ", запас \(trimmed(d.headroom, places: 1))× над белым")
                }
            case "off": text += L(", HDR switched off", ", HDR выключен")
            default: text += L(", SDR only", ", только SDR")
            }
            out.append((L("Display", "Дисплей"), text))
        }
        if let a = status.sound {
            var text = codecName(a.codec)
            if a.profile.contains("Atmos") { text += " Atmos" }
            if a.profile.contains("HD MA") { text += "-HD MA" }
            // "5.1(side)" is FFmpeg's way of saying which speakers; the count is what matters here.
            let layout = a.layout.replacingOccurrences(of: "\\(.*\\)", with: "", options: .regularExpression)
            text += " \(layout), \(kilohertz(a.sampleRate))"
            out.append((L("Sound", "Звук"), text))

            var device = a.device
            if a.channels > a.deviceChannels {
                device += a.deviceChannels == 2
                    ? L(", mixed down to stereo", ", сведено в стерео")
                    : L(", mixed down to \(a.deviceChannels) channels", ", сведено в \(a.deviceChannels) канала")
            }
            if a.sampleRate != a.deviceRate {
                device += L(", resampled to \(kilohertz(a.deviceRate))", ", пересчитано в \(kilohertz(a.deviceRate))")
            }
            out.append((L("Plays on", "Играет на"), device))
        }
        return out
    }
}

/// A row of choices where one is on. Selection is porcelain, like everything you can press.
struct Choice: View {
    let options: [(String, String)]
    let selected: String
    let onSelect: (String) -> Void

    var body: some View {
        HStack(spacing: 2) {
            ForEach(options, id: \.0) { option in
                let on = option.0 == selected
                Button {
                    onSelect(option.0)
                } label: {
                    Text(option.1)
                        .font(.system(size: 12, weight: on ? .semibold : .regular))
                        .foregroundStyle(on ? Color.slate : Color.porcelain)
                        .frame(maxWidth: .infinity)
                        .frame(height: 26)
                        .background(Capsule().fill(on ? Color.porcelain : Color.clear))
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
            }
        }
        .padding(2)
        .background(Capsule().fill(Color.black.opacity(0.22)))
    }
}

/// The video's range of light against the display's, on one logarithmic scale.
///
/// The bar for the video is brass where the display shows it as graded and violet where it
/// has to be compressed. A tick marks the current scene's peak when the file says what it is.
private struct LightRuler: View {
    let status: Status

    private let low = 0.001
    private let high = 10_000.0
    private let labelWidth: CGFloat = 62

    var body: some View {
        Canvas { context, size in
            let scaleWidth = size.width - labelWidth
            func x(_ value: Double) -> CGFloat {
                let clamped = min(max(value, low), high)
                return labelWidth + CGFloat((log10(clamped) - log10(low)) / (log10(high) - log10(low))) * scaleWidth
            }
            func bar(_ from: Double, _ to: Double, y: CGFloat, color: Color) {
                guard to > from else { return }
                let rect = CGRect(x: x(from), y: y, width: max(x(to) - x(from), 2), height: 8)
                context.fill(Path(roundedRect: rect, cornerRadius: 4), with: .color(color))
            }
            func label(_ text: String, at point: CGPoint, anchor: UnitPoint, color: Color = .quiet) {
                context.draw(
                    Text(text).font(.figures(11)).foregroundStyle(color),
                    at: point, anchor: anchor)
            }

            // Decade lines, with a figure under a few of them.
            for exponent in -3...4 {
                let value = pow(10, Double(exponent))
                var line = Path()
                line.move(to: CGPoint(x: x(value), y: 0))
                line.addLine(to: CGPoint(x: x(value), y: 40))
                context.stroke(line, with: .color(Color.porcelain.opacity(0.14)), lineWidth: 1)
            }
            for (value, text) in [(0.01, "0.01"), (1.0, "1"), (100.0, "100"), (10_000.0, "10 000")] {
                let anchor: UnitPoint = value == high ? .topTrailing : .top
                label(text, at: CGPoint(x: x(value), y: 44), anchor: anchor)
            }
            label(nitsUnit, at: CGPoint(x: 0, y: 44), anchor: .topLeading)

            // The video.
            let contentMin = status.video?.masteringMin ?? 0.005
            let contentMax = status.contentPeak ?? 1000
            let limit: Double
            switch status.treatment {
            case .mapped(let to): limit = to
            case .toSdr: limit = 203
            default: limit = .infinity
            }
            label(L("Video", "Видео"), at: CGPoint(x: 0, y: 10), anchor: .leading, color: .porcelain)
            bar(contentMin, min(contentMax, limit), y: 6, color: .brass)
            if contentMax > limit {
                bar(limit, contentMax, y: 6, color: .violet)
            }
            if let scene = status.signal?.scenePeak, scene > 0 {
                var tick = Path()
                tick.move(to: CGPoint(x: x(scene), y: 2))
                tick.addLine(to: CGPoint(x: x(scene), y: 18))
                context.stroke(tick, with: .color(.porcelain), lineWidth: 2)
            }

            // The display.
            let display = status.display
            let displayMax = display.hdr == "on" ? display.peak : 203
            label(L("Display", "Дисплей"), at: CGPoint(x: 0, y: 30), anchor: .leading, color: .porcelain)
            bar(display.min ?? 0.05, displayMax, y: 26, color: Color.porcelain.opacity(0.42))
        }
        .frame(height: 60)
        .accessibilityLabel(L("Light range of the video and the display", "Диапазон яркости видео и дисплея"))
    }
}

// MARK: - Transport

private struct Transport: View {
    @ObservedObject var model: PlayerModel

    private var status: Status { model.status }
    private var live: Color { status.treatment?.color ?? .porcelain }

    /// What the bar can put away in its "…" menu when the window is too narrow for all of it:
    /// a window shaped to a vertical video can be narrower than one can be dragged to.
    enum Extra { case volume, sleep, chapters, picture, sound, speed, subtitles, fullscreen, mute, queue }

    /// The order the bar gives them up in, first to go first. The volume's slider has no place
    /// in a menu and simply steps out; the speaker beside it stays a while longer. Full screen
    /// goes before it: a double-click on the picture does the same.
    static let foldOrder: [Extra] = [
        .volume, .sleep, .chapters, .picture, .sound, .speed, .subtitles, .fullscreen, .mute, .queue,
    ]

    /// The order they are listed in the "…" menu: what is reached for most, first.
    private static let moreOrder: [Extra] = [
        .queue, .subtitles, .sound, .mute, .chapters, .speed, .sleep, .picture, .fullscreen,
    ]

    /// The seek bar's least width. Below it a click lands too far from where it was aimed,
    /// so the other things give way instead.
    static let seekRoom: CGFloat = 140

    var body: some View {
        // The fullest bar that fits, each one with one more thing put away than the last.
        ViewThatFits(in: .horizontal) {
            ForEach(0...Self.foldOrder.count, id: \.self) { n in
                // The last, with everything put away, is taken when none fits: its seek bar
                // makes do with what is left rather than push the play key out of the window.
                bar(folding: Set(Self.foldOrder.prefix(n)), seekRoom: n == Self.foldOrder.count ? 0 : Self.seekRoom)
            }
        }
        .padding(.leading, 9)
        .padding(.trailing, 10)
        .frame(height: 56)
        .glassEffect(playerGlass(), in: .capsule)
    }

    /// Whether this file has the thing at all: chapters, subtitles, a choice of sound.
    private func has(_ extra: Extra) -> Bool {
        switch extra {
        case .volume, .mute: return status.sound != nil
        case .queue: return (status.queue?.items.count ?? 0) > 1
        case .chapters: return !status.chapters.isEmpty
        case .subtitles: return !status.subtitleTracks.isEmpty
        // More than one track to choose from, or one that is not playing (a sound file
        // beside the video that could not be put on by itself).
        case .sound:
            return status.audioTracks.count > 1 || status.audioTracks.contains(where: { $0.id != status.audioTrack })
        case .speed, .sleep, .picture, .fullscreen: return true
        }
    }

    private func bar(folding folded: Set<Extra>, seekRoom: CGFloat) -> some View {
        let shows = { (extra: Extra) in has(extra) && !folded.contains(extra) }
        let more = Self.moreOrder.filter { has($0) && folded.contains($0) }
        let queue = shows(.queue) ? status.queue : nil

        return HStack(spacing: 12) {
            if let queue {
                step("backward.end.fill", "previous", queue.hasPrevious, L("The one before", "Предыдущее"), key: "P")
                    .padding(.trailing, -6)
            }

            Button {
                model.send(status.ended ? "seek-to 0" : "toggle-pause")
            } label: {
                // The one filled shape in the interface: the key takes the signal's colour.
                Image(systemName: status.ended ? "arrow.counterclockwise" : (status.paused ? "play.fill" : "pause.fill"))
                    .font(.system(size: 15, weight: .bold))
                    .foregroundStyle(Color.slate)
                    .frame(width: 38, height: 38)
                    .background(Circle().fill(live))
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .help(status.paused ? L("Play", "Играть") : L("Pause", "Пауза"))

            if let queue {
                step("forward.end.fill", "next", queue.hasNext, L("The next one", "Следующее"), key: "N")
                    .padding(.leading, -6)
            }

            // The times keep to one line, whatever the room: it is the seek bar that gives.
            Text(clock(max(status.duration, model.shownPosition)))
                .hidden()
                .overlay(alignment: .trailing) { Text(clock(model.shownPosition)) }
                .font(.figures(15))
                .fixedSize()
                .frame(minWidth: 44, alignment: .trailing)

            Track(
                fraction: status.duration > 0 ? model.shownPosition / status.duration : 0,
                fill: live,
                label: { seekLabel(at: $0 * status.duration) },
                marks: status.duration > 0 ? status.chapters.dropFirst().map { $0.start / status.duration } : [],
                preview: { model.thumbnail },
                onPoint: { model.pointing(at: $0.map { $0 * status.duration }) },
                onChange: { model.seek(to: $0 * status.duration) })
                .frame(minWidth: seekRoom)

            Button {
                model.showsRemaining.toggle()
            } label: {
                Text((model.showsRemaining ? "−" : "") + clock(status.duration))
                    .hidden()
                    .overlay(alignment: .leading) {
                        Text(model.showsRemaining ? "−" + clock(status.duration - model.shownPosition) : clock(status.duration))
                    }
                    .font(.figures(15))
                    .foregroundStyle(Color.quiet)
                    .fixedSize()
                    .frame(minWidth: 44, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(L("Switch between length and time left", "Длительность или оставшееся время"))

            // The speed, as a figure beside the times: quiet at 1×, bright at any other.
            if shows(.speed) {
                Menu {
                    speedPicker.pickerStyle(.inline)
                } label: {
                    Text(speedName(status.speed))
                        .font(.figures(15))
                        .foregroundStyle(status.speed == 1 ? Color.quiet : Color.porcelain)
                        .frame(minWidth: 30, minHeight: 40)
                        .contentShape(Rectangle())
                }
                .barMenu()
                .padding(.leading, -6)
                .help(L("Speed ([ and ])", "Скорость ([ и ])"))
                .accessibilityLabel(speedNote(status.speed))
            }

            if shows(.mute) {
                Button {
                    model.send("toggle-mute")
                } label: {
                    Image(systemName: speakerSymbol)
                        .font(.system(size: 14, weight: .medium))
                        .frame(width: 26, height: 40)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(status.muted ? L("Unmute", "Включить звук") : L("Mute", "Без звука"))

                if shows(.volume) {
                    Track(
                        fraction: status.muted ? 0 : status.volume,
                        fill: .porcelain,
                        label: nil,
                        onChange: { model.send("volume \($0)") })
                        .frame(width: 68)
                }
            }

            if shows(.chapters) {
                Menu {
                    Section(L("Chapters", "Главы")) { chapterToggles }
                } label: {
                    icon("rectangle.split.3x1")
                }
                .barMenu()
                .help(L("Chapters (Page Up, Page Down)", "Главы (Page Up, Page Down)"))
                .accessibilityLabel(L("Chapters", "Главы"))
            }

            if shows(.subtitles) {
                Menu {
                    subtitleItems
                } label: {
                    icon(status.subtitleTrack == nil ? "captions.bubble" : "captions.bubble.fill")
                }
                .barMenu()
                .help(L("Subtitles", "Субтитры"))
            }

            if shows(.sound) {
                Menu {
                    soundPicker.pickerStyle(.inline)
                } label: {
                    icon("waveform")
                }
                .barMenu()
                .help(L("Sound track", "Звуковая дорожка"))
            }

            // The sleep timer: a pause after this file or after a while, the sound fading out.
            if shows(.sleep) {
                Menu {
                    sleepItems
                } label: {
                    HStack(spacing: 3) {
                        Image(systemName: status.sleep == nil ? "moon" : "moon.fill")
                            .font(.system(size: 13, weight: .medium))
                        if let sleep = status.sleep, sleep.kind == "time" {
                            Text("\(Int((sleep.left / 60).rounded(.up)))")
                                .font(.system(size: 12, weight: .medium).monospacedDigit())
                                .foregroundStyle(Color.quiet)
                        }
                    }
                    .frame(minWidth: 30, minHeight: 40)
                    .contentShape(Rectangle())
                }
                .barMenu()
                .help(sleepNote)
                .accessibilityLabel(sleepNote)
            }

            // How the picture sits in the window, and a frame of it to keep.
            if shows(.picture) {
                Menu {
                    pictureItems
                } label: {
                    icon("aspectratio")
                }
                .barMenu()
                .help(L("Picture", "Картинка"))
                .accessibilityLabel(L("Picture", "Картинка"))
            }

            // What the window had no room for, each under its own name.
            if !more.isEmpty {
                Menu {
                    ForEach(more, id: \.self) { extra in moreItem(extra) }
                } label: {
                    icon("ellipsis")
                }
                .barMenu()
                .help(L("More", "Ещё"))
                .accessibilityLabel(L("More", "Ещё"))
            }

            if shows(.fullscreen) {
                Button {
                    model.send("toggle-fullscreen")
                } label: {
                    Image(systemName: status.fullscreen
                        ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 13, weight: .semibold))
                        .frame(width: 34, height: 40)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(fullscreenNote)
            }
        }
    }

    private var fullscreenNote: String {
        status.fullscreen ? L("Leave full screen", "Выйти из полного экрана") : L("Full screen", "На весь экран")
    }

    /// One of the bar's menus as a submenu of "…".
    @ViewBuilder
    private func moreItem(_ extra: Extra) -> some View {
        switch extra {
        case .subtitles: Menu(L("Subtitles", "Субтитры")) { subtitleItems }
        case .sound: soundPicker.pickerStyle(.menu)
        case .chapters: Menu(L("Chapters", "Главы")) { chapterToggles }
        case .speed: speedPicker.pickerStyle(.menu)
        case .sleep: Menu(sleepNote) { sleepItems }
        case .picture: Menu(L("Picture", "Картинка")) { pictureItems }
        case .fullscreen: Button(fullscreenNote) { model.send("toggle-fullscreen") }
        case .mute:
            Toggle(L("Mute", "Без звука"), isOn: Binding(
                get: { status.muted },
                set: { _ in model.send("toggle-mute") }))
        case .queue:
            Button(L("The one before", "Предыдущее")) { model.send("previous") }
                .disabled(!(status.queue?.hasPrevious ?? false))
            Button(L("The next one", "Следующее")) { model.send("next") }
                .disabled(!(status.queue?.hasNext ?? false))
            Divider()
        case .volume: EmptyView()
        }
    }

    /// A menu's face on the bar: one symbol.
    private func icon(_ symbol: String) -> some View {
        Image(systemName: symbol)
            .font(.system(size: 14, weight: .medium))
            .frame(width: 30, height: 40)
            .contentShape(Rectangle())
    }

    // MARK: What the menus hold, on the bar or under "…"

    private var speedPicker: some View {
        Picker(L("Speed", "Скорость"), selection: speedChoice) {
            ForEach(Self.speeds, id: \.self) { speed in
                Text(speed == 1 ? L("Normal", "Обычная") : speedName(speed)).tag(speed)
            }
        }
    }

    private var chapterToggles: some View {
        ForEach(status.chapters.indices, id: \.self) { n in
            // The one playing is ticked; each says where it begins.
            Toggle(isOn: chapterChoice(n)) {
                Text(status.chapterName(n))
                Text(clock(status.chapters[n].start))
            }
        }
    }

    @ViewBuilder
    private var subtitleItems: some View {
        Picker(L("Subtitles", "Субтитры"), selection: subtitleChoice) {
            Text(L("Off", "Выключены")).tag(-1)
            ForEach(status.subtitleTracks) { track in
                Text(track.subtitleLabel).tag(track.id)
            }
        }
        .pickerStyle(.inline)
        // A second language at the top: text only, and not the track at the bottom.
        if status.subtitleTrack != nil && !secondTracks.isEmpty {
            Picker(L("Also at the top", "Ещё сверху"), selection: secondChoice) {
                Text(L("None", "Нет")).tag(-1)
                ForEach(secondTracks) { track in
                    Text(track.subtitleLabel).tag(track.id)
                }
            }
            .pickerStyle(.inline)
        }
        // Moved to meet the speech when they come too early or too late.
        if status.subtitleTrack != nil {
            Section(subtitleDelayNote(status.subtitleDelay)) {
                Button(L("Earlier by 0.1 s (Z)", "Раньше на 0.1 с (Z)")) {
                    model.send("subtitle-delay-by -0.1")
                }
                Button(L("Later by 0.1 s (X)", "Позже на 0.1 с (X)")) {
                    model.send("subtitle-delay-by 0.1")
                }
                if status.subtitleDelay != 0 {
                    Button(L("On time", "Без сдвига")) { model.send("subtitle-delay 0") }
                }
            }
        }
    }

    private var soundPicker: some View {
        Picker(L("Sound", "Звук"), selection: soundChoice) {
            ForEach(status.audioTracks) { track in
                Text(track.soundLabel).tag(track.id)
            }
        }
    }

    @ViewBuilder
    private var sleepItems: some View {
        Button(L("After this one", "После этого видео")) { model.send("sleep end") }
        ForEach([15, 30, 60, 90], id: \.self) { minutes in
            Button(L("In \(minutes) min", "Через \(minutes) мин")) { model.send("sleep \(minutes)") }
        }
        if status.sleep != nil {
            Divider()
            Button(L("Turn off", "Выключить")) { model.send("sleep off") }
        }
    }

    @ViewBuilder
    private var pictureItems: some View {
        Picker(L("Shape", "Форма"), selection: pictureChoice(\.shape, "picture-shape")) {
            Text(L("As made", "Как в файле")).tag(0.0)
            ForEach(Self.shapes, id: \.self) { shape in Text(shapeName(shape)).tag(shape) }
        }
        .pickerStyle(.inline)
        Picker(L("Cut away bars", "Обрезать полосы"), selection: pictureChoice(\.cut, "picture-cut")) {
            Text(L("None", "Нет")).tag(0.0)
            ForEach(Self.shapes, id: \.self) { shape in
                Text(L("To \(shapeName(shape))", "До \(shapeName(shape))")).tag(shape)
            }
        }
        .pickerStyle(.inline)
        Toggle(L("Fill the window", "Заполнить окно"), isOn: Binding(
            get: { status.picture.fill },
            set: { model.send("picture-fill \($0 ? 1 : 0)") }))
        Divider()
        Toggle(L("Keep above other windows", "Поверх других окон"), isOn: Binding(
            get: { model.onTop },
            set: { _ in model.send("on-top") }))
        Button(L("Small, in a corner (⌃⌘P)", "Маленьким, в углу (⌃⌘P)")) { model.send("mini") }
        Divider()
        Button(L("Save this frame (⌘S)", "Сохранить кадр (⌘S)")) { model.send("save-frame") }
    }

    /// To the file before or after this one in the queue.
    private func step(
        _ symbol: String, _ command: String, _ possible: Bool, _ name: String, key: String
    ) -> some View {
        Button {
            model.send(command)
        } label: {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .medium))
                .frame(width: 28, height: 40)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!possible)
        .opacity(possible ? 1 : 0.3)
        .help("\(name) (\(key))")
        .accessibilityLabel(name)
    }

    static let speeds: [Double] = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2]
    static let shapes: [Double] = [16.0 / 9, 4.0 / 3, 2.39, 1.85]

    private func shapeName(_ shape: Double) -> String {
        switch shape {
        case 16.0 / 9: return "16:9"
        case 4.0 / 3: return "4:3"
        default: return trimmed(shape, places: 2) + ":1"
        }
    }

    private func pictureChoice(_ key: KeyPath<PictureInfo, Double>, _ command: String) -> Binding<Double> {
        Binding(
            get: { Self.shapes.first { abs($0 - status.picture[keyPath: key]) < 0.005 } ?? 0 },
            set: { model.send("\(command) \($0)") })
    }

    private var speedChoice: Binding<Double> {
        Binding(get: { status.speed }, set: { model.send("speed \($0)") })
    }

    /// The time under the pointer on the seek bar, and the chapter it falls in.
    private func seekLabel(at seconds: Double) -> Text {
        let time = Text(clock(seconds))
        guard let n = status.chapter(at: seconds) else { return time }
        return time + Text("  ") + Text(status.chapterName(n)).foregroundStyle(Color.quiet)
    }

    private func chapterChoice(_ n: Int) -> Binding<Bool> {
        Binding(
            get: { status.chapter == n },
            set: { _ in model.seek(to: status.chapters[n].start) })
    }

    private var subtitleChoice: Binding<Int> {
        Binding(
            get: { status.subtitleTrack ?? -1 },
            set: { model.send($0 < 0 ? "subtitle-track off" : "subtitle-track \($0)") })
    }

    /// The tracks that can be shown at the top: text, other than the one at the bottom.
    private var secondTracks: [TrackInfo] {
        status.subtitleTracks.filter { !$0.pictures && $0.id != status.subtitleTrack }
    }

    private var secondChoice: Binding<Int> {
        Binding(
            get: { status.secondSubtitleTrack ?? -1 },
            set: { model.send($0 < 0 ? "second-subtitle-track off" : "second-subtitle-track \($0)") })
    }

    /// What the sleep timer is doing, for its button's tip.
    private var sleepNote: String {
        guard let sleep = status.sleep else { return L("Sleep timer", "Таймер сна") }
        if sleep.kind == "end" { return L("Pauses when this one ends", "Пауза, когда это видео закончится") }
        let minutes = Int((sleep.left / 60).rounded(.up))
        return L("Pauses in \(minutes) min", "Пауза через \(minutes) мин")
    }

    private var soundChoice: Binding<Int> {
        Binding(
            get: { status.audioTrack ?? -1 },
            set: { model.send("audio-track \($0)") })
    }

    private var speakerSymbol: String {
        if status.muted || status.volume <= 0.001 { return "speaker.slash.fill" }
        if status.volume < 0.4 { return "speaker.wave.1.fill" }
        if status.volume < 0.8 { return "speaker.wave.2.fill" }
        return "speaker.wave.3.fill"
    }
}

/// A thin track you can click or drag: the seek bar, the volume, and the sliders in settings.
struct Track: View {
    let fraction: Double
    let fill: Color
    /// Text for the bubble shown while pointing at the track, given a position from 0 to 1.
    let label: ((Double) -> Text)?
    var height: CGFloat = 40
    /// Where the filled part starts, 0 to 1: the left end, or the zero of a scale that runs both ways.
    var origin: Double = 0
    /// Places, 0 to 1, where the track is cut: the starts of chapters on the seek bar.
    var marks: [Double] = []
    /// A picture to show above the bubble (the seek bar's small frames), when there is one.
    var preview: (() -> NSImage?)? = nil
    /// Where the pointer is over the track, 0 to 1, or nil when it leaves.
    var onPoint: ((Double?) -> Void)? = nil
    let onChange: (Double) -> Void

    @State private var hover: CGFloat?
    @State private var drag: Double?
    @State private var lastSent = Date.distantPast

    var body: some View {
        GeometryReader { geometry in
            let width = geometry.size.width
            let shown = min(max(drag ?? fraction, 0), 1)
            let active = hover != nil || drag != nil
            let thickness: CGFloat = active ? 6 : 4

            ZStack(alignment: .leading) {
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.black.opacity(0.28)).frame(height: thickness)
                    Capsule().fill(Color.porcelain.opacity(0.3)).frame(height: thickness)
                    Capsule().fill(fill)
                        .frame(width: max(width * abs(shown - origin), thickness), height: thickness)
                        .offset(x: width * min(shown, origin))
                }
                // Each mark is a gap the glass shows through, filled part and all.
                .mask {
                    Canvas { context, size in
                        context.fill(Path(CGRect(origin: .zero, size: size)), with: .color(.white))
                        context.blendMode = .clear
                        for mark in marks where mark > 0 && mark < 1 {
                            let x = (size.width * mark).rounded()
                            context.fill(Path(CGRect(x: x - 1, y: 0, width: 2, height: size.height)), with: .color(.white))
                        }
                    }
                }
                Circle()
                    .fill(Color.porcelain)
                    .frame(width: 13, height: 13)
                    .shadow(color: .black.opacity(0.35), radius: 2, y: 1)
                    .offset(x: width * shown - 6.5)
                    .opacity(active ? 1 : 0)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
            .animation(.easeOut(duration: 0.12), value: active)
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        let position = min(max(value.location.x / width, 0), 1)
                        drag = position
                        // While dragging, follow along a few times a second.
                        if Date().timeIntervalSince(lastSent) > 0.15 {
                            lastSent = Date()
                            onChange(position)
                        }
                    }
                    .onEnded { value in
                        onChange(min(max(value.location.x / width, 0), 1))
                        drag = nil
                    }
            )
            .onContinuousHover { phase in
                switch phase {
                case .active(let point):
                    hover = point.x
                    onPoint?(Double(min(max(point.x / width, 0), 1)))
                case .ended:
                    hover = nil
                    onPoint?(nil)
                }
            }
            .overlay(alignment: .topLeading) {
                if let label, let at = drag.map({ CGFloat($0) * width }) ?? hover {
                    VStack(spacing: 6) {
                        if let image = preview?() {
                            Image(nsImage: image)
                                .resizable()
                                .aspectRatio(contentMode: .fit)
                                .frame(width: 176)
                                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .strokeBorder(Color.porcelain.opacity(0.22), lineWidth: 1))
                                .shadow(color: .black.opacity(0.35), radius: 6, y: 2)
                        }
                        label(Double(min(max(at / width, 0), 1)))
                            .font(.figures(13))
                            .padding(.horizontal, 10)
                            .frame(height: 26)
                            .glassEffect(playerGlass(), in: .capsule)
                            .fixedSize()
                    }
                    .fixedSize()
                    .alignmentGuide(.leading) { $0.width / 2 }
                    .alignmentGuide(.top) { $0.height }
                    .offset(x: at, y: -14)
                    .allowsHitTesting(false)
                }
            }
        }
        .frame(height: height)
    }
}

// MARK: - Nothing open

/// The files played lately, to pick one up again with a click.
private struct RecentList: View {
    @ObservedObject var model: PlayerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(L("Played lately", "Недавно смотрели"))
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Color.quiet)
                .padding(.horizontal, 12)
                .padding(.bottom, 4)
            ForEach(model.status.recent) { file in
                Button {
                    model.send("open " + file.path)
                } label: {
                    HStack(spacing: 16) {
                        Text(file.name)
                            .font(.system(size: 13, weight: .medium))
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Spacer(minLength: 8)
                        Text(where_(file))
                            .font(.figures(12))
                            .foregroundStyle(Color.quiet)
                    }
                    .padding(.horizontal, 12)
                    .frame(height: 30)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(file.path)
            }
        }
        .frame(width: 460)
    }

    /// Where it was left: "stopped at 42:10", or "watched".
    private func where_(_ file: RecentInfo) -> String {
        if file.position > 0 {
            return L("stopped at \(clock(file.position))", "остановлено на \(clock(file.position))")
        }
        return file.duration > 0 ? L("watched", "досмотрено") : ""
    }
}

private struct EmptyState: View {
    @ObservedObject var model: PlayerModel

    var body: some View {
        VStack(spacing: 14) {
            Text(L("Drop a video here", "Перетащите сюда видео"))
                .font(.system(size: 30, weight: .semibold))

            Text(L(
                "Or a folder of them, or a playlist. Subtitles can be dropped on a video that is playing.",
                "Или папку с ними, или плейлист. Субтитры можно бросить на видео, которое уже играет."))
                .font(.system(size: 14))
                .foregroundStyle(Color.quiet)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 460)

            Text(displayLine)
                .font(.system(size: 14))
                .foregroundStyle(model.status.display.hdr == "off" ? Color.brass : Color.quiet)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 460)

            if let error = model.status.error {
                Text(error)
                    .font(.system(size: 13))
                    .foregroundStyle(Color.alarm)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 460)
            }

            Button {
                model.send("open-dialog")
            } label: {
                Text(L("Open…", "Открыть…"))
                    .font(.system(size: 14, weight: .medium))
                    .padding(.horizontal, 20)
                    .frame(height: 38)
                    .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            .glassEffect(Glass.regular.interactive(), in: .capsule)
            .padding(.top, 8)

            if !model.status.recent.isEmpty {
                RecentList(model: model)
                    .padding(.top, 18)
            }
        }
        .padding(40)
    }

    /// The first thing the player says is what the connected display can do.
    private var displayLine: String {
        let d = model.status.display
        guard !d.name.isEmpty else { return "" }
        switch d.hdr {
        case "on":
            return d.peakKnown
                ? L("\(d.name) is showing HDR, up to \(nits(d.peak)) \(nitsUnit).", "\(d.name) показывает HDR, до \(nits(d.peak)) \(nitsUnit).")
                : L("\(d.name) is showing HDR. It does not say how bright it gets.", "\(d.name) показывает HDR. Свою яркость он не сообщает.")
        case "off":
            return L(
                "\(d.name) can show HDR, but it is switched off. Turn it on in System Settings, Displays.",
                "\(d.name) умеет HDR, но он выключен. Включите его в Системных настройках, раздел «Дисплеи».")
        default:
            return L("\(d.name) shows SDR. HDR video will be mapped down to it.", "\(d.name) показывает SDR. HDR-видео будет сведено под него.")
        }
    }
}

extension View {
    /// The look of the transport bar's menus: the label alone, no arrow, no button behind it.
    func barMenu() -> some View {
        menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
    }
}
