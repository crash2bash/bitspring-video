package app.bitspring.video

import org.json.JSONArray
import org.json.JSONObject

/**
 * What the core says is going on, as it tells it a few times a second (the `State` of
 * `crates/player/src/ui.rs`). Only what this interface shows is read out of it.
 */
data class PlayerState(
    val file: String? = null,
    val error: String? = null,
    val position: Double = 0.0,
    val duration: Double = 0.0,
    val paused: Boolean = false,
    val ended: Boolean = false,
    val waiting: Boolean = false,
    /** Where the film was picked up from, for the first seconds after it was. */
    val resumedFrom: Double? = null,
    val speed: Double = 1.0,
    val muted: Boolean = false,
    val video: Video? = null,
    val signal: Signal? = null,
    val sound: Sound? = null,
    val audioTracks: List<Track> = emptyList(),
    val subtitleTracks: List<Track> = emptyList(),
    val audioTrack: Int? = null,
    val subtitleTrack: Int? = null,
    /** The track of text shown at the top as well. */
    val secondSubtitleTrack: Int? = null,
    val chapters: List<Chapter> = emptyList(),
    val chapter: Int? = null,
    val skip: Skip? = null,
    /** What was just skipped by itself ("opening", "credits"), while there is a way back to it. */
    val skipped: String? = null,
    val sleep: Sleep? = null,
    val picture: Picture = Picture(),
    val display: Display = Display(),
    val settings: Settings = Settings(),
    val queue: List<QueueItem> = emptyList(),
    val queueAt: Int? = null,
    val recent: List<Recent> = emptyList(),
) {
    data class Video(
        val codec: String,
        val width: Int,
        val height: Int,
        /** How wide one of its pixels is shown against its height: 1 for square ones. */
        val pixelAspect: Double,
        /** How far the picture is turned, clockwise, to stand upright: 0, 90, 180 or 270. */
        val rotation: Int,
        val bitDepth: Int,
        val fps: Double,
        /** "SDR", "PQ" or "HLG". */
        val transfer: String,
        val masteringMin: Double?,
        val masteringMax: Double?,
        val maxCll: Double?,
        /** "8.1", when the file is Dolby Vision. */
        val dolbyVision: String?,
        val hardware: Boolean,
    ) {
        /** Width against height as the picture stands on the screen: its pixels' shape and its turning counted. */
        val shape: Double
            get() = (width * pixelAspect / height).let { if (rotation % 180 != 0) 1 / it else it }
    }

    data class Signal(
        val dolbyVision: Boolean,
        val hdr10Plus: Boolean,
        val outputTransfer: String,
        /** The picture is SDR shown as HDR, its highlights raised: to [expandNow] cd/m² in this scene, of [outputPeak] at most. */
        val expanded: Boolean = false,
        val expandNow: Double = 0.0,
        val outputPeak: Double = 0.0,
    )

    data class Sound(
        val codec: String,
        val profile: String,
        val layout: String,
        val channels: Int,
        val device: String,
        val deviceChannels: Int,
        /** What the stream is handed to the device as, undecoded; null when decoded here. */
        val passedOn: String?,
    )

    data class Track(
        val id: Int,
        val codec: String,
        val profile: String,
        val language: String,
        val title: String,
        val layout: String,
        val forced: Boolean,
        val hearingImpaired: Boolean,
        val pictures: Boolean,
    )

    data class Chapter(val start: Double, val title: String)

    /** An opening or the credits playing now: [action] is "skip" or "next". */
    data class Skip(val kind: String, val action: String, val left: Double)

    /** The sleep timer while it runs: [kind] is "end" (after this file) or "time", [left] in seconds. */
    data class Sleep(val kind: String, val left: Double)

    /**
     * The picture's place on the screen, as asked for: the shape it is shown at ([shape], width
     * over height, 0 for its own), the shape it is cut down to ([cut], 0 for none), and whether
     * it fills the screen with what does not fit cut away.
     */
    data class Picture(val shape: Double = 0.0, val cut: Double = 0.0, val fill: Boolean = false)

    data class Display(
        val name: String = "",
        /** "on", "off" or "unsupported". */
        val hdr: String = "unsupported",
        val peak: Double = 0.0,
        val min: Double? = null,
        val peakKnown: Boolean = false,
    )

    data class Settings(
        val subtitleScale: Double = 1.0,
        val subtitleColor: String = "white",
        val subtitleBackground: String = "outline",
        val subtitleHeight: Double = 0.0,
        val audioDelay: Double = 0.0,
        val autoNext: Boolean = true,
        val nightMode: Boolean = false,
        val clearSpeech: Boolean = false,
        val soundPassOn: Boolean = true,
        val levelLoudness: Boolean = true,
        val skipSegments: String = "button",
        val dolbyVision: Boolean = true,
        /** "off", "subtle", "standard", "vivid": SDR shown as HDR, its highlights raised. */
        val autoHdr: String = "off",
    )

    data class QueueItem(val label: String, val progress: Double?)

    data class Recent(val name: String, val path: String, val position: Double, val duration: Double) {
        /** Watched to its end: only that leaves a film's place at exactly its beginning. */
        val finished: Boolean get() = duration > 0 && (position == 0.0 || duration - position < 30)

        /** How much of it was watched, all of it once finished; null when its length is not known. */
        val part: Float? get() = if (duration <= 0) null else if (finished) 1f else (position / duration).toFloat()
    }

    companion object {
        private fun JSONObject.text(key: String): String? =
            if (isNull(key)) null else optString(key).takeIf { it.isNotEmpty() }

        private fun JSONObject.number(key: String): Double? =
            if (isNull(key)) null else optDouble(key).takeIf { it.isFinite() }

        private fun JSONObject.whole(key: String): Int? = if (isNull(key)) null else optInt(key)

        private fun <T> JSONArray?.each(make: (JSONObject) -> T): List<T> {
            if (this == null) return emptyList()
            return List(length()) { make(getJSONObject(it)) }
        }

        fun parse(json: String): PlayerState {
            val s = try {
                JSONObject(json)
            } catch (e: Exception) {
                return PlayerState()
            }
            fun track(t: JSONObject) = Track(
                id = t.optInt("id"),
                codec = t.optString("codec"),
                profile = t.optString("profile"),
                language = t.optString("language"),
                title = t.optString("title"),
                layout = t.optString("layout"),
                forced = t.optBoolean("forced"),
                hearingImpaired = t.optBoolean("hearingImpaired"),
                pictures = t.optBoolean("pictures"),
            )
            val queue = s.optJSONObject("queue")
            return PlayerState(
                file = s.text("file"),
                error = s.text("error"),
                position = s.optDouble("position", 0.0),
                duration = s.optDouble("duration", 0.0),
                paused = s.optBoolean("paused"),
                ended = s.optBoolean("ended"),
                waiting = s.optBoolean("waiting"),
                resumedFrom = s.number("resumedFrom"),
                speed = s.optDouble("speed", 1.0),
                muted = s.optBoolean("muted"),
                video = s.optJSONObject("video")?.let {
                    Video(
                        codec = it.optString("codec"),
                        width = it.optInt("width"),
                        height = it.optInt("height"),
                        pixelAspect = it.optDouble("pixelAspect", 1.0).takeIf { a -> a.isFinite() && a > 0 } ?: 1.0,
                        rotation = it.optInt("rotation"),
                        bitDepth = it.optInt("bitDepth"),
                        fps = it.optDouble("fps", 0.0),
                        transfer = it.optString("transfer"),
                        masteringMin = it.number("masteringMin"),
                        masteringMax = it.number("masteringMax"),
                        maxCll = it.number("maxCll"),
                        dolbyVision = it.text("dolbyVision"),
                        hardware = it.optBoolean("hardware"),
                    )
                },
                signal = s.optJSONObject("signal")?.let {
                    Signal(
                        dolbyVision = it.optBoolean("dolbyVision"),
                        hdr10Plus = it.optBoolean("hdr10Plus"),
                        outputTransfer = it.optString("outputTransfer"),
                        expanded = it.optBoolean("expanded"),
                        expandNow = it.optDouble("expandNow", 0.0),
                        outputPeak = it.optDouble("outputPeak", 0.0),
                    )
                },
                sound = s.optJSONObject("sound")?.let {
                    Sound(
                        codec = it.optString("codec"),
                        profile = it.optString("profile"),
                        layout = it.optString("layout"),
                        channels = it.optInt("channels"),
                        device = it.optString("device"),
                        deviceChannels = it.optInt("deviceChannels"),
                        passedOn = it.text("passedOn"),
                    )
                },
                audioTracks = s.optJSONArray("audioTracks").each(::track),
                subtitleTracks = s.optJSONArray("subtitleTracks").each(::track),
                audioTrack = s.whole("audioTrack"),
                subtitleTrack = s.whole("subtitleTrack"),
                secondSubtitleTrack = s.whole("secondSubtitleTrack"),
                chapters = s.optJSONArray("chapters").each { Chapter(it.optDouble("start", 0.0), it.optString("title")) },
                chapter = s.whole("chapter"),
                skip = s.optJSONObject("skip")?.let {
                    Skip(it.optString("kind"), it.optString("action"), it.optDouble("left", 0.0))
                },
                skipped = s.text("skipped"),
                sleep = s.optJSONObject("sleep")?.let { Sleep(it.optString("kind"), it.optDouble("left", 0.0)) },
                picture = s.optJSONObject("picture")?.let {
                    Picture(it.optDouble("shape", 0.0), it.optDouble("cut", 0.0), it.optBoolean("fill"))
                } ?: Picture(),
                display = s.optJSONObject("display")?.let {
                    Display(
                        name = it.optString("name"),
                        hdr = it.optString("hdr"),
                        peak = it.optDouble("peak", 0.0),
                        min = it.number("min"),
                        peakKnown = it.optBoolean("peakKnown"),
                    )
                } ?: Display(),
                settings = s.optJSONObject("settings")?.let {
                    Settings(
                        subtitleScale = it.optDouble("subtitleScale", 1.0),
                        subtitleColor = it.optString("subtitleColor", "white"),
                        subtitleBackground = it.optString("subtitleBackground", "outline"),
                        subtitleHeight = it.optDouble("subtitleHeight", 0.0),
                        audioDelay = it.optDouble("audioDelay", 0.0),
                        autoNext = it.optBoolean("autoNext", true),
                        nightMode = it.optBoolean("nightMode"),
                        clearSpeech = it.optBoolean("clearSpeech"),
                        soundPassOn = it.optBoolean("soundPassOn", true),
                        levelLoudness = it.optBoolean("levelLoudness", true),
                        skipSegments = it.optString("skipSegments", "button"),
                        dolbyVision = it.optBoolean("dolbyVision", true),
                        autoHdr = it.optString("autoHdr", "off"),
                    )
                } ?: Settings(),
                queue = queue?.optJSONArray("items").each { QueueItem(it.optString("label"), it.number("progress")) },
                queueAt = queue?.whole("current"),
                recent = s.optJSONArray("recent").each {
                    Recent(it.optString("name"), it.optString("path"), it.optDouble("position", 0.0), it.optDouble("duration", 0.0))
                },
            )
        }
    }
}

