// The character set of the subtitles inside a film, when they are not UTF-8.
//
// What is not UTF-8 is made UTF-8 before FFmpeg takes it to pieces. A file of subtitles is seen
// to before it comes here, in src/charset.rs, which knows many sets and guesses by all of the
// text. Here are the lines of a track inside a film, which come one at a time and are taken for
// Windows-1251 or Windows-1252.
//
// Not with FFmpeg's own means: it refuses 8-bit text line by line unless told the set
// (`sub_charenc`), and then needs iconv, which the libraries for Android are built without.
#ifndef BSV_SUB_TEXT_H
#define BSV_SUB_TEXT_H

#include <stdbool.h>
#include <stdint.h>

enum bsv_charset {
    BSV_CHARSET_UTF8,         // as it should be: nothing is to be done
    BSV_CHARSET_UTF8_DAMAGED, // UTF-8 with bytes in it that are not: those are replaced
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

// The text as UTF-8. `out` has room for three times `len`. Returns the length written.
int bsv_text_to_utf8(const uint8_t *text, int len, enum bsv_charset from, uint8_t *out);

#endif
