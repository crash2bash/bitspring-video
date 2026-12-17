// Films for the television: the person's own television, on the same network, running the
// player, watches films from folders of this Mac. A lens in the top row says whether that is
// on; it opens into a panel with the switch, the folders and the televisions let in.
//
// A television asks to be let in once: it shows a code of four figures, and the panel opens
// by itself with the television's name and the code it claims, for the person to compare.
// That code is the one large thing here; everything around it is kept quiet.

import SwiftUI

/// The lens, or the panel it opens into.
struct TelevisionCorner: View {
    @ObservedObject var model: PlayerModel
    let glass: Namespace.ID

    var body: some View {
        if let sharing = model.status.sharing {
            if model.panel == .television {
                TelevisionPanel(model: model, sharing: sharing)
                    // A click between the panel's own controls stays in the panel.
                    .contentShape(Rectangle())
                    .onTapGesture {}
                    .glassEffect(playerGlass(), in: .rect(cornerRadius: 24, style: .continuous))
                    .glassEffectID("television", in: glass)
            } else {
                Button {
                    model.toggle(.television)
                } label: {
                    // Said by the shape, not by a colour: an outline while nothing is shared,
                    // filled while it is, and with a play mark while a television watches.
                    Image(systemName: sharing.watching ? "play.tv.fill" : sharing.on ? "tv.fill" : "tv")
                        .font(.system(size: 13, weight: .medium))
                        .frame(width: Layout.topHeight, height: Layout.topHeight)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .glassEffect(playerGlass(interactive: true), in: .circle)
                .glassEffectID("television", in: glass)
                .help(lensHelp(sharing))
                .accessibilityLabel(L("Films for the television"))
            }
        }
    }

    private func lensHelp(_ sharing: SharingInfo) -> String {
        if let watching = sharing.televisions.first(where: \.watching) {
            return L("{0} is watching", watching.name)
        }
        return sharing.on
            ? L("The television can watch films from this Mac")
            : L("Watch this Mac's films on the television")
    }
}

private struct TelevisionPanel: View {
    @ObservedObject var model: PlayerModel
    let sharing: SharingInfo

    var body: some View {
        // In a short window the panel scrolls instead of running under the transport bar.
        ViewThatFits(in: .vertical) {
            content
            ScrollView(.vertical) { content }
                .scrollIndicators(.never)
        }
        .frame(width: 372)
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 18) {
            Button {
                model.toggle(.television)
            } label: {
                HStack {
                    Text(L("On the television"))
                        .font(.system(size: 15, weight: .semibold))
                    Spacer()
                    Image(systemName: "chevron.up")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Color.quiet)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if let asking = sharing.asking {
                question(asking)
                    // It comes in softly and goes at once: fading out while the lines below
                    // move up into its place, the two were drawn over each other for a moment.
                    .transition(.asymmetric(insertion: .opacity, removal: .identity))
            }

            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 10) {
                    Text(L("Let the television watch"))
                        .font(.system(size: 13, weight: .semibold))
                    Spacer(minLength: 8)
                    Toggle("", isOn: Binding(
                        get: { sharing.on },
                        set: { on in
                            model.set("shareOn", on ? "1" : "0")
                            // Switched on with nothing to show: the next thing wanted is a folder.
                            if on, sharing.folders.isEmpty { model.send("share-dialog") }
                        }))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .labelsHidden()
                        .tint(Color.porcelain.opacity(0.85))
                }
                if let error = sharing.error {
                    note(L("It could not be started: {0}", error), color: .alarm)
                } else {
                    note(stateNote)
                }
            }

