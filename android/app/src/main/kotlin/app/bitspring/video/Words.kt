package app.bitspring.video

import java.util.Locale

/** Everything the interface says is said in English or Russian, by the system's language. */
private val russian = Locale.getDefault().language == "ru"

fun L(en: String, ru: String): String = if (russian) ru else en

object Words {
    /** "1:52:40", "38:12". */
    fun clock(seconds: Double): String {
        if (!seconds.isFinite() || seconds < 0) return "0:00"
        val whole = seconds.toLong()
        val hours = whole / 3600
        val minutes = whole / 60 % 60
        val rest = whole % 60
        return if (hours > 0) "%d:%02d:%02d".format(hours, minutes, rest) else "%d:%02d".format(minutes, rest)
    }

    /** "14 min left", "1 h 20 min left". */
    fun left(seconds: Double): String {
        val minutes = (seconds / 60).toLong().coerceAtLeast(1)
        val hours = minutes / 60
        val amount = when {
            hours == 0L -> L("$minutes min", "$minutes мин")
            minutes % 60 == 0L -> L("$hours h", "$hours ч")
            else -> L("$hours h ${minutes % 60} min", "$hours ч ${minutes % 60} мин")
        }
        return L("$amount left", "осталось $amount")
    }

    /** "1×", "1.25×". */
    fun speed(speed: Double): String = trimmed(speed) + "×"

    fun trimmed(value: Double): String =
        "%.2f".format(Locale.ROOT, value).trimEnd('0').trimEnd('.')

    private val languages = mapOf(
        "rus" to ("Russian" to "Русский"), "ru" to ("Russian" to "Русский"),
        "eng" to ("English" to "Английский"), "en" to ("English" to "Английский"),
        "jpn" to ("Japanese" to "Японский"), "ja" to ("Japanese" to "Японский"),
        "ukr" to ("Ukrainian" to "Украинский"), "uk" to ("Ukrainian" to "Украинский"),
        "deu" to ("German" to "Немецкий"), "ger" to ("German" to "Немецкий"), "de" to ("German" to "Немецкий"),
        "fra" to ("French" to "Французский"), "fre" to ("French" to "Французский"), "fr" to ("French" to "Французский"),
        "spa" to ("Spanish" to "Испанский"), "es" to ("Spanish" to "Испанский"),
        "ita" to ("Italian" to "Итальянский"), "it" to ("Italian" to "Итальянский"),
        "por" to ("Portuguese" to "Португальский"), "pt" to ("Portuguese" to "Португальский"),
        "kor" to ("Korean" to "Корейский"), "ko" to ("Korean" to "Корейский"),
        "zho" to ("Chinese" to "Китайский"), "chi" to ("Chinese" to "Китайский"), "zh" to ("Chinese" to "Китайский"),
        "pol" to ("Polish" to "Польский"), "pl" to ("Polish" to "Польский"),
        "tur" to ("Turkish" to "Турецкий"), "tr" to ("Turkish" to "Турецкий"),
        "kat" to ("Georgian" to "Грузинский"), "geo" to ("Georgian" to "Грузинский"), "ka" to ("Georgian" to "Грузинский"),
    )

    /** A language by its code as files write it ("rus", "en"); the code itself when unknown. */
    fun language(code: String): String {
        val known = languages[code.lowercase()] ?: return code
        return L(known.first, known.second)
    }

    /** "5.1", "7.1", "stereo": a channel layout as people say it. */
    fun layout(layout: String, channels: Int): String = when {
        layout.startsWith("7.1") -> "7.1"
        layout.startsWith("5.1") -> "5.1"
        layout == "stereo" || channels == 2 -> L("stereo", "стерео")
        layout == "mono" || channels == 1 -> L("mono", "моно")
        layout.isNotEmpty() -> layout
        else -> L("$channels channels", "каналов: $channels")
    }

    /** What a sound codec is called on a box: "Dolby Digital Plus", "DTS-HD MA", "AAC". */
    fun soundKind(codec: String, profile: String): String {
        val atmos = profile.contains("Atmos")
        val name = when (codec) {
            "eac3" -> "Dolby Digital Plus"
            "ac3" -> "Dolby Digital"
            "truehd" -> "Dolby TrueHD"
            "dts" -> if (profile.startsWith("DTS")) profile else "DTS"
            else -> codec.uppercase()
        }
        return if (atmos) L("$name with Atmos", "$name с Atmos") else name
    }

    private val brackets = Regex("""\s*\[[^\]]*]""")
    private val made = Regex(
        """(?i)(^|[ ._(\-])(2160p|1080[pi]|720p|576p|480p|4k|uhd|web[- .]?dl|web[- .]?rip|blu[- .]?ray|bdrip|bdremux|remux|hdtv|dvdrip|hdr10\+?|hdr|dovi|hevc|[xh][. ]?26[45]|av1|10[- ]?bit)($|[ ._)\-])""",
    )

    /**
     * A file's name as people would say the film's: without the ending, without what a
     * release adds about how it was made ("[2160p WEB-DL DV HDR10]", ".1080p.BluRay.x264"),
     * and with spaces where a name was written with dots.
     */
    fun film(name: String): String {
        var text = title(name).replace(brackets, " ")
        if (!text.contains(' ')) text = text.replace('.', ' ').replace('_', ' ')
        made.find(text)?.let { found -> if (found.range.first >= 3) text = text.substring(0, found.range.first) }
        text = text.trim(' ', '-', '.', '_', '(').replace(Regex("""\s+"""), " ")
        return text.ifEmpty { title(name) }
    }

    /**
     * What the names of a folder's films begin with alike, up to the end of a word: the
     * series' name, when they are its episodes. Empty when they share nothing worth leaving out.
     */
    fun shared(names: List<String>): String {
        if (names.size < 2) return ""
        var common = names.first()
        for (name in names) common = common.commonPrefixWith(name)
        // Not through the middle of a number or a word: "Episode 1" and "Episode 12" share "Episode ".
        while (common.isNotEmpty() && common.last().isLetterOrDigit()) common = common.dropLast(1)
        return if (common.trim(' ', '-', '.', '_').length >= 4 && names.all { it.length > common.length }) common else ""
    }

    /** "4K", "1080p": how large a picture is, as it is written on a box. */
    fun size(width: Int, height: Int): String = when {
        width >= 3800 || height >= 2100 -> "4K"
        width >= 1900 || height >= 1000 -> "1080p"
        width >= 1200 || height >= 700 -> "720p"
        height > 0 -> "${height}p"
        else -> ""
    }

    /** "Dolby Vision", "HDR10", "HLG"; nothing for a picture of the ordinary range. */
    fun range(range: String): String = when (range) {
        "dolby-vision" -> "Dolby Vision"
        "hdr10" -> "HDR10"
        "hlg" -> "HLG"
        else -> ""
    }

    /** "27 min", "1 h 52 min": how long a film is. */
    fun length(seconds: Double): String {
        if (!seconds.isFinite() || seconds < 30) return ""
        val minutes = Math.round(seconds / 60)
        return when {
            minutes < 60 -> L("$minutes min", "$minutes мин")
            minutes % 60 == 0L -> L("${minutes / 60} h", "${minutes / 60} ч")
            else -> L("${minutes / 60} h ${minutes % 60} min", "${minutes / 60} ч ${minutes % 60} мин")
        }
    }

    /** A file's name as a title: without the folder and the ending. */
    fun title(name: String): String = name.substringAfterLast('/').substringBeforeLast('.', name)
}
