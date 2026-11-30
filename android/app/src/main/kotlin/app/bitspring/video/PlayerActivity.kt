package app.bitspring.video

import android.app.Activity
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.graphics.Color
import android.graphics.PixelFormat
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Display
import android.view.Gravity
import android.view.KeyEvent
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.TextView
import org.json.JSONObject
import java.io.File

/**
 * The screen a film plays on.
 *
 * Two windows of the system's compositor lie on it. The lower one is the picture: the device's
 * own decoder draws into it directly, which is what lets the television go into Dolby Vision.
 * The upper one is see-through and carries the subtitles. The core is given both and does the
 * rest; this class lays them out, passes the remote's keys on and shows what the core reports.
 *
 * This is the player's first form on Android: enough to play a file handed to it. The
 * interface proper (browsing, the transport bar, menus, settings) is still to come.
 */
class PlayerActivity : Activity() {
    private var host = 0L
    private lateinit var frame: FrameLayout
    private lateinit var video: SurfaceView
    private lateinit var overlay: SurfaceView
    private lateinit var note: TextView

    private var videoSurface: Surface? = null
    private var overlaySurface: Surface? = null
    private var overlayWidth = 0
    private var overlayHeight = 0
    /** The core has the windows. */
    private var given = false
    /** Width over height of the picture the video window is laid out for. */
    private var shape = 0f
    /** The line last shown and logged. */
    private var said = ""

