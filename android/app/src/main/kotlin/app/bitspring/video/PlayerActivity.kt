package app.bitspring.video

import android.content.Intent
import android.content.pm.ApplicationInfo
import android.graphics.Color
import android.graphics.PixelFormat
import android.os.Bundle
import android.os.CancellationSignal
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
import kotlin.concurrent.thread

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

    /** Stops the asking after the film behind an address, when another is handed over or the player goes. */
    private var asking: CancellationSignal? = null

    private var videoSurface: Surface? = null
    private var overlaySurface: Surface? = null
    private var overlayWidth = 0
    private var overlayHeight = 0
    /** The core has the windows. */
    private var given = false
    /** What the video window was last laid out for: the picture's shape, what was asked of it, and the screen. */
    private var laidOut: Any? = null
    /** The screen is kept from going dark: a film is playing. */
    private var awake = false
    /** What was last written to the log about what is playing. */
    private var said = ""
    /** The display mode asked of the system for the film playing; 0: whichever it likes. */
    private var askedMode = 0

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)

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
        asking?.cancel()
        takeWindows()
        Core.destroy(host)
        host = 0
        super.onDestroy()
    }

    /**
     * Play the file the system hands over ("open with"): a `file:` address, or the `content:`
     * one most file managers give, which is played as the file it stands for ([Handed]).
     * Where there is no such file the person is told, where films are chosen.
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
        val address = intent.data
        val path = intent.getStringExtra("path")?.takeIf { debugging } ?: address?.takeIf { it.scheme == "file" }?.path
        if (path == null && address?.scheme != "content") return
        // Whatever was being found out about an earlier address is no longer wanted, and
        // what was said of one that could not be played is taken back.
        asking?.cancel()
        asking = null
        model.say(null)
        val mine = model.asking()
        if (path != null) {
            play(path)
            return
        }
        val content = address ?: return
        // (`--ez door true`, in a build for debugging, has the file found by the last of
        // the three ways alone, which no address on an emulator comes down to.)
        val doorOnly = debugging && intent.getBooleanExtra("door", false)
        // The application that sent the address is asked what is behind it, and may take
        // its time over the answer, or never give one: asked apart from the thread the
        // interface is drawn on, stopped when it is no longer wanted, and listened to only if
        // no other film was asked for since, here or by another application.
        val stop = CancellationSignal().also { asking = it }
        val resolver = applicationContext
        thread(name = "handed over", isDaemon = true) {
            val file = Handed.file(resolver, content, doorOnly, stop)
            runOnUiThread {
                if (asking === stop) asking = null
                if (mine != model.asked || host == 0L) return@runOnUiThread
                if (file != null) {
                    play(file.path)
                } else {
                    model.say(
                        L(
                            "That film is kept where only the application that sent it can read it. Open it here, from the folder it is in.",
                            "Этот фильм лежит там, где его может прочитать только приложение, которое его прислало. Откройте его здесь, из папки, где он лежит.",
                        ),
                    )
                }
            }
        }
    }

    private fun play(path: String) {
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
        state.video?.takeIf { it.width > 0 && it.height > 0 }?.let { fit(it.shape, state.picture) }
        // The screen stays awake for a film that is playing, and is the system's to darken
        // otherwise: paused, ended, or with nothing open, as when the sleep timer has run out.
        val playing = state.file != null && !state.paused && !state.ended
        if (playing != awake) {
            awake = playing
            if (playing) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
        // A film that is being opened has not said its rate yet. The mode is left as it is
        // until it does: going back to the system's own for that moment, when one film is
        // opened over another, changed the mode twice, the sound output went away twice,
        // and sound handed on undecoded was given up for it.
        val picture = state.video
        if (state.file == null) matchRefresh(null) else if (picture != null) matchRefresh(picture.fps)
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
     * Give the picture's window its place: the decoder fills whatever window it is given, so
     * the picture's shape has to be the window's, and what is cut away of the picture is
     * the part of the window that lies off the screen ([windowFor]).
     */
    private fun fit(shape: Double, asked: PlayerState.Picture) {
        if (frame.width == 0 || frame.height == 0) return
        val now = listOf(shape, asked, frame.width, frame.height)
        if (now == laidOut) return
        laidOut = now
        val (width, height) = windowFor(shape, asked, frame.width, frame.height)
        val params = video.layoutParams as FrameLayout.LayoutParams
        params.width = width
        params.height = height
        video.layoutParams = params
    }
}

/**
 * How large the picture's window is on a screen of [screenWidth] by [screenHeight], for a
 * picture of [own] shape (width over height) and what was [asked] of it. The same reckoning
 * as the renderer's on the other systems (`place_picture`): the shape asked for, or the
 * picture's own; cut down to a shape; and, to fill the screen, cut at the sides or at the top
 * and bottom. There the renderer draws a part of the picture; here the decoder always draws
 * all of it, so the window is made as much larger than the part that shows as the picture is,
 * and stands in the middle of the screen with the rest off its edges. (What is cut away and
 * still lies on the screen is covered by the core, in the subtitles' window above this one.)
 */
fun windowFor(own: Double, asked: PlayerState.Picture, screenWidth: Int, screenHeight: Int): Pair<Int, Int> {
    val screen = screenWidth.toDouble() / screenHeight
    var shape = if (asked.shape > 0) asked.shape else own
    // The share of the picture's width and of its height that is kept.
    var across = 1.0
    var down = 1.0
    if (asked.cut > 0 && kotlin.math.abs(asked.cut - shape) > 0.01) {
        if (asked.cut > shape) down = shape / asked.cut else across = asked.cut / shape
        shape = asked.cut
    }
    if (asked.fill && kotlin.math.abs(screen - shape) > 0.001) {
        if (shape > screen) across *= screen / shape else down *= shape / screen
        shape = screen
    }
    // What is kept, as large as the screen allows.
    val width = if (shape >= screen) screenWidth.toDouble() else screenHeight * shape
    val height = if (shape >= screen) screenWidth / shape else screenHeight.toDouble()
    // A window is not asked for at more than four screens either way, whatever was asked.
    val most = 4.0
    return Pair(
        (width / across).coerceAtMost(screenWidth * most).toInt().coerceAtLeast(1),
        (height / down).coerceAtMost(screenHeight * most).toInt().coerceAtLeast(1),
    )
}
