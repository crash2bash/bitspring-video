// The seam between the Rust player and the native interface.
//
// Rust owns the window and the picture. It calls `bsv_ui_attach` once with the window's content
// view, then `bsv_ui_update` a few times a second with the player's state as JSON. The interface
// answers through one callback carrying short text commands ("toggle-pause", "seek-to 12.5").
// Everything here runs on the main thread.

import AppKit
import SwiftUI
import UniformTypeIdentifiers

typealias CommandCallback = @convention(c) (UnsafePointer<CChar>, UnsafeMutableRawPointer?) -> Void

/// Hosts the SwiftUI controls above the video layer without taking the keyboard from the window.
final class OverlayView: NSHostingView<PlayerOverlay> {
    override var acceptsFirstResponder: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override var mouseDownCanMoveWindow: Bool { false }
}

@MainActor
final class InterfaceController {
    let model = PlayerModel()
    private let view: OverlayView
    private var monitors: [Any] = []
    private var observers: [NSObjectProtocol] = []
    private let decoder = JSONDecoder()
    private var nowPlaying: NowPlaying?

    init(parent: NSView, callback: @escaping CommandCallback, user: UnsafeMutableRawPointer?) {
        view = OverlayView(rootView: PlayerOverlay(model: model))
        view.sizingOptions = []
        view.frame = parent.bounds
        view.autoresizingMask = [.width, .height]
        parent.addSubview(view)

        // A stage, not a document window: black wherever there is no picture.
        parent.window?.backgroundColor = .black
        // An empty toolbar makes the title bar tall enough for the system to centre the close,
        // minimise and zoom buttons on the same line as the top row of glass.
        if let window = parent.window {
            let toolbar = NSToolbar(identifier: "player")
            toolbar.showsBaselineSeparator = false
            window.toolbar = toolbar
            window.toolbarStyle = .unified
            window.titlebarSeparatorStyle = .none
            // In full screen the system draws that toolbar as a solid bar across the top of
            // the picture, over the top row of glass. There are no window buttons to line up
            // there, so it goes for as long as full screen lasts.
            let center = NotificationCenter.default
            observers.append(center.addObserver(
                forName: NSWindow.willEnterFullScreenNotification, object: window, queue: .main
            ) { [weak window] _ in
                MainActor.assumeIsolated { window?.toolbar?.isVisible = false }
            })
            observers.append(center.addObserver(
                forName: NSWindow.didExitFullScreenNotification, object: window, queue: .main
            ) { [weak window] _ in
                MainActor.assumeIsolated { window?.toolbar?.isVisible = true }
            })
        }

        model.send = { [weak self] command in
            switch command {
            case "open-dialog": self?.chooseFiles(adding: false)
            case "add-dialog": self?.chooseFiles(adding: true)
            case "save-dialog": self?.savePlaylist()
            case "share-dialog": self?.chooseSharedFolders()
            case "mini": self?.toggleMini()
            case "on-top": self?.toggleOnTop()
            default: command.withCString { callback($0, user) }
            }
        }
        model.onControlsVisibility = { [weak self] visible in
            self?.showWindowButtons(visible)
            // Subtitles move up out of the controls' way, and back down when they go.
            (visible ? "controls 1" : "controls 0").withCString { callback($0, user) }
        }

        nowPlaying = NowPlaying(model: model)
        Information.shared.install()

        // A file may already be waiting: the one whose double-click launched the app.
        Arrivals.controller = self
        let waiting = Arrivals.waiting
        Arrivals.waiting = []
        if !waiting.isEmpty {
            DispatchQueue.main.async { Arrivals.open(waiting) }
        }

        // Keys are read here whatever has the focus, so the picture never needs to be clicked first.
        monitors.append(NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, event.window === self.view.window else { return event }
            return self.handleKey(event) ? nil : event
        } as Any)
        monitors.append(NSEvent.addLocalMonitorForEvents(matching: [.mouseMoved, .leftMouseDown, .scrollWheel]) { [weak self] event in
            if let self, event.window === self.view.window { self.model.reveal() }
            return event
        } as Any)
    }

    func update(json: String) {
        guard let data = json.data(using: .utf8) else { return }
        do {
            model.update(try decoder.decode(Status.self, from: data))
            nowPlaying?.update(model.status)
            syncWindowButtons()
        } catch {
            NSLog("BitSpring Video: unreadable state from the player: \(error)")
        }
    }

    /// Interface-only actions, for scripted runs and screenshots.
    func perform(_ action: String) {
        switch action {
        case "panel":
            model.toggle(.signal)
            model.reveal()
        case "settings":
            model.toggle(.settings)
            model.reveal()
        case "queue":
            model.toggle(.queue)
            model.reveal()
        case "television":
            model.toggle(.television)
            model.reveal()
        case "pin":
            model.pinned = true
            model.reveal()
        case "mini":
            toggleMini()
        case "on-top":
            toggleOnTop()
        default:
            break
        }
    }

    func detach() {
        nowPlaying?.stop()
        nowPlaying = nil
        monitors.forEach(NSEvent.removeMonitor)
        monitors.removeAll()
        observers.forEach(NotificationCenter.default.removeObserver)
        observers.removeAll()
        view.removeFromSuperview()
    }

    /// Keys by their place on the keyboard, named as the player names them: the same key
    /// whatever the keyboard's language.
    private static let keyNames: [UInt16: String] = [
        0: "A", 11: "B", 8: "C", 2: "D", 14: "E", 3: "F", 5: "G", 4: "H", 34: "I", 38: "J",
        40: "K", 37: "L", 46: "M", 45: "N", 31: "O", 35: "P", 12: "Q", 15: "R", 1: "S", 17: "T",
        32: "U", 9: "V", 13: "W", 7: "X", 16: "Y", 6: "Z",
        29: "0", 18: "1", 19: "2", 20: "3", 21: "4", 23: "5", 22: "6", 26: "7", 28: "8", 25: "9",
        49: "Space", 123: "Left", 124: "Right", 126: "Up", 125: "Down", 116: "PageUp",
        121: "PageDown", 115: "Home", 119: "End", 36: "Return", 76: "Return", 48: "Tab",
        51: "Delete", 117: "ForwardDelete", 43: "Comma", 47: "Period", 44: "Slash",
        41: "Semicolon", 39: "Quote", 33: "BracketLeft", 30: "BracketRight", 27: "Minus",
        24: "Equal", 50: "Backquote", 42: "Backslash",
        122: "F1", 120: "F2", 99: "F3", 118: "F4", 96: "F5", 97: "F6", 98: "F7", 100: "F8",
        101: "F9", 109: "F10", 103: "F11", 111: "F12",
    ]

    private func handleKey(_ event: NSEvent) -> Bool {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        // The settings are waiting for a new key for an action: this is it, or Escape to keep
        // the old one.
        if let action = model.capturingKey {
            if event.keyCode != 53, let name = Self.keyNames[event.keyCode] {
                model.set("key", "\(action) \(name)")
            }
            model.capturingKey = nil
            return true
        }
        if flags.contains(.command) {
            if event.charactersIgnoringModifiers == "o" {
                chooseFiles(adding: false)
                return true
            }
            if event.keyCode == 35, flags.contains(.control) { // ⌃⌘P, as other players have it
                toggleMini()
                return true
            }
            if event.keyCode == 1 { // S
                model.send("save-frame")
                return true
            }
            if event.charactersIgnoringModifiers == "," {
                model.reveal()
                model.toggle(.settings)
                return true
            }
            return false // the system's own shortcuts: quit, close, minimise
        }
        model.reveal()
        // Option with an arrow, as it jumps a word in text, jumps a chapter here.
        if flags.contains(.option), event.keyCode == 123 || event.keyCode == 124 {
            model.send(event.keyCode == 124 ? "chapter-next" : "chapter-previous")
            return true
        }
        if event.keyCode == 53 { // escape
            if model.panel != .none {
                model.toggle(model.panel)
            } else {
                model.send("exit-fullscreen")
            }
            return true
        }
        guard let name = Self.keyNames[event.keyCode] else { return false }
        if let binding = model.status.settings.keys.first(where: { $0.key == name }) {
            return perform(binding.action, longer: flags.contains(.shift))
        }
        // Return goes full screen as well, while no action has it.
        if name == "Return" {
            model.send("toggle-fullscreen")
            return true
        }
        return false
    }

    /// Do what a key's action says. `longer`: Shift was held, for a step a minute long
    /// rather than five seconds, a second rather than a tenth.
    private func perform(_ action: String, longer: Bool) -> Bool {
        let step = longer ? 60 : 5
        switch action {
        case "pause": model.send("toggle-pause")
        case "seek-back": model.send("seek-by -\(step)")
        case "seek-forward": model.send("seek-by \(step)")
        case "volume-up": model.send("volume-by 0.05")
        case "volume-down": model.send("volume-by -0.05")
        case "mute": model.send("toggle-mute")
        case "fullscreen": model.send("toggle-fullscreen")
        case "next": model.send("next")
        case "previous": model.send("previous")
        case "chapter-next": model.send("chapter-next")
        case "chapter-previous": model.send("chapter-previous")
        case "skip": model.send("skip-segment")
        case "subtitles": model.cycleSubtitles()
        case "sound": model.cycleSound()
        case "subtitles-earlier": model.send("subtitle-delay-by \(longer ? -1 : -0.1)")
        case "subtitles-later": model.send("subtitle-delay-by \(longer ? 1 : 0.1)")
        case "slower": model.send("speed-by -0.25")
        case "faster": model.send("speed-by 0.25")
        case "normal-speed": model.send("speed 1")
        case "frame-back": model.send("step -1")
        case "frame-forward": model.send("step 1")
        case "queue":
            guard model.status.queue != nil else { return false }
            model.toggle(.queue)
        case "signal":
            guard model.status.video != nil else { return false }
            model.toggle(.signal)
        case "sleep": model.send(model.status.sleep == nil ? "sleep end" : "sleep off")
        default: return false
        }
        return true
    }

    /// Choose what to play, or what to put at the end of the list: videos, a folder of
    /// them, a playlist, or a subtitle file for the video that is playing.
    private func chooseFiles(adding: Bool) {
        guard let window = view.window else { return }
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = true
        panel.message = adding
            ? L("Choose what to add to the list", "Выберите, что добавить в список")
            : L("Choose a video, several, or a folder of them", "Выберите видео, несколько или папку с ними")
        panel.prompt = adding ? L("Add", "Добавить") : L("Play", "Играть")
        panel.beginSheetModal(for: window) { [weak self] response in
            let urls = panel.urls
            guard response == .OK, !urls.isEmpty else { return }
            Access.opening(urls, in: window) {
                self?.model.send((adding ? "queue-add " : "open ") + urls.map(\.path).joined(separator: "\n"))
            }
        }
    }

    /// Choose folders of films for the television to watch.
    private func chooseSharedFolders() {
        guard let window = view.window else { return }
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = true
        panel.message = L(
            "Choose folders of films for the television. Everything in them, folders within folders too, can be watched there.",
            "Выберите папки с фильмами для телевизора. Смотреть там можно будет всё, что в них лежит, включая вложенные папки.")
        panel.prompt = L("Share", "Показывать")
        panel.beginSheetModal(for: window) { [weak self] response in
            guard response == .OK else { return }
            for url in panel.urls {
                Access.allow(folder: url)
                self?.model.set("shareAdd", url.path)
            }
        }
    }

    /// Write the list to a playlist file: plain text, one path to a line.
    private func savePlaylist() {
        guard let window = view.window, let queue = model.status.queue else { return }
        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "m3u8") ?? .plainText]
        panel.nameFieldStringValue = (queue.name.isEmpty ? L("Playlist", "Плейлист") : queue.name) + ".m3u8"
        panel.message = L(
            "The playlist is a text file that names the videos. They stay where they are.",
            "Плейлист — текстовый файл с именами видео. Сами видео остаются на месте.")
        panel.prompt = L("Save", "Сохранить")
        panel.beginSheetModal(for: window) { [weak self] response in
            guard response == .OK, let url = panel.url else { return }
            self?.model.send("queue-save \(url.path)")
        }
    }

    // MARK: Above everything

    /// The window's place before it was made small, to go back to.
    private var bigFrame: NSRect?
    private var bigBehavior: NSWindow.CollectionBehavior = []

    /// Keep the window above other windows, or let it go back among them.
    private func toggleOnTop() {
        guard let window = view.window else { return }
        model.onTop.toggle()
        if !model.mini { window.level = model.onTop ? .floating : .normal }
    }

    /// The player made small in a corner of the screen and kept above everything, on every
    /// desktop and over other programs in full screen; and back to where it was.
    private func toggleMini() {
        guard let window = view.window else { return }
        if window.styleMask.contains(.fullScreen) {
            // Out of full screen first; made small once that is over.
            model.send("exit-fullscreen")
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) { [weak self] in self?.toggleMini() }
            return
        }
        if model.mini, let frame = bigFrame {
            model.mini = false
            window.level = model.onTop ? .floating : .normal
            window.collectionBehavior = bigBehavior
            window.toolbar?.isVisible = true
            window.setFrame(frame, display: true, animate: true)
            bigFrame = nil
        } else if !model.mini {
            guard let screen = window.screen ?? NSScreen.main else { return }
            bigFrame = window.frame
            bigBehavior = window.collectionBehavior
            model.panel = .none
            model.mini = true
            // The window's shape, which is the picture's (it runs under the title bar), and a
            // quarter of the screen's width at most.
            let whole = window.frame.size
            let shape = whole.height > 0 ? whole.width / whole.height : 16.0 / 9
            let width = min(480, screen.visibleFrame.width / 4)
            let size = NSSize(width: width, height: (width / shape).rounded())
            let area = screen.visibleFrame
            let frame = NSRect(x: area.maxX - size.width - 20, y: area.minY + 20, width: size.width, height: size.height)
            window.toolbar?.isVisible = false
            window.level = .floating
            window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            window.setFrame(frame, display: true, animate: true)
        }
    }

    /// The window the interface is in, for a question asked from outside it to sit on.
    var window: NSWindow? { view.window }

    /// The close, minimise and zoom buttons come and go with the rest of the controls.
    private func showWindowButtons(_ visible: Bool) {
        guard let window = view.window, !window.styleMask.contains(.fullScreen) else { return }
        NSAnimationContext.runAnimationGroup { context in
            context.duration = visible ? 0.3 : 0.5
            for kind in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
                window.standardWindowButton(kind)?.animator().alphaValue = visible ? 1 : 0
            }
        }
    }

    /// The system redraws the title bar on its own schedule and brings the buttons back; put
    /// them back the way the controls are.
    private func syncWindowButtons() {
        guard let window = view.window, !window.styleMask.contains(.fullScreen) else { return }
        let wanted: CGFloat = model.controlsVisible || model.status.file == nil ? 1 : 0
        for kind in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
            if let button = window.standardWindowButton(kind), button.alphaValue != wanted, button.layer?.animationKeys()?.isEmpty ?? true {
                button.alphaValue = wanted
            }
        }
    }
}

