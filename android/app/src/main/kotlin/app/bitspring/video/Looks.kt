package app.bitspring.video

import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.security.MessageDigest

/**
 * What films look like, for the screen where one is chosen: a frame of each and what it is
 * (how long, how large, what range of light). There are no posters: the player looks at
 * nothing but the person's own files, so a film is shown by a picture out of itself.
 *
 * A film on this television is looked at by the core here ([Core.glance]); one on a computer
 * is looked at there and the frame sent over, a computer being much the quicker at it. What
 * was made is kept in the cache folder for a month, and the last few dozen in memory.
 */
class Looks(private val folder: File, private val computers: Computers, private val storage: Storage) {
    /** Where a film to look at is. A folder is shown by the first film found in it. */
    sealed interface Source {
        data class Local(val file: File) : Source
        data class Shared(val computer: Computers.Found, val path: String, val size: Long = 0) : Source
        data class LocalFolder(val folder: File) : Source
        data class SharedFolder(val computer: Computers.Found, val path: String) : Source
    }

    /** A film as it is shown before it is played. [picture] is null when no frame could be made. */
    class Look(val picture: ImageBitmap?, val duration: Double, val width: Int, val height: Int, val range: String)

    private val memory = object : LruCache<String, Look>(72 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Look): Int =
            (value.picture?.let { it.width * it.height * 4 } ?: 0) + 256
    }

    /** Two at a time: a frame takes a processor's whole attention here, and a network's there. */
    private val turns = Semaphore(2)

    /**
     * One at a time for one film. A few dozen locks, each film falling to one of them by its
     * name: two films that share a lock only wait for one another.
     */
    private val asked = Array(32) { Mutex() }

    init {
        folder.mkdirs()
        // Frames made long ago go: the films may be gone, or changed.
        val old = System.currentTimeMillis() - 30L * 24 * 3600 * 1000
        folder.listFiles()?.forEach { if (it.lastModified() < old) it.delete() }
    }

    private fun name(source: Source, at: Double?): String {
        val what = when (source) {
            is Source.Local -> "local\n${source.file.path}\n${source.file.length()}\n${source.file.lastModified()}"
            is Source.Shared -> "shared\n${source.computer.id}\n${source.path}\n${source.size}"
            is Source.LocalFolder -> "folder\n${source.folder.path}\n${source.folder.lastModified()}"
            is Source.SharedFolder -> "shared folder\n${source.computer.id}\n${source.path}"
        }
        val sum = MessageDigest.getInstance("SHA-1").digest("$what\n${at?.toLong()}".toByteArray())
        return sum.take(12).joinToString("") { "%02x".format(it) }
    }

    /** What is already known of it, without waiting. */
    fun known(source: Source, at: Double?): Look? = memory.get(name(source, at))

    /** Look at a film, or bring back what was seen of it before. Null when it cannot be looked at. */
    suspend fun look(source: Source, at: Double?): Look? {
        val name = name(source, at)
        memory.get(name)?.let { return it }
        // One film is looked at once, however many ask: on the first screen its tile and the
        // large frame ask together, and two at work on one film would write one file.
        return asked[(name.hashCode() and Int.MAX_VALUE) % asked.size].withLock {
            memory.get(name) ?: turns.withPermit {
                withContext(Dispatchers.IO) { make(source, at, name) }?.also { memory.put(name, it) }
            }
        }
    }

    private fun make(source: Source, at: Double?, name: String): Look? {
        val picture = File(folder, "$name.png")
        val facts = File(folder, "$name.json")
        if (!picture.isFile || !facts.isFile) {
            val began = System.nanoTime()
            val json = when (source) {
                is Source.Local -> Core.glance(source.file.path, at ?: -1.0, WIDTH, picture.path)
                // A computer that is away (known by its name for itself only) is not asked:
                // what was seen of its film before is shown, or nothing.
                is Source.Shared -> if (source.computer.host.isEmpty()) null else computers.glance(source.computer, source.path, at, picture)
                is Source.LocalFolder -> first(source.folder, 2)?.let { Core.glance(it.path, -1.0, WIDTH, picture.path) }
                is Source.SharedFolder -> first(source.computer, source.path, 2)
                    ?.let { computers.glance(source.computer, it, null, picture) }
            } ?: return null
            // How long a frame takes is worth knowing from a computer (`adb logcat`).
            val where = if (source is Source.Local || source is Source.LocalFolder) "here" else "by the computer"
            android.util.Log.i("BitSpringVideo", "Look:    a frame made $where in ${(System.nanoTime() - began) / 1_000_000} ms")
            facts.writeText(json)
        }
        val json = runCatching { JSONObject(facts.readText()) }.getOrNull() ?: return null
        // Its size is read before the picture is: a frame is [WIDTH] across, and a file that
        // claims to be far larger is not unpacked into memory.
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        runCatching { BitmapFactory.decodeFile(picture.path, bounds) }
        val fits = bounds.outWidth in 1..2 * WIDTH && bounds.outHeight in 1..2 * WIDTH
        val bitmap = if (fits) runCatching { BitmapFactory.decodeFile(picture.path) }.getOrNull() else null
        return Look(
            bitmap?.asImageBitmap(),
            json.optDouble("duration", 0.0),
            json.optInt("width"),
            json.optInt("height"),
            json.optString("range"),
        )
    }

    /** The first film in a folder, or in the folders within it, [deep] levels down. */
    private fun first(folder: File, deep: Int): File? {
        val entries = storage.list(folder)
        entries.firstOrNull { !it.folder }?.let { return it.file }
        if (deep > 0) for (entry in entries.take(6)) first(entry.file, deep - 1)?.let { return it }
        return null
    }

    private fun first(computer: Computers.Found, path: String, deep: Int): String? {
        val entries = computers.list(computer, path)?.entries ?: return null
        entries.firstOrNull { !it.folder }?.let { return it.path }
        if (deep > 0) for (entry in entries.take(4)) first(computer, entry.path, deep - 1)?.let { return it }
        return null
    }

    companion object {
        /** How wide a frame is made, in pixels: a tile is under half of that across, the large frame a little more. */
        const val WIDTH = 960
    }
}

/**
 * The look of a film, once it is known: what is in memory at once, the rest a moment after
 * the tile has come to rest on the screen (tiles flying past as a list is run through are
 * not looked at).
 */
@Composable
fun rememberLook(looks: Looks, source: Looks.Source?, at: Double? = null): Looks.Look? {
    var look by remember(source, at) { mutableStateOf(source?.let { looks.known(it, at) }) }
    LaunchedEffect(source, at) {
        if (look == null && source != null) {
            delay(180)
            look = looks.look(source, at)
        }
    }
    return look
}
