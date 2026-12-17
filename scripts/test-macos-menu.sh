#!/bin/bash
# Check the actual menus and localized resources without launching a second player.
set -euo pipefail
app="${1:-target/app-store/BitSpring Video.app}"
tmp="$(mktemp -d "$PWD/target/menu-check.XXXXXX")"
trap 'rm -r "$tmp"' EXIT
mkdir -p "$tmp/Test.app/Contents/MacOS"
ditto "$app/Contents/Resources" "$tmp/Test.app/Contents/Resources"
cp "$app/Contents/Info.plist" "$tmp/Test.app/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string app.bitspring.video.menutest "$tmp/Test.app/Contents/Info.plist"
cat > "$tmp/main.swift" <<'SWIFT'
import AppKit
MainActor.assumeIsolated {
    let app = NSApplication.shared
    app.setActivationPolicy(.prohibited)
    let menu = NSMenu()
    let main = NSMenu()
    main.addItem(NSMenuItem())
    main.items[0].submenu = menu
    menu.addItem(withTitle: "About", action:nil, keyEquivalent:"")
    app.mainMenu = main
    var count = 0
    Information.shared.install { count += 100 }
    Information.shared.install { count += 1 }
    precondition(menu.numberOfItems == 4 && main.numberOfItems == 2)
    let file = main.items[1].submenu!
    precondition(file.title == L("File") && file.numberOfItems == 1)
    let open = file.items[0]
    precondition(open.title == L("Open…") && open.keyEquivalent == "o" && open.keyEquivalentModifierMask.contains(.command))
    file.performActionForItem(at: 0)
    precondition(count == 1)
    let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0, windowNumber: 0, context: nil, characters: "o", charactersIgnoringModifiers: "o", isARepeat: false, keyCode: 31)!
    precondition(main.performKeyEquivalent(with: event) && count == 2)
    precondition(menu.items[3].title == L("Support…"))
    let lang = UILanguage.code
    let path = lang == "en" ? "" : lang.lowercased()+"/"
    let url = Bundle.main.url(forResource:"Privacy", withExtension:"txt", subdirectory:nil,localization:lang)!
    let text = try! String(contentsOf:url,encoding:.utf8)
    precondition(text.contains("https://video.bitspring.app/"+path+"support/") && text.contains("~/Library/Containers/app.bitspring.video"))
    print(lang,file.title,open.title,menu.items[3].title)
}
SWIFT
binary="$tmp/Test.app/Contents/MacOS/bitspring-video"
xcrun swiftc -swift-version 5 crates/player/macos/{Localization,Information}.swift "$tmp/main.swift" -o "$binary"
for loc in crates/player/macos/Locales/*.lproj; do
    BSV_LANG="$(basename "$loc" .lproj)" "$binary"
done
