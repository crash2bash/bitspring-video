package app.bitspring.video

import androidx.activity.compose.BackHandler
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentHeight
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
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import java.io.File

/**
 * Where a film is chosen. First the films left unfinished, each shown by the frame it was
 * stopped at and the one the remote is on shown large, and under them the places films are
 * kept: this television, what is plugged into it, the person's computers. Inside a place,
 * its folders and films, laid out the way the person chose: as tiles, as a list, or as names
 * beside one large frame.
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
    // What the player is and the licences of what it is made with: a screen of its own,
    // and whether it was just come out of, for the remote to be put back on its word.
    var about by remember { mutableStateOf(false) }
    var leftAbout by remember { mutableStateOf(false) }

    fun goUp() {
        if (about) {
            about = false
            leftAbout = true
            return
        }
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
    BackHandler(enabled = folder != null || computer != null || about) { goUp() }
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
        val error = model.notice ?: state.error
        // How tall what is said at the foot of the screen stands: the first screen, which
        // reaches down to there, keeps clear of it.
        var said by remember { mutableStateOf(0) }
        val foot = if (error == null) 0.dp else with(LocalDensity.current) { said.toDp() }
        // The first screen is laid out to the screen's very edges, its frame in the corner:
        // it stands outside the margins every folder is given.
        if (open == null && looking == null && !about) {
            First(
                model = model,
                allowed = allowed,
                noSettings = noSettings,
                ask = { noSettings = !storage.ask() },
                cameFrom = if (leftAbout) ABOUT else leftFolder?.path ?: leftPath,
                foot = foot,
                openPlace = { found ->
                    leftAbout = false
                    place = found
                    folder = found.root
                },
                openComputer = { found ->
                    leftAbout = false
                    trail = emptyList()
                    computer = found
                },
                openAbout = { about = true },
            )
        }
        Column(Modifier.fillMaxSize().padding(start = 42.dp, end = 42.dp, top = 30.dp)) {
            when {
                about -> About(foot)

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
            }
        }
        if (error != null) {
            // Said in full, on as many lines as it takes: a reason cut short is no reason.
            BasicText(
                error,
                Modifier
                    .align(Alignment.BottomStart)
                    .fillMaxWidth()
                    .onSizeChanged { said = it.height }
                    .background(Ink.ground)
                    .padding(horizontal = 56.dp, vertical = 18.dp),
                style = Type.body.copy(color = Ink.alarm),
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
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

/** What the remote comes back to from the screen about the player, said as a place is. */
private const val ABOUT = "about:"

/**
 * The first screen. The film the remote is on is shown large: a frame of it in the corner of
 * the screen, and beside the frame its name and how much of it is left. Under that the films
 * left unfinished, in a row, and under them the places to look for others.
 * [cameFrom] is the place just come out of, for the remote to be put back on; [foot] is how
 * much of the screen's foot is taken by something said there.
 */
