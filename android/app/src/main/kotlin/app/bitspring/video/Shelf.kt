package app.bitspring.video

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.itemsIndexed
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** How a folder's films are laid out: the person's choice, kept between runs. */
enum class Shown { Tiles, List, Frame }

/**
 * One thing that can be chosen where films are: a film, or a folder of them. [source] is
 * where its frame comes from, taken at [at] seconds (null: where one is usually taken);
 * [progress] is how much of a film was watched; [note] stands in for what the film is
 * ("12 min left").
 */
data class Item(
    val key: String,
    /** What tells it from its neighbours: in a series' folder, the episode's own part of the name. */
    val title: String,
    /** Its name whole, where there is room to say it. */
    val whole: String = title,
    val folder: Boolean,
    val source: Looks.Source?,
    val at: Double? = null,
    val progress: Float? = null,
    val note: String? = null,
    val press: () -> Unit,
)

private val FrameShape = RoundedCornerShape(9.dp)

// Up from a folder's first line is the choice of layout, and down from that the first line
// again: said outright, since the two are not always one above the other on the screen.
private val Switch = FocusRequester()
private val Top = FocusRequester()

/**
 * A frame of a film, as wide as it is given room for. Until the frame is there, and for a
 * film none could be taken from, a dark plate of the same shape: nothing moves when it
 * arrives. A folder is a stack of them, the first film's on top.
 */
@Composable
fun Frame(look: Looks.Look?, modifier: Modifier = Modifier, stack: Boolean = false, progress: Float? = null) {
    Box(modifier.fillMaxWidth().aspectRatio(16f / 9f)) {
        if (stack) {
            // The films under the first, by their top edges only.
            Canvas(Modifier.fillMaxSize()) {
                val step = 5.dp.toPx()
                val round = CornerRadius(7.dp.toPx())
                for (under in 2 downTo 1) {
                    val inset = under * step * 1.6f
                    drawRoundRect(
                        Ink.porcelain.copy(alpha = if (under == 2) 0.10f else 0.18f),
                        Offset(inset, (2 - under) * step),
                        Size(size.width - 2 * inset, size.height - (2 - under) * step),
                        round,
                    )
                }
            }
        }
        Box(
            Modifier
                .fillMaxSize()
                .padding(top = if (stack) 10.dp else 0.dp)
                .clip(FrameShape)
                .background(Ink.slate),
        ) {
            look?.picture?.let { picture ->
                Image(picture, contentDescription = null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            }
            if (progress != null) {
                Canvas(Modifier.align(Alignment.BottomStart).fillMaxWidth().height(4.dp)) {
                    drawRect(Color.Black.copy(alpha = 0.55f))
                    drawRect(Ink.porcelain, size = Size(size.width * progress.coerceIn(0f, 1f), size.height))
                }
            }
        }
    }
}

/**
 * What a film is, in a line: how large its picture, its range of light in the colour of
 * what this television will do with it (brass: shown as made; violet: changed to fit), and
 * how long. On the thing the remote is on ([on]) everything is slate: there porcelain rules.
 */
@Composable
fun Facts(model: Model, look: Looks.Look?, on: Boolean, modifier: Modifier = Modifier, note: String? = null) {
    val dim = if (on) Ink.slate.copy(alpha = 0.72f) else Ink.quiet
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        if (note != null) {
            Line(note, Type.small, color = dim)
            return@Row
        }
        if (look == null) {
            // The line keeps its height while the film is being looked at.
            Line(" ", Type.small)
            return@Row
        }
        val size = Words.size(look.width, look.height)
        val range = Words.range(look.range)
        val length = Words.length(look.duration)
        if (size.isNotEmpty()) Line(size, Type.small, color = dim)
        if (range.isNotEmpty()) {
            Line(range, Type.small.copy(fontWeight = FontWeight.Medium), color = if (on) Ink.slate else Ink.of(model.treatment(look.range)))
        }
        if (length.isNotEmpty()) Line(length, with(Type) { Type.small.counting() }, color = dim)
        if (size.isEmpty() && range.isEmpty() && length.isEmpty()) Line(" ", Type.small)
    }
}

/**
 * A film as a tile: its frame, and under it its name and what it is ([facts]: left out where
 * that is said elsewhere on the screen). While the remote is on it the tile is porcelain all
 * through, the frame set in it as a slide is in its mount.
 */
