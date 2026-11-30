package app.bitspring.video

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.storage.StorageManager
import android.provider.Settings
import java.io.File

/** The films on the device and on what is plugged into it: where they are, and leave to read them. */
class Storage(private val activity: Activity) {
    /** A place films are kept: the device's own storage, a USB drive. */
    data class Place(val name: String, val root: File)

    data class Entry(val name: String, val file: File, val folder: Boolean)

    /**
     * Whether the player may read files by their names. It has to: a film is opened by its
     * path, and its subtitles and dubbings are found beside it by theirs.
     */
    fun allowed(): Boolean =
        if (Build.VERSION.SDK_INT >= 30) {
            Environment.isExternalStorageManager()
        } else {
            activity.checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED
        }

    /**
     * Take the person to where leave is given. False when this system has no such place,
     * which some televisions do not: then it can only be given from a computer.
     */
    fun ask(): Boolean {
        if (Build.VERSION.SDK_INT < 30) {
            activity.requestPermissions(arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE), 1)
            return true
        }
        val own = Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${activity.packageName}"))
        val all = Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
        for (intent in listOf(own, all)) {
            try {
                activity.startActivity(intent)
                return true
            } catch (e: Exception) {
                // No such screen here: the next one.
            }
        }
        return false
    }

    fun places(): List<Place> {
        val own = L("This television", "Этот телевизор")
        if (Build.VERSION.SDK_INT >= 30) {
            val manager = activity.getSystemService(StorageManager::class.java)
            return manager.storageVolumes
                .filter { it.state == Environment.MEDIA_MOUNTED || it.state == Environment.MEDIA_MOUNTED_READ_ONLY }
                .mapNotNull { volume ->
                    val root = volume.directory ?: return@mapNotNull null
                    Place(if (volume.isPrimary) own else volume.getDescription(activity) ?: root.name, root)
                }
        }
        @Suppress("DEPRECATION")
        val first = Place(own, Environment.getExternalStorageDirectory())
        val others = File("/storage").listFiles().orEmpty()
            .filter { it.isDirectory && it.canRead() && it.name != "emulated" && it.name != "self" }
            .map { Place(L("USB drive ${it.name}", "USB-накопитель ${it.name}"), it) }
        return listOf(first) + others
    }

    /** What a folder holds that the player can show: folders, then videos, each in the order a person reads names in. */
    fun list(folder: File): List<Entry> {
        val all = folder.listFiles().orEmpty().filter { !it.name.startsWith(".") }
        val folders = all.filter { it.isDirectory }
        val videos = all.filter { it.isFile && it.extension.lowercase() in VIDEO }
        return folders.sortedWith(byName).map { Entry(it.name, it, true) } +
            videos.sortedWith(byName).map { Entry(Words.title(it.name), it, false) }
    }

    companion object {
        private val VIDEO = setOf(
            "mkv", "mp4", "m4v", "mov", "avi", "ts", "m2ts", "mts", "webm", "wmv", "flv", "mpg", "mpeg", "vob",
            "3gp", "ogv", "m3u8", "m3u",
        )

        /** Names in the order people read them: "Episode 2" before "Episode 10". */
        private val byName = Comparator<File> { a, b -> natural(a.name.lowercase(), b.name.lowercase()) }

        private fun natural(a: String, b: String): Int {
            var i = 0
            var j = 0
            while (i < a.length && j < b.length) {
                if (a[i].isDigit() && b[j].isDigit()) {
                    val startA = i
                    val startB = j
                    while (i < a.length && a[i].isDigit()) i++
                    while (j < b.length && b[j].isDigit()) j++
                    val numberA = a.substring(startA, i).trimStart('0')
                    val numberB = b.substring(startB, j).trimStart('0')
                    if (numberA.length != numberB.length) return numberA.length - numberB.length
                    val order = numberA.compareTo(numberB)
                    if (order != 0) return order
                } else {
                    if (a[i] != b[j]) return a[i].compareTo(b[j])
                    i++
                    j++
                }
            }
            return (a.length - i) - (b.length - j)
        }
    }
}