// MARK: - Files opened from outside

/// Files the system asks the app to open: a double-click in Finder, "Open With", a drop on
/// the Dock icon. When that is what launches the app, the request arrives before there is an
/// interface to act on it, so it waits here.
@MainActor
enum Arrivals {
    static var waiting: [String] = []
    static weak var controller: InterfaceController?

    static func open(_ paths: [String]) {
        guard !paths.isEmpty else { return }
        if let controller {
            Access.opening(paths.map { URL(fileURLWithPath: $0) }, in: controller.window) { [weak controller] in
                controller?.model.send("open " + paths.joined(separator: "\n"))
            }
        } else {
            waiting = paths
        }
    }
}

final class OpenDocumentsHandler: NSObject {
    static let shared = OpenDocumentsHandler()

    @objc func handle(_ event: NSAppleEventDescriptor, withReply reply: NSAppleEventDescriptor) {
        guard let direct = event.paramDescriptor(forKeyword: keyDirectObject) else { return }
        var paths: [String] = []
        if direct.numberOfItems > 0 {
            for index in 1...direct.numberOfItems {
                if let url = direct.atIndex(index)?.fileURLValue { paths.append(url.path) }
            }
        } else if let url = direct.fileURLValue {
            paths.append(url.path)
        }
        MainActor.assumeIsolated { Arrivals.open(paths) }
    }
}

