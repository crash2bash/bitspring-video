package app.bitspring.video

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlin.math.log10
import kotlin.math.roundToInt

/** One thing to choose in a list of a panel. */
private class Choice(val title: String, val note: String? = null, val mark: String? = null, val progress: Float? = null, val press: () -> Unit)

/**
 * A panel that is a list to choose from: its name, then the choices, with the remote put on
 * the one that holds now ([at]).
 */
@Composable
private fun ColumnScope.Choices(name: String, choices: List<Choice>, at: Int) {
    Line(name, Type.title, Modifier.padding(horizontal = 14.dp))
    Spacer(Modifier.height(14.dp))
    val start = at.coerceIn(0, (choices.size - 1).coerceAtLeast(0))
    val first = remember { FocusRequester() }
    val list = rememberLazyListState(initialFirstVisibleItemIndex = (start - 2).coerceAtLeast(0))
    LazyColumn(state = list, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        items(choices.size) { index ->
            val choice = choices[index]
            ListRow(
                title = choice.title,
                note = choice.note,
                mark = choice.mark,
                progress = choice.progress,
                onPress = choice.press,
                modifier = if (index == start) Modifier.focusRequester(first) else Modifier,
            )
        }
    }
    LaunchedEffect(Unit) { runCatching { first.requestFocus() } }
}

private val now = L("now", "сейчас")

@Composable
fun ColumnScope.SoundSheet(model: Model) {
    val state = model.state
    val choices = state.audioTracks.mapIndexed { index, track ->
        Choice(
            title = track.title.ifEmpty { track.language.takeIf { it.isNotEmpty() }?.let(Words::language) ?: L("Track ${index + 1}", "Дорожка ${index + 1}") },
            note = listOfNotNull(
                track.language.takeIf { it.isNotEmpty() && track.title.isNotEmpty() }?.let(Words::language),
                Words.soundKind(track.codec, track.profile),
                Words.layout(track.layout, 0).takeIf { track.layout.isNotEmpty() },
            ).joinToString(", "),
            mark = now.takeIf { track.id == state.audioTrack },
        ) {
            model.send("audio-track ${track.id}")
            model.sheet = Sheet.None
        }
    }
    Choices(L("Sound", "Звук"), choices, state.audioTracks.indexOfFirst { it.id == state.audioTrack })
}

@Composable
fun ColumnScope.SubtitleSheet(model: Model) {
    val state = model.state
    val off = Choice(L("Off", "Выключены"), mark = now.takeIf { state.subtitleTrack == null }) {
        model.send("subtitle-track off")
        model.sheet = Sheet.None
    }
    val tracks = state.subtitleTracks.mapIndexed { index, track ->
        Choice(
            title = track.title.ifEmpty { track.language.takeIf { it.isNotEmpty() }?.let(Words::language) ?: L("Track ${index + 1}", "Дорожка ${index + 1}") },
            note = listOfNotNull(
                track.language.takeIf { it.isNotEmpty() && track.title.isNotEmpty() }?.let(Words::language),
                L("signs and songs only", "только надписи").takeIf { track.forced },
                L("for the hard of hearing", "для слабослышащих").takeIf { track.hearingImpaired },
                L("pictures", "картинками").takeIf { track.pictures },
            ).joinToString(", ").ifEmpty { null },
            mark = now.takeIf { track.id == state.subtitleTrack },
        ) {
            model.send("subtitle-track ${track.id}")
            model.sheet = Sheet.None
        }
    }
    // A second track of text at the top, for two languages at once: a list of its own.
    val second = secondTracks(state)
    val top = state.subtitleTracks.firstOrNull { it.id == state.secondSubtitleTrack }
    val also = Choice(
        L("Also at the top", "Ещё сверху"),
        mark = if (top == null) L("off", "выкл") else trackName(top, state.subtitleTracks.indexOf(top)),
    ) { model.sheet = Sheet.SecondSubtitles }
    val choices = listOf(off) + tracks + if (second.isEmpty() && top == null) emptyList() else listOf(also)
    val at = state.subtitleTracks.indexOfFirst { it.id == state.subtitleTrack }
    // Back out of the second track's list is back on the line that led to it.
    Choices(L("Subtitles", "Субтитры"), choices, if (model.leftSheet == Sheet.SecondSubtitles) choices.lastIndex else at + 1)
}

