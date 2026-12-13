package app.bitspring.video

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTimestamp
import android.media.AudioTrack
import android.os.Build
import android.util.Log
import java.nio.ByteBuffer

/**
 * The player's sound output: the system's AudioTrack, held here for the core, which calls
 * these functions from its own threads (`crates/audio/src/android.rs`).
 *
 * One track at a time, known to the core by a number: opening another closes the one before,
 * and whatever is still asked of that one by its number is then quietly passed over (the core
 * opens the new output before it lets go of the old). It takes either decoded sound, as 32-bit float samples, or a stream
 * handed on as it lies in the file (Dolby Digital, Dolby Digital Plus), for the television or
 * a receiver to decode. The second is how Dolby Atmos is kept: its objects travel inside
 * Dolby Digital Plus, and only a licensed decoder unpacks them.
 */
object SoundOut {
    private const val TAG = "BitSpringVideo"

    private var manager: AudioManager? = null
    private var track: AudioTrack? = null
    /** The number of the track now open: goes up with each one opened. */
    private var number = 0
    private val stamp = AudioTimestamp()

    /** The track, if [id] is the one now open. */
    private fun track(id: Int): AudioTrack? = track.takeIf { id == number }

    private val attributes: AudioAttributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
        .build()

    /** Called once, before the core is created. */
    fun prepare(context: Context) {
        manager = context.getSystemService(AudioManager::class.java)
    }

    private fun outputs(): Array<AudioDeviceInfo> =
        manager?.getDevices(AudioManager.GET_DEVICES_OUTPUTS) ?: emptyArray()

    /**
     * How many channels of decoded sound are worth sending: more than two only when something
     * connected by HDMI says it takes them (a receiver). A television's own speakers take two,
     * and the core's own fold-down is better than the system's.
     */
    @JvmStatic
    @Synchronized
    fun plainChannels(): Int {
        var most = 2
        for (device in outputs()) {
            val hdmi = device.type == AudioDeviceInfo.TYPE_HDMI ||
                device.type == AudioDeviceInfo.TYPE_HDMI_ARC ||
                (Build.VERSION.SDK_INT >= 31 && device.type == AudioDeviceInfo.TYPE_HDMI_EARC)
            if (hdmi) most = maxOf(most, device.channelCounts.maxOrNull() ?: 2)
        }
        return if (most >= 8) 8 else if (most >= 6) 6 else 2
    }

    private fun mask(channels: Int): Int = when (channels) {
        1 -> AudioFormat.CHANNEL_OUT_MONO
        2 -> AudioFormat.CHANNEL_OUT_STEREO
        3 -> AudioFormat.CHANNEL_OUT_STEREO or AudioFormat.CHANNEL_OUT_FRONT_CENTER
        4 -> AudioFormat.CHANNEL_OUT_QUAD
        5 -> AudioFormat.CHANNEL_OUT_QUAD or AudioFormat.CHANNEL_OUT_FRONT_CENTER
        6 -> AudioFormat.CHANNEL_OUT_5POINT1
        7 -> AudioFormat.CHANNEL_OUT_5POINT1 or AudioFormat.CHANNEL_OUT_BACK_CENTER
        else -> AudioFormat.CHANNEL_OUT_7POINT1_SURROUND
    }

    private fun format(encoding: Int, sampleRate: Int, channels: Int): AudioFormat =
        AudioFormat.Builder()
            .setEncoding(encoding)
            .setSampleRate(sampleRate)
            .setChannelMask(mask(channels))
            .build()

    /**
     * Whether what is connected says it takes this kind of stream undecoded. Asked two ways,
     * since devices answer one or the other: of the system as a whole, and of each output.
     */
    @Suppress("DEPRECATION")
    private fun takes(encoding: Int, sampleRate: Int, channels: Int): Boolean {
        if (Build.VERSION.SDK_INT >= 29) {
            // Asked with the stream's own channels and with two: some answer only for two.
            if (AudioTrack.isDirectPlaybackSupported(format(encoding, sampleRate, channels), attributes) ||
                AudioTrack.isDirectPlaybackSupported(format(encoding, sampleRate, 2), attributes)
            ) {
                return true
            }
        }
        return outputs().any { encoding in it.encodings }
    }

    /**
     * The buffer of a track for such a stream, in bytes. Before Android 12 a track handed a
     * stream undecoded starts only once its buffer is full, and the core reads no more than a
     * second and a half or so ahead of a clock that has not started: a buffer that holds more
     * of the stream than that never starts, and the film stands still. So it is sized for
     * what streams carry, not for the most they could: a quarter of a second of Dolby Digital
     * at its highest rate (640 kb/s); half a second of Dolby Digital Plus at 768 kb/s, the
     * usual rate of Dolby Atmos, which is a second at 384 kb/s, the usual rate of 5.1. Faster
     * streams get less time in it, as much as other players give them.
     */
    private fun encodedBuffer(encoding: Int): Int = when (encoding) {
        AudioFormat.ENCODING_AC3 -> 20_000
        else -> 48_000
    }

    /** The channel counts a track is opened with, in the order tried. */
    private fun counts(encoding: Int, channels: Int): List<Int> = when {
        encoding == AudioFormat.ENCODING_PCM_FLOAT -> listOf(channels)
        // A stream with Atmos is objects, not channels: it is offered as the widest bed the
        // output takes.
        encoding == AudioFormat.ENCODING_E_AC3_JOC -> listOf(8, 6)
        channels in 3..5 -> listOf(6)
        channels == 7 -> listOf(8)
        else -> listOf(channels)
    }