/// Called once, before the application starts running. The handler has to go in while the
/// application is finishing its launch: earlier and AppKit replaces it with its own, later
/// and the request that launched the app has already gone by.
@_cdecl("bsv_app_prepare")
public func bsvAppPrepare() {
    // The application menu (winit's) says "About …", "Hide …" and "Quit …" with the process's
    // name, which is the program's file, bitspring-video: the app's own name is put in its
    // place before the menu is made. Run outside an app (cargo run) it stays as it is.
    if let name = Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String
        ?? Bundle.main.object(forInfoDictionaryKey: "CFBundleName") as? String {
        ProcessInfo.processInfo.processName = name
    }
    // In the App Store's sandbox: the folders and files allowed before, before anything is
    // opened or shared.
    MainActor.assumeIsolated { Access.restore() }
    NotificationCenter.default.addObserver(
        forName: NSApplication.willFinishLaunchingNotification, object: nil, queue: nil
    ) { _ in
        NSAppleEventManager.shared().setEventHandler(
            OpenDocumentsHandler.shared,
            andSelector: #selector(OpenDocumentsHandler.handle(_:withReply:)),
            forEventClass: AEEventClass(kCoreEventClass),
            andEventID: AEEventID(kAEOpenDocuments))
    }
}

// MARK: - C interface

