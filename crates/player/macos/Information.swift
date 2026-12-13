import AppKit

/// The store resources are bundled, so the policy is available even on an offline Mac.
@MainActor
final class Information: NSObject {
    static let shared = Information()
    private var window: NSWindow?

    func install() {
        guard let menu = NSApp.mainMenu?.items.first?.submenu else { return }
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
            (L("Support on GitHub…"), #selector(support))
        ]
        // Immediately after About, before the system services and window commands.
        let start = min(menu.numberOfItems, 1)
        for (index, item) in items.enumerated() {
            menu.insertItem(withTitle: item.0, action: item.1, keyEquivalent: "", at: start + index).target = self
        }
    }

    @objc private func privacy(_ item: NSMenuItem) {
        show("Privacy", title: item.title)
    }

    @objc private func licenses(_ item: NSMenuItem) {
        show("Licenses", title: item.title)
    }

    @objc private func support() {
        if let url = URL(string: "https://github.com/crash2bash/bitspring-video/issues") {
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
