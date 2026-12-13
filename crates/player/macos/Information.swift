import AppKit

/// The store resources are bundled, so the policy is available even on an offline Mac.
@MainActor
final class Information: NSObject {
    static let shared = Information()
    private var window: NSWindow?

    private var openFiles: (() -> Void)?
    private weak var fileMenu: NSMenu?

    func install(openFiles: @escaping () -> Void) {
        self.openFiles = openFiles
        guard let main = NSApp.mainMenu, let menu = main.items.first?.submenu else { return }
        // winit creates only the application menu. Give AppKit a native Open command
        // even when the player window does not receive the key-down event.
        if fileMenu == nil {
            let title = L("File")
            let file = NSMenu(title: title)
            file.addItem(withTitle: L("Open…"), action: #selector(openDocument), keyEquivalent: "o").target = self
            main.insertItem(withTitle: title, action: nil, keyEquivalent: "", at: 1).submenu = file
            fileMenu = file
        }
        // winit supplies these titles in English, including on localized systems.
        for item in menu.items {
            switch item.action.map(NSStringFromSelector) {
            case "hide:": item.title = L("Hide BitSpring Video")
            case "hideOtherApplications:": item.title = L("Hide Others")
            case "unhideAllApplications:": item.title = L("Show All")
            case "terminate:": item.title = L("Quit BitSpring Video")
            case "orderFrontStandardAboutPanel:": item.title = L("About BitSpring Video")
            default: if item.submenu != nil && item.title == "Services" { item.title = L("Services") }
            }
        }
        guard Bundle.main.url(forResource: "Privacy", withExtension: "txt") != nil,
              !menu.items.contains(where: { $0.target === self }) else { return }
        let items = [
            (L("Privacy Policy"), #selector(privacy)),
            (L("Third-Party Licenses"), #selector(licenses)),
            (L("Support…"), #selector(support))
        ]
        // Immediately after About, before the system services and window commands.
        let start = min(menu.numberOfItems, 1)
        for (index, item) in items.enumerated() {
            menu.insertItem(withTitle: item.0, action: item.1, keyEquivalent: "", at: start + index).target = self
        }
    }

    @objc private func openDocument() {
        openFiles?()
    }

    @objc private func privacy(_ item: NSMenuItem) {
        show("Privacy", title: item.title)
    }

    @objc private func licenses(_ item: NSMenuItem) {
        show("Licenses", title: item.title)
    }

    @objc private func support() {
        let prefix = UILanguage.code == "en" ? "" : UILanguage.code.lowercased() + "/"
        if let url = URL(string: "https://video.bitspring.app/\(prefix)support/") {
            NSWorkspace.shared.open(url)
        }
    }

    private func show(_ name: String, title: String) {
        guard let url = Bundle.main.url(forResource: name, withExtension: "txt",
                                        subdirectory: nil, localization: UILanguage.code) else { return }
        do {
            let text = try String(contentsOf: url, encoding: .utf8)
            let panel = window ?? NSWindow(contentRect: NSRect(x: 0, y: 0, width: 620, height: 540),
                                            styleMask: [.titled, .closable, .resizable],
                                            backing: .buffered, defer: false)
            panel.isReleasedWhenClosed = false
            panel.title = title
            panel.contentMinSize = NSSize(width: 340, height: 240)
            let scroll = NSTextView.scrollableTextView()
            panel.contentView = scroll
            if let view = scroll.documentView as? NSTextView {
                view.isEditable = false
                view.textContainerInset = NSSize(width: 20, height: 18)
                view.font = .systemFont(ofSize: 14)
                view.string = text
                view.scrollToBeginningOfDocument(nil)
            }
            if window == nil { panel.center() }
            window = panel
            panel.makeKeyAndOrderFront(nil)
        } catch {
            NSApp.presentError(error)
        }
    }
}