            group(L("Folders")) {
                if sharing.folders.isEmpty {
                    note(L("Add a folder of films: without one the television has nothing to show."))
                }
                ForEach(sharing.folders, id: \.path) { folder in
                    HStack(alignment: .center, spacing: 10) {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(folder.name)
                                .font(.system(size: 12, weight: .medium))
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Text(folder.missing
                                ? L("Not found. Is its disk connected?")
                                : folder.path)
                                .font(.system(size: 10))
                                .foregroundStyle(Color.porcelain.opacity(folder.missing ? 0.66 : 0.45))
                                .lineLimit(1)
                                .truncationMode(.head)
                        }
                        .opacity(folder.missing ? 0.7 : 1)
                        Spacer(minLength: 8)
                        Button {
                            model.set("shareRemove", folder.path)
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(Color.quiet)
                                .frame(width: 24, height: 24)
                                .background(Circle().fill(Color.black.opacity(0.22)))
                                .contentShape(Circle())
                        }
                        .buttonStyle(.plain)
                        .help(L("Stop sharing this folder"))
                        .accessibilityLabel(L("Stop sharing {0}", folder.name))
                    }
                    .help(folder.path)
                }
                action(L("Add a folder…")) { model.send("share-dialog") }
            }

            if sharing.on {
                group(L("Televisions")) {
                    if sharing.televisions.isEmpty {
                        note(L("Open BitSpring Video on the television: this Mac appears there by itself. The first time, the television shows a code and you are asked here whether to let it in."))
                    }
                    ForEach(sharing.televisions, id: \.id) { television in
                        HStack(alignment: .center, spacing: 10) {
                            Text(television.name)
                                .font(.system(size: 12, weight: .medium))
                                .lineLimit(1)
                                .truncationMode(.tail)
                            if television.watching {
                                Text(L("watching now"))
                                    .font(.system(size: 11))
                                    .foregroundStyle(Color.quiet)
                                    .fixedSize()
                            }
                            Spacer(minLength: 8)
                            action(L("Forget")) { model.send("share-forget \(television.id)") }
                                .help(L("It will have to ask to be let in again"))
                        }
                    }
                }
            }

            note(L("For a home network: what is sent is not encrypted. Only videos and the subtitle and sound files beside them are read from these folders, and nothing is written."))
        }
        .padding(16)
        .animation(.smooth(duration: 0.3), value: sharing.asking)
    }

    /// What stands under the switch: what it would do, or what it is doing.
    private var stateNote: String {
        if !sharing.on {
            return L("A television on the same network, running BitSpring Video, plays films from the folders you choose here.")
        }
        return L("The television sees this Mac as \"{0}\", for as long as the player is open.", sharing.name)
    }

    /// A television asks to be let in: its name, the code it claims, and the two answers.
    private func question(_ asking: SharingAsking) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L("\"{0}\" asks to be let in", asking.name))
                .font(.system(size: 13, weight: .semibold))
                .fixedSize(horizontal: false, vertical: true)
            // The same four figures, at the same moment, on two screens.
            Text(asking.code)
                .font(.figures(44, weight: .semibold))
                .tracking(10)
                .accessibilityLabel(asking.code.map(String.init).joined(separator: " "))
            Text(L("Is this the code on the television's screen? Then it is yours."))
                .font(.system(size: 12))
                .foregroundStyle(Color.quiet)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Button {
                    model.send("share-answer yes")
                } label: {
                    Text(L("Let it in"))
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Color.slate)
                        .padding(.horizontal, 18)
                        .frame(height: 32)
                        .background(Capsule().fill(Color.porcelain))
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                Button {
                    model.send("share-answer no")
                } label: {
                    Text(L("Refuse"))
                        .font(.system(size: 13, weight: .medium))
                        .padding(.horizontal, 16)
                        .frame(height: 32)
                        .background(Capsule().fill(Color.black.opacity(0.22)))
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                Spacer(minLength: 0)
            }
            .padding(.top, 2)
        }
    }

    // MARK: Building blocks (as in the settings)

    private func group(_ title: String, @ViewBuilder _ rows: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.system(size: 13, weight: .semibold))
            rows()
        }
    }

    private func note(_ text: String, color: Color = .quiet) -> some View {
        Text(text)
            .font(.system(size: 11))
            .foregroundStyle(color)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func action(_ title: String, _ perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Text(title)
                .font(.system(size: 12, weight: .medium))
                .padding(.horizontal, 12)
                .frame(height: 26)
                .background(Capsule().fill(Color.black.opacity(0.22)))
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .fixedSize()
    }
}
