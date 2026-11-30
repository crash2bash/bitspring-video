package app.bitspring.video

import android.content.Context
import android.os.Build
import android.provider.Settings
import org.json.JSONObject
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.SocketTimeoutException
import java.net.URL
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * The person's computers on the home network that serve their films (the player there, with
 * folders shared: `crates/player/src/share.rs`). A television finds them by asking the network
 * who is there, asks once to be let in, and from then on lists their folders and plays what is
 * in them.
 *
 * Anyone on the network can answer in a computer's name, so a computer is never taken at its
 * word. The key this television was given when it was let in is not sent again: the computer
 * is first made to prove that it holds the key ([enter]), by a keyed sum over a number of
 * this television's making, one of its own and the address it is being spoken to at. What is
 * then asked by is a pass worked out from the same things, which is of use only at that
 * address and for some hours.
 *
 * Everything here waits on the network: call it off the main thread.
 */
class Computers(context: Context) {
    /** A computer that answered: who it says it is, and where. */
    data class Found(val id: String, val name: String, val host: String, val port: Int)

    data class Entry(val name: String, val path: String, val folder: Boolean, val size: Long = 0)

    data class Listing(val name: String, val entries: List<Entry>)

    /** How an asking to be let in stands. */
    sealed interface Asked {
        data object Waiting : Asked
        data object Refused : Asked

        /** The computer is asking its person about another television: try again in a while. */
        data object Busy : Asked
        data object Unreachable : Asked
        data class Allowed(val key: String) : Asked
    }

    /** The keys of the computers that have let this television in, by the computer's id. */
    private val keys = context.getSharedPreferences("computers", Context.MODE_PRIVATE)

    /** What this television is called, for the person at the computer to recognise. */
    val name: String = (Settings.Global.getString(context.contentResolver, "device_name") ?: Build.MODEL).take(48)

    fun key(computer: Found): String? = keys.getString(computer.id, null)

    fun remember(computer: Found, key: String) = keys.edit().putString(computer.id, key).apply()

    fun forget(computer: Found) {
        keys.edit().remove(computer.id).apply()
        synchronized(passes) { passes.remove(computer.id) }
    }

    /** What a computer that has proved itself is asked by, and where it proved itself. */
    private data class Pass(val host: String, val port: Int, val token: String)

    private val passes = HashMap<String, Pass>()

    /**
     * Have [computer] prove that it is the one that let this television in, and work out the
     * pass to ask it by. Null when this television was never let in there, when it does not
     * answer, or when what answers in its name does not hold the key.
     */
    private fun enter(computer: Found, again: Boolean = false): Pass? {
        val key = key(computer) ?: return null
        synchronized(passes) {
            val held = passes[computer.id]
            if (!again && held != null && held.host == computer.host && held.port == computer.port) return held
        }
        val mine = ByteArray(16).also(random::nextBytes).joinToString("") { "%02x".format(it) }
        val answer = get(computer, "/prove?t=${keyed(key, "television").take(16)}&n=$mine") ?: return null
        val json = runCatching { JSONObject(answer) }.getOrNull() ?: return null
        val theirs = json.optString("number")
        val proof = json.optString("proof")
        if (theirs.length != 32 || !theirs.all { it.isLetterOrDigit() }) return null
        val at = "${computer.host}:${computer.port}"
        val expected = keyed(key, "computer\n$mine\n$theirs\n$at")
        // Compared whole, in the same time whichever figure differs.
        if (!MessageDigest.isEqual(expected.toByteArray(), proof.toByteArray())) return null
        val pass = Pass(computer.host, computer.port, keyed(key, "pass\n$mine\n$theirs\n$at").take(32))
        synchronized(passes) { passes[computer.id] = pass }
        return pass
    }

    /** Ask the network who serves films, and wait a moment for the answers. */
    fun search(): List<Found> {
        val found = LinkedHashMap<String, Found>()
        try {
            DatagramSocket().use { socket ->
                socket.broadcast = true
                socket.soTimeout = 250
                val question = QUESTION.toByteArray()
                for (address in broadcasts()) {
                    runCatching { socket.send(DatagramPacket(question, question.size, address, ASK_PORT)) }
                }
                val buffer = ByteArray(512)
                val until = System.nanoTime() + 700_000_000L
                while (System.nanoTime() < until) {
                    val packet = DatagramPacket(buffer, buffer.size)
                    try {
                        socket.receive(packet)
                    } catch (e: SocketTimeoutException) {
                        continue
                    }
                    // Only a computer of a private network is one of the person's own.
                    if (!packet.address.isSiteLocalAddress && !packet.address.isLinkLocalAddress) continue
                    val answer = runCatching { JSONObject(String(packet.data, 0, packet.length)) }.getOrNull() ?: continue
                    val id = answer.optString("id")
                    val port = answer.optInt("port")
                    if (id.length != 16 || port !in 1..65535) continue
                    val host = packet.address.hostAddress ?: continue
                    found[id] = Found(id, answer.optString("name").take(64).ifBlank { host }, host, port)
                }
            }
        } catch (e: Exception) {
            // No network: nobody is there.
        }
        return found.values.toList()
    }

    /** Where a question to everyone on each of this television's networks is sent. */
    private fun broadcasts(): List<InetAddress> {
        val all = mutableListOf<InetAddress>()
        runCatching {
            for (network in NetworkInterface.getNetworkInterfaces()) {
                if (!network.isUp || network.isLoopback) continue
                for (address in network.interfaceAddresses) address.broadcast?.let(all::add)
            }
        }
        if (all.isEmpty()) all += InetAddress.getByName("255.255.255.255")
        return all
    }

