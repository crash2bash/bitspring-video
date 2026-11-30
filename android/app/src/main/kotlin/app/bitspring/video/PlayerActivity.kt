package app.bitspring.video

import android.content.Intent
import android.content.pm.ApplicationInfo
import android.graphics.Color
import android.graphics.PixelFormat
import android.os.Bundle
import android.view.Display
import android.view.Gravity
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.delay
import java.io.File

/**
 * The player's one screen.
 *
 * Two windows of the system's compositor lie on it. The lower one is the picture: the device's
 * own decoder draws into it directly, which is what lets the television go into Dolby Vision.
 * The upper one is see-through and carries the subtitles. The core is given both and does the
 * rest. Above them is the interface (`Home`, `Player`), which reads the core's state a few
 * times a second and sends it the remote's commands.
 */
class PlayerActivity : ComponentActivity() {
    private var host = 0L
    private lateinit var frame: FrameLayout
    private lateinit var video: SurfaceView
    private lateinit var overlay: SurfaceView
    private lateinit var model: Model

    private var videoSurface: Surface? = null
    private var overlaySurface: Surface? = null
    private var overlayWidth = 0
    private var overlayHeight = 0
    /** The core has the windows. */
    private var given = false
    /** Width over height of the picture the video window is laid out for. */
    private var shape = 0f
    /** What was last written to the log about what is playing. */
    private var said = ""
    /** The display mode asked of the system for the film playing; 0: whichever it likes. */
    private var askedMode = 0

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
        val storage = Storage(this)
        val computers = Computers(applicationContext)
        model = Model(
            { host },
            storage,
            computers,
            Looks(File(cacheDir, "looks"), computers, storage),
            getSharedPreferences("interface", MODE_PRIVATE),
        )
        val face = ComposeView(this).apply {
            setContent {
                // The core is asked how things stand: often while the bar is up and its
                // figures are being read, seldom otherwise.
                LaunchedEffect(Unit) {
                    while (true) {
                        look()
                        delay(if (model.controls) 100 else 250)
                    }
                }
                if (model.state.file != null) Player(model) else Home(model)
            }
        }
        frame.addView(video, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT, Gravity.CENTER))
        frame.addView(overlay, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        frame.addView(face, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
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
        model.displayKinds = kinds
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

    /** Read the core's state: lay the picture's window out for its shape, and note in the log what plays. */
    private fun look() {
        if (host == 0L) return
        model.refresh()
        val state = model.state
        state.video?.let { if (it.width > 0 && it.height > 0) fit(it.width.toFloat() / it.height) }
        matchRefresh(state.video?.fps?.takeIf { state.file != null })
        // A line in the log whenever what is playing changes: once a second while a film
        // plays, which is how the player is followed from a computer (`adb logcat`).
        val line = state.error ?: state.file?.let { file ->
            val how = when {
                state.waiting -> " waiting"
                state.ended -> " ended"
                state.paused -> " paused"
                else -> ""
            }
            "$file  ${Words.clock(state.position)} / ${Words.clock(state.duration)}$how"
        } ?: "nothing open"
        if (line != said) {
            said = line
            android.util.Log.i("BitSpringVideo", "Screen:  $line")
        }
    }

    /**
     * Have the television refresh in step with the film: a film of 23.976 pictures a second
     * on a screen refreshing 59.94 times shows its pictures for two refreshes and three by
     * turns, which is seen as a stutter in every slow pan. The system is asked for a mode of
     * the same size whose rate is the film's or a whole multiple of it, and for its own
     * again when no film plays ([fps] null). The television goes dark for a moment as it
     * changes over.
     */
    private fun matchRefresh(fps: Double?) {
        val display = display ?: return
        var wanted = 0
        if (fps != null && fps > 1) {
            val now = display.mode
            wanted = display.supportedModes
                .filter { it.physicalWidth == now.physicalWidth && it.physicalHeight == now.physicalHeight }
                .mapNotNull { mode ->
                    val times = Math.round(mode.refreshRate / fps).coerceAtLeast(1)
                    // 24 is not 23.976: within a hundredth of a refresh a second, or not at all.
                    val off = Math.abs(mode.refreshRate - times * fps)
                    if (off < 0.01) mode to off else null
                }
                // The nearest; of those as near, the fastest, which keeps the interface smooth.
                .minWithOrNull(compareBy({ Math.round(it.second * 1000) }, { -it.first.refreshRate }))
                ?.first?.modeId ?: 0
        }
        if (wanted == askedMode) return
        askedMode = wanted
        window.attributes = window.attributes.also { it.preferredDisplayModeId = wanted }
        android.util.Log.i("BitSpringVideo", if (wanted == 0) "Display: the system's own mode again" else "Display: asked for mode $wanted, for ${fps} pictures a second")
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
}
