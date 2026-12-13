import AppKit
import Darwin

// MARK: - What the sandbox lets the app see

/// From the App Store the app runs in a sandbox: it sees the files the person opens, and
/// nothing else, not even the folder they lie in. The player looks in that folder for a
/// video's subtitles and sound tracks and for the episodes after it, and reads a folder
/// shared with the television whenever the television asks. So the first time a video is
/// opened from a folder the app cannot see, it asks for that folder (or one above it, a whole
/// disk say, which then covers everything in it), and remembers the answer: a yes as a
/// bookmark opened again every time the app starts, a no so as not to ask about that folder
/// again. Each file opened is remembered as well, so that "Played lately" and picking a film
/// up where it was left still work after the app is started anew.
///
/// A bookmark to a disk that is not there (unplugged, a network disk not mounted) is kept,
/// and opened when it is: when the system says a disk was mounted, or at the next start.
///
/// Outside the sandbox (the copy given out as a disk image) none of this does anything.
@MainActor
enum Access {
    static let sandboxed = ProcessInfo.processInfo.environment["APP_SANDBOX_CONTAINER_ID"] != nil

    /// Folders allowed, by path: everything in them is seen.
    private static let foldersKey = "accessFolders"
    /// Files opened, oldest first, each as ["path": String, "bookmark": Data].
    private static let filesKey = "accessFiles"
    /// Folders the person would not show, by path: not asked for again.
    private static let declinedKey = "accessDeclined"
    /// The system lets a program hold only so many of these open at once.
    private static let filesKept = 200

    /// What is open now, by the path it was remembered under, to be let go of again.
    private static var held: [String: URL] = [:]

