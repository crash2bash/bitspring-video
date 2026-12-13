// Settings: a glass panel in the player's own window, so that every change is seen on the
// picture as it is made. It opens from the gear at the top right, or with Cmd+comma.
//
// The limits of the sliders are the same as in `prefs.rs`, which enforces them.

import SwiftUI

/// The gear, or the panel it opens into.
struct SettingsCorner: View {
    @ObservedObject var model: PlayerModel
    let glass: Namespace.ID

    var body: some View {
        if model.panel == .settings {
            SettingsPanel(model: model)
                // A click between the panel's own controls stays in the panel: without this
                // it would reach the picture behind and close the settings.
                .contentShape(Rectangle())
                .onTapGesture {}
                .glassEffect(playerGlass(), in: .rect(cornerRadius: 24, style: .continuous))
                .glassEffectID("settings", in: glass)
        } else {
            Button {
                model.toggle(.settings)
            } label: {
                Image(systemName: "gearshape")
                    .font(.system(size: 14, weight: .medium))
                    .frame(width: Layout.topHeight, height: Layout.topHeight)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .glassEffect(playerGlass(interactive: true), in: .circle)
            .glassEffectID("settings", in: glass)
            .help(L("Settings", "Настройки"))
        }
    }
}

private struct SettingsPanel: View {
    @ObservedObject var model: PlayerModel

    private var settings: SettingsInfo { model.status.settings }

    var body: some View {
        // In a short window the panel scrolls instead of running under the transport bar.
        ViewThatFits(in: .vertical) {
            content
            ScrollView(.vertical) { content }
                .scrollIndicators(.never)
        }
        .frame(width: 372)
        // Outputs come and go (headphones, a receiver switched on): looked at each time.
        .onAppear { model.send("sound-devices") }
    }