/** A track's name as the lists say it: its title, else its language, else its number. */
private fun trackName(track: PlayerState.Track, index: Int): String =
    track.title.ifEmpty { track.language.takeIf { it.isNotEmpty() }?.let(Words::language) ?: L("Track ${index + 1}", "Дорожка ${index + 1}") }

/** The tracks that can be shown at the top: text, other than the one at the bottom. */
private fun secondTracks(state: PlayerState): List<PlayerState.Track> =
    state.subtitleTracks.filter { !it.pictures && it.id != state.subtitleTrack }

@Composable
fun ColumnScope.SecondSubtitleSheet(model: Model) {
    val state = model.state
    val off = Choice(L("Off", "Выключены"), mark = now.takeIf { state.secondSubtitleTrack == null }) {
        model.send("second-subtitle-track off")
        model.sheet = Sheet.None
    }
    val second = secondTracks(state)
    val tracks = second.map { track ->
        Choice(
            title = trackName(track, state.subtitleTracks.indexOf(track)),
            note = track.language.takeIf { it.isNotEmpty() && track.title.isNotEmpty() }?.let(Words::language),
            mark = now.takeIf { track.id == state.secondSubtitleTrack },
        ) {
            model.send("second-subtitle-track ${track.id}")
            model.sheet = Sheet.None
        }
    }
    Choices(L("Also at the top", "Ещё сверху"), listOf(off) + tracks, second.indexOfFirst { it.id == state.secondSubtitleTrack } + 1)
}

@Composable
fun ColumnScope.ChapterSheet(model: Model) {
    val state = model.state
    val choices = state.chapters.mapIndexed { index, chapter ->
        Choice(
            title = chapter.title.trim().ifEmpty { L("Chapter ${index + 1}", "Глава ${index + 1}") },
            mark = Words.clock(chapter.start),
        ) {
            model.send("seek-to ${"%.3f".format(Locale.ROOT, chapter.start)}")
            model.sheet = Sheet.None
        }
    }
    Choices(L("Chapters", "Главы"), choices, state.chapter ?: 0)
}

@Composable
fun ColumnScope.SpeedSheet(model: Model) {
    val state = model.state
    val speeds = listOf(0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0)
    val choices = speeds.map { speed ->
        Choice(
            title = if (speed == 1.0) L("As made", "Как снято") else Words.speed(speed),
            mark = now.takeIf { kotlin.math.abs(speed - state.speed) < 0.01 },
        ) {
            model.send("speed ${Words.trimmed(speed)}")
            model.sheet = Sheet.None
        }
    }
    Choices(L("Speed", "Скорость"), choices, speeds.indexOfFirst { kotlin.math.abs(it - state.speed) < 0.01 })
}

@Composable
fun ColumnScope.QueueSheet(model: Model) {
    val state = model.state
    val choices = state.queue.mapIndexed { index, item ->
        Choice(
            title = Words.title(item.label),
            mark = now.takeIf { index == state.queueAt },
            progress = item.progress?.toFloat()?.takeIf { index != state.queueAt },
        ) {
            if (index != state.queueAt) model.send("queue-play $index")
            model.sheet = Sheet.None
        }
    }
    Choices(L("List", "Список"), choices, state.queueAt ?: 0)
}

// ---- The sleep timer -------------------------------------------------------------------------