    /// At launch: whatever was allowed before is allowed again, where it is there. Nothing is
    /// mounted or asked for here: a network disk is left until it is mounted by other means.
    static func restore() {
        guard sandboxed else { return }
        reopenAll()
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didMountNotification, object: nil, queue: .main
        ) { _ in
            MainActor.assumeIsolated { reopenAll() }
        }
    }

    /// Open what `urls` name (videos, folders, playlists) by calling `send`, once their
    /// folders have been asked for where they need to be.
    static func opening(_ urls: [URL], in window: NSWindow?, then send: @escaping () -> Void) {
        guard sandboxed else {
            send()
            return
        }
        var folders: [URL] = []
        for url in urls {
            if isFolder(url) {
                allow(folder: url)
            } else {
                remember(file: url)
                let folder = url.deletingLastPathComponent()
                if !folders.contains(folder) { folders.append(folder) }
            }
        }
        ask(folders.filter { !canSee($0) && !declined($0) }, in: window, then: send)
    }

    /// A folder the person chose themselves (one to share with the television): seen from
    /// now on.
    static func allow(folder url: URL) {
        guard sandboxed, let data = bookmark(url) else { return }
        hold(url, as: url.path)
        var folders = defaults.dictionary(forKey: foldersKey) as? [String: Data] ?? [:]
        folders[url.path] = data
        defaults.set(folders, forKey: foldersKey)
        var refused = defaults.stringArray(forKey: declinedKey) ?? []
        refused.removeAll { $0 == url.path || $0.hasPrefix(url.path + "/") }
        defaults.set(refused, forKey: declinedKey)
    }

    private static func ask(_ folders: [URL], in window: NSWindow?, then send: @escaping () -> Void) {
        guard let folder = folders.first else {
            send()
            return
        }
        let rest = Array(folders.dropFirst())
        // An answer to an earlier one (a folder above this one) may have covered it.
        if canSee(folder) {
            ask(rest, in: window, then: send)
            return
        }
        let panel = NSOpenPanel()
        panel.directoryURL = folder
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = false
        // The panel does not wrap its message: it grows as wide as the longest line, so the
        // lines are kept short enough for a small window, a long folder name shortened too.
        var name = folder.lastPathComponent
        if name.count > 40 { name = "\(name.prefix(24))…\(name.suffix(15))" }
        panel.message = L(
            "To find a video's subtitles, other sound tracks and next episodes,\nBitSpring Video needs to see the folder “\(name)”.\nOr choose a folder above it, a whole disk say, to allow all within.",
            "Чтобы найти субтитры, другие звуковые дорожки и следующие серии,\nBitSpring Video нужно видеть папку «\(name)».\nИли выберите папку выше, например весь диск, чтобы разрешить всё в ней.")
        panel.prompt = L("Allow", "Разрешить")
        let answered: (NSApplication.ModalResponse) -> Void = { response in
            if response == .OK, let chosen = panel.url {
                allow(folder: chosen)
            } else {
                var refused = defaults.stringArray(forKey: declinedKey) ?? []
                refused.append(folder.path)
                defaults.set(refused, forKey: declinedKey)
            }
            ask(rest, in: window, then: send)
        }
        // Shown once whatever sheet came before (the Open panel) has gone from the window.
        DispatchQueue.main.async {
            if let window, window.attachedSheet == nil {
                // Left to itself the panel takes the size it last had, or one fit for a large
                // screen, and hangs over the sides of a small window with its buttons outside.
                let room = window.contentLayoutRect.size
                panel.setContentSize(NSSize(
                    width: max(480, min(760, room.width - 40)), height: max(300, min(440, room.height - 60))))
                panel.beginSheetModal(for: window, completionHandler: answered)
            } else {
                answered(panel.runModal())
            }
        }
    }

    /// A file opened, to be seen again after the app is started anew: unless a folder allowed
    /// already holds it.
    private static func remember(file url: URL) {
        // Only a folder open now covers it: one kept for a disk not there, or another disk
        // mounted where it was, does not.
        let folders = defaults.dictionary(forKey: foldersKey) as? [String: Data] ?? [:]
        if held.keys.contains(where: { folders[$0] != nil && url.path.hasPrefix($0 + "/") }) { return }
        guard let data = bookmark(url) else { return }
        hold(url, as: url.path)
        var files = defaults.array(forKey: filesKey) as? [[String: Any]] ?? []
        files.removeAll { ($0["path"] as? String) == url.path }
        files.append(["path": url.path, "bookmark": data])
        // The oldest beyond the number kept are forgotten, and let go of.
        for gone in files.dropLast(filesKept) {
            if let path = gone["path"] as? String { release(path) }
        }
        defaults.set(Array(files.suffix(filesKept)), forKey: filesKey)
    }

    /// Every bookmark kept that is not open yet, opened where what it leads to is there. One
    /// that cannot be opened now is kept as it is.
    private static func reopenAll() {
        var folders = defaults.dictionary(forKey: foldersKey) as? [String: Data] ?? [:]
        for (path, data) in folders where held[path] == nil {
            if let fresh = reopen(data, as: path) { folders[path] = fresh }
        }
        defaults.set(folders, forKey: foldersKey)
        var files = defaults.array(forKey: filesKey) as? [[String: Any]] ?? []
        for index in files.indices {
            guard let path = files[index]["path"] as? String, held[path] == nil,
                  let data = files[index]["bookmark"] as? Data
            else { continue }
            if let fresh = reopen(data, as: path) { files[index]["bookmark"] = fresh }
        }
        defaults.set(files, forKey: filesKey)
    }

    /// A bookmark opened, without mounting a disk or asking anything: the bookmark to keep for
    /// it from now on (made anew when the system says the old one has gone stale, as after the
    /// file was moved), or nil when it leads nowhere at the moment.
    private static func reopen(_ data: Data, as path: String) -> Data? {
        var stale = false
        guard let url = try? URL(
            resolvingBookmarkData: data, options: [.withSecurityScope, .withoutUI, .withoutMounting],
            relativeTo: nil, bookmarkDataIsStale: &stale)
        else { return nil }
        hold(url, as: path)
        return stale ? (bookmark(url) ?? data) : data
    }

    private static func hold(_ url: URL, as path: String) {
        guard held[path] == nil, url.startAccessingSecurityScopedResource() else { return }
        held[path] = url
    }

    private static func release(_ path: String) {
        held.removeValue(forKey: path)?.stopAccessingSecurityScopedResource()
    }

    private static func declined(_ folder: URL) -> Bool {
        (defaults.stringArray(forKey: declinedKey) ?? []).contains(folder.path)
    }

    /// Whether the folder may be listed: opened, not read through.
    private static func canSee(_ folder: URL) -> Bool {
        guard let directory = opendir(folder.path) else { return false }
        closedir(directory)
        return true
    }

    private static func isFolder(_ url: URL) -> Bool {
        (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
    }

    private static func bookmark(_ url: URL) -> Data? {
        try? url.bookmarkData(options: .withSecurityScope, includingResourceValuesForKeys: nil, relativeTo: nil)
    }

    private static var defaults: UserDefaults { .standard }
}
