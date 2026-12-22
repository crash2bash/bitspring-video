package app.bitspring.video

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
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
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import java.io.File

/**
 * Where a film is chosen. First the films left unfinished, each shown by the frame it was
 * stopped at, and under them the places films are kept: this television, what is plugged
 * into it, the person's computers. Inside a place, its folders and films, laid out the way
 * the person chose: as tiles, as a list, or as names beside one large frame.
 *
 * There are no posters. The player looks at nothing but the person's own files, so what it
 * shows of a film is a picture out of the film itself.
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
    // The folder shown and the place it is in (none: the first screen), or the computer
    // being looked into: kept by the model, so that they are still there after a film.
    var place by model::place
    var folder by model::folder
    var leftFolder by model::leftFolder
    var computer by model::computer
    var trail by model::trail
    var leftPath by model::leftPath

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
            val found = withContext(Dispatchers.IO) { model.computers.search() }
            // Told only when it differs: a list drawn again takes the remote off its line.
            if (found != model.found) model.found = found
            delay(4000)
        }
    }

    Box(Modifier.fillMaxSize().background(Ink.ground)) {
        val open = folder
        val looking = computer
        Column(Modifier.fillMaxSize().padding(start = 42.dp, end = 42.dp, top = 30.dp)) {
            when {
                looking != null -> {
                    // A folder's name is tidied as a film's is; a computer's is its person's to choose.
                    Heading(model, trail.lastOrNull()?.let { Words.film(it.name) } ?: looking.name, switch = model.computers.key(looking) != null)
                    Remote(
                        model = model,
                        computer = looking,
                        path = trail.lastOrNull()?.path.orEmpty(),
                        cameFrom = leftPath,
                        enter = { trail = trail + it },
                        back = { goUp() },
                    )
                }

                open != null -> {
                    Heading(model, if (open == place?.root) place?.name.orEmpty() else Words.film(open.name), switch = true)
                    var entries by remember(open) { mutableStateOf<List<Storage.Entry>?>(null) }
                    LaunchedEffect(open) { entries = withContext(Dispatchers.IO) { storage.list(open) } }
                    val shown = entries
                    when {
                        shown == null -> {}
                        shown.isEmpty() -> Column(Modifier.width(600.dp)) {
                            val here = remember(open) { FocusRequester() }
                            BasicText(
                                L("No films in this folder.", "В этой папке нет фильмов."),
                                Modifier.padding(horizontal = 14.dp),
                                style = Type.body.copy(color = Ink.quiet),
                            )
                            Spacer(Modifier.height(16.dp))
                            ListRow(L("Back", "Назад"), { goUp() }, Modifier.focusRequester(here))
                            LaunchedEffect(Unit) { runCatching { here.requestFocus() } }
                        }

                        else -> {
                            val common = Words.shared(shown.filter { !it.folder }.map { Words.film(it.file.name) })
                            val items = remember(shown, state.recent) {
                                shown.map { entry ->
                                    val seen = state.recent.firstOrNull { it.path == entry.file.path }
                                    val name = Words.film(entry.file.name)
                                    Item(
                                        key = entry.file.path,
                                        title = if (entry.folder) name else name.removePrefix(common).trim(' ', '-', '.', '_').ifEmpty { name },
                                        whole = name,
                                        folder = entry.folder,
                                        source = if (entry.folder) Looks.Source.LocalFolder(entry.file) else Looks.Source.Local(entry.file),
                                        progress = seen?.part,
                                        press = {
                                            if (entry.folder) {
                                                folder = entry.file
                                            } else {
                                                // Left for a film: come back to, on that film.
                                                leftFolder = entry.file
                                                model.play(entry.file.path)
                                            }
                                        },
                                    )
                                }
                            }
                            Shelf(model, items, leftFolder?.path)
                        }
                    }
                }

                else -> First(
                    model = model,
                    allowed = allowed,
                    noSettings = noSettings,
                    ask = { noSettings = !storage.ask() },
                    cameFrom = leftFolder?.path ?: leftPath,
                    openPlace = { found ->
                        place = found
                        folder = found.root
                    },
                    openComputer = { found ->
                        trail = emptyList()
                        computer = found
                    },
                )
            }
        }
        (model.notice ?: state.error)?.let { error ->
            // Said in full, on as many lines as it takes: a reason cut short is no reason.
            BasicText(
                error,
                Modifier
                    .align(Alignment.BottomStart)
                    .fillMaxWidth()
                    .background(Ink.ground)
                    .padding(horizontal = 56.dp, vertical = 18.dp),
                style = Type.body.copy(color = Ink.alarm),
                maxLines = 3,
                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
            )
        }
    }
}

/** A screen's name, and at its right the choice of how a folder is laid out. */
@Composable
private fun Heading(model: Model, title: String, switch: Boolean) {
    Row(Modifier.fillMaxWidth().padding(start = 12.dp, bottom = 14.dp), verticalAlignment = Alignment.CenterVertically) {
        Line(title, Type.title, Modifier.weight(1f))
        if (switch) {
            Spacer(Modifier.width(24.dp))
            ShownSwitch(model)
        }
    }
}

/**
 * The first screen: the films left unfinished, and the places to look for others.
 * [cameFrom] is the place just come out of, for the remote to be put back on.
 */