// Raw pointers cross into the main actor as plain addresses: the compiler cannot know that
// Rust only ever calls these functions on the main thread.

@_cdecl("bsv_ui_attach")
public func bsvUIAttach(
    _ parent: UnsafeMutableRawPointer,
    _ callback: @escaping @convention(c) (UnsafePointer<CChar>, UnsafeMutableRawPointer?) -> Void,
    _ user: UnsafeMutableRawPointer?
) -> UnsafeMutableRawPointer {
    let parentAddress = UInt(bitPattern: parent)
    let userAddress = UInt(bitPattern: user)
    let address: UInt = MainActor.assumeIsolated {
        let view = Unmanaged<NSView>.fromOpaque(UnsafeRawPointer(bitPattern: parentAddress)!).takeUnretainedValue()
        let controller = InterfaceController(
            parent: view, callback: callback, user: UnsafeMutableRawPointer(bitPattern: userAddress))
        return UInt(bitPattern: Unmanaged.passRetained(controller).toOpaque())
    }
    return UnsafeMutableRawPointer(bitPattern: address)!
}

private func controller(at address: UInt) -> Unmanaged<InterfaceController> {
    Unmanaged<InterfaceController>.fromOpaque(UnsafeRawPointer(bitPattern: address)!)
}

@_cdecl("bsv_ui_update")
public func bsvUIUpdate(_ ui: UnsafeMutableRawPointer, _ json: UnsafePointer<CChar>) {
    let text = String(cString: json)
    let address = UInt(bitPattern: ui)
    MainActor.assumeIsolated { controller(at: address).takeUnretainedValue().update(json: text) }
}

@_cdecl("bsv_ui_perform")
public func bsvUIPerform(_ ui: UnsafeMutableRawPointer, _ action: UnsafePointer<CChar>) {
    let text = String(cString: action)
    let address = UInt(bitPattern: ui)
    MainActor.assumeIsolated { controller(at: address).takeUnretainedValue().perform(text) }
}

@_cdecl("bsv_ui_detach")
public func bsvUIDetach(_ ui: UnsafeMutableRawPointer) {
    let address = UInt(bitPattern: ui)
    MainActor.assumeIsolated { controller(at: address).takeRetainedValue().detach() }
}