/** What becomes of the picture's range of light on its way to the screen. */
enum class Treatment {
    /** It reaches the screen as it was made. */
    AsMade,

    /** It is changed on the way to fit the screen. */
    Changed,
}

/** The brightest the video gets, in cd/m², as the file says or as its kind usually is. */
fun PlayerState.Video.peak(): Double = maxCll ?: masteringMax ?: if (transfer == "SDR" && dolbyVision == null) 100.0 else 1000.0

/**
 * How the picture is treated, by the same reckoning as on the Mac: one handed to the
 * television as it is counts as made, also when it is brighter than the television gets,
 * since fitting it to the panel is then the television's own doing and nothing was changed
 * on the way (what a television says of its own brightness is often a round figure besides).
 * Changed is what the device has to convert first: an HDR picture for a television that
 * takes none, a Dolby Vision one wanted as Dolby Vision that can only be shown as the
 * plain HDR underneath, and an SDR one whose highlights are raised. [Model.treatment] says the same of a film before it is played.
 */
fun PlayerState.pictureTreatment(): Treatment? {
    val video = video ?: return null
    val signal = signal ?: return null
    val hdr = video.transfer != "SDR" || video.dolbyVision != null
    if (!hdr) return if (signal.expanded) Treatment.Changed else Treatment.AsMade
    if (display.hdr == "unsupported") return Treatment.Changed
    val fellBack = video.dolbyVision != null && settings.dolbyVision && !signal.dolbyVision
    return if (fellBack) Treatment.Changed else Treatment.AsMade
}

/** The picture is brighter than the television says it gets: the television will bring its highlights down. */
fun PlayerState.brighterThanScreen(): Boolean {
    val video = video ?: return false
    return display.peakKnown && video.peak() > display.peak * 1.05
}

/** How the sound is treated: handed on or played as it is, or folded down to fewer channels. */
fun PlayerState.soundTreatment(): Treatment? {
    val sound = sound ?: return null
    return if (sound.passedOn == null && sound.channels > sound.deviceChannels) Treatment.Changed else Treatment.AsMade
}