@Composable
private fun First(
    model: Model,
    allowed: Boolean,
    noSettings: Boolean,
    ask: () -> Unit,
    cameFrom: String?,
    openPlace: (Storage.Place) -> Unit,
    openComputer: (Computers.Found) -> Unit,
) {
    val state = model.state
    val first = remember { FocusRequester() }
    val back = remember { FocusRequester() }
    val places = remember(allowed) { if (allowed) model.storage.places() else emptyList() }

    Line(L("Continue", "Продолжить"), Type.title, Modifier.padding(start = 12.dp, bottom = 10.dp))
    if (state.recent.isEmpty()) {
        BasicText(
            L(
                "Nothing has been played yet. Choose below where to look for a film.",
                "Пока ничего не смотрели. Выберите ниже, где искать фильм.",
            ),
            Modifier.padding(horizontal = 12.dp).height(120.dp),
            style = Type.body.copy(color = Ink.quiet),
        )
    } else {
        val films = remember(state.recent, model.found) {
            state.recent.map { film ->
                Item(
                    key = film.path,
                    title = Words.film(film.name),
                    folder = false,
                    source = model.source(film.path),
                    // The frame it was stopped at: the film is known by where one was in it.
                    // One hardly begun was stopped in its logos or its opening, which say
                    // nothing: for it, the frame any film is shown by.
                    at = film.position.takeIf { it > 90 && !film.finished },
                    progress = film.part,
                    note = when {
                        film.duration <= 0 -> null
                        film.finished -> L("Watched", "Досмотрено")
                        else -> Words.left(film.duration - film.position)
                    },
                    press = { model.play(film.path) },
                )
            }
        }
        LazyRow(
            state = rememberLazyListState(),
            contentPadding = PaddingValues(end = 42.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            itemsIndexed(films, key = { _, film -> film.key }) { index, film ->
                Tile(model, film, Modifier.width(270.dp).then(if (index == 0) Modifier.focusRequester(first) else Modifier), lines = 1)
            }
        }
    }

    Spacer(Modifier.height(16.dp))
    Line(L("Where to look", "Где искать"), Type.title, Modifier.padding(start = 12.dp, bottom = 12.dp))
    if (!allowed) {
        BasicText(
            L(
                "The player finds films, and the subtitles beside them, by their names. For that it needs access to all files.",
                "Плеер находит фильмы и субтитры рядом с ними по именам файлов. Для этого ему нужен доступ ко всем файлам.",
            ),
            Modifier.padding(horizontal = 12.dp).padding(bottom = 10.dp).width(640.dp),
            style = Type.body.copy(color = Ink.quiet),
        )
    }
    LazyRow(contentPadding = PaddingValues(start = 6.dp, end = 42.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (!allowed) {
            item {
                Place(
                    L("Allow access to files", "Разрешить доступ к файлам"),
                    L("Opens the system's settings", "Откроет настройки системы"),
                    ask,
                    if (state.recent.isEmpty()) Modifier.focusRequester(first) else Modifier,
                )
            }
        }
        itemsIndexed(places) { index, found ->
            Place(
                found.name,
                if (index == 0) L("Its own storage", "Своя память") else L("Plugged in", "Подключён"),
                { openPlace(found) },
                when {
                    found.root.path == cameFrom -> Modifier.focusRequester(back)
                    index == 0 && state.recent.isEmpty() && allowed -> Modifier.focusRequester(first)
                    else -> Modifier
                },
            )
        }
        itemsIndexed(model.found, key = { _, found -> found.id }) { _, found ->
            Place(
                found.name,
                if (model.computers.key(found) != null) {
                    L("A computer of yours", "Ваш компьютер")
                } else {
                    L("On this network: asks once to let you in", "В этой сети: один раз спросит разрешения")
                },
                { openComputer(found) },
                if (found.id == cameFrom) Modifier.focusRequester(back) else Modifier,
            )
        }
    }
    if (noSettings) {
        BasicText(
            L(
                "This television has no screen for that. From a computer: adb shell appops set app.bitspring.video MANAGE_EXTERNAL_STORAGE allow",
                "На этом телевизоре нет такого экрана. С компьютера: adb shell appops set app.bitspring.video MANAGE_EXTERNAL_STORAGE allow",
            ),
            Modifier.padding(horizontal = 12.dp, vertical = 12.dp),
            style = Type.small.copy(color = Ink.quiet),
        )
    }
    // The remote starts on the place just come out of, or else on the film last watched;
    // the list of them arrives a moment after the screen does.
    LaunchedEffect(state.recent.isEmpty(), allowed, cameFrom) {
        if (cameFrom == null || runCatching { back.requestFocus() }.isFailure) runCatching { first.requestFocus() }
    }
}

/** A place films are kept, to go into: its name, and a word on what it is. */
@Composable
private fun Place(name: String, note: String, onPress: () -> Unit, modifier: Modifier = Modifier) {
    Pressable(onPress, modifier.width(250.dp).border(1.dp, Ink.porcelain.copy(alpha = 0.16f), Rounded), resting = Ink.slate) { on ->
        Row(Modifier.padding(horizontal = 18.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Line(name, Type.row, color = if (on) Ink.slate else Ink.porcelain)
                Line(note, Type.small, color = if (on) Ink.slate.copy(alpha = 0.7f) else Ink.quiet)
            }
            Spacer(Modifier.width(10.dp))
            Chevron(if (on) Ink.slate.copy(alpha = 0.7f) else Ink.quiet)
        }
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
                Chevron(dim)
            }
        }
    }
}

