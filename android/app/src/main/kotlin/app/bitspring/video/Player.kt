package app.bitspring.video

import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.bitspring.video.Type.counting
import kotlinx.coroutines.delay

/** How long the transport bar stays up after the remote was last used, while a film plays. */
private const val BAR_STAYS_MS = 4500L
/** How long the last picture of a film stands before the player goes back to where films are chosen. */
private const val ENDED_STAYS_MS = 2500L
/** How long something said over a film stays. */
private const val NOTICE_STAYS_MS = 9000L
/** Two askings to go back closer together than this are one press of the key. */
private const val BACK_ONCE_MS = 120L

/**
 * Over the film. Nothing, most of the time: the picture is the point. A key on the remote
 * brings up the name, the line of time and a row of words to press; a panel opens at the
 * right for whatever is chosen from a list. The line of time is also the signal's light:
 * brass while the picture reaches the screen as it was made, violet while it is changed to fit.
 */
@Composable
fun Player(model: Model) {
    val state = model.state
    val root = remember { FocusRequester() }
    val seek = remember { FocusRequester() }
    val skip = remember { FocusRequester() }
    val aside = remember { FocusRequester() }
    val pills = remember { Sheet.entries.associateWith { FocusRequester() } }
    // The panel that was open last, to put the remote back on the word that opened it.
    var cameFrom by remember { mutableStateOf(Sheet.None) }
    // Whether the remote is on something of the bar's, the skip button or a note's word.
    var onSomething by remember { mutableStateOf(false) }
    var backAt by remember { mutableStateOf(0L) }

    fun show() {
        model.controls = true
        model.touchedAt = SystemClock.uptimeMillis()
    }

    // Back: out of the panel that is open (into the one it was opened from, when there is
    // one), else the bar away, else out of the film. One press is one step: a press reaches
    // here as a key, as the system's word that back was asked for, or (on Android 16) as
    // both at once, and the second of a pair is the same press.
    fun back() {
        val now = SystemClock.uptimeMillis()
        if (now - backAt < BACK_ONCE_MS) return
        backAt = now
        val open = model.sheet
        when {
            open.opener != open -> {
                model.leftSheet = open
                model.sheet = open.opener
            }
            open != Sheet.None -> model.sheet = Sheet.None
            model.controls -> model.controls = false
            else -> model.leave()
        }
    }
    BackHandler { back() }
    // The film is over and nothing follows it (the next of a series starts by itself before
    // this is reached): a last picture standing on the screen with nothing to say what to
    // do is a dead end, so the person is taken back to where they chose the film. A moment
    // is left first, for the last picture to be seen as the last.
    LaunchedEffect(state.ended) {
        if (state.ended) {
            delay(ENDED_STAYS_MS)
            if (model.state.ended && model.sheet == Sheet.None) model.leave()
        }
    }
    // Subtitles keep clear of the bar while it is up: the core is told.
    LaunchedEffect(model.controls) { model.send("controls " + if (model.controls) "1" else "0") }
    LaunchedEffect(model.touchedAt, model.controls, state.paused, model.sheet) {
        if (model.controls && !state.paused && model.sheet == Sheet.None) {
            delay(BAR_STAYS_MS)
            model.controls = false
        }
    }
    // What the film has to say for itself for a few seconds: that it was picked up where it
    // was left, or that its opening was skipped; each with a way to undo it.
    val note = asideOf(state)
    LaunchedEffect(model.controls, model.sheet) {
        runCatching {
            when {
                model.sheet != Sheet.None -> cameFrom = model.sheet.opener
                !model.controls -> (if (state.skip != null) skip else root).requestFocus()
                cameFrom != Sheet.None -> {
                    pills.getValue(cameFrom).requestFocus()
                    cameFrom = Sheet.None
                }
                else -> seek.requestFocus()
            }
        }
    }
    // The skip button and a note come and go by themselves. With the bar down the button
    // takes the remote as it appears. With the bar up the remote stays where the person put
    // it, and is only given a place again when what it stood on has gone.
    LaunchedEffect(state.skip != null, note != null) {
        withFrameNanos { }
        runCatching {
            when {
                model.sheet != Sheet.None -> {}
                !model.controls -> (if (state.skip != null) skip else root).requestFocus()
                !onSomething -> seek.requestFocus()
            }
        }
    }

    Box(
        Modifier
            .fillMaxSize()
            .onPreviewKeyEvent { event ->
                if (event.type == KeyEventType.KeyDown) model.touchedAt = SystemClock.uptimeMillis()
                // The back key is taken here, before the lists inside a panel see it: left to
                // them, the first press only takes the remote off its line (a list gives the
                // key that meaning), the panel stays, and nothing answers until a second press.
                if (event.key == Key.Back) {
                    if (event.type == KeyEventType.KeyUp) back()
                    return@onPreviewKeyEvent true
                }
                mediaKey(model, event)
            }
            .onFocusChanged { onSomething = it.hasFocus && !it.isFocused }
            .focusRequester(root)
            .focusable()
            // With the bar down the remote works the film itself.
            .onKeyEvent { event ->
                if (model.controls || event.type != KeyEventType.KeyDown) return@onKeyEvent false
                when (event.key) {
                    Key.DirectionCenter, Key.Enter, Key.NumPadEnter, Key.Spacebar -> model.send("toggle-pause")
                    Key.DirectionLeft -> model.send("seek-by -10")
                    Key.DirectionRight -> model.send("seek-by 10")
                    // Up is the way onto the note's own word while there is a note; the
                    // middle key is left to pausing, which is what it is reached for.
                    Key.DirectionUp -> if (note != null && state.skip == null) {
                        runCatching { aside.requestFocus() }
                        return@onKeyEvent true
                    }
                    Key.DirectionDown -> {}
                    else -> return@onKeyEvent false
                }
                show()
                true
            },
    ) {
        if (model.controls && model.sheet == Sheet.None) {
            Heading(state)
            Transport(model, seek, pills)
        }
        state.skip?.let { part ->
            if (model.sheet == Sheet.None) {
                PillButton(
                    label = when {
                        part.action == "next" -> L("Next episode", "Следующая серия")
                        part.kind == "opening" -> L("Skip opening", "Пропустить заставку")
                        else -> L("Skip credits", "Пропустить титры")
                    },
                    onPress = { model.send("skip-segment") },
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(end = 48.dp, bottom = if (model.controls) 172.dp else 48.dp)
                        .focusRequester(skip),
                )
            }
        }
        if (note != null && model.sheet == Sheet.None) {
            Row(
                Modifier
                    .align(Alignment.BottomStart)
                    .padding(start = 48.dp, bottom = if (model.controls) 172.dp else 48.dp)
                    // On glass: the picture under it may be as light as its words.
                    .glass(Pill)
                    .padding(start = 18.dp, end = 5.dp, top = 5.dp, bottom = 5.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Line(note.says, Type.body, color = Ink.quiet)
                Spacer(Modifier.width(14.dp))
                // The mark says which key leads here: nothing else on the screen is above it.
                PillButton(note.offers, { model.send(note.command) }, Modifier.focusRequester(aside), value = "▲")
            }
        }
        if (model.sheet != Sheet.None) Panel(model)
        // Why a film another application handed over is not the one playing: said over the
        // film that is, for a while, since where films are chosen is not on the screen.
        model.notice?.let { notice ->
            LaunchedEffect(notice) {
                delay(NOTICE_STAYS_MS)
                model.say(null)
            }
            if (model.sheet == Sheet.None) {
                BasicText(
                    notice,
                    Modifier
                        .align(Alignment.TopCenter)
                        .padding(top = if (model.controls) 150.dp else 40.dp)
                        .fillMaxWidth(0.7f)
                        .glass(PanelShape)
                        .padding(horizontal = 24.dp, vertical = 16.dp),
                    style = Type.body.copy(color = Ink.alarm),
                )
            }
        }
        if (state.waiting && !model.controls) {
            Line(
                L("Waiting for the file", "Жду данные"),
                Type.body,
                Modifier.align(Alignment.TopStart).padding(48.dp),
                color = Ink.quiet,
            )
        }
    }
}

/** A note over the picture: what it [says], the word that undoes it and the [command] that word sends. */
private class Aside(val says: String, val offers: String, val command: String)

private fun asideOf(state: PlayerState): Aside? = when {
    state.skipped != null -> Aside(
        if (state.skipped == "opening") L("Opening skipped", "Заставка пропущена") else L("Credits skipped", "Титры пропущены"),
        L("Watch it", "Смотреть"),
        "skip-back",
    )
    state.resumedFrom != null -> Aside(
        L("Picked up from ${Words.clock(state.resumedFrom)}", "Продолжено с ${Words.clock(state.resumedFrom)}"),
        L("From the start", "С начала"),
        "seek-to 0",
    )
    else -> null
}

/** The keys a remote has for a player work whatever the remote is on. */
private fun mediaKey(model: Model, event: KeyEvent): Boolean {
    val command = when (event.key) {
        Key.MediaPlayPause, Key.MediaPlay, Key.MediaPause -> "toggle-pause"
        Key.MediaRewind -> "seek-by -30"
        Key.MediaFastForward -> "seek-by 30"
        Key.MediaNext -> "skip-next"
        Key.MediaPrevious -> "skip-previous"
        else -> return false
    }
    if (event.type == KeyEventType.KeyDown) {
        model.send(command)
        model.controls = true
    }
    return true
}

/** The film's name and the chapter playing, at the top left, on a shade that keeps them legible. */
@Composable
private fun BoxScope.Heading(state: PlayerState) {
    Column(
        Modifier
            .align(Alignment.TopStart)
            .fillMaxWidth()
            .background(Brush.verticalGradient(listOf(Ink.slate.copy(alpha = 0.86f), Color.Transparent)))
            .padding(start = 48.dp, end = 48.dp, top = 36.dp, bottom = 72.dp),
    ) {
        Line(Words.title(state.file.orEmpty()), Type.title)
        val chapter = state.chapter?.let { state.chapters.getOrNull(it) }
        val under = when {
            state.paused -> L("Paused", "Пауза")
            chapter != null -> chapterName(state, state.chapter)
            else -> null
        }
        if (under != null) Line(under, Type.body, color = Ink.quiet)
        state.sleep?.let { Line(sleepNote(it), Type.body, color = Ink.quiet) }
    }
}

private fun chapterName(state: PlayerState, index: Int): String {
    val title = state.chapters[index].title.trim()
    return title.ifEmpty { L("Chapter ${index + 1}", "Глава ${index + 1}") }
}

@Composable
private fun BoxScope.Transport(model: Model, seek: FocusRequester, pills: Map<Sheet, FocusRequester>) {
    val state = model.state
    Column(
        Modifier
            .align(Alignment.BottomStart)
            .fillMaxWidth()
            .background(Brush.verticalGradient(listOf(Color.Transparent, Ink.slate.copy(alpha = 0.94f))))
            .padding(start = 48.dp, end = 48.dp, top = 96.dp, bottom = 36.dp),
    ) {
        // Down from the line of time is the first of the words under it, wherever along the
        // line the film has got to; up from any of them is the line again.
        val firstWord = when {
            state.sound != null -> Sheet.Sound
            state.subtitleTracks.isNotEmpty() -> Sheet.Subtitles
            state.chapters.size > 1 -> Sheet.Chapters
            else -> Sheet.Speed
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Line(Words.clock(state.position), Type.figures)
            Spacer(Modifier.width(22.dp))
            SeekLine(
                state,
                model,
                Modifier.weight(1f).focusRequester(seek).focusProperties { down = pills.getValue(firstWord) },
            )
            Spacer(Modifier.width(22.dp))
            Line(Words.clock(state.duration), Type.row.counting(), color = Ink.quiet)
        }
        Spacer(Modifier.height(14.dp))
        // The words under the line of time, each with what is chosen now beside it where
        // there is room for that: in a language of long words, or with a list and chapters
        // both, there is not, and a word pushed off the screen's edge could not be read.
        val words = buildList {
            state.sound?.let { sound ->
                val track = state.audioTracks.firstOrNull { it.id == state.audioTrack }
                val language = track?.language?.takeIf { it.isNotEmpty() }?.let(Words::language)
                add(Word(Sheet.Sound, L("Sound", "Звук"), listOfNotNull(language, Words.layout(sound.layout, sound.channels)).joinToString(" ")))
            }
            if (state.subtitleTracks.isNotEmpty()) {
                val track = state.subtitleTracks.firstOrNull { it.id == state.subtitleTrack }
                val chosen = when {
                    track == null -> L("off", "выкл")
                    track.language.isNotEmpty() -> Words.language(track.language)
                    else -> L("on", "вкл")
                }
                add(Word(Sheet.Subtitles, L("Subtitles", "Субтитры"), chosen))
            }
            if (state.chapters.size > 1) add(Word(Sheet.Chapters, L("Chapters", "Главы")))
            add(Word(Sheet.Speed, L("Speed", "Скорость"), Words.speed(state.speed)))
            if (state.queue.size > 1) {
                add(Word(Sheet.Queue, L("List", "Список"), state.queueAt?.let { "${it + 1} / ${state.queue.size}" }))
            }
            add(Word(Sheet.Signal, L("Signal", "Сигнал"), dot = Ink.of(state.pictureTreatment())))
            add(Word(Sheet.Settings, L("Settings", "Настройки")))
        }
        BoxWithConstraints(Modifier.fillMaxWidth()) {
            val measurer = rememberTextMeasurer()
            val density = LocalDensity.current
            val roomy = remember(words.map { it.label to it.value }, maxWidth, density) {
                with(density) {
                    fun wide(text: String, style: androidx.compose.ui.text.TextStyle) = measurer.measure(text, style, maxLines = 1).size.width.toDp()
                    val all = words.fold(0.dp) { sum, word ->
                        sum + PILL_PADDING * 2 + wide(word.label, PillLabel) +
                            (if (word.dot != null) PILL_DOT + PILL_DOT_GAP else 0.dp) +
                            (if (word.value.isNullOrEmpty()) 0.dp else PILL_VALUE_GAP + wide(word.value, Type.body))
                    } + PILL_GAP * (words.size - 1)
                    all <= maxWidth
                }
            }
            // Should the words alone still be too many, the row moves under the remote.
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(PILL_GAP)) {
                for (word in words) {
                    PillButton(
                        word.label,
                        {
                            model.leftSheet = Sheet.None
                            model.sheet = word.sheet
                        },
                        Modifier.focusRequester(pills.getValue(word.sheet)).focusProperties { up = seek },
                        word.value.takeIf { roomy },
                        word.dot,
                    )
                }
            }
        }
    }
}