    private val clock = Handler(Looper.getMainLooper())
    private val tick = object : Runnable {
        override fun run() {
            look()
            clock.postDelayed(this, 250)
        }
    }

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)

        frame = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        video = SurfaceView(this)
        overlay = SurfaceView(this).apply {
            // Above the picture's window, below this activity's own views; and see-through.
            setZOrderMediaOverlay(true)
            holder.setFormat(PixelFormat.TRANSLUCENT)
        }
        note = TextView(this).apply {
            setTextColor(Color.argb(200, 230, 230, 230))
            setShadowLayer(4f, 0f, 1f, Color.BLACK)
            textSize = 14f
            setPadding(48, 27, 48, 27)
        }
        frame.addView(video, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT, Gravity.CENTER))
        frame.addView(overlay, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        frame.addView(note, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.TOP or Gravity.START))
        setContentView(frame)

        SoundOut.prepare(applicationContext)
        host = Core.create(
            File(filesDir, "settings.json").path,
            cacheDir.path,
            intent.getBooleanExtra("sound", true),
        )
        describeDisplay()

        video.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {
                videoSurface = holder.surface
                giveWindows()
            }

            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}

            override fun surfaceDestroyed(holder: SurfaceHolder) {
                takeWindows()
                videoSurface = null
            }
        })
        overlay.holder.addCallback(object : SurfaceHolder.Callback {
            override fun surfaceCreated(holder: SurfaceHolder) {}

            override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
                overlaySurface = holder.surface
                overlayWidth = width
                overlayHeight = height
                giveWindows()
            }

            override fun surfaceDestroyed(holder: SurfaceHolder) {
                takeWindows()
                overlaySurface = null
            }
        })

        open(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        open(intent)
    }

    override fun onStart() {
        super.onStart()
        clock.post(tick)
    }

    override fun onStop() {
        clock.removeCallbacks(tick)
        super.onStop()
    }

    override fun onDestroy() {
        takeWindows()
        Core.destroy(host)
        host = 0
        super.onDestroy()
    }

    /**
     * Play the file the system hands over ("open with": a `file:` address).
     *
     * Any application on the device can send this activity an intent, so nothing in one is
     * trusted beyond that: it may name a file to play, and no more. The two extras below are
     * for trying the player without a remote, and are read only in a build made for debugging,
     * which is never the one people install. There `path` plays a file, and `command` is one
     * of the core's own commands (some of which write files and change settings):
     * `adb shell am start -n app.bitspring.video/.PlayerActivity --es command "seek-to 90"`.
     */
    private fun open(intent: Intent) {
        val debugging = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        if (debugging) {
            intent.getStringExtra("command")?.let { Core.command(host, it) }
        }
        val path = intent.getStringExtra("path")?.takeIf { debugging }
            ?: intent.data?.takeIf { it.scheme == "file" }?.path
            ?: return
        // The core reads a line as a path: a name with a line break in it would be several.
        if (path.contains('\n') || path.contains('\r')) return
        Core.command(host, "open $path")
    }

    private fun giveWindows() {
        val picture = videoSurface ?: return
        val subtitles = overlaySurface ?: return
        if (given || host == 0L) return
        Core.setWindows(host, picture, subtitles, overlayWidth, overlayHeight)
        given = true
    }

    /** Before either window goes: the core lets go of both, and remembers where the film was. */
    private fun takeWindows() {
        if (!given || host == 0L) return
        Core.setWindows(host, null, null, 0, 0)
        given = false
    }

    /** Tell the core what the system says the television can do. */
    @Suppress("DEPRECATION")
    private fun describeDisplay() {
        val display = display ?: return
        val mode = display.mode
        val capabilities = display.hdrCapabilities
        var kinds = 0
        for (kind in capabilities?.supportedHdrTypes ?: IntArray(0)) {
            kinds = kinds or when (kind) {
                Display.HdrCapabilities.HDR_TYPE_DOLBY_VISION -> 1
                Display.HdrCapabilities.HDR_TYPE_HDR10 -> 2
                Display.HdrCapabilities.HDR_TYPE_HLG -> 4
                Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS -> 8
                else -> 0
            }
        }
        // Luminances come back as nonsense (zero, infinity, not a number) when not known.
        fun known(nits: Float?) = nits?.takeIf { it.isFinite() && it > 0f } ?: 0f
        Core.setDisplay(
            host,
            display.name,
            mode.physicalWidth,
            mode.physicalHeight,
            mode.refreshRate,
            kinds,
            known(capabilities?.desiredMaxLuminance),
            known(capabilities?.desiredMaxAverageLuminance),
            known(capabilities?.desiredMinLuminance),
            resources.displayMetrics.density,
        )
    }

    /** Read the core's state: lay the picture's window out for its shape, show what plays. */
    private fun look() {
        if (host == 0L) return
        val state = JSONObject(Core.state(host))
        val picture = state.optJSONObject("video")
        if (picture != null) {
            val width = picture.optInt("width")
            val height = picture.optInt("height")
            if (width > 0 && height > 0) fit(width.toFloat() / height)
        }
        val line = describe(state, picture)
        note.text = line
        // A line in the log whenever what is shown changes: once a second while a film plays.
        if (line != said) {
            said = line
            android.util.Log.i("BitSpringVideo", "Screen:  $line")
        }
    }

    private fun describe(state: JSONObject, picture: JSONObject?): String {
        val error = state.optString("error").takeIf { it.isNotEmpty() && !state.isNull("error") }
        if (error != null) return error
        val file = state.optString("file").takeIf { !state.isNull("file") } ?: return "BitSpring Video"
        val parts = mutableListOf(file)
        parts += "${time(state.optDouble("position"))} / ${time(state.optDouble("duration"))}" +
            when {
                state.optBoolean("waiting") -> " waiting"
                state.optBoolean("ended") -> " ended"
                state.optBoolean("paused") -> " paused"
                else -> ""
            }
        if (picture != null) {
            var what = "${picture.optString("codec")} ${picture.optInt("width")}×${picture.optInt("height")}"
            if (!picture.isNull("dolbyVision")) what += " Dolby Vision ${picture.optString("dolbyVision")}"
            parts += what
        }
        return parts.joinToString("  ·  ")
    }

    private fun time(seconds: Double): String {
        if (!seconds.isFinite() || seconds < 0) return "0:00"
        val whole = seconds.toLong()
        val hours = whole / 3600
        val minutes = whole / 60 % 60
        val rest = whole % 60
        return if (hours > 0) "%d:%02d:%02d".format(hours, minutes, rest) else "%d:%02d".format(minutes, rest)
    }

    /**
     * Give the picture's window the picture's shape, as large as the screen allows: the
     * decoder fills whatever window it is given, so the shape has to be the window's.
     */
    private fun fit(wanted: Float) {
        if (kotlin.math.abs(wanted - shape) < 0.001f || frame.width == 0 || frame.height == 0) return
        shape = wanted
        val screen = frame.width.toFloat() / frame.height
        val params = video.layoutParams as FrameLayout.LayoutParams
        if (wanted >= screen) {
            params.width = frame.width
            params.height = (frame.width / wanted).toInt()
        } else {
            params.height = frame.height
            params.width = (frame.height * wanted).toInt()
        }
        video.layoutParams = params
    }

    override fun onKeyDown(code: Int, event: KeyEvent): Boolean {
        val command = when (code) {
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER,
            KeyEvent.KEYCODE_SPACE, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
            KeyEvent.KEYCODE_MEDIA_PLAY, KeyEvent.KEYCODE_MEDIA_PAUSE -> "toggle-pause"
            KeyEvent.KEYCODE_DPAD_LEFT -> "seek-by -10"
            KeyEvent.KEYCODE_DPAD_RIGHT -> "seek-by 10"
            KeyEvent.KEYCODE_MEDIA_REWIND -> "seek-by -30"
            KeyEvent.KEYCODE_MEDIA_FAST_FORWARD -> "seek-by 30"
            KeyEvent.KEYCODE_MEDIA_NEXT -> "skip-next"
            KeyEvent.KEYCODE_MEDIA_PREVIOUS -> "skip-previous"
            else -> return super.onKeyDown(code, event)
        }
        Core.command(host, command)
        return true
    }
}
