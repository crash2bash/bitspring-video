// The character set of subtitles that are not UTF-8.
//
// A subtitle file is UTF-16, which begins with a byte order mark, or UTF-8, or, an older one,
// in one of the 8-bit sets of Windows, and does not say in which. What is not UTF-8 is told
// apart here and made UTF-8 before FFmpeg takes it to pieces.
//
// Not with FFmpeg's own means. It refuses 8-bit text line by line unless told the set
// (`sub_charenc`), and then needs iconv, which the libraries for Android are built without. It
// does read UTF-16, but loses part of the first letter of a line when that is not an ASCII one
// (ff_text_peek_r8 keeps one byte of it), and then refuses the line as well.
#ifndef BSV_SUB_TEXT_H
#define BSV_SUB_TEXT_H

#include <stdbool.h>
#include <stdint.h>

enum bsv_charset {
    BSV_CHARSET_UTF8,         // as it should be: nothing is to be done
    BSV_CHARSET_UTF8_DAMAGED, // UTF-8 with bytes in it that are not: those are replaced
    BSV_CHARSET_UTF16LE,
    BSV_CHARSET_UTF16BE,
    BSV_CHARSET_CP1251,       // Windows Cyrillic
    BSV_CHARSET_CP1252,       // Windows Western European
};

// What a piece of text is like.
struct bsv_text_look {
    int64_t sequences; // characters written as UTF-8 writes those beyond ASCII
    int64_t strays;    // bytes that UTF-8 has no such place for
    int64_t cyrillic;  // taken as 8-bit text: letters beyond ASCII side by side
    int64_t latin;     // ...and beside an ASCII letter
};

struct bsv_text_look bsv_text_look(const uint8_t *text, int len);
// Whether what was looked at is written in an 8-bit set, rather than UTF-8, whole or damaged.
bool bsv_text_is_8bit(const struct bsv_text_look *look);
// Which 8-bit set, for text that is in one.
enum bsv_charset bsv_text_8bit_set(const struct bsv_text_look *look);
// What a whole file of text is written in, by its byte order mark or else by all of it.
enum bsv_charset bsv_text_file_charset(const uint8_t *text, int len);

// The text as UTF-8. `out` has room for three times `len`. Returns the length written.
int bsv_text_to_utf8(const uint8_t *text, int len, enum bsv_charset from, uint8_t *out);

#endif