@Composable
fun Tile(model: Model, item: Item, modifier: Modifier = Modifier, lines: Int = 2, facts: Boolean = true) {
    val look = rememberLook(model.looks, item.source, item.at)
    Pressable(item.press, modifier, shape = RoundedCornerShape(14.dp), align = Alignment.TopStart) { on ->
        Column(Modifier.padding(6.dp)) {
            Frame(look, stack = item.folder, progress = item.progress)
            Column(Modifier.padding(start = 5.dp, end = 5.dp, top = 7.dp, bottom = 3.dp)) {
                BasicText(
                    item.title,
                    style = Type.body.copy(fontWeight = FontWeight.Medium, color = if (on) Ink.slate else Ink.porcelain),
                    maxLines = lines,
                    overflow = TextOverflow.Ellipsis,
                )
                if (facts) {
                    Spacer(Modifier.height(2.dp))
                    Facts(
                        model, look, on,
                        note = item.note ?: if (item.folder) L("Folder", "Папка") else null,
                    )
                }
            }
        }
    }
}

/** A film as a line of a list: a small frame, its name, and at the right what it is. */
@Composable
private fun FilmRow(model: Model, item: Item, modifier: Modifier = Modifier) {
    val look = rememberLook(model.looks, item.source, item.at)
    Pressable(item.press, modifier.fillMaxWidth()) { on ->
        Row(Modifier.padding(horizontal = 8.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Frame(look, Modifier.width(92.dp), stack = item.folder, progress = item.progress)
            Spacer(Modifier.width(16.dp))
            Line(item.title, Type.row, Modifier.weight(1f), color = if (on) Ink.slate else Ink.porcelain)
            Spacer(Modifier.width(16.dp))
            if (item.folder) Chevron(if (on) Ink.slate.copy(alpha = 0.7f) else Ink.quiet) else Facts(model, look, on, note = item.note)
            Spacer(Modifier.width(8.dp))
        }
    }
}

/** A film as a name only, for the list beside the large frame. */
@Composable
private fun NameRow(item: Item, modifier: Modifier = Modifier) {
    Pressable(item.press, modifier.fillMaxWidth()) { on ->
        Row(Modifier.padding(horizontal = 14.dp, vertical = 9.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Line(item.title, Type.row, color = if (on) Ink.slate else Ink.porcelain)
                item.progress?.let {
                    Spacer(Modifier.height(6.dp))
                    Watched(it.coerceIn(0f, 1f), if (on) Ink.slate else Ink.porcelain)
                }
            }
            if (item.folder) {
                Spacer(Modifier.width(12.dp))
                Chevron(if (on) Ink.slate.copy(alpha = 0.7f) else Ink.quiet)
            }
        }
    }
}

/** The mark of something that leads further in. */
@Composable
fun Chevron(ink: Color) {
    Canvas(Modifier.width(9.dp).height(16.dp)) {
        val stroke = 2.dp.toPx()
        drawLine(ink, Offset(1f, 1f), Offset(size.width - 1f, size.height / 2), stroke, StrokeCap.Round)
        drawLine(ink, Offset(size.width - 1f, size.height / 2), Offset(1f, size.height - 1f), stroke, StrokeCap.Round)
    }
}

/** How much of a film has been watched: a line, filled that far. */
@Composable
fun Watched(part: Float, ink: Color) {
    Canvas(Modifier.fillMaxWidth().height(3.dp)) {
        val y = size.height / 2
        drawLine(ink.copy(alpha = 0.22f), Offset(0f, y), Offset(size.width, y), size.height, StrokeCap.Round)
        if (part > 0f) drawLine(ink, Offset(0f, y), Offset(size.width * part, y), size.height, StrokeCap.Round)
    }
}

/** The three ways a folder can be laid out, to choose among: at the top right of a folder. */
@Composable
fun ShownSwitch(model: Model, modifier: Modifier = Modifier) {
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        for ((shown, name) in listOf(
            Shown.Tiles to L("Tiles", "Плитки"),
            Shown.List to L("List", "Список"),
            Shown.Frame to L("With a frame", "С кадром"),
        )) {
            val chosen = model.shown == shown
            Pressable(
                { model.show(shown) },
                (if (chosen) Modifier.focusRequester(Switch) else Modifier)
                    .focusProperties { if (model.shelfShown) down = Top },
                shape = Pill,
                resting = if (chosen) Ink.porcelain.copy(alpha = 0.16f) else Color.Transparent,
                align = Alignment.Center,
            ) { on ->
                Line(
                    name,
                    Type.body.copy(fontWeight = if (chosen) FontWeight.Medium else FontWeight.Normal),
                    Modifier.padding(horizontal = 16.dp, vertical = 7.dp),
                    color = if (on) Ink.slate else if (chosen) Ink.porcelain else Ink.quiet,
                )
            }
        }
    }
}

