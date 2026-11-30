package app.bitspring.video

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/**
 * A computer of the person's, looked into from the television: first, once, the asking to be
 * let in, with a code for the person to compare on the computer's screen; then its folders
 * and the films in them, as the folders of the television's own storage are shown.
 *
 * [path] is the folder open on it (empty: the folders it shares), [cameFrom] the one just
 * come out of.
 */
@Composable
fun Remote(
    model: Model,
    computer: Computers.Found,
    path: String,
    cameFrom: String?,
    enter: (Computers.Entry) -> Unit,
    back: () -> Unit,
) {
    val computers = model.computers
    var key by remember(computer.id) { mutableStateOf(computers.key(computer)) }
    val held = key
    if (held == null) {
        // Words to read and one or two things to press: not the width of the screen.
        Column(Modifier.width(600.dp)) {
            Asking(computers, computer, back) { given ->
                computers.remember(computer, given)
                key = given
            }
        }
        return
    }

    // What the folder holds; null while it is being asked for, and `gone` when no answer came.
    var listing by remember(computer.id, path) { mutableStateOf<Computers.Listing?>(null) }
    var gone by remember(computer.id, path) { mutableStateOf(false) }
    LaunchedEffect(computer, path) {
        val answer = withContext(Dispatchers.IO) { computers.list(computer, path) }
        listing = answer
        gone = answer == null
    }
    val here = remember(path) { FocusRequester() }
    val shown = listing
    LaunchedEffect(shown, gone) { if (shown != null || gone) runCatching { here.requestFocus() } }
    when {
        gone -> Column(Modifier.width(600.dp)) {
            BasicText(
                L(
                    "\"${computer.name}\" does not answer, no longer lets this television in, " +
                        "or what answers in its name is not the computer that did.",
                    "«${computer.name}» не отвечает, больше не пускает этот телевизор, " +
                        "или под его именем отвечает не тот компьютер.",
                ),
                Modifier.padding(horizontal = 14.dp),
                style = Type.body.copy(color = Ink.quiet),
            )
            Spacer(Modifier.height(16.dp))
            ListRow(L("Back", "Назад"), back, Modifier.focusRequester(here))
            ListRow(L("Ask to be let in again", "Попросить разрешения заново"), {
                computers.forget(computer)
                key = null
            })
        }

        shown == null -> {}

        shown.entries.isEmpty() -> Column(Modifier.width(600.dp)) {
            BasicText(
                L("No films in this folder.", "В этой папке нет фильмов."),
                Modifier.padding(horizontal = 14.dp),
                style = Type.body.copy(color = Ink.quiet),
            )
            Spacer(Modifier.height(16.dp))
            ListRow(L("Back", "Назад"), back, Modifier.focusRequester(here))
        }

        else -> {
            // What the films' names begin with alike is the series' name: it is said once,
            // above, and each tile says what tells it from the others.
            val films = shown.entries.filter { !it.folder }.map { Words.film(it.name) }
            val common = Words.shared(films)
            val items = remember(shown, model.state.recent) {
                shown.entries.map { entry ->
                    val seen = model.state.recent.firstOrNull {
                        it.path.substringAfter("/file/") == entry.path && it.path.contains("/${computer.id}/")
                    }
                    Item(
                        key = entry.path,
                        title = if (entry.folder) Words.film(entry.name) else Words.film(entry.name).removePrefix(common).trim(' ', '-', '.', '_').ifEmpty { Words.film(entry.name) },
                        whole = Words.film(entry.name),
                        folder = entry.folder,
                        source = if (entry.folder) Looks.Source.SharedFolder(computer, entry.path) else Looks.Source.Shared(computer, entry.path, entry.size),
                        progress = seen?.takeIf { it.duration > 0 }?.let { (it.position / it.duration).toFloat() },
                        press = {
                            if (entry.folder) {
                                enter(entry)
                            } else {
                                // Left for a film: come back to, on that film.
                                model.leftPath = entry.path
                                model.playShared(computer, entry.path)
                            }
                        },
                    )
                }
            }
            Shelf(model, items, cameFrom)
        }
    }
}

/**
 * Asking a computer to let this television in. The television shows a code; the computer
 * shows this television's name and the code it was told, and its person says yes or no. The
 * code is what lets them see that the television asking is the one in front of them.
 */
@Composable
private fun Asking(computers: Computers, computer: Computers.Found, back: () -> Unit, allowed: (String) -> Unit) {
    val code = remember(computer.id) { Computers.code() }
    val nonce = remember(computer.id) { Computers.nonce() }
    var stands by remember(computer.id) { mutableStateOf<Computers.Asked>(Computers.Asked.Waiting) }
    LaunchedEffect(computer.id) {
        while (true) {
            val answer = withContext(Dispatchers.IO) { computers.ask(computer, nonce, code) }
            stands = answer
            if (answer is Computers.Asked.Allowed) {
                allowed(answer.key)
                return@LaunchedEffect
            }
            if (answer == Computers.Asked.Refused) return@LaunchedEffect
            delay(1500)
        }
    }
    val here = remember { FocusRequester() }
    Column(Modifier.padding(horizontal = 14.dp)) {
        BasicText(
            L(
                "On \"${computer.name}\", BitSpring Video is asking whether to let this television in. " +
                    "Say yes there if it shows this code:",
                "На компьютере «${computer.name}» BitSpring Video спрашивает, пустить ли этот телевизор. " +
                    "Ответьте там «да», если он показывает этот код:",
            ),
            style = Type.body.copy(color = Ink.quiet),
        )
        Spacer(Modifier.height(14.dp))
        Line(code.toCharArray().joinToString(" "), Type.figures)
        Spacer(Modifier.height(14.dp))
        BasicText(
            when (stands) {
                Computers.Asked.Waiting -> L("Waiting for the answer…", "Жду ответа…")
                Computers.Asked.Refused -> L("It said no.", "Там ответили «нет».")
                Computers.Asked.Busy -> L("The computer is busy with another television: a moment.", "Компьютер занят другим телевизором: минуту.")
                Computers.Asked.Unreachable -> L("The computer does not answer.", "Компьютер не отвечает.")
                is Computers.Asked.Allowed -> L("Let in.", "Пустили.")
            },
            style = Type.body,
        )
    }
    Spacer(Modifier.height(16.dp))
    ListRow(L("Back", "Назад"), back, Modifier.focusRequester(here))
    LaunchedEffect(Unit) { runCatching { here.requestFocus() } }
}