/** What the sleep timer is about to do, in a line. */
fun sleepNote(sleep: PlayerState.Sleep): String {
    if (sleep.kind == "end") return L("Pauses when this one ends", "Пауза, когда это закончится")
    val minutes = kotlin.math.ceil(sleep.left / 60).toInt().coerceAtLeast(1)
    return L("Pauses in $minutes min", "Пауза через $minutes мин")
}

/** The minutes the sleep timer is offered for: the same as on the Mac. */
private val sleepMinutes = listOf(15, 30, 60, 90)

@Composable
fun ColumnScope.SleepSheet(model: Model) {
    val sleep = model.state.sleep
    fun set(asked: String) {
        model.send("sleep $asked")
        model.sheet = Sheet.None
    }
    val choices = buildList {
        add(Choice(L("After this one", "После этого файла"), mark = now.takeIf { sleep?.kind == "end" }) { set("end") })
        for (minutes in sleepMinutes) {
            add(Choice(L("In $minutes min", "Через $minutes мин")) { set("$minutes") })
        }
        if (sleep != null) {
            add(Choice(L("Turn off", "Выключить"), note = sleepNote(sleep)) { set("off") })
        }
    }
    Choices(L("Sleep timer", "Таймер сна"), choices, 0)
}

// ---- The picture's shape ---------------------------------------------------------------------

/** The shapes a picture can be shown at or cut down to, width over height: the same as on the Mac. */
private val shapes = listOf(16.0 / 9, 4.0 / 3, 2.39, 1.85)

private fun shapeName(shape: Double): String = when (shape) {
    16.0 / 9 -> "16:9"
    4.0 / 3 -> "4:3"
    else -> Words.trimmed(shape) + ":1"
}

/** Which of [shapes] is asked for now, by its place in the list; -1 for none of them. */
private fun shapeAt(asked: Double): Int = shapes.indexOfFirst { kotlin.math.abs(it - asked) < 0.005 }

@Composable
fun ColumnScope.PictureSheet(model: Model) {
    val picture = model.state.picture
    Line(L("Picture", "Картинка"), Type.title, Modifier.padding(horizontal = 14.dp))
    Spacer(Modifier.height(14.dp))
    val first = remember { FocusRequester() }
    // One step on from "its own" is the first shape, and one on from the last is "its own" again.
    fun stepped(at: Int, by: Int): Double = shapes.getOrNull((at + 1 + by).mod(shapes.size + 1) - 1) ?: 0.0
    fun number(value: Double) = "%.4f".format(Locale.ROOT, value)
    val shown = shapeAt(picture.shape)
    SettingRow(
        L("Shape", "Форма"),
        shapes.getOrNull(shown)?.let(::shapeName) ?: L("as made", "как снято"),
        Modifier.focusRequester(first),
        step = { by -> model.send("picture-shape ${number(stepped(shown, by))}") },
    ) { model.send("picture-shape ${number(stepped(shown, 1))}") }
    val cut = shapeAt(picture.cut)
    SettingRow(
        L("Cut away bars", "Обрезать полосы"),
        shapes.getOrNull(cut)?.let { L("to ${shapeName(it)}", "до ${shapeName(it)}") } ?: L("none", "нет"),
        note = L("For a film with black bars inside its picture", "Для фильма с чёрными полосами внутри кадра"),
        step = { by -> model.send("picture-cut ${number(stepped(cut, by))}") },
    ) { model.send("picture-cut ${number(stepped(cut, 1))}") }
    SettingRow(
        L("Fill the screen", "Заполнить экран"),
        if (picture.fill) L("on", "вкл") else L("off", "выкл"),
        note = L("What does not fit is cut away", "Что не помещается, обрезается"),
    ) { model.send("picture-fill ${if (picture.fill) 0 else 1}") }
    LaunchedEffect(Unit) { runCatching { first.requestFocus() } }
}

// ---- The signal ------------------------------------------------------------------------------

/** The scale the ranges of light are drawn on: from a hundredth of a cd/m² to ten thousand, each tenfold step as wide as the next. */
private const val DARKEST = 0.005
private const val BRIGHTEST = 10000.0