/** One of the words under the line of time: the panel it opens, and what is chosen there now. */
private class Word(val sheet: Sheet, val label: String, val value: String? = null, val dot: Color? = null)

private val PILL_PADDING = 16.dp
private val PILL_GAP = 8.dp
private val PILL_DOT = 9.dp
private val PILL_DOT_GAP = 9.dp
private val PILL_VALUE_GAP = 8.dp
private val PillLabel = Type.body.copy(fontWeight = FontWeight.Medium)

/**
 * The line of time. Filled as far as the film has got, in the signal's colour; cut where
 * each chapter begins. With the remote on it, left and right move through the film (faster
 * the longer the key is held) and the middle key pauses.
 */
@Composable
private fun SeekLine(state: PlayerState, model: Model, modifier: Modifier) {
    var on by remember { mutableStateOf(false) }
    val light = Ink.of(state.pictureTreatment())
    Canvas(
        modifier
            .height(40.dp)
            .onFocusChanged { on = it.isFocused }
            .onKeyEvent { event ->
                if (event.type != KeyEventType.KeyDown) return@onKeyEvent false
                val held = event.nativeKeyEvent.repeatCount
                val step = if (held < 6) 10 else if (held < 20) 30 else 60
                when (event.key) {
                    Key.DirectionLeft -> model.send("seek-by -$step")
                    Key.DirectionRight -> model.send("seek-by $step")
                    Key.DirectionCenter, Key.Enter, Key.NumPadEnter, Key.Spacebar -> model.send("toggle-pause")
                    else -> return@onKeyEvent false
                }
                true
            }
            .focusable(),
    ) {
        val y = size.height / 2
        val thick = (if (on) 6.dp else 4.dp).toPx()
        val part = if (state.duration > 0) (state.position / state.duration).toFloat().coerceIn(0f, 1f) else 0f
        drawLine(Ink.porcelain.copy(alpha = 0.24f), Offset(0f, y), Offset(size.width, y), thick, StrokeCap.Round)
        if (part > 0f) drawLine(light, Offset(0f, y), Offset(size.width * part, y), thick, StrokeCap.Round)
        if (state.duration > 0) {
            for (chapter in state.chapters) {
                if (chapter.start <= 0.5) continue
                val x = (chapter.start / state.duration).toFloat() * size.width
                drawLine(Ink.slate, Offset(x, y - thick), Offset(x, y + thick), 3.dp.toPx())
            }
        }
        if (on) drawCircle(Ink.porcelain, 10.dp.toPx(), Offset(size.width * part, y))
    }
}

