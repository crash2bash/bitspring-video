package app.bitspring.video

import android.content.Context
import android.net.Uri
import android.os.CancellationSignal
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.system.Os
import java.io.File

/**
 * A film another application handed over as a `content:` address ("open with" in a file
 * manager). Such an address names no file: it is a door the other application holds open.
 * The core reads files by their paths, and a film is better off as a file besides: its
 * folder's other episodes follow it, and the subtitle and sound files beside it are found.
 * So the file behind the address is looked for, three ways, and played as any file is.
 *
 * What is behind no file this application can read (another application's own storage, a
 * film a file manager is fetching from the network) is not played: the door alone cannot be
 * handed to the core, which opens a film several times over and may not be given a way
 * around the system's permissions (`/proc/self/fd` is refused for such a file, rightly).
 */
object Handed {
    /**
     * The file [address] stands for; null when there is none this application can read.
     * Whatever the three ways come to is only a hint of where to look: what comes back is a
     * file that is there and can be read, under the storage people keep films in, never one
     * of an application's own (this one's settings and what it remembers least of all), and
     * as large as what the address itself opens, so that an answer gone stale does not have
     * another film played. An address that cannot be opened at all is taken only by what is
     * written in it, which needs nobody's answer.
     * [doorOnly] (for trying, in a build made for debugging) leaves out the first two ways.
     *
     * Another application is asked here, and may take its time: not for the thread the
     * interface is drawn on. [stop] ends the asking early, where that application allows it.
     */
    fun file(context: Context, address: Uri, doorOnly: Boolean = false, stop: CancellationSignal? = null): File? {
        val written = if (doorOnly) null else runCatching { documentPath(context, address) }.getOrNull()
        val door = runCatching { context.contentResolver.openFileDescriptor(address, "r", stop) }.getOrNull()
            ?: return written?.takeIf { stop?.isCanceled != true }?.let(::readable)
        door.use {
            val size = it.statSize
            if (size <= 0) return null
            val answered = if (doorOnly) null else runCatching { mediaPath(context, address, stop) }.getOrNull()
            val behind = runCatching { doorPath(it.fd) }.getOrNull()
            return sequenceOf(written, answered, behind)
                .filterNotNull()
                .mapNotNull(::readable)
                .firstOrNull { file -> file.length() == size }
        }
    }

    private fun readable(hint: String): File? {
        val file = runCatching { File(hint).canonicalFile }.getOrNull() ?: return null
        val shared = file.path.startsWith("/storage/")
        val own = file.path.contains("/Android/data/") || file.path.contains("/Android/obb/")
        return file.takeIf { shared && !own && it.isFile && it.canRead() }
    }

    /** The system's own files application names a file by its drive and its path on it: "primary:Movies/film.mkv". */
    private fun documentPath(context: Context, address: Uri): String? {
        if (address.authority != "com.android.externalstorage.documents") return null
        if (!DocumentsContract.isDocumentUri(context, address)) return null
        val parts = DocumentsContract.getDocumentId(address).split(':', limit = 2)
        if (parts.size != 2) return null
        val root = if (parts[0].equals("primary", ignoreCase = true)) Environment.getExternalStorageDirectory().path else "/storage/${parts[0]}"
        return "$root/${parts[1]}"
    }

    /** The system's list of media, and the file managers that answer as it does, say where the file is. */
    @Suppress("DEPRECATION")
    private fun mediaPath(context: Context, address: Uri, stop: CancellationSignal?): String? =
        context.contentResolver.query(address, arrayOf(MediaStore.MediaColumns.DATA), null, null, null, stop)?.use { row ->
            if (row.moveToFirst()) row.getString(0) else null
        }

    /**
     * The door itself says what it opens on: the system keeps the name of the file behind
     * every descriptor. That name is the file as the system's storage service sees it, which
     * is the same file under another root than applications read it by.
     */
    private fun doorPath(door: Int): String {
        val behind = Os.readlink("/proc/self/fd/$door")
        return roots.firstNotNullOfOrNull { (root, shown) -> root.matchEntire(behind)?.let { found -> shown(found.groupValues) } } ?: behind
    }

    /** The roots the storage service knows shared files by, and each as applications see it. */
    private val roots: List<Pair<Regex, (List<String>) -> String>> = listOf(
        Regex("/data/media/(\\d+)/(.*)") to { g -> "/storage/emulated/${g[1]}/${g[2]}" },
        Regex("/mnt/(?:user|pass_through)/\\d+/emulated/(.*)") to { g -> "/storage/emulated/${g[1]}" },
        Regex("/mnt/(?:user|pass_through)/\\d+/([^/]+)/(.*)") to { g -> "/storage/${g[1]}/${g[2]}" },
        Regex("/mnt/media_rw/([^/]+)/(.*)") to { g -> "/storage/${g[1]}/${g[2]}" },
    )
}
