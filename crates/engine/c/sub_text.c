#include "sub_text.h"

#include <libavutil/avstring.h>
#include <libavutil/common.h>
#include <libavutil/intreadwrite.h>

#define NOT_A_CHARACTER 0xFFFD

// Windows-1251 from 0x80 to 0xBF. From 0xC0 on it is the alphabet in order, from U+0410.
static const uint16_t CP1251[64] = {
    0x0402, 0x0403, 0x201A, 0x0453, 0x201E, 0x2026, 0x2020, 0x2021,
    0x20AC, 0x2030, 0x0409, 0x2039, 0x040A, 0x040C, 0x040B, 0x040F,
    0x0452, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    NOT_A_CHARACTER, 0x2122, 0x0459, 0x203A, 0x045A, 0x045C, 0x045B, 0x045F,
    0x00A0, 0x040E, 0x045E, 0x0408, 0x00A4, 0x0490, 0x00A6, 0x00A7,
    0x0401, 0x00A9, 0x0404, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x0407,
    0x00B0, 0x00B1, 0x0406, 0x0456, 0x0491, 0x00B5, 0x00B6, 0x00B7,
    0x0451, 0x2116, 0x0454, 0x00BB, 0x0458, 0x0405, 0x0455, 0x0457,
};

// Windows-1252 from 0x80 to 0x9F. From 0xA0 on it is Unicode's own first page.
static const uint16_t CP1252[32] = {
    0x20AC, NOT_A_CHARACTER, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021,
    0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, NOT_A_CHARACTER, 0x017D, NOT_A_CHARACTER,
    NOT_A_CHARACTER, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, NOT_A_CHARACTER, 0x017E, 0x0178,
};

// The character at `*text`, which is moved past it, or -1 where there is no UTF-8 one, with
// `*text` moved past one byte. What FFmpeg takes for UTF-8 in subtitles is taken for it here:
// such text must go to it as it is.
static int32_t next_character(const uint8_t **text, const uint8_t *end)
{
    const uint8_t *from = *text;
    int32_t code;
    if (av_utf8_decode(&code, text, end, AV_UTF8_FLAG_ACCEPT_NON_CHARACTERS) >= 0)
        return code;
    *text = from + 1;
    return -1;
}

static bool ascii_letter(uint8_t c)
{
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z');
}

// A letter in Windows-1251: the Russian alphabet, and what Ukrainian and Belarusian add to it.
// In Windows-1252 nearly all of these are letters as well, or stand apart from words.
static bool high_letter(uint8_t c)
{
    return c >= 0xC0 || c == 0xA8 || c == 0xB8 || c == 0xAA || c == 0xBA || c == 0xAF || c == 0xBF ||
           c == 0xB2 || c == 0xB3 || c == 0xA1 || c == 0xA2 || c == 0xA5 || c == 0xB4;
}

struct bsv_text_look bsv_text_look(const uint8_t *text, int len)
{
    struct bsv_text_look look = { 0 };
    const uint8_t *end = text + len;
    for (const uint8_t *at = text; at < end;) {
        int32_t code = next_character(&at, end);
        if (code < 0)
            look.strays++;
        else if (code >= 0x80)
            look.sequences++;
    }
    // A word in Cyrillic has no ASCII letters in it; in the languages of Western Europe a
    // letter with a mark mostly stands among them.
    for (int i = 0; i + 1 < len; i++) {
        bool high = high_letter(text[i]), next = high_letter(text[i + 1]);
        // The letter of a line break written `\N` belongs to no word.
        bool break_mark = i > 0 && text[i - 1] == '\\';
        if (high && next)
            look.cyrillic++;
        else if ((high && ascii_letter(text[i + 1])) || (next && ascii_letter(text[i]) && !break_mark))
            look.latin++;
    }
    return look;
}

bool bsv_text_is_8bit(const struct bsv_text_look *look)
{
    // Letters of an 8-bit set hardly ever fall together into a UTF-8 character. A UTF-8 text
    // with a letter cut in half has all its other letters whole.
    return look->strays > look->sequences;
}

enum bsv_charset bsv_text_8bit_set(const struct bsv_text_look *look)
{
    return look->cyrillic > look->latin ? BSV_CHARSET_CP1251 : BSV_CHARSET_CP1252;
}

enum bsv_charset bsv_text_file_charset(const uint8_t *text, int len)
{
    if (len >= 2 && text[0] == 0xFF && text[1] == 0xFE)
        return BSV_CHARSET_UTF16LE;
    if (len >= 2 && text[0] == 0xFE && text[1] == 0xFF)
        return BSV_CHARSET_UTF16BE;
    struct bsv_text_look look = bsv_text_look(text, len);
    if (!look.strays)
        return BSV_CHARSET_UTF8;
    return bsv_text_is_8bit(&look) ? bsv_text_8bit_set(&look) : BSV_CHARSET_UTF8_DAMAGED;
}

// The character of UTF-16 at `*text`, which is moved past it. Half of a pair is not one.
static uint32_t next_utf16(const uint8_t **text, const uint8_t *end, bool big)
{
    const uint8_t *at = *text;
    if (end - at < 2) {
        *text = end;
        return NOT_A_CHARACTER;
    }
    uint32_t code = big ? AV_RB16(at) : AV_RL16(at);
    *text = at + 2;
    if (code < 0xD800 || code > 0xDFFF)
        return code;
    uint32_t low = end - at < 4 ? 0 : big ? AV_RB16(at + 2) : AV_RL16(at + 2);
    if (code > 0xDBFF || low < 0xDC00 || low > 0xDFFF)
        return NOT_A_CHARACTER;
    *text = at + 4;
    return 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
}

int bsv_text_to_utf8(const uint8_t *text, int len, enum bsv_charset from, uint8_t *out)
{
    uint8_t *to = out;
    const uint8_t *end = text + len;
    while (text < end) {
        uint32_t code = *text;
        if (from == BSV_CHARSET_UTF8 || from == BSV_CHARSET_UTF8_DAMAGED) {
            int32_t read = next_character(&text, end);
            code = read < 0 ? NOT_A_CHARACTER : (uint32_t) read;
        } else if (from == BSV_CHARSET_UTF16LE || from == BSV_CHARSET_UTF16BE) {
            code = next_utf16(&text, end, from == BSV_CHARSET_UTF16BE);
        } else {
            text++;
            if (from == BSV_CHARSET_CP1251 && code >= 0x80)
                code = code >= 0xC0 ? code - 0xC0 + 0x0410 : CP1251[code - 0x80];
            else if (from == BSV_CHARSET_CP1252 && code >= 0x80 && code < 0xA0)
                code = CP1252[code - 0x80];
        }
        uint8_t byte;
        PUT_UTF8(code, byte, *to++ = byte;)
    }
    return (int) (to - out);
}