    /// The first choice of the output menu: whatever the system uses, named.
    private var systemChoice: String {
        let base = L("As the system", "Как в системе")
        guard let name = settings.systemDevice else { return base }
        return "\(base) (\(name))"
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 18) {
            Button {
                model.toggle(.settings)
            } label: {
                HStack {
                    Text(L("Settings", "Настройки"))
                        .font(.system(size: 15, weight: .semibold))
                    Spacer()
                    Image(systemName: "chevron.up")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Color.quiet)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            group(L("Picture", "Картинка")) {
                displayPeak
                row(L("Rendering", "Обработка")) {
                    Choice(
                        options: [
                            ("high", L("Best", "Лучшая")),
                            ("balanced", L("Balanced", "Средняя")),
                            ("fast", L("Fast", "Быстрая")),
                        ],
                        selected: settings.quality,
                        onSelect: { model.set("quality", $0) })
                        .frame(width: 236)
                }
                if let now = settings.qualityNow {
                    Text(qualityNote(now))
                        .font(.system(size: 11))
                        .foregroundStyle(Color.quiet)
                        .fixedSize(horizontal: false, vertical: true)
                }
                row(L("Upscaling", "Апскейлинг")) {
                    Choice(
                        options: [
                            ("off", L("Off", "Выкл")),
                            ("faithful", L("Faithful", "Точный")),
                            ("restoring", L("Restoring", "С очисткой")),
                        ],
                        selected: settings.upscaling,
                        onSelect: { model.set("upscaling", $0) })
                        .frame(width: 236)
                }
                Text(upscalingNote)
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
                if !settings.interpolations.isEmpty {
                    row(L("Motion", "Плавность")) {
                        Choice(
                            options: [("off", L("Off", "Выкл"))]
                                + settings.interpolations.map {
                                    ($0, $0 == "smooth" ? L("Smooth", "Плавная")
                                        : $0 == "fast" ? L("Fast", "Быстрая") : L("Neural", "Нейросеть"))
                                },
                            selected: settings.interpolation,
                            onSelect: { model.set("interpolation", $0) })
                            .frame(width: 236)
                    }
                    if settings.interpolation == "smooth" {
                        row(L("How smooth", "Степень")) {
                            Choice(
                                options: [
                                    ("0.4", L("Film", "Кино")),
                                    ("0.7", L("Balanced", "Средняя")),
                                    ("1", L("Full", "Полная")),
                                ],
                                selected: settings.smoothness < 0.55 ? "0.4" : settings.smoothness < 0.85 ? "0.7" : "1",
                                onSelect: { model.set("smoothness", $0) })
                                .frame(width: 236)
                        }
                    }
                    Text(motionNote)
                        .font(.system(size: 11))
                        .foregroundStyle(Color.quiet)
                        .fixedSize(horizontal: false, vertical: true)
                }
                adjustment(L("Brightness", "Яркость"), "pictureBrightness", settings.pictureBrightness)
                adjustment(L("Contrast", "Контраст"), "pictureContrast", settings.pictureContrast)
                adjustment(L("Saturation", "Насыщенность"), "pictureSaturation", settings.pictureSaturation)
                if settings.pictureBrightness != 0 || settings.pictureContrast != 0 || settings.pictureSaturation != 0 {
                    Button(L("As made", "Как в фильме")) { model.set("pictureAdjustment", "reset") }
                        .font(.system(size: 11, weight: .medium))
                        .buttonStyle(.plain)
                        .padding(.horizontal, 10)
                        .frame(height: 22)
                        .background(Capsule().fill(Color.black.opacity(0.22)))
                }
                row(L("Display rate to suit the film", "Частота экрана под фильм")) {
                    Toggle("", isOn: Binding(
                        get: { settings.matchRefresh },
                        set: { model.set("matchRefresh", $0 ? "1" : "0") }))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .labelsHidden()
                        .tint(Color.porcelain.opacity(0.85))
                }
                Text(L(
                    "In full screen the display runs at a whole multiple of the film's frame rate, where it has such a rate, so every picture is shown for the same time. The screen goes dark for a moment as it changes, and goes back when the film stops.",
                    "В полноэкранном режиме экран работает на частоте, кратной частоте кадров фильма, если такая у него есть: каждый кадр показывается одинаковое время. При смене экран на мгновение гаснет, а после фильма возвращается к прежней частоте."))
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
                row(
                    L("The Mac's video decoder", "Аппаратный декодер"),
                    note: L("From the next file", "Со следующего файла")
                ) {
                    Toggle("", isOn: Binding(
                        get: { settings.hardwareDecoding },
                        set: { model.set("hardwareDecoding", $0 ? "1" : "0") }))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .labelsHidden()
                        .tint(Color.porcelain.opacity(0.85))
                }
            }

            group(L("Subtitles", "Субтитры")) {
                slider(
                    L("Size", "Размер"),
                    value: settings.subtitleScale, in: 0.5...2, step: 0.05,
                    text: { "\(Int(($0 * 100).rounded()))%" },
                    send: { model.set("subtitleScale", String(format: "%.2f", $0)) })
                slider(
                    L("Brightness in HDR", "Яркость в HDR"),
                    value: settings.subtitleNits, in: 60...400, step: 1,
                    text: { "\(nits($0)) \(nitsUnit)" },
                    send: { model.set("subtitleNits", String(format: "%.0f", $0)) })
                slider(
                    L("Height above the bottom", "Высота над краем"),
                    value: settings.subtitleHeight, in: 0...25, step: 1,
                    text: { "\(Int($0.rounded()))%" },
                    send: { model.set("subtitleHeight", String(format: "%.0f", $0)) })
                row(L("Colour", "Цвет")) {
                    Choice(
                        options: [("white", L("White", "Белые")), ("yellow", L("Yellow", "Жёлтые"))],
                        selected: settings.subtitleColor,
                        onSelect: { model.set("subtitleColor", $0) })
                        .frame(width: 180)
                }
                row(L("Background", "Фон")) {
                    Choice(
                        options: [("outline", L("Outline", "Обводка")), ("box", L("Box", "Подложка"))],
                        selected: settings.subtitleBackground,
                        onSelect: { model.set("subtitleBackground", $0) })
                        .frame(width: 180)
                }
                row(L("In the black bar", "В чёрной полосе")) {
                    Toggle("", isOn: Binding(
                        get: { settings.subtitleInBars },
                        set: { model.set("subtitleInBars", $0 ? "1" : "0") }))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .labelsHidden()
                        .tint(Color.porcelain.opacity(0.85))
                }
                Text(L(
                    "Colour and background are for plain subtitles: styled ones (ASS) and pictures (Blu-ray) keep their own look. The black bar is the one below a film wider than the window.",
                    "Цвет и фон меняют простые субтитры: оформленные (ASS) и субтитры-картинки (Blu-ray) сохраняют свой вид. Чёрная полоса — та, что под фильмом шире окна."))
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
            }

            group(L("Sound", "Звук")) {
                row(L("Output", "Вывод")) {
                    PickMenu(
                        options: [("", systemChoice)] + settings.soundDevices.map { ($0.id, $0.name) }
                            + (settings.soundDeviceMissing
                                ? [(settings.soundDevice, settings.soundDeviceName)] : []),
                        selected: settings.soundDevice,
                        title: settings.soundDevice.isEmpty
                            ? L("As the system", "Как в системе")
                            : settings.soundDeviceName,
                        onSelect: { model.set("soundDevice", $0) })
                }
                if settings.soundDeviceMissing {
                    Text(L(
                        "\(settings.soundDeviceName) is not connected: sound plays through \(settings.systemDevice ?? "the system's output").",
                        "Устройство «\(settings.soundDeviceName)» не подключено: звук идёт через \(settings.systemDevice ?? "системный вывод")."))
                        .font(.system(size: 11))
                        .foregroundStyle(Color.quiet)
                        .fixedSize(horizontal: false, vertical: true)
                }
                row(L("Night sound", "Ночной звук")) {
                    Toggle("", isOn: Binding(
                        get: { settings.nightMode },
                        set: { model.set("nightMode", $0 ? "1" : "0") }))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .labelsHidden()
                        .tint(Color.porcelain.opacity(0.85))
                }
                Text(L(
                    "Quiet speech raised and loud passages brought down, for late evenings and thin walls.",
                    "Тихая речь громче, громкие сцены тише: для позднего вечера и тонких стен."))
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
                row(L("Clear speech", "Чёткая речь")) {
                    Toggle("", isOn: Binding(
                        get: { settings.clearSpeech },
                        set: { model.set("clearSpeech", $0 ? "1" : "0") }))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .labelsHidden()
                        .tint(Color.porcelain.opacity(0.85))
                }
                Text(clearSpeechNote)
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
                row(L("Even loudness", "Ровная громкость")) {
                    Toggle("", isOn: Binding(
                        get: { settings.levelLoudness },
                        set: { model.set("levelLoudness", $0 ? "1" : "0") }))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        .labelsHidden()
                        .tint(Color.porcelain.opacity(0.85))
                }
                Text(levelNote)
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
                slider(
                    L("Picture delay", "Задержка картинки"),
                    value: settings.audioDelay, in: -200...500, step: 10,
                    text: { "\(Int($0.rounded())) " + L("ms", "мс") },
                    send: { model.set("audioDelay", String(format: "%.0f", $0)) })
                Text(L(
                    "For a TV or receiver that delays sound.",
                    "Для телевизора или ресивера, который задерживает звук."))
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
            }

            group(L("Series", "Сериалы")) {
                row(L("Openings and credits", "Заставки и титры")) {
                    Choice(
                        options: [
                            ("button", L("Button", "Кнопка")),
                            ("auto", L("Skip", "Пропускать")),
                            ("off", L("Off", "Не трогать")),
                        ],
                        selected: settings.skipSegments,
                        onSelect: { model.set("skipSegments", $0) })
                        .frame(width: 236)
                }
                Text(skipNote)
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
            }

            group(L("Keys", "Клавиши")) {
                ForEach(settings.keys, id: \.action) { binding in
                    row(actionName(binding.action)) {
                        Button {
                            model.capturingKey = model.capturingKey == binding.action ? nil : binding.action
                        } label: {
                            Text(model.capturingKey == binding.action
                                ? L("Press a key…", "Нажмите клавишу…")
                                : keyLabel(binding.key))
                                .font(.system(size: 12, weight: .medium).monospacedDigit())
                                .foregroundStyle(binding.key.isEmpty ? Color.quiet : Color.porcelain)
                                .padding(.horizontal, 10)
                                .frame(minWidth: 44)
                                .frame(height: 24)
                                .background(Capsule().fill(Color.black.opacity(
                                    model.capturingKey == binding.action ? 0.42 : 0.22)))
                                .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                    }
                }
                Text(L(
                    "Click a key, then press the new one; Escape keeps the old. Shift makes a step longer: a minute, a second.",
                    "Нажмите на клавишу, затем новую; Esc оставит прежнюю. С Shift шаг длиннее: минута, секунда."))
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
                if settings.keys.contains(where: { $0.key != $0.usual }) {
                    Button(L("Usual keys", "Как было")) { model.set("keys", "default") }
                        .font(.system(size: 11, weight: .medium))
                        .buttonStyle(.plain)
                        .padding(.horizontal, 10)
                        .frame(height: 22)
                        .background(Capsule().fill(Color.black.opacity(0.22)))
                }
            }

            // Rules for files yet to be opened, kept apart from what acts on the one playing:
            // beside the size and the delay they read as a choice for the film on screen.
            group(L("When a file opens", "При открытии файла")) {
                row(L("Sound track", "Звуковая дорожка")) {
                    LanguageMenu(
                        none: L("As the file prefers", "Как в файле"),
                        selected: settings.audioLanguage,
                        onSelect: { model.set("audioLanguage", $0) })
                }
                row(L("Subtitles", "Субтитры")) {
                    LanguageMenu(
                        none: L("Only when forced", "Только форсированные"),
                        selected: settings.subtitleLanguage,
                        onSelect: { model.set("subtitleLanguage", $0) })
                }
                Text(L(
                    "Which tracks a file starts with. While it plays, change them from the bar below.",
                    "С какими дорожками файл начинается. Во время просмотра они меняются на панели внизу."))
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(16)
    }

    // MARK: Keys

    private func actionName(_ action: String) -> String {
        switch action {
        case "pause": return L("Play and pause", "Пауза")
        case "seek-back": return L("Back 5 s", "Назад на 5 с")
        case "seek-forward": return L("Ahead 5 s", "Вперёд на 5 с")
        case "volume-up": return L("Louder", "Громче")
        case "volume-down": return L("Quieter", "Тише")
        case "mute": return L("Sound off", "Без звука")
        case "fullscreen": return L("Full screen", "Во весь экран")
        case "next": return L("Next video", "Следующее видео")
        case "previous": return L("Previous video", "Предыдущее видео")
        case "chapter-next": return L("Next chapter", "Следующая глава")
        case "chapter-previous": return L("Previous chapter", "Предыдущая глава")
        case "skip": return L("Skip opening or credits", "Пропустить заставку или титры")
        case "subtitles": return L("Next subtitles", "Другие субтитры")
        case "sound": return L("Next sound track", "Другая дорожка")
        case "subtitles-earlier": return L("Subtitles earlier", "Субтитры раньше")
        case "subtitles-later": return L("Subtitles later", "Субтитры позже")
        case "slower": return L("Slower", "Медленнее")
        case "faster": return L("Faster", "Быстрее")
        case "normal-speed": return L("Usual speed", "Обычная скорость")
        case "frame-back": return L("Frame back", "Кадр назад")
        case "frame-forward": return L("Frame ahead", "Кадр вперёд")
        case "queue": return L("What plays next", "Список")
        case "signal": return L("Signal panel", "Панель сигнала")
        case "sleep": return L("Pause after this one", "Пауза после этого видео")
        default: return action
        }
    }

    private func keyLabel(_ name: String) -> String {
        switch name {
        case "": return "—"
        case "Space": return L("Space", "Пробел")
        case "Left": return "←"
        case "Right": return "→"
        case "Up": return "↑"
        case "Down": return "↓"
        case "PageUp": return "Page Up"
        case "PageDown": return "Page Down"
        case "Return": return "Return"
        case "Delete": return "Delete"
        case "ForwardDelete": return "⌦"
        case "Comma": return ","
        case "Period": return "."
        case "Slash": return "/"
        case "Semicolon": return ";"
        case "Quote": return "'"
        case "BracketLeft": return "["
        case "BracketRight": return "]"
        case "Minus": return "-"
        case "Equal": return "="
        case "Backquote": return "`"
        case "Backslash": return "\\"
        default: return name
        }
    }

    // MARK: What the chosen preset does

    /// One of the picture's adjustments, from -100 to 100 with 0 in the middle: "+12", "0".
    private func adjustment(_ label: String, _ key: String, _ value: Double) -> some View {
        slider(
            label,
            value: value, in: -100...100, step: 1,
            text: { $0 == 0 ? "0" : String(format: "%+.0f", $0) },
            send: { model.set(key, String(format: "%.0f", $0)) })
    }

    /// What clear speech does, and whether it does anything to the sound playing: only a
    /// track of more channels than the output has is folded down.
    private var clearSpeechNote: String {
        let what = L(
            "When 5.1 is folded down to stereo, voices louder and music and effects quieter.",
            "Когда 5.1 сводится в стерео, голоса громче, а музыка и эффекты тише.")
        guard settings.clearSpeech, let sound = model.status.sound else { return what }
        return what + " " + (sound.channels > sound.deviceChannels
            ? L("At work now.", "Сейчас работает.")
            : L("Not needed now: nothing is folded down.", "Сейчас не нужна: звук не сводится."))
    }

    /// What evening out does, and what it does to the file playing.
    private var levelNote: String {
        guard settings.levelLoudness else {
            return L("Each file plays as loud as it was mixed.", "Каждый файл играет с той громкостью, с какой его свели.")
        }
        let what = L("Quiet files play louder and loud ones quieter. ", "Тихие файлы звучат громче, громкие тише. ")
        let status = model.status
        guard status.file != nil else { return what }
        if let gain = status.levelGain {
            let db = trimmed(abs(gain), places: 1)
            if abs(gain) < 0.5 { return what + L("This one is already at the usual level.", "Этот уже на обычном уровне.") }
            return what + (gain > 0
                ? L("This one plays \(db) dB louder.", "Этот звучит на \(db) дБ громче.")
                : L("This one plays \(db) dB quieter.", "Этот звучит на \(db) дБ тише."))
        }
        return status.levelMeasuring ? what + L("Measuring this one…", "Этот измеряется…") : what
    }

    private var skipNote: String {
        let how = L(
            "Found by the chapters' names, or by comparing the sound with the episodes beside it in the folder.",
            "Находятся по названиям глав или по звуку соседних серий в папке.")
        switch settings.skipSegments {
        case "auto":
            return L("Skipped as they begin. ", "Пропускаются сразу, как начнутся. ") + how
        case "off":
            return L("Played as they are, with no button.", "Играют как есть, без кнопки.")
        default:
            return L("A button over the picture skips them. ", "Кнопка поверх картинки пропускает их. ") + how
        }
    }

    /// One or two sentences for the preset that is on: what it does and what it is for.
    /// Said while the film playing is drawn at less than was chosen.
    private func qualityNote(_ now: String) -> String {
        let name = now == "fast" ? L("Fast", "Быстрая") : L("Balanced", "Средняя")
        return L(
            "This film is drawn at “\(name)”: the GPU kept missing refreshes of the display. Choosing again draws it as chosen; the next film starts that way anyway.",
            "Этот фильм идёт на «\(name)»: видеокарта не успевала за обновлениями экрана. Выберите заново, чтобы вернуть выбранное; следующий фильм и так начнётся с него.")
    }

    private var upscalingNote: String {
        switch settings.upscaling {
        case "faithful":
            return L(
                "Faithful: a neural network doubles a picture smaller than the window and adds nothing of its own. For good sources.",
                "Точный: нейросеть удваивает картинку, которая меньше окна, и ничего не добавляет от себя. Для хороших источников.")
        case "restoring":
            return L(
                "Restoring: doubles the picture and takes away noise and what compression left. For weak sources.",
                "С очисткой: удваивает картинку и заодно убирает шум и следы сжатия. Для слабых источников.")
        default:
            return L(
                "A neural network can double a picture before it is fitted to the screen. It works when the window is at least 1.3 times the picture's size.",
                "Нейросеть может удваивать картинку перед подгонкой под экран. Работает, когда окно больше картинки хотя бы в 1,3 раза.")
        }
    }

    private var motionNote: String {
        switch settings.interpolation {
        case "smooth":
            return L(
                "Smooth: every refresh of the display shows the picture of its own moment, drawn from the movement between two of the film's pictures, so a film at 24 a second moves as evenly as a display at 60 or 120 allows. Any video at up to 60 a second, 4K and HDR too. Full follows the movement all the way, as a television's smoothing does; Film and Balanced let what moves rest a little at each of the film's own pictures, which keeps some of the look of film. When the Mac cannot keep up, fewer are drawn, and the signal panel says so.",
                "Плавная: каждое обновление экрана показывает кадр своего момента, нарисованный по движению между двумя кадрами фильма, так что фильм в 24 кадр/с движется так ровно, как позволяет экран на 60 или 120 Гц. Для любого видео до 60 кадр/с, включая 4K и HDR. «Полная» следует за движением до конца, как сглаживание в телевизоре; «Кино» и «Средняя» дают движению чуть задержаться на каждом кадре самого фильма, и часть киношного вида остаётся. Если Mac не успевает, кадров рисуется меньше, и панель сигнала об этом скажет.")
        case "fast":
            return L(
                "Fast: macOS itself makes a frame between every two, so 25 a second become 50. For 8-bit video up to 1080p and 30 a second.",
                "Быстрая: macOS сама делает кадр между каждыми двумя, и 25 кадров в секунду становятся 50. Для 8-битного видео до 1080p и 30 кадр/с.")
        case "neural":
            return L(
                "Neural: a neural network (RIFE) makes the frames. 8-bit video of any size, but heavy: when the graphics card cannot keep up, frames stop being added and the signal panel says so.",
                "Нейросеть (RIFE) делает кадры сама. Подходит 8-битное видео любого размера, но это тяжело: если видеокарта не успевает, кадры перестают добавляться, и панель сигнала об этом скажет.")
        default:
            return L(
                "Pictures can be drawn between the film's own, so that what moves moves more evenly than the film's 24 or 25 a second.",
                "Между кадрами фильма можно рисовать промежуточные, чтобы движение было ровнее, чем дают 24 или 25 кадр/с самого фильма.")
        }
    }

    // MARK: The display's peak

    /// The level HDR is fitted to: the display's own figure, or the user's.
    private var displayPeak: some View {
        let low = 200.0, high = 4000.0
        let shown = settings.displayPeak ?? max(settings.reportedPeak, low)
        // Brightness is judged in ratios, so the slider moves in them too.
        let fraction = log(min(max(shown, low), high) / low) / log(high / low)
        return VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text(L("Display peak", "Пик дисплея"))
                    .font(.system(size: 12))
                    .foregroundStyle(Color.quiet)
                Spacer()
                Text("\(nits(shown)) \(nitsUnit)")
                    .font(.figures(13))
            }
            Track(fraction: fraction, fill: .porcelain, label: nil, height: 22) { position in
                let value = (low * pow(high / low, position) / 10).rounded() * 10
                model.set("displayPeak", String(format: "%.0f", value))
            }
            HStack(alignment: .firstTextBaseline) {
                Text(L(
                    "HDR is fitted to this level. Set it yourself if highlights clip or the picture looks dim.",
                    "Под этот уровень подгоняется HDR. Задайте его сами, если света срезаются или картинка тусклая."))
                    .font(.system(size: 11))
                    .foregroundStyle(Color.quiet)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                if settings.displayPeak != nil {
                    Button {
                        model.set("displayPeak", "auto")
                    } label: {
                        Text(L(
                            "Use the display's \(nits(settings.reportedPeak))",
                            "Вернуть \(nits(settings.reportedPeak))"))
                            .font(.system(size: 11, weight: .medium))
                            .padding(.horizontal, 10)
                            .frame(height: 24)
                            .background(Capsule().fill(Color.black.opacity(0.22)))
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .fixedSize()
                }
            }
        }
    }

    // MARK: Building blocks

    private func group(_ title: String, @ViewBuilder _ rows: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.system(size: 13, weight: .semibold))
            rows()
        }
    }

