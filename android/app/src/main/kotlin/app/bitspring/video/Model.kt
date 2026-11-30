package app.bitspring.video

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The panel open at the right of the player, one at a time. */
enum class Sheet { None, Sound, Subtitles, Chapters, Speed, Queue, Signal, Settings }

/**
 * What the interface knows: the core's state as last read, and what of its own is showing.
 * Everything is touched from the main thread only.
 */
class Model(private val host: () -> Long, val storage: Storage, val computers: Computers) {
    /** The computers that answered when the network was last asked who serves films. */
    var found by mutableStateOf<List<Computers.Found>>(emptyList())

    /** What waits on the network is started here and comes back to the main thread. */
    private val scope = MainScope()

    var state by mutableStateOf(PlayerState())
        private set

    /** The transport bar is up. */
    var controls by mutableStateOf(false)
    var sheet by mutableStateOf(Sheet.None)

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

    fun play(path: String) {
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
        scope.launch {
            // A pass made now: the film may take hours, and the computer proves itself anew.
            val address = withContext(Dispatchers.IO) { computers.address(computer, path, fresh = true) } ?: return@launch
            controls = false
            sheet = Sheet.None
            send("open $address")
            refresh()
        }
    }

    /**
     * A film on a computer is remembered by the address it was played from, which names
     * the computer (`http://host:port/<computer>/<pass>/file/<path>`). A network hands
     * addresses out anew and a pass lasts some hours, so both are made again from where
     * that computer answers now. If it does not, the old address is tried, and the player
     * says that it cannot be opened.
     */
    private fun playAgain(address: String) {
        val parts = address.removePrefix("http://").split('/', limit = 5)
        val now = parts.getOrNull(1)?.let { id -> found.firstOrNull { it.id == id } }
        val path = parts.getOrNull(4)
        if (now == null || path == null || parts.getOrNull(3) != "file") {
            send("open $address")
            refresh()
            return
        }
        playShared(now, path)
    }

    /** Back to where a film is chosen. */
    fun leave() {
        controls = false
        sheet = Sheet.None
        send("close")
        refresh()
    }
}
