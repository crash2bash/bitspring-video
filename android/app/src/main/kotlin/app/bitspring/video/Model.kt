package app.bitspring.video

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The panel open at the right of the player, one at a time. */
enum class Sheet {
    None, Sound, Subtitles, SecondSubtitles, Chapters, Speed, Queue, Signal, Settings, Sleep, Picture;

    /**
     * The panel this one is opened from, and where the back key leads out of it; itself for
     * one opened by a word under the line of time.
     */
    val opener: Sheet
        get() = when (this) {
            SecondSubtitles -> Subtitles
            Sleep, Picture -> Settings
            else -> this
        }
}

/**
 * What the interface knows: the core's state as last read, and what of its own is showing.
 * Everything is touched from the main thread only.
 */
class Model(
    private val host: () -> Long,
    val storage: Storage,
    val computers: Computers,
    /** What films look like: their frames, and what they are. */
    val looks: Looks,
    /** Where the interface keeps its own choices between runs. */
    private val kept: android.content.SharedPreferences,
) {
    /** A folder's films are on the screen: the choice of layout has somewhere to lead down to. */
    var shelfShown by mutableStateOf(false)

    /** How a folder's films are laid out. */
    var shown by mutableStateOf(runCatching { Shown.valueOf(kept.getString("shown", null) ?: "") }.getOrDefault(Shown.Tiles))
        private set

    fun show(wanted: Shown) {
        shown = wanted
        kept.edit().putString("shown", wanted.name).apply()
    }

    /**
     * What the television says it can show, as [Core.setDisplay] is told it: 1 Dolby Vision,
     * 2 HDR10, 4 HLG, added together.
     */
    var displayKinds = 0

    /**
     * What will become of a film's range of light on this television, before it is played:
     * shown as made where the television takes that kind, changed where it does not.
     * Null for a picture of the ordinary range, which needs nothing.
     */
    fun treatment(range: String): Treatment? {
        val taken = when (range) {
            // Dolby Vision the person has asked to see as plain HDR is plain HDR.
            "dolby-vision" -> displayKinds and (if (state.settings.dolbyVision) 1 else 2) != 0
            "hdr10" -> displayKinds and 2 != 0
            "hlg" -> displayKinds and 4 != 0
            else -> return null
        }
        // The same reckoning as while the film plays (`pictureTreatment`), so that what a
        // tile promises is what the line of time then shows: handed to a television that
        // takes it, a picture counts as made, however bright the television gets.
        return if (taken && state.display.hdr != "unsupported") Treatment.AsMade else Treatment.Changed
    }

    // Where the person is among the places films are kept. Kept here and not by the screen
    // that shows it: that screen goes while a film plays, and when the film is left the
    // person should be back in the folder they chose it from, on the film itself.
    var place by mutableStateOf<Storage.Place?>(null)
    var folder by mutableStateOf<java.io.File?>(null)
    /** The folder just come out of, or the film just played: the remote is put back on it. */
    var leftFolder by mutableStateOf<java.io.File?>(null)
    /** A computer being looked into, the folders gone down into on it, and what was just left there. */
    var computer by mutableStateOf<Computers.Found?>(null)
    var trail by mutableStateOf(listOf<Computers.Entry>())
    var leftPath by mutableStateOf<String?>(null)

    /** The computers that answered when the network was last asked who serves films. */
    var found by mutableStateOf<List<Computers.Found>>(emptyList())

    /** What waits on the network is started here and comes back to the main thread. */
    private val scope = MainScope()

    var state by mutableStateOf(PlayerState())
        private set

    /** The transport bar is up. */
    var controls by mutableStateOf(false)
    var sheet by mutableStateOf(Sheet.None)

    /** The panel just come back out of, into the one it was opened from: the remote is put on the line that led there. */
    var leftSheet by mutableStateOf(Sheet.None)

    /** When the remote was last used, on the system's clock: the bar goes away a while after. */
    var touchedAt by mutableStateOf(0L)

    fun send(command: String) {
        val host = host()
        if (host != 0L) Core.command(host, command)
    }

    fun refresh() {
        val host = host()
        if (host != 0L) state = PlayerState.parse(Core.state(host))
    }

    /**
     * Why a film was not opened (one on a computer, one another application handed over):
     * said by the interface, since the core was never asked. Gone at the next attempt.
     */
    var notice by mutableStateOf<String?>(null)
        private set

    /** Something the person is to be told; null takes it back. */
    fun say(text: String?) {
        notice = text
    }

    /**
     * How many times a film has been asked for, here or by another application: an answer
     * that comes late, about a film asked for before the last one, is not acted on.
     */
    var asked = 0
        private set

    /** A film is being asked for: its number, to know afterwards whether it is still the last. */
    fun asking(): Int = ++asked

    fun play(path: String) {
        asking()
        notice = null
        if (path.startsWith("http://")) {
            playAgain(path)
            return
        }
        controls = false
        sheet = Sheet.None
        send("open $path")
        refresh()
    }

    /** Play a film of [computer]'s, [path] as its listing gave it. */
    fun playShared(computer: Computers.Found, path: String) {
        asking()
        notice = null
        scope.launch { open(computer, path) }
    }

    /**
     * The core is given a film's address only once the computer has proved, now, that it is
     * the one this television was let in by: with a pass made for this film, which may take
     * hours. Otherwise nothing is asked of whatever answers there, and the person is told.
     */
    private suspend fun open(computer: Computers.Found, path: String) {
        val address = withContext(Dispatchers.IO) { computers.address(computer, path, fresh = true) }
        if (address == null) {
            notice = L(
                "\"${computer.name}\" does not answer, no longer lets this television in, " +
                    "or what answers in its name is not the computer that did.",
                "«${computer.name}» не отвечает, больше не пускает этот телевизор, " +
                    "или под его именем отвечает не тот компьютер.",
            )
            return
        }
        controls = false
        sheet = Sheet.None
        send("open $address")
        refresh()
    }

    /**
     * A film on a computer is remembered by the address it was played from, which names
     * the computer (`http://host:port/<computer>/<pass>/file/<path>`). A network hands
     * addresses out anew and a pass lasts some hours, so only the computer's name for
     * itself and the path are taken from it: where that computer answers now is found, it
     * proves itself, and a pass is made. The remembered address itself is never opened: by
     * now something else may be answering there.
     */
    private fun playAgain(address: String) {
        val parts = address.removePrefix("http://").split('/', limit = 5)
        val id = parts.getOrNull(1)?.takeIf { it.length == 16 }
        val path = parts.getOrNull(4)?.takeIf { it.isNotEmpty() }
        val absent = L(
            "The computer this film is on is not answering on this network.",
            "Компьютер, на котором лежит этот фильм, сейчас не отвечает в этой сети.",
        )
        if (id == null || path == null || parts.getOrNull(2)?.length != 32 || parts.getOrNull(3) != "file") {
            notice = absent
            return
        }
        scope.launch {
            // The network may not have been asked yet, just after the player was started.
            val now = found.firstOrNull { it.id == id }
                ?: withContext(Dispatchers.IO) { computers.search() }.firstOrNull { it.id == id }
            if (now == null) notice = absent else open(now, path)
        }
    }

    /**
     * Where the frame of a film played before comes from: the file, or the computer it is
     * on, if that one is answering now. Null for a film on a computer that is away.
     */
    fun source(path: String): Looks.Source? {
        if (!path.startsWith("http://")) return Looks.Source.Local(java.io.File(path))
        val parts = path.removePrefix("http://").split('/', limit = 5)
        val id = parts.getOrNull(1)?.takeIf { it.length == 16 } ?: return null
        val film = parts.getOrNull(4)?.takeIf { parts.getOrNull(3) == "file" } ?: return null
        // Away now: known by its name for itself, with nowhere to ask. What was seen of the
        // film before is still shown.
        val computer = found.firstOrNull { it.id == id } ?: Computers.Found(id, "", "", 0)
        return Looks.Source.Shared(computer, film)
    }

    /** Back to where a film is chosen. */
    fun leave() {
        controls = false
        sheet = Sheet.None
        send("close")
        refresh()
    }
}