/**
 * A folder's films and folders, laid out the way the person chose. The remote starts on the
 * item known by [start] (the folder just come out of), or on the first.
 */
@Composable
fun Shelf(model: Model, items: List<Item>, start: String?, modifier: Modifier = Modifier) {
    val from = items.indexOfFirst { it.key == start }.coerceAtLeast(0)
    val here = remember(items) { FocusRequester() }
    // Only when what is listed changes: a change of layout leaves the remote on the switch.
    LaunchedEffect(items) { runCatching { here.requestFocus() } }
    val across = if (model.shown == Shown.Tiles) 4 else 1
    fun place(index: Int): Modifier = Modifier
        .then(if (index == from) Modifier.focusRequester(here) else Modifier)
        .then(if (index == 0) Modifier.focusRequester(Top) else Modifier)
        .then(if (index < across) Modifier.focusProperties { up = Switch } else Modifier)
    DisposableEffect(Unit) {
        model.shelfShown = true
        onDispose { model.shelfShown = false }
    }

    when (model.shown) {
        Shown.Tiles -> LazyVerticalGrid(
            GridCells.Fixed(4),
            modifier,
            state = rememberLazyGridState(initialFirstVisibleItemIndex = (from / 4 * 4 - 4).coerceAtLeast(0)),
            contentPadding = PaddingValues(bottom = 24.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            itemsIndexed(items, key = { _, item -> item.key }) { index, item -> Tile(model, item, place(index)) }
        }

        Shown.List -> LazyColumn(
            modifier,
            state = rememberLazyListState(initialFirstVisibleItemIndex = (from - 3).coerceAtLeast(0)),
            contentPadding = PaddingValues(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            itemsIndexed(items, key = { _, item -> item.key }) { index, item -> FilmRow(model, item, place(index)) }
        }

        Shown.Frame -> {
            var on by remember(items) { mutableStateOf(items.getOrNull(from)) }
            Row(modifier) {
                LazyColumn(
                    Modifier.weight(0.42f).fillMaxHeight(),
                    state = rememberLazyListState(initialFirstVisibleItemIndex = (from - 3).coerceAtLeast(0)),
                    contentPadding = PaddingValues(bottom = 24.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    itemsIndexed(items, key = { _, item -> item.key }) { index, item ->
                        NameRow(item, place(index).onFocusChanged { if (it.isFocused) on = item })
                    }
                }
                Spacer(Modifier.width(32.dp))
                Column(Modifier.weight(0.58f).fillMaxHeight()) {
                    on?.let { item -> Large(model, item) }
                }
            }
        }
    }
}

/** The film the remote is on, large: its frame, its name whole, and what it is. */
@Composable
private fun Large(model: Model, item: Item) {
    val look = rememberLook(model.looks, item.source, item.at)
    Frame(look, stack = item.folder, progress = item.progress)
    Spacer(Modifier.height(16.dp))
    BasicText(item.whole, style = Type.title, maxLines = 2, overflow = TextOverflow.Ellipsis)
    Spacer(Modifier.height(8.dp))
    if (item.folder) {
        Line(L("Folder", "Папка"), Type.body, color = Ink.quiet)
        return
    }
    if (look == null) return
    val size = Words.size(look.width, look.height)
    val range = Words.range(look.range)
    @Composable
    fun fact(name: String, value: String, ink: Color = Ink.porcelain) {
        if (value.isEmpty()) return
        Row(Modifier.padding(vertical = 2.dp)) {
            Line(name, Type.body, Modifier.width(150.dp), color = Ink.quiet)
            Line(value, Type.body.copy(fontWeight = FontWeight.Medium), color = ink)
        }
    }
    fact(L("Picture", "Картинка"), if (look.width > 0) "$size, ${look.width} × ${look.height}" else "")
    if (range.isNotEmpty()) {
        val treatment = model.treatment(look.range)
        fact(
            L("Light", "Свет"),
            range + when (treatment) {
                Treatment.AsMade -> L(": shown as made", ": как в фильме")
                Treatment.Changed -> L(": fitted to this television", ": под этот телевизор")
                null -> ""
            },
            Ink.of(treatment),
        )
    }
    fact(L("Length", "Длительность"), Words.length(look.duration))
    item.note?.let { fact(L("Watched", "Просмотр"), it) }
}