private fun along(nits: Double): Float {
    val span = log10(BRIGHTEST) - log10(DARKEST)
    return ((log10(nits.coerceIn(DARKEST, BRIGHTEST)) - log10(DARKEST)) / span).toFloat()
}

/**
 * What the picture and the sound are, and what becomes of each on the way out. The picture's
 * range of light is drawn against the television's: brass as far as the television's own
 * range goes, violet for the part above it, which the television will bring down. That is
 * the one place this is shown: a picture handed on as it is counts as made (see
 * [pictureTreatment]).
 */
@Composable
fun ColumnScope.SignalSheet(model: Model) {
    val state = model.state
    Line(L("Signal", "Сигнал"), Type.title, Modifier.padding(horizontal = 14.dp))
    Spacer(Modifier.height(18.dp))
    val video = state.video
    Column(Modifier.padding(horizontal = 14.dp)) {
        if (video != null) {
            Ranges(video, state.display)
            Spacer(Modifier.height(20.dp))
            Path(L("Picture", "Картинка"), picturePath(state, video), state.pictureTreatment())
            Line(
                listOf(
                    video.codec.uppercase(),
                    "${video.width}×${video.height}",
                    L("${video.bitDepth} bit", "${video.bitDepth} бит"),
                    L("${Words.trimmed(video.fps)} frames a second", "${Words.trimmed(video.fps)} кадров в секунду"),
                ).joinToString(", "),
                Type.small,
                Modifier.padding(start = 21.dp, top = 2.dp),
                color = Ink.quiet,
            )
            Line(
                if (video.hardware) L("Decoded by the device's chip", "Декодирует чип устройства")
                else L("Decoded in software", "Декодируется программно"),
                Type.small,
                Modifier.padding(start = 21.dp),
                color = Ink.quiet,
            )
        }
        state.sound?.let { sound ->
            Spacer(Modifier.height(16.dp))
            Path(L("Sound", "Звук"), soundPath(sound), state.soundTreatment())
        }
    }
    Spacer(Modifier.height(18.dp))
    val first = remember { FocusRequester() }
    if (video?.dolbyVision != null) {
        SettingRow(
            L("Dolby Vision", "Dolby Vision"),
            if (state.settings.dolbyVision) L("as Dolby Vision", "как Dolby Vision") else L("as plain HDR", "как обычный HDR"),
            Modifier.focusRequester(first),
        ) { model.send("set dolbyVision ${if (state.settings.dolbyVision) 0 else 1}") }
    } else if (video != null && video.transfer == "SDR" && state.display.hdr == "on" && state.display.peak >= 305.0) {
        // SDR on a television that takes HDR and has room above SDR's white (half as much
        // again as its 203 cd/m², as the player itself asks): its highlights may be given it.
        val kinds = listOf("off", "subtle", "standard", "vivid")
        val at = kinds.indexOf(state.settings.autoHdr).coerceAtLeast(0)
        SettingRow(
            L("Highlights", "Света"),
            when (kinds[at]) {
                "subtle" -> L("raised a little", "подняты мягко")
                "standard" -> L("raised", "подняты заметно")
                "vivid" -> L("raised a lot", "подняты ярко")
                else -> L("as graded", "как есть")
            },
            Modifier.focusRequester(first),
            note = L(
                "Sends this SDR video to the television as HDR: what is brightest in it shines, the rest stays where it was",
                "Отдаёт это SDR-видео телевизору как HDR: самое яркое в нём светится, остальное остаётся на месте",
            ),
            step = { by -> model.send("set autoHdr ${kinds[(at + by).mod(kinds.size)]}") },
        ) { model.send("set autoHdr ${kinds[(at + 1) % kinds.size]}") }
    } else {
        ListRow(L("Done", "Готово"), { model.sheet = Sheet.None }, Modifier.focusRequester(first))
    }
    LaunchedEffect(Unit) { runCatching { first.requestFocus() } }
}

