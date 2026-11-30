package app.bitspring.video

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** The panel open at the right of the player, one at a time. */
enum class Sheet { None, Sound, Subtitles, Chapters, Speed, Queue, Signal, Settings }

/**
 * What the interface knows: the core's state as last read, and what of its own is showing.
 * Everything is touched from the main thread only.
 */
class Model(private val host: () -> Long, val storage: Storage) {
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
        controls = false
        sheet = Sheet.None
        send("open $path")
        refresh()
    }

    /** Back to where a film is chosen. */
    fun leave() {
        controls = false
        sheet = Sheet.None
        send("close")
        refresh()
    }
}