    /**
     * Whether what is connected says now that it takes this stream undecoded, in a form
     * [open] would offer it in. Opens nothing: cheap enough to ask every few seconds.
     */
    @JvmStatic
    @Synchronized
    fun accepts(encoding: Int, sampleRate: Int, channels: Int): Boolean =
        counts(encoding, channels).any { takes(encoding, sampleRate, it) }

    /**
     * Open the track. [encoding] is AudioFormat's number: ENCODING_PCM_FLOAT for decoded
     * sound, or the stream's own to hand it on undecoded, which succeeds only where what is
     * connected says it takes it ([force]: try all the same). Returns the track's number
     * times 256 plus the number of channels it was opened with, or 0 when there is no such
     * output.
     */
    @JvmStatic
    @Synchronized
    fun open(encoding: Int, sampleRate: Int, channels: Int, force: Boolean): Int {
        track?.release()
        track = null
        val plain = encoding == AudioFormat.ENCODING_PCM_FLOAT
        for (count in counts(encoding, channels)) {
            if (!plain && !force && !takes(encoding, sampleRate, count)) continue
            val made = try {
                val wanted = format(encoding, sampleRate, count)
                val size = if (plain) {
                    // Half a second: the core reads the file and feeds this in one thread.
                    maxOf(
                        sampleRate * count * 4 / 2,
                        AudioTrack.getMinBufferSize(sampleRate, mask(count), encoding),
                    )
                } else {
                    encodedBuffer(encoding)
                }
                AudioTrack.Builder()
                    .setAudioAttributes(attributes)
                    .setAudioFormat(wanted)
                    .setTransferMode(AudioTrack.MODE_STREAM)
                    .setBufferSizeInBytes(size)
                    .build()
            } catch (e: Exception) {
                Log.i(TAG, "Sound:   no output for encoding $encoding, $count channels at $sampleRate Hz ($e)")
                null
            }
            if (made != null && made.state == AudioTrack.STATE_INITIALIZED) {
                track = made
                number += 1
                return number * 256 + count
            }
            made?.release()
        }
        return 0
    }

    /**
     * Hand over [size] bytes of [data] from [offset]. Returns how many the track took, which
     * is fewer when it is full, or a negative number when the track has died.
     */
    @JvmStatic
    @Synchronized
    fun write(id: Int, data: ByteBuffer, offset: Int, size: Int): Int {
        val track = track(id) ?: return -1
        data.limit(offset + size)
        data.position(offset)
        return track.write(data, size, AudioTrack.WRITE_NON_BLOCKING)
    }

    @JvmStatic
    @Synchronized
    fun play(id: Int) {
        try {
            track(id)?.play()
        } catch (e: IllegalStateException) {
            Log.w(TAG, "Sound:   the track would not start ($e)")
        }
    }

    @JvmStatic
    @Synchronized
    fun pause(id: Int) {
        try {
            track(id)?.pause()
        } catch (e: IllegalStateException) {
            Log.w(TAG, "Sound:   the track would not pause ($e)")
        }
    }

    /** Throw away what the track holds. It must be paused: the core pauses it first. */
    @JvmStatic
    @Synchronized
    fun flush(id: Int) {
        track(id)?.flush()
    }

    @JvmStatic
    @Synchronized
    fun release(id: Int) {
        if (id != number) return
        track?.release()
        track = null
    }

    @JvmStatic
    @Synchronized
    fun volume(id: Int, gain: Float) {
        track(id)?.setVolume(gain)
    }

    /**
     * Where playback is. Fills [out] with: a frame and how many nanoseconds ago it was heard
     * (both -1 while the track has no timestamp to give), the frames the track has taken from
     * its buffer, and how often it has run dry. False when there is no track.
     */
    @JvmStatic
    @Synchronized
    fun position(id: Int, out: LongArray): Boolean {
        val track = track(id) ?: return false
        if (track.getTimestamp(stamp)) {
            out[0] = stamp.framePosition
            out[1] = System.nanoTime() - stamp.nanoTime
        } else {
            out[0] = -1
            out[1] = -1
        }
        // The count is 32 bits wide and wraps: read as unsigned.
        out[2] = track.playbackHeadPosition.toLong() and 0xFFFFFFFFL
        out[3] = track.underrunCount.toLong()
        return true
    }

    /** What the track plays through, as the system names it. */
    @JvmStatic
    @Synchronized
    fun name(id: Int): String {
        val device = track(id)?.routedDevice ?: return ""
        val kind = when (device.type) {
            AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> L("the television's speakers", "динамики телевизора")
            AudioDeviceInfo.TYPE_HDMI -> "HDMI"
            AudioDeviceInfo.TYPE_HDMI_ARC -> "HDMI ARC"
            AudioDeviceInfo.TYPE_BLUETOOTH_A2DP -> "Bluetooth"
            AudioDeviceInfo.TYPE_LINE_DIGITAL -> L("the digital output", "цифровой выход")
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET -> L("headphones", "наушники")
            else -> if (Build.VERSION.SDK_INT >= 31 && device.type == AudioDeviceInfo.TYPE_HDMI_EARC) "HDMI eARC" else ""
        }
        val product = device.productName?.toString().orEmpty()
        return when {
            kind.isEmpty() -> product
            product.isEmpty() || product == Build.MODEL -> kind
            else -> "$kind ($product)"
        }
    }
}