    private func row(_ label: String, note: String? = nil, @ViewBuilder _ control: () -> some View) -> some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(label)
                    .font(.system(size: 12))
                    .foregroundStyle(Color.quiet)
                if let note {
                    Text(note)
                        .font(.system(size: 10))
                        .foregroundStyle(Color.porcelain.opacity(0.45))
                }
            }
            Spacer(minLength: 8)
            control()
        }
    }

    private func slider(
        _ label: String, value: Double, in range: ClosedRange<Double>, step: Double,
        text: (Double) -> String, send: @escaping (Double) -> Void
    ) -> some View {
        let span = range.upperBound - range.lowerBound
        // A scale that crosses zero is filled from its zero, so "none" looks like none.
        let origin = range.lowerBound < 0 ? -range.lowerBound / span : 0
        return VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline) {
                Text(label)
                    .font(.system(size: 12))
                    .foregroundStyle(Color.quiet)
                Spacer()
                Text(text(value))
                    .font(.figures(13))
            }
            Track(
                fraction: (value - range.lowerBound) / span, fill: .porcelain, label: nil, height: 22, origin: origin
            ) { position in
                send(((range.lowerBound + position * span) / step).rounded() * step)
            }
        }
    }
}

/// A menu in a capsule, for choices too many or too long for buttons side by side.
private struct PickMenu: View {
    /// Tag and title of each choice, in order.
    let options: [(String, String)]
    let selected: String
    /// What the capsule says.
    let title: String
    let onSelect: (String) -> Void

