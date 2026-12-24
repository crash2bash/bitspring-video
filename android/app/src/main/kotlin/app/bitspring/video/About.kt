package app.bitspring.video

import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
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
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Where the player's source is, for whoever would build it or put a library of their own in. */
private const val SOURCE = "github.com/crash2bash/bitspring-video"

/**
 * What the player is: its name and version, where its source is, and the licences of what
 * it is made with (assets/Licenses.txt, written by scripts/android/licenses.py as the
 * application is built). Those are long: the remote's up and down turn the pages. [foot] is
 * how much of the screen's foot is taken by something said there, which the last lines are
 * kept clear of.
 */
@Composable
fun About(foot: Dp) {
    val context = LocalContext.current
    val version = remember {
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull().orEmpty()
    }
    // Paragraph by paragraph: a list draws only those on the screen, and there are thousands.
    var text by remember { mutableStateOf<List<String>?>(null) }
    LaunchedEffect(Unit) {
        text = withContext(Dispatchers.IO) {
            runCatching { context.assets.open("Licenses.txt").bufferedReader().use { it.readText() } }
                .getOrNull()
                ?.split(Regex("\n{2,}"))
                ?.map { it.trimEnd() }
                ?.filter { it.isNotBlank() }
                .orEmpty()
        }
    }
    val list = rememberLazyListState()
    val here = remember { FocusRequester() }
    // At once, not eased: a key held down asks again before an eased turn is over, and each
    // asking would cut the last one short, so that holding the key would go slower than pressing.
    // A page is what can be read: what is said at the screen's foot lies over the last lines,
    // and a turn by the whole height would pass over the lines that were under it.
    val covered = with(LocalDensity.current) { foot.toPx() }
    fun turn(pages: Float) {
        val seen = (list.layoutInfo.viewportSize.height - covered).coerceAtLeast(list.layoutInfo.viewportSize.height * 0.25f)
        list.dispatchRawDelta(seen * 0.8f * pages)
    }

    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(start = 12.dp, bottom = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Line(L("About the player", "О плеере"), Type.title, Modifier.weight(1f))
            Spacer(Modifier.width(24.dp))
            Line(L("Up and down turn the pages", "Вверх и вниз — листать"), Type.small, color = Ink.quiet)
        }
        LazyColumn(
            Modifier
                .fillMaxSize()
                .focusRequester(here)
                .onKeyEvent { event ->
                    if (event.type != KeyEventType.KeyDown) return@onKeyEvent false
                    when (event.key) {
                        Key.DirectionDown, Key.PageDown -> turn(1f)
                        Key.DirectionUp, Key.PageUp -> turn(-1f)
                        else -> return@onKeyEvent false
                    }
                    true
                }
                .focusable(),
            state = list,
            contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = maxOf(40.dp, foot + 12.dp)),
        ) {
            item {
                Line("BitSpring Video $version".trim(), Type.row)
                Spacer(Modifier.height(6.dp))
                BasicText(
                    L(
                        "It plays the films in your own files. Its source is open, under the GNU General Public License, version 3: $SOURCE. What it is made with, and under which licences, follows.",
                        "Играет фильмы из ваших файлов. Его исходный код открыт по лицензии GNU General Public License версии 3: $SOURCE. Ниже — из чего он сделан и по каким лицензиям.",
                    ),
                    style = Type.body.copy(color = Ink.quiet),
                )
                Spacer(Modifier.height(18.dp))
            }
            val shown = text
            when {
                shown == null -> {}
                // A build made past the scripts, with plain Gradle, has no such file.
                shown.isEmpty() -> item {
                    BasicText(
                        L("This build was made without its file of licences.", "Эта сборка сделана без файла лицензий."),
                        style = Type.body.copy(color = Ink.alarm),
                    )
                }

                else -> items(shown) { paragraph ->
                    BasicText(paragraph, Modifier.padding(bottom = 12.dp), style = Type.body.copy(color = Ink.quiet))
                }
            }
        }
    }
    LaunchedEffect(Unit) { runCatching { here.requestFocus() } }
}