@Composable
private fun First(
    model: Model,
    allowed: Boolean,
    noSettings: Boolean,
    ask: () -> Unit,
    cameFrom: String?,
    foot: Dp,
    openPlace: (Storage.Place) -> Unit,
    openComputer: (Computers.Found) -> Unit,
    openAbout: () -> Unit,
) {
    val state = model.state
    val first = remember { FocusRequester() }
    val back = remember { FocusRequester() }
    // Where it came from is asked once, as the screen comes up. A film pressed here forgets
    // the place, and the remote is to stay on that film while it opens.
    val from = remember { cameFrom }
    val places = remember(allowed) { if (allowed) model.storage.places() else emptyList() }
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
                press = {
                    // Left for a film, not for a place: come back to, on this film.
                    model.leftFolder = null
                    model.leftPath = null
                    model.play(film.path)
                },
            )
        }
    }
    // The film shown large is the one the remote was last on, and before the remote has been
    // anywhere, the one watched last. It stays while the remote is among the places.
    var chosen by remember { mutableStateOf<String?>(null) }
    val large = films.firstOrNull { it.key == chosen } ?: films.firstOrNull()
    val film = large?.let { item -> state.recent.firstOrNull { it.path == item.key } }
    // Looked at once, for the frame and for the words beside it.
    val look = large?.let { rememberLook(model.looks, it.source, it.at) }
    val why = L(
        "The player finds films, and the subtitles beside them, by their names. For that it needs access to all files.",
        "Плеер находит фильмы и субтитры рядом с ними по именам файлов. Для этого ему нужен доступ ко всем файлам.",
    )

    Box(Modifier.fillMaxSize()) {
        if (large != null && film != null) Stage(large.key, look)
        // No margin at the left of the whole: a row run along goes out at the screen's edge.
        Column(Modifier.fillMaxSize().padding(bottom = maxOf(32.dp, foot + 8.dp))) {
            if (large != null && film != null) {
                // The words stand on the row of films, whatever else is on the screen: the
                // room above them is what is left over. Where things said lower down have
                // taken that room, the name keeps to one line; and where even so the words
                // do not fit, it is their top that goes off the screen, not how much is left.
                BoxWithConstraints(
                    Modifier.weight(1f).padding(start = 54.dp).width(440.dp),
                    contentAlignment = Alignment.BottomStart,
                ) {
                    Told(
                        model, large, film, look,
                        lines = if (maxHeight < 170.dp) 1 else 2,
                        Modifier.wrapContentHeight(Alignment.Bottom, unbounded = true),
                    )
                }
                Spacer(Modifier.height(24.dp))
                LazyRow(
                    state = rememberLazyListState(),
                    contentPadding = PaddingValues(start = 42.dp, end = 42.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    itemsIndexed(films, key = { _, item -> item.key }) { index, item ->
                        Tile(
                            model,
                            item,
                            Modifier
                                .width(168.dp)
                                .onFocusChanged { if (it.isFocused) chosen = item.key }
                                .then(if (index == 0) Modifier.focusRequester(first) else Modifier),
                            facts = false,
                        )
                    }
                }
                Spacer(Modifier.height(22.dp))
            } else {
                // Nothing to go on with: the player says what it is, a little above the middle.
                Spacer(Modifier.weight(1f))
                // The icon has a margin of its own in its picture: set that much further left.
                Row(Modifier.padding(start = 46.dp), verticalAlignment = Alignment.CenterVertically) {
                    Image(painterResource(R.mipmap.icon), contentDescription = null, Modifier.size(76.dp))
                    Spacer(Modifier.width(22.dp))
                    Column {
                        Line("BitSpring Video", Type.figures)
                        Spacer(Modifier.height(4.dp))
                        BasicText(
                            if (allowed) {
                                L(
                                    "Nothing has been played yet. Choose below where to look for a film.",
                                    "Пока ничего не смотрели. Выберите ниже, где искать фильм.",
                                )
                            } else {
                                why
                            },
                            Modifier.width(560.dp),
                            style = Type.body.copy(color = Ink.quiet),
                        )
                    }
                }
                Spacer(Modifier.height(30.dp))
            }

            Line(L("Where your films are", "Где лежат фильмы"), Type.row, Modifier.padding(start = 54.dp, bottom = 10.dp))
            // Said above already where nothing has been played; here only beside films to go on with.
            if (!allowed && large != null) {
                BasicText(
                    why,
                    Modifier.padding(start = 54.dp, bottom = 10.dp).width(800.dp),
                    style = Type.body.copy(color = Ink.quiet),
                )
            }
            // The word on the player is the row's last and may lie past the screen's edge: come
            // back to, the row starts at its end, or there would be nothing to put the remote on.
            val row = rememberLazyListState(
                initialFirstVisibleItemIndex = if (from == ABOUT) (if (allowed) 0 else 1) + places.size + model.found.size else 0,
            )
            LazyRow(
                state = row,
                contentPadding = PaddingValues(start = 48.dp, end = 42.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (!allowed) {
                    item {
                        Place(
                            Kind.Lock,
                            L("Allow access to files", "Разрешить доступ к файлам"),
                            L("Opens the system's settings", "Откроет настройки системы"),
                            ask,
                            // Its name is a whole sentence: it is given the room for it.
                            (if (films.isEmpty()) Modifier.focusRequester(first) else Modifier).width(380.dp),
                        )
                    }
                }
                itemsIndexed(places) { index, found ->
                    Place(
                        if (index == 0) Kind.Television else Kind.Drive,
                        found.name,
                        if (index == 0) L("Its own storage", "Своя память") else L("Plugged in", "Подключён"),
                        { openPlace(found) },
                        when {
                            found.root.path == from -> Modifier.focusRequester(back)
                            index == 0 && films.isEmpty() && allowed -> Modifier.focusRequester(first)
                            else -> Modifier
                        },
                    )
                }
                itemsIndexed(model.found, key = { _, found -> found.id }) { _, found ->
                    Place(
                        Kind.Computer,
                        found.name,
                        if (model.computers.key(found) != null) {
                            L("A computer of yours", "Ваш компьютер")
                        } else {
                            L("On this network: asks once to let you in", "В этой сети: один раз спросит разрешения")
                        },
                        { openComputer(found) },
                        if (found.id == from) Modifier.focusRequester(back) else Modifier,
                    )
                }
                // Not a place: said last and quietly, by a word with no card around it. Known by
                // a name of its own, so a computer found or lost meanwhile does not take the
                // remote off it.
                item(key = ABOUT) {
                    Pressable(openAbout, (if (from == ABOUT) Modifier.focusRequester(back) else Modifier).height(58.dp)) { on ->
                        val ink = if (on) Ink.slate else Ink.quiet
                        Row(Modifier.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                            Glyph(Kind.About, ink)
                            Spacer(Modifier.width(12.dp))
                            Line(L("About the player", "О плеере"), Type.body, color = ink)
                        }
                    }
                }
            }
            if (noSettings) {
                BasicText(
                    L(
                        "This television has no screen for that. From a computer: adb shell appops set app.bitspring.video MANAGE_EXTERNAL_STORAGE allow",
                        "На этом телевизоре нет такого экрана. С компьютера: adb shell appops set app.bitspring.video MANAGE_EXTERNAL_STORAGE allow",
                    ),
                    Modifier.padding(start = 54.dp, end = 42.dp, top = 12.dp),
                    style = Type.small.copy(color = Ink.quiet),
                )
            }
            if (large == null) Spacer(Modifier.weight(1.3f))
        }
    }
    // The remote starts on the place just come out of, or else on the film last watched;
    // the list of them arrives a moment after the screen does.
    LaunchedEffect(films.isEmpty(), allowed) {
        if (from == null || runCatching { back.requestFocus() }.isFailure) runCatching { first.requestFocus() }
    }
}

/**
 * The frame of the film shown large, in the top right corner of the screen. At its left and
 * at its foot it fades into the ground: it has no edge there, and the row under it and the
 * words beside it stand clear of it.
 */
@Composable
private fun BoxScope.Stage(film: String, look: Looks.Look?) {
    // The frame before stays until the next is known, or a row run along with the remote
    // would blink. For a film no frame comes of, it goes after a moment.
    var shown by remember { mutableStateOf(look?.picture) }
    LaunchedEffect(film, look) {
        if (look == null) delay(900)
        shown = look?.picture
    }
    // As wide as a frame is made ([Looks.WIDTH]) on a screen of 1080 lines: shown as it is.
    Crossfade(shown, Modifier.align(Alignment.TopEnd).width(480.dp).height(270.dp), tween(280), label = "stage") { picture ->
        if (picture != null) {
            Image(
                picture,
                contentDescription = null,
                Modifier.fillMaxSize().drawWithContent {
                    drawContent()
                    fun ground(part: Float) = Ink.ground.copy(alpha = part)
                    drawRect(
                        Brush.horizontalGradient(
                            0f to ground(1f), 0.12f to ground(0.86f), 0.28f to ground(0.5f), 0.46f to ground(0.16f), 0.62f to ground(0f),
                        ),
                    )
                    // Gone a little above its foot: the row of films may stand that much higher,
                    // when a name in it takes two lines.
                    drawRect(Brush.verticalGradient(0.45f to ground(0f), 0.74f to ground(0.7f), 0.87f to ground(1f)))
                },
                contentScale = ContentScale.Crop,
            )
        }
    }
}

/**
 * What the film shown large is: whether it is to be gone on with or seen again, its name,
 * how far it was watched and how much is left, and what its picture is.
 */
@Composable
private fun Told(model: Model, item: Item, film: PlayerState.Recent, look: Looks.Look?, lines: Int, modifier: Modifier = Modifier) {
    Column(modifier) {
        Line(if (film.finished) L("Watch again", "Посмотреть снова") else L("Continue", "Продолжить"), Type.body, color = Ink.quiet)
        Spacer(Modifier.height(2.dp))
        BasicText(item.title, style = Type.figures, maxLines = lines, overflow = TextOverflow.Ellipsis)
        film.part?.let { part ->
            Spacer(Modifier.height(14.dp))
            Box(Modifier.width(300.dp)) { Watched(part, Ink.porcelain) }
        }
        Spacer(Modifier.height(10.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(14.dp), verticalAlignment = Alignment.CenterVertically) {
            val length = Words.length(film.duration)
            val left = Words.left(film.duration - film.position)
            when {
                film.duration <= 0 -> {}
                film.finished -> if (length.isNotEmpty()) Line(length, Type.body)
                length.isEmpty() -> Line(left, Type.body)
                // "3 min left of 15 min": the two lengths side by side would not say which is which.
                else -> Line(L("$left of $length", "$left из $length"), Type.body)
            }
            val size = look?.let { Words.size(it.width, it.height) }.orEmpty()
            val range = look?.let { Words.range(it.range) }.orEmpty()
            if (size.isNotEmpty()) Line(size, Type.body, color = Ink.quiet)
            if (range.isNotEmpty()) {
                Line(range, Type.body.copy(fontWeight = FontWeight.Medium), color = Ink.of(look?.let { model.treatment(it.range) }))
            }
            // The line keeps its height while nothing is known of the film.
            Line(" ", Type.body)
        }
    }
}

/** What kind of place films are kept in, or the lock on them all, or the word on the player itself. */
private enum class Kind { Television, Drive, Computer, Lock, About }

/** A place's kind, drawn in a few lines. */
@Composable
private fun Glyph(kind: Kind, ink: Color) {
    Canvas(Modifier.size(28.dp)) {
        // Drawn on a square of 28.
        val unit = size.width / 28f
        val wide = 1.6.dp.toPx()
        fun box(x: Float, y: Float, width: Float, height: Float) = drawRoundRect(
            ink, Offset(x * unit, y * unit), Size(width * unit, height * unit), CornerRadius(2f * unit), style = Stroke(wide),
        )
        fun line(x: Float, y: Float, toX: Float, toY: Float) =
            drawLine(ink, Offset(x * unit, y * unit), Offset(toX * unit, toY * unit), wide, StrokeCap.Round)
        when (kind) {
            // A screen on its foot.
            Kind.Television -> {
                box(2f, 5f, 24f, 15f)
                line(9f, 24f, 19f, 24f)
            }
            // A stick, its plug upward.
            Kind.Drive -> {
                box(9f, 10f, 10f, 15f)
                line(11f, 10f, 11f, 4f)
                line(11f, 4f, 17f, 4f)
                line(17f, 4f, 17f, 10f)
            }
            // A screen with its keys under it.
            Kind.Computer -> {
                box(5f, 6f, 18f, 12f)
                line(2f, 22f, 26f, 22f)
            }
            Kind.Lock -> {
                box(7f, 13f, 14f, 11f)
                drawArc(
                    ink, 180f, 180f, useCenter = false,
                    topLeft = Offset(10f * unit, 5f * unit), size = Size(8f * unit, 10f * unit), style = Stroke(wide, cap = StrokeCap.Round),
                )
                line(10f, 10f, 10f, 13f)
                line(18f, 10f, 18f, 13f)
            }
            // The letter i in a ring.
            Kind.About -> {
                drawCircle(ink, 11f * unit, Offset(14f * unit, 14f * unit), style = Stroke(wide))
                line(14f, 13f, 14f, 19f)
                drawCircle(ink, 1.1f * unit, Offset(14f * unit, 9.3f * unit))
            }
        }
    }
}

/** A place films are kept, to go into: what kind it is, its name, and a word on what it is. */
@Composable
private fun Place(kind: Kind, name: String, note: String, onPress: () -> Unit, modifier: Modifier = Modifier) {
    // [modifier] may say how wide: the width here is for a place's name, said last so that it yields.
    Pressable(onPress, modifier.width(262.dp).border(1.dp, Ink.porcelain.copy(alpha = 0.16f), Rounded), resting = Ink.slate) { on ->
        val dim = if (on) Ink.slate.copy(alpha = 0.7f) else Ink.quiet
        Row(Modifier.padding(start = 16.dp, end = 18.dp, top = 10.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Glyph(kind, dim)
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Line(name, Type.row, color = if (on) Ink.slate else Ink.porcelain)
                Line(note, Type.small, color = dim)
            }
            Spacer(Modifier.width(10.dp))
            Chevron(dim)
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