/** A word to press, perhaps with what is chosen now beside it, or the signal's light before it. */
@Composable
fun PillButton(
    label: String,
    onPress: () -> Unit,
    modifier: Modifier = Modifier,
    value: String? = null,
    dot: Color? = null,
) {
    Pressable(
        onPress,
        modifier.border(1.dp, Ink.porcelain.copy(alpha = 0.16f), Pill),
        shape = Pill,
        resting = Ink.slate.copy(alpha = 0.72f),
    ) { on ->
        Row(Modifier.padding(horizontal = PILL_PADDING, vertical = 9.dp), verticalAlignment = Alignment.CenterVertically) {
            if (dot != null) {
                Box(Modifier.size(PILL_DOT).background(dot, CircleShape))
                Spacer(Modifier.width(PILL_DOT_GAP))
            }
            Line(label, PillLabel, color = if (on) Ink.slate else Ink.porcelain)
            if (!value.isNullOrEmpty()) {
                Spacer(Modifier.width(PILL_VALUE_GAP))
                Line(value, Type.body, color = if (on) Ink.slate.copy(alpha = 0.7f) else Ink.quiet)
            }
        }
    }
}

/** The panel at the right: one list, or the signal, at a time. */
@Composable
private fun BoxScope.Panel(model: Model) {
    Column(
        Modifier
            .align(Alignment.CenterEnd)
            .padding(36.dp)
            .width(440.dp)
            .fillMaxHeight()
            .glass(PanelShape)
            .padding(horizontal = 16.dp, vertical = 22.dp),
    ) {
        when (model.sheet) {
            Sheet.Sound -> SoundSheet(model)
            Sheet.Subtitles -> SubtitleSheet(model)
            Sheet.SecondSubtitles -> SecondSubtitleSheet(model)
            Sheet.Chapters -> ChapterSheet(model)
            Sheet.Speed -> SpeedSheet(model)
            Sheet.Queue -> QueueSheet(model)
            Sheet.Signal -> SignalSheet(model)
            Sheet.Settings -> SettingsSheet(model)
            Sheet.Sleep -> SleepSheet(model)
            Sheet.Picture -> PictureSheet(model)
            Sheet.None -> {}
        }
    }
}
