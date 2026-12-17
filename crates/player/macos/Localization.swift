import Foundation

/// The Mac and music players use the same BCP 47 tags. A regional preference can
/// select a translation even when its exact region isn't shipped.
enum UILanguage {
    static let supported = [
        "en", "de", "fr", "es", "it", "pt-BR", "nl", "sv", "da", "nb", "fi", "pl",
        "cs", "hu", "ro", "el", "tr", "uk", "ru", "ar", "zh-Hans", "zh-Hant", "ja", "ko",
    ]

    static func pick(_ preferences: [String]) -> String {
        for tag in preferences {
            let parts = tag.lowercased().split { $0 == "-" || $0 == "_" }
            guard let language = parts.first else { continue }
            switch language {
            case "zh":
                if parts.contains("hans") { return "zh-Hans" }
                return parts.contains { ["hant", "tw", "mo", "hk"].contains($0) } ? "zh-Hant" : "zh-Hans"
            case "nb", "no", "nn": return "nb"
            case "pt": return "pt-BR"
            default:
                if supported.contains(String(language)) { return String(language) }
            }
        }
        return "en"
    }

    static let code = pick(ProcessInfo.processInfo.environment["BSV_LANG"].map { [$0] }
        ?? Locale.preferredLanguages)
    static let locale = Locale(identifier: code)

    static let strings: [String: String] = {
        guard code != "en" else { return [:] }
        // Cargo runs without a .app wrapper. The signed app reads only its own resources.
        let root: URL
        if Bundle.main.bundleURL.pathExtension == "app" {
            guard let resources = Bundle.main.resourceURL else { return [:] }
            root = resources
        } else {
            root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("Locales")
        }
        let url = root.appendingPathComponent(code + ".lproj").appendingPathComponent("Interface.json")
        guard let data = try? Data(contentsOf: url),
              let strings = try? JSONDecoder().decode([String: String].self, from: data) else { return [:] }
        return strings
    }()

    /// Substitute by index in one pass. A file name containing "{1}" must stay literal.
    static func format(_ template: String, _ arguments: [Any]) -> String {
        if arguments.isEmpty { return template }
        var result = ""
        var rest = template[...]
        while let start = rest.firstIndex(of: "{"), let end = rest[start...].firstIndex(of: "}") {
            result += rest[..<start]
            if let index = Int(rest[rest.index(after: start)..<end]), arguments.indices.contains(index) {
                let text = String(describing: arguments[index])
                result += code == "ar" ? "\u{2068}\(text)\u{2069}" : text
            } else {
                result += rest[start...end]
            }
            rest = rest[rest.index(after: end)...]
        }
        return result + rest
    }
}

func L(_ english: String, _ arguments: Any...) -> String {
    UILanguage.format(UILanguage.strings[english] ?? english, arguments)
}