private fun picturePath(state: PlayerState, video: PlayerState.Video): String {
    val unsupported = state.display.hdr == "unsupported"
    val dolby = video.dolbyVision
    val kind = when {
        video.transfer == "HLG" -> "HLG"
        video.transfer == "PQ" -> if (state.signal?.hdr10Plus == true) "HDR10+" else "HDR10"
        else -> "SDR"
    }
    return when {
        dolby != null && state.signal?.dolbyVision == true ->
            L("Dolby Vision, profile $dolby: decoded by the device as Dolby Vision", "Dolby Vision, профиль $dolby: устройство декодирует как Dolby Vision")
        dolby != null && unsupported ->
            L("Dolby Vision, profile $dolby: brought down to SDR, the television takes no HDR", "Dolby Vision, профиль $dolby: сведён к SDR, телевизор не принимает HDR")
        dolby != null ->
            L("Dolby Vision, profile $dolby: shown as the plain HDR underneath", "Dolby Vision, профиль $dolby: показан как обычный HDR под ним")
        kind == "SDR" && state.signal?.expanded == true -> {
            val now = state.signal.expandNow.roundToInt()
            val most = state.signal.outputPeak.roundToInt()
            L(
                "SDR, sent to the television as HDR: highlights raised to $now cd/m² in this scene, of $most at most",
                "SDR, отдан телевизору как HDR: света подняты до $now кд/м² в этой сцене, из $most возможных",
            )
        }
        kind == "SDR" -> L("SDR, as it is", "SDR, как есть")
        unsupported -> L("$kind: brought down to SDR, the television takes no HDR", "$kind: сведён к SDR, телевизор не принимает HDR")
        state.brighterThanScreen() ->
            L(
                "$kind, handed to the television as it is; it is brighter than the screen gets, and the television brings the highlights down",
                "$kind отдан телевизору как есть; он ярче экрана, света приглушает сам телевизор",
            )
        else -> L("$kind, handed to the television as it is", "$kind, отдан телевизору как есть")
    }
}

private fun soundPath(sound: PlayerState.Sound): String {
    val what = "${Words.soundKind(sound.codec, sound.profile)} ${Words.layout(sound.layout, sound.channels)}"
    val where = sound.device
    return when {
        sound.passedOn != null -> L("$what: handed to $where undecoded", "$what: отдан без декодирования ($where)")
        sound.channels > sound.deviceChannels ->
            L("$what: folded down to ${sound.deviceChannels} channels for $where", "$what: сведён в ${sound.deviceChannels} канала ($where)")
        else -> L("$what: decoded and played as it is", "$what: декодирован и играет как есть")
    }
}

/** One of the two things the panel reports on: a light in the signal's colour, its name, and what becomes of it. */
@Composable
private fun Path(name: String, text: String, treatment: Treatment?) {
    Row {
        Box(Modifier.padding(top = 7.dp).size(9.dp).background(Ink.of(treatment), CircleShape))
        Spacer(Modifier.width(12.dp))
        Column {
            Line(name, Type.body.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.Medium))
            BasicText(text, style = Type.body.copy(color = Ink.quiet))
        }
    }
}