    var body: some View {
        Menu {
            Picker(title, selection: Binding(get: { selected }, set: onSelect)) {
                ForEach(options, id: \.0) { option in
                    Text(option.1).tag(option.0)
                }
            }
            .pickerStyle(.inline)
            .labelsHidden()
        } label: {
            MenuCapsule(text: title)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
    }
}

/// How a menu looks before it is opened: its choice, and the sign that it opens.
private struct MenuCapsule: View {
    let text: String

    var body: some View {
        HStack(spacing: 6) {
            Text(text)
                .font(.system(size: 12))
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: 200)
                .fixedSize(horizontal: true, vertical: false)
            Image(systemName: "chevron.up.chevron.down")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(Color.quiet)
        }
        .padding(.horizontal, 10)
        .frame(height: 26)
        .background(Capsule().fill(Color.black.opacity(0.22)))
        .contentShape(Capsule())
    }
}

/// A menu of languages, with one more choice at the top for "no preference".
private struct LanguageMenu: View {
    let none: String
    /// ISO 639 code, or empty.
    let selected: String
    let onSelect: (String) -> Void

    /// The languages films usually come in. The player matches any spelling of a code.
    private static let codes = [
        "eng", "rus", "ukr", "kat", "deu", "fra", "spa", "ita", "por", "pol", "tur", "jpn", "kor", "zho",
    ]

    private var languages: [(String, String)] {
        Self.codes
            .map { ($0, languageName($0) ?? $0) }
            .sorted { $0.1.localizedCaseInsensitiveCompare($1.1) == .orderedAscending }
    }

    var body: some View {
        Menu {
            Picker(none, selection: Binding(get: { selected }, set: onSelect)) {
                Text(none).tag("")
                ForEach(languages, id: \.0) { language in
                    Text(language.1).tag(language.0)
                }
            }
            .pickerStyle(.inline)
            .labelsHidden()
        } label: {
            MenuCapsule(text: selected.isEmpty ? none : (languageName(selected) ?? selected))
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
    }
}
