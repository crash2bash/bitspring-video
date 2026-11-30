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
import java.security.SecureRandom

/**
 * The person's computers on the home network that serve their films (the player there, with
 * folders shared: `crates/player/src/share.rs`). A television finds them by asking the network
 * who is there, asks once to be let in, and from then on lists their folders and plays what is
 * in them.
 *
 * Everything here waits on the network: call it off the main thread.
 */
class Computers(context: Context) {
    /** A computer that answered: who it says it is, and where. */
    data class Found(val id: String, val name: String, val host: String, val port: Int)

    data class Entry(val name: String, val path: String, val folder: Boolean)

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

    fun forget(computer: Found) = keys.edit().remove(computer.id).apply()

    /** The id of the computer this key was given by, if any. */
    fun owner(key: String): String? = keys.all.entries.firstOrNull { it.value == key }?.key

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
            if (connection.responseCode == 200) connection.inputStream.bufferedReader().use { it.readText() } else null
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

    /** What a folder of [computer] holds ([path] as its listing gave it; empty: the folders it shares). Null when it does not answer, or no longer lets this television in. */
    fun list(computer: Found, key: String, path: String): Listing? {
        val answer = get(computer, "/$key/list" + if (path.isEmpty()) "" else "/$path") ?: return null
        val json = runCatching { JSONObject(answer) }.getOrNull() ?: return null
        val entries = json.optJSONArray("entries") ?: return null
        return Listing(
            json.optString("name"),
            List(entries.length()) { index ->
                val entry = entries.getJSONObject(index)
                Entry(entry.optString("name"), entry.optString("path"), entry.optBoolean("folder"))
            },
        )
    }

    /** The address a film of [computer] is played from. */
    fun address(computer: Found, key: String, path: String): String = "http://${computer.host}:${computer.port}/$key/file/$path"

    companion object {
        private const val ASK_PORT = 47810
        private const val QUESTION = "BitSpring Video?"
        private val random = SecureRandom()

        /** A code for the person to compare: four figures. */
        fun code(): String = "%04d".format(random.nextInt(10000))

        /** A number of this television's own making, by which it asks again about the same request. */
        fun nonce(): String = ByteArray(8).also(random::nextBytes).joinToString("") { "%02x".format(it) }
    }
}