@Composable
private fun Ranges(video: PlayerState.Video, display: PlayerState.Display) {
    val top = video.peak()
    val floor = video.masteringMin ?: 0.005
    val limit = display.peak.takeIf { display.peakKnown && it > 0 }
    Column {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Line(L("Video", "Видео"), Type.small, Modifier.width(74.dp))
            Canvas(Modifier.weight(1f).height(12.dp)) {
                rail()
                val shown = if (limit != null) minOf(top, limit) else top
                bar(floor, shown, Ink.brass)
                if (limit != null && top > limit * 1.05) bar(limit, top, Ink.violet)
            }
        }
        Spacer(Modifier.height(8.dp))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Line(L("Television", "Телевизор"), Type.small, Modifier.width(74.dp))
            Canvas(Modifier.weight(1f).height(12.dp)) {
                rail()
                if (limit != null) {
                    bar(display.min ?: 0.05, limit, Ink.porcelain.copy(alpha = 0.42f))
                } else {
                    // Not known: an outline of the usual range, not a claim.
                    val x0 = along(0.05) * size.width
                    val x1 = along(if (display.hdr == "unsupported") 200.0 else 1000.0) * size.width
                    drawRoundRect(
                        Ink.porcelain.copy(alpha = 0.42f),
                        Offset(x0, 1f),
                        Size(x1 - x0, size.height - 2f),
                        CornerRadius(size.height / 2),
                        style = Stroke(1.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(6f, 6f))),
                    )
                }
            }
        }
        Spacer(Modifier.height(6.dp))
        Line(
            when {
                limit == null -> L("The television does not say how bright it gets", "Телевизор не сообщает свою яркость")
                else -> L(
                    "Video up to ${top.roundToInt()} cd/m², television up to ${limit.roundToInt()}",
                    "Видео до ${top.roundToInt()} кд/м², телевизор до ${limit.roundToInt()}",
                )
            },
            Type.small,
            Modifier.padding(start = 74.dp),
            color = Ink.quiet,
        )
    }
}

private fun DrawScope.rail() {
    drawRoundRect(Ink.porcelain.copy(alpha = 0.1f), cornerRadius = CornerRadius(size.height / 2))
}

private fun DrawScope.bar(from: Double, to: Double, color: Color) {
    val x0 = along(from) * size.width
    val x1 = along(to) * size.width
    if (x1 <= x0) return
    drawRoundRect(color, Offset(x0, 0f), Size(x1 - x0, size.height), CornerRadius(size.height / 2))
}

// ---- Settings --------------------------------------------------------------------------------

/**
 * A setting: its name and what it is set to. The middle key changes it to the next thing it
 * can be; for one that is a number, left and right step it ([step]).
 */
@Composable
fun SettingRow(
    name: String,
    value: String,
    modifier: Modifier = Modifier,
    note: String? = null,
    step: ((Int) -> Unit)? = null,
    press: () -> Unit,
) {
    ListRow(
        title = name,
        note = note,
        // One that left and right step says so by the marks either side of what it is set to.
        mark = if (step == null) value else "‹  $value  ›",
        onPress = press,
        modifier = if (step == null) modifier else modifier.onKeyEvent { event ->
            if (event.type != KeyEventType.KeyDown) return@onKeyEvent false
            when (event.key) {
                Key.DirectionLeft -> step(-1)
                Key.DirectionRight -> step(1)
                else -> return@onKeyEvent false
            }
            true
        },
    )
}

