package app.bitspring.video

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import java.io.File

/**
 * Where a film is chosen. Two lists side by side: on the left the films played lately, each
 * with how much of it is left; on the right the places films are kept and, inside them,
 * folders and files. Words only, set large: there are no posters to show, and a name read
 * from across the room is what finds a film.
 */
@Composable
fun Home(model: Model) {
    val state = model.state
    val storage = model.storage
    var allowed by remember { mutableStateOf(storage.allowed()) }
    var noSettings by remember { mutableStateOf(false) }
    // Leave is given on another screen: looked at again when the person comes back.
    LaunchedEffect(allowed) {
        while (!allowed) {
            delay(700)
            allowed = storage.allowed()
        }
    }
    // The folder shown on the right, and the place it is in; none: the places themselves.
    var place by remember { mutableStateOf<Storage.Place?>(null) }
    var folder by remember { mutableStateOf<File?>(null) }
    // The folder just come out of: the remote is put back on its line.
    var leftFolder by remember { mutableStateOf<File?>(null) }
    // Or a computer of the person's is being looked into: which one, the folders gone down
    // into on it, and the one just come out of.
    var computer by remember { mutableStateOf<Computers.Found?>(null) }
    var trail by remember { mutableStateOf(listOf<Computers.Entry>()) }
    var leftPath by remember { mutableStateOf<String?>(null) }
    val first = remember { FocusRequester() }

    fun goUp() {
        if (computer != null) {
            leftPath = trail.lastOrNull()?.path ?: computer?.id
            if (trail.isEmpty()) computer = null else trail = trail.dropLast(1)
            return
        }
        val up = folder?.parentFile
        leftFolder = folder
        if (folder == place?.root || up == null) {
            folder = null
            place = null
        } else {
            folder = up
        }
    }
    BackHandler(enabled = folder != null || computer != null) { goUp() }
    // The network is asked who serves films, again and again while this screen is up: a
    // computer switched on a minute ago should be there without anything being pressed.
    LaunchedEffect(Unit) {
        while (true) {
            model.found = withContext(Dispatchers.IO) { model.computers.search() }
            delay(4000)
        }
    }

    Box(Modifier.fillMaxSize().background(Ink.ground)) {
        Row(Modifier.fillMaxSize().padding(horizontal = 48.dp, vertical = 40.dp)) {
            Column(Modifier.weight(1.15f).fillMaxHeight()) {
                // Headings stand over the words of the rows, not over the rows' edges.
                Line(L("Continue", "Продолжить"), Type.title, Modifier.padding(horizontal = 14.dp))
                Spacer(Modifier.height(18.dp))
                if (state.recent.isEmpty()) {
                    BasicText(
                        L(
                            "Nothing has been played yet.\nChoose a film on the right.",
                            "Пока ничего не смотрели.\nВыберите фильм справа.",
                        ),
                        Modifier.padding(horizontal = 14.dp),
                        style = Type.body.copy(color = Ink.quiet),
                    )
                } else {
                    LazyColumn(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        itemsIndexed(state.recent) { index, film ->
                            val part = if (film.duration > 0) (film.position / film.duration).toFloat() else null
                            ListRow(
                                title = Words.title(film.name),
                                note = if (film.duration > 0) Words.left(film.duration - film.position) else null,
                                progress = part,
                                onPress = { model.play(film.path) },
                                modifier = if (index == 0) Modifier.focusRequester(first) else Modifier,
                            )
                        }
                    }
                }
            }
            Spacer(Modifier.width(48.dp))
            Column(Modifier.weight(1f).fillMaxHeight()) {
                val open = folder
                val looking = computer
                Line(
                    when {
                        looking != null -> trail.lastOrNull()?.name ?: looking.name
                        open == null -> L("Where to look", "Где искать")
                        open == place?.root -> place?.name.orEmpty()
                        else -> open.name
                    },
                    Type.title,
                    Modifier.padding(horizontal = 14.dp),
                )
                Spacer(Modifier.height(18.dp))
                when {
                    looking != null -> Remote(
                        model = model,
                        computer = looking,
                        path = trail.lastOrNull()?.path.orEmpty(),
                        cameFrom = leftPath,
                        enter = { trail = trail + it },
                        back = { goUp() },
                    )

                    open == null -> {
                        // The places films are kept here, once the player may read them, and
                        // the person's computers that answered.
                        val places = remember(allowed) { if (allowed) storage.places() else emptyList() }
                        val back = places.indexOfFirst { it.root == leftFolder }
                        val here = remember { FocusRequester() }
                        LazyColumn(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            if (!allowed) {
                                item {
                                    BasicText(
                                        L(
                                            "The player finds films, and the subtitles beside them, by their names. " +
                                                "For that it needs access to all files.",
                                            "Плеер находит фильмы и субтитры рядом с ними по именам файлов. " +
                                                "Для этого ему нужен доступ ко всем файлам.",
                                        ),
                                        Modifier.padding(horizontal = 14.dp).padding(bottom = 12.dp),
                                        style = Type.body.copy(color = Ink.quiet),
                                    )
                                }
                                item {
                                    ListRow(
                                        title = L("Allow access to files", "Разрешить доступ к файлам"),
                                        onPress = { noSettings = !storage.ask() },
                                        modifier = if (state.recent.isEmpty()) Modifier.focusRequester(first) else Modifier,
                                    )
                                }
                                if (noSettings) {
                                    item {
                                        BasicText(
                                            L(
                                                "This television has no screen for that. From a computer: " +
                                                    "adb shell appops set app.bitspring.video MANAGE_EXTERNAL_STORAGE allow",
                                                "На этом телевизоре нет такого экрана. С компьютера: " +
                                                    "adb shell appops set app.bitspring.video MANAGE_EXTERNAL_STORAGE allow",
                                            ),
                                            Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                                            style = Type.small.copy(color = Ink.quiet),
                                        )
                                    }
                                }
                            }
                            itemsIndexed(places) { index, found ->
                                ListRow(
                                    title = found.name,
                                    opens = true,
                                    onPress = {
                                        place = found
                                        folder = found.root
                                    },
                                    modifier = when {
                                        index == back -> Modifier.focusRequester(here)
                                        index == 0 && state.recent.isEmpty() -> Modifier.focusRequester(first)
                                        else -> Modifier
                                    },
                                )
                            }
                            itemsIndexed(model.found) { _, found ->
                                ListRow(
                                    title = found.name,
                                    note = if (model.computers.key(found) != null) {
                                        L("A computer of yours", "Ваш компьютер")
                                    } else {
                                        L("On this network: asks once to let you in", "В этой сети: один раз спросит разрешения")
                                    },
                                    opens = true,
                                    onPress = {
                                        trail = emptyList()
                                        computer = found
                                    },
                                    modifier = if (found.id == leftPath) Modifier.focusRequester(here) else Modifier,
                                )
                            }
                        }
                        LaunchedEffect(back, leftPath) {
                            if (back >= 0 || model.found.any { it.id == leftPath }) runCatching { here.requestFocus() }
                        }
                    }

                    else -> {
                        var entries by remember(open) { mutableStateOf<List<Storage.Entry>?>(null) }
                        LaunchedEffect(open) { entries = withContext(Dispatchers.IO) { storage.list(open) } }
                        val shown = entries
                        val here = remember(open) { FocusRequester() }
                        // On the folder just come out of, or else on the first line.
                        val start = shown?.indexOfFirst { it.file == leftFolder }?.coerceAtLeast(0) ?: 0
                        LaunchedEffect(shown) { if (shown != null) runCatching { here.requestFocus() } }
                        when {
                            shown == null -> {}
                            shown.isEmpty() -> Column {
                                BasicText(
                                    L("No films in this folder.", "В этой папке нет фильмов."),
                                    Modifier.padding(horizontal = 14.dp),
                                    style = Type.body.copy(color = Ink.quiet),
                                )
                                Spacer(Modifier.height(16.dp))
                                ListRow(L("Back", "Назад"), { goUp() }, Modifier.focusRequester(here))
                            }

                            else -> LazyColumn(
                                state = rememberLazyListState(initialFirstVisibleItemIndex = (start - 3).coerceAtLeast(0)),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                itemsIndexed(shown) { index, entry ->
                                    val seen = state.recent.firstOrNull { it.path == entry.file.path }
                                    ListRow(
                                        title = entry.name,
                                        opens = entry.folder,
                                        progress = seen?.takeIf { it.duration > 0 }?.let { (it.position / it.duration).toFloat() },
                                        onPress = { if (entry.folder) folder = entry.file else model.play(entry.file.path) },
                                        modifier = if (index == start) Modifier.focusRequester(here) else Modifier,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
        (model.notice ?: state.error)?.let { error ->
            Line(
                error,
                Type.body,
                Modifier.align(Alignment.BottomStart).padding(horizontal = 62.dp, vertical = 28.dp),
                color = Ink.alarm,
            )
        }
    }
    // The remote starts on the film last watched; the list of them arrives a moment after the
    // screen does.
    LaunchedEffect(state.recent.isEmpty(), allowed) {
        if (folder == null) runCatching { first.requestFocus() }
    }
}

/**
 * A line of a list: a name, perhaps a note under it and a line showing how far a film has
 * been watched. [opens]: it leads further in (a folder), which a small mark at the right says.
 */
@Composable
fun ListRow(
    title: String,
    onPress: () -> Unit,
    modifier: Modifier = Modifier,
    note: String? = null,
    progress: Float? = null,
    opens: Boolean = false,
    mark: String? = null,
) {
    Pressable(onPress, modifier.fillMaxWidth()) { on ->
        val ink = if (on) Ink.slate else Ink.porcelain
        val dim = if (on) Ink.slate.copy(alpha = 0.7f) else Ink.quiet
        Row(Modifier.padding(horizontal = 14.dp, vertical = 9.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Line(title, Type.row, color = ink)
                if (note != null) Line(note, Type.body, color = dim)
                if (progress != null) {
                    Spacer(Modifier.height(7.dp))
                    Watched(progress.coerceIn(0f, 1f), ink)
                }
            }
            if (mark != null) {
                Spacer(Modifier.width(12.dp))
                Line(mark, Type.body, color = dim)
            }
            if (opens) {
                Spacer(Modifier.width(12.dp))
                Canvas(Modifier.size(9.dp, 16.dp)) {
                    val stroke = 2.dp.toPx()
                    drawLine(dim, Offset(1f, 1f), Offset(size.width - 1f, size.height / 2), stroke, StrokeCap.Round)
                    drawLine(dim, Offset(size.width - 1f, size.height / 2), Offset(1f, size.height - 1f), stroke, StrokeCap.Round)
                }
            }
        }
    }
}

/** How much of a film has been watched: a line, filled that far. */
@Composable
private fun Watched(part: Float, ink: Color) {
    Canvas(Modifier.fillMaxWidth().height(3.dp)) {
        val y = size.height / 2
        drawLine(ink.copy(alpha = 0.22f), Offset(0f, y), Offset(size.width, y), size.height, StrokeCap.Round)
        if (part > 0f) drawLine(ink, Offset(0f, y), Offset(size.width * part, y), size.height, StrokeCap.Round)
    }
}
