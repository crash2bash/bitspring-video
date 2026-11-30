package app.bitspring.video

import android.content.Context
import android.view.Surface

/**
 * The player itself: the Rust core (`crates/androidhost`), the same one the Mac and Windows
 * applications carry. Its state comes out as JSON and commands go in as short lines of text
 * ("toggle-pause", "seek-by 10", "open /storage/films/film.mkv").
 *
 * Every function is called from the main thread.
 */
object Core {
    init {
        System.loadLibrary("bitspring_video_core")
    }

    /** Returns the player, to be given to every other function and at last to [destroy]. */
    @JvmStatic
    external fun create(context: Context, settings: String, cache: String, sound: Boolean): Long

    @JvmStatic
    external fun destroy(host: Long)

    /**
     * The window the device's decoder draws the picture in, and the see-through one above it
     * for subtitles, [width] by [height] pixels. A null [video] says they are gone: say so
     * before they are destroyed.
     */
    @JvmStatic
    external fun setWindows(host: Long, video: Surface?, overlay: Surface?, width: Int, height: Int)

    /**
     * What the system says of the display. [hdr]: 1 Dolby Vision, 2 HDR10, 4 HLG, 8 HDR10+,
     * added together. Luminances in cd/m², 0 when not known.
     */
    @JvmStatic
    external fun setDisplay(
        host: Long,
        name: String?,
        width: Int,
        height: Int,
        refreshHz: Float,
        hdr: Int,
        peakNits: Float,
        averageNits: Float,
        minNits: Float,
        scale: Float,
    )

    @JvmStatic
    external fun command(host: Long, command: String)

    /** The player's state as JSON, brought up to date first. */
    @JvmStatic
    external fun state(host: Long): String
}