@Composable
fun ColumnScope.SettingsSheet(model: Model) {
    val settings = model.state.settings
    val on = L("on", "вкл")
    val off = L("off", "выкл")
    fun said(value: Boolean) = if (value) on else off
    fun flip(key: String, value: Boolean) = model.send("set $key ${if (value) 0 else 1}")
    fun number(value: Double) = "%.2f".format(Locale.ROOT, value)

    Line(L("Settings", "Настройки"), Type.title, Modifier.padding(horizontal = 14.dp))
    Spacer(Modifier.height(14.dp))
    val first = remember { FocusRequester() }
    val picture = remember { FocusRequester() }
    val state = model.state
    LazyColumn(verticalArrangement = Arrangement.spacedBy(2.dp), contentPadding = PaddingValues(bottom = 8.dp)) {
        // Two that hold for this evening and not for good, each with a panel of its own.
        item {
            ListRow(
                L("Sleep timer", "Таймер сна"),
                { model.sheet = Sheet.Sleep },
                Modifier.focusRequester(first),
                mark = state.sleep?.let(::sleepNote) ?: off,
                opens = true,
            )
        }
        item {
            val changed = state.picture != PlayerState.Picture()
            ListRow(
                L("Picture", "Картинка"),
                { model.sheet = Sheet.Picture },
                Modifier.focusRequester(picture),
                mark = if (changed) L("changed", "изменена") else L("as made", "как снято"),
                opens = true,
            )
        }
        item {
            SettingRow(
                L("Dolby sound undecoded", "Звук Dolby без декодирования"),
                said(settings.soundPassOn),
                note = L("The television decodes it: keeps Atmos", "Декодирует телевизор: сохраняет Atmos"),
            ) { flip("soundPassOn", settings.soundPassOn) }
        }
        item {
            SettingRow(
                L("Night sound", "Ночной звук"),
                said(settings.nightMode),
                note = L("Quiet speech up, loud passages down", "Тихая речь громче, громкие места тише"),
            ) { flip("nightMode", settings.nightMode) }
        }
        item {
            SettingRow(
                L("Clear speech", "Чёткая речь"),
                said(settings.clearSpeech),
                note = L("Voices louder when 5.1 plays in two channels", "Голоса громче, когда 5.1 играет в двух каналах"),
            ) { flip("clearSpeech", settings.clearSpeech) }
        }
        item {
            SettingRow(L("Even loudness between films", "Ровная громкость фильмов"), said(settings.levelLoudness)) {
                flip("levelLoudness", settings.levelLoudness)
            }
        }
        item {
            val delay = settings.audioDelay.roundToInt()
            SettingRow(
                L("Picture later than sound by", "Картинка позже звука на"),
                L("$delay ms", "$delay мс"),
                step = { model.send("set audioDelay ${(delay + it * 10).coerceIn(-200, 500)}") },
            ) { model.send("set audioDelay 0") }
        }
        item {
            val size = (settings.subtitleScale * 100).roundToInt()
            SettingRow(
                L("Subtitle size", "Размер субтитров"),
                "$size %",
                step = { model.send("set subtitleScale ${number(((size + it * 10).coerceIn(50, 200)) / 100.0)}") },
            ) { model.send("set subtitleScale 1") }
        }
        item {
            val yellow = settings.subtitleColor == "yellow"
            SettingRow(L("Subtitle colour", "Цвет субтитров"), if (yellow) L("yellow", "жёлтые") else L("white", "белые")) {
                model.send("set subtitleColor ${if (yellow) "white" else "yellow"}")
            }
        }
        item {
            val boxed = settings.subtitleBackground == "box"
            SettingRow(L("Behind subtitles", "Под субтитрами"), if (boxed) L("a dark box", "тёмная плашка") else L("an outline", "обводка")) {
                model.send("set subtitleBackground ${if (boxed) "outline" else "box"}")
            }
        }
        item {
            val height = settings.subtitleHeight.roundToInt()
            SettingRow(
                L("Subtitles higher by", "Субтитры выше на"),
                "$height %",
                step = { model.send("set subtitleHeight ${(height + it * 2).coerceIn(0, 25)}") },
            ) { model.send("set subtitleHeight 0") }
        }
        item {
            SettingRow(L("Next episode by itself", "Следующая серия сама"), said(settings.autoNext)) {
                flip("autoNext", settings.autoNext)
            }
        }
        item {
            val next = when (settings.skipSegments) {
                "button" -> "auto"
                "auto" -> "off"
                else -> "button"
            }
            SettingRow(
                L("Openings and credits", "Заставки и титры"),
                when (settings.skipSegments) {
                    "auto" -> L("skipped", "пропускаются")
                    "off" -> L("played", "играют")
                    else -> L("a button", "кнопка")
                },
            ) { model.send("set skipSegments $next") }
        }
    }
    // Back out of the picture's panel is back on the line that led to it.
    LaunchedEffect(Unit) { runCatching { (if (model.leftSheet == Sheet.Picture) picture else first).requestFocus() } }
}