    private fun get(computer: Found, path: String): String? = try {
        val connection = URL("http://${computer.host}:${computer.port}$path").openConnection() as HttpURLConnection
        connection.connectTimeout = 3000
        connection.readTimeout = 5000
        connection.instanceFollowRedirects = false
        try {
            if (connection.responseCode == 200) connection.inputStream.use { read(it, MOST_TEXT) }?.toString(Charsets.UTF_8) else null
        } finally {
            connection.disconnect()
        }
    } catch (e: Exception) {
        null
    }

    /**
     * Ask [computer] to let this television in, or ask again how that stands: the same
     * [nonce] and [code] each time, until the person there has answered.
     */
    fun ask(computer: Found, nonce: String, code: String): Asked {
        val called = URLEncoder.encode(name, "UTF-8").replace("+", "%20")
        val answer = get(computer, "/pair?i=$nonce&c=$code&n=$called") ?: return Asked.Unreachable
        val json = runCatching { JSONObject(answer) }.getOrNull() ?: return Asked.Unreachable
        return when (json.optString("state")) {
            "allowed" -> json.optString("key").takeIf { it.length == 32 }?.let { Asked.Allowed(it) } ?: Asked.Refused
            "waiting" -> Asked.Waiting
            "busy", "later" -> Asked.Busy
            else -> Asked.Refused
        }
    }

    /**
     * What a folder of [computer] holds ([path] as its listing gave it; empty: the folders it
     * shares). Null when it does not answer, does not prove itself, or no longer lets this
     * television in.
     */
    fun list(computer: Found, path: String): Listing? {
        val where = "/list" + if (path.isEmpty()) "" else "/$path"
        var pass = enter(computer) ?: return null
        var answer = get(computer, "/${computer.id}/${pass.token}$where")
        if (answer == null) {
            // A pass lasts some hours, and not past the computer's player being started again.
            pass = enter(computer, again = true) ?: return null
            answer = get(computer, "/${computer.id}/${pass.token}$where")
        }
        val json = runCatching { JSONObject(answer ?: return null) }.getOrNull() ?: return null
        val entries = json.optJSONArray("entries") ?: return null
        return Listing(
            json.optString("name"),
            List(entries.length()) { index ->
                val entry = entries.getJSONObject(index)
                Entry(entry.optString("name"), entry.optString("path"), entry.optBoolean("folder"), entry.optLong("size"))
            },
        )
    }

    /**
     * What a film of [computer] is, as JSON (see [Core.glance]), with a frame of it written
     * to [picture]: at [at] seconds, or where one is usually taken. The computer makes both.
     * Null when it does not answer or prove itself, or the file is no film it can read.
     */
    fun glance(computer: Found, path: String, at: Double?, picture: java.io.File): String? {
        val pass = enter(computer) ?: return null
        val time = if (at != null) "?t=${at.toLong()}" else ""
        val about = get(computer, "/${computer.id}/${pass.token}/about/$path$time") ?: return null
        return try {
            val connection = URL("http://${pass.host}:${pass.port}/${computer.id}/${pass.token}/still/$path$time")
                .openConnection() as HttpURLConnection
            connection.connectTimeout = 3000
            connection.readTimeout = 8000
            connection.instanceFollowRedirects = false
            try {
                if (connection.responseCode != 200) return null
                // A frame is some hundreds of kilobytes: what goes on past a few megabytes is
                // not one, and is not waited for or kept.
                val bytes = connection.inputStream.use { read(it, MOST_PICTURE) } ?: return null
                val partial = java.io.File(picture.path + ".part")
                partial.writeBytes(bytes)
                if (!partial.renameTo(picture)) {
                    partial.delete()
                    return null
                }
                about
            } finally {
                connection.disconnect()
            }
        } catch (e: Exception) {
            null
        }
    }

    /**
     * The address a film of [computer] is played from, [path] as its listing gave it. Null
     * when the computer does not prove itself. With [fresh], by a pass made now: for a film
     * that may take hours.
     */
    fun address(computer: Found, path: String, fresh: Boolean = false): String? {
        val pass = enter(computer, again = fresh) ?: return null
        return "http://${pass.host}:${pass.port}/${computer.id}/${pass.token}/file/$path"
    }

    companion object {
        /** The most that is read of an answer in words (a folder of thousands of files), and of a frame. */
        private const val MOST_TEXT = 4 * 1024 * 1024
        private const val MOST_PICTURE = 6 * 1024 * 1024

        /** What a stream holds, up to [most] bytes; null when it holds more than that. */
        private fun read(from: java.io.InputStream, most: Int): ByteArray? {
            val all = java.io.ByteArrayOutputStream()
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val count = from.read(buffer)
                if (count < 0) return all.toByteArray()
                if (all.size() + count > most) return null
                all.write(buffer, 0, count)
            }
        }

        private const val ASK_PORT = 47810
        private const val QUESTION = "BitSpring Video?"
        private val random = SecureRandom()

        /** A sum of [text] that only a holder of [key] can make (HMAC-SHA-256), in hex. */
        fun keyed(key: String, text: String): String {
            val mac = Mac.getInstance("HmacSHA256")
            mac.init(SecretKeySpec(key.toByteArray(), "HmacSHA256"))
            return mac.doFinal(text.toByteArray()).joinToString("") { "%02x".format(it) }
        }

        /** A code for the person to compare: four figures. */
        fun code(): String = "%04d".format(random.nextInt(10000))

        /** A number of this television's own making, by which it asks again about the same request. */
        fun nonce(): String = ByteArray(8).also(random::nextBytes).joinToString("") { "%02x".format(it) }
    }
}
