// Android: part of bsv.c. Subtitles in letters Roboto does not have.
//
// libass finds a font for such letters through a font provider, and has none for Android. This
// is one: Roboto for every letter it has, as before, and for each other letter the font the
// system itself would write it in. From Android 10 on the system is asked (AFontMatcher). On
// Android 9, where it cannot be, the font is looked for in the order of the system's own list,
// /system/etc/fonts.xml, which the Rust side reads (src/fonts.rs).
//
// A font is given to libass by its path, and FreeType maps the file instead of reading it: of
// the 20 to 32 MB that Chinese, Japanese and Korean take, only the parts used are in memory.
//
// The fonts are under a family name nothing else has. libass comes to that name only when the
// font a line asks for is missing or has not the letter, so a film's own fonts go first.

#include <android/font.h>
#include <dlfcn.h>
#include <ft2build.h>
#include FT_FREETYPE_H
#include <sys/system_properties.h>

// ---- From libass's libass/ass_fontselect.h, which it does not install -------------------------
//
// The functions are in the static library, which is built from the one version that
// scripts/android/build-libraries.sh names.
#if LIBASS_VERSION != 0x01705000
#error "compare what follows with the new libass's libass/ass_fontselect.h, then change the version here"
#endif

typedef struct font_provider ASS_FontProvider;

typedef struct {
    char **families;
    char **fullnames;
    char *postscript_name;
    char *extended_family;
    int n_family;
    int n_fullname;
    FT_Long style_flags;
    int weight;
    bool is_postscript;
} ASS_FontProviderMetaData;

typedef struct {
    size_t (*get_data)(void *font, unsigned char *data, size_t offset, size_t len);
    bool (*check_postscript)(void *font);
    bool (*check_glyph)(void *font, uint32_t code);
    void (*destroy_font)(void *font);
    void (*destroy_provider)(void *provider);
    void (*match_fonts)(void *provider, ASS_Library *lib, ASS_FontProvider *self, char *name);
    void (*get_substitutions)(void *provider, const char *name, ASS_FontProviderMetaData *meta);
    char *(*get_fallback)(void *provider, ASS_Library *lib, const char *family, uint32_t code);
    unsigned (*get_font_index)(void *font);
} ASS_FontProviderFuncs;

ASS_FontProvider *ass_create_font_provider(ASS_Renderer *renderer, ASS_FontProviderFuncs *funcs, void *data);
bool ass_font_provider_add_font(ASS_FontProvider *provider, ASS_FontProviderMetaData *meta, const char *path,
                                int index, void *font);
void ass_font_provider_free(ASS_FontProvider *provider);

// ---- The system's fonts ----------------------------------------------------------------------

#define DROID_FAMILY "the system's fonts"

// What the system chooses a font with, from Android 10 on. The player runs on Android 9 too,
// so these are looked up and not linked.
static struct {
    void *(*create)(void);
    void (*destroy)(void *matcher);
    void (*set_locales)(void *matcher, const char *tags);
    AFont *(*match)(const void *matcher, const char *family, const uint16_t *text, uint32_t len, uint32_t *run);
    const char *(*path)(const AFont *font);
    size_t (*index)(const AFont *font);
    void (*close)(AFont *font);
} g_droid_match;

// The system's list, where the system cannot be asked: filled once, before the first film.
static struct droid_listed {
    char *path;
    char *languages; // ",zh-Hant,zh-Bopo,"
    int index;
} *g_droid_listed;
static int g_droid_listed_count;

int bsv_android_wants_fonts(void)
{
    // `adb shell setprop debug.bsv.fonts listed` has the list used on any device, to try it.
    char how[PROP_VALUE_MAX] = "";
    __system_property_get("debug.bsv.fonts", how);
    void *lib = strcmp(how, "listed") ? dlopen("libandroid.so", RTLD_NOW) : NULL;
    if (!lib)
        return 1;
    *(void **) &g_droid_match.create = dlsym(lib, "AFontMatcher_create");
    *(void **) &g_droid_match.destroy = dlsym(lib, "AFontMatcher_destroy");
    *(void **) &g_droid_match.set_locales = dlsym(lib, "AFontMatcher_setLocales");
    *(void **) &g_droid_match.path = dlsym(lib, "AFont_getFontFilePath");
    *(void **) &g_droid_match.index = dlsym(lib, "AFont_getCollectionIndex");
    *(void **) &g_droid_match.close = dlsym(lib, "AFont_close");
    if (g_droid_match.create && g_droid_match.destroy && g_droid_match.set_locales && g_droid_match.path
        && g_droid_match.index && g_droid_match.close)
        *(void **) &g_droid_match.match = dlsym(lib, "AFontMatcher_match");
    return !g_droid_match.match;
}

void bsv_android_add_font(const char *path, int index, const char *languages)
{
    struct droid_listed *more = realloc(g_droid_listed, (g_droid_listed_count + 1) * sizeof(*more));
    if (!more)
        return;
    g_droid_listed = more;
    struct droid_listed *font = &more[g_droid_listed_count];
    *font = (struct droid_listed) { strdup(path), strdup(languages), index };
    if (font->path && font->languages) {
        g_droid_listed_count++;
    } else {
        free(font->path);
        free(font->languages);
    }
}

// ---- One renderer's fonts --------------------------------------------------------------------

#define DROID_FONTS 64 // more than any text is written in

struct droid_font {
    struct droid_fonts *in;
    char *path;
    int index;
    bool usable;
};

struct droid_fonts {
    ASS_FontProvider *provider;
    FT_Library ft;
    FT_Face own;    // Roboto
    FT_Face *faces; // the fonts of the system's list, each opened when it is first looked in
    bool *tried;
    // The letters Chinese, Japanese and Korean share are drawn in the shapes of this language:
    // the track's own, or when it names none, the one its text shows itself to be in.
    char letters[12];
    enum { DROID_UNSEEN, DROID_SHARED, DROID_KNOWN } language;
    struct droid_font used[DROID_FONTS]; // Roboto first
    int count;
    // For each character met so far, one more than the number of its font in `used`.
    uint8_t *of[0x110000 >> 8];
};

static bool droid_font_has(void *priv, uint32_t code)
{
    const struct droid_font *font = priv;
    const uint8_t *page = code < 0x110000 ? font->in->of[code >> 8] : NULL;
    int number = page ? page[code & 0xFF] : 0;
    // Roboto also stands for what no font has: the empty box is drawn from it, as before.
    return font == font->in->used ? number <= 1 : number == font - font->in->used + 1;
}

static void droid_font_gone(void *priv)
{
}

static void droid_hand_over(struct droid_fonts *f, struct droid_font *font)
{
    char *family = DROID_FAMILY;
    ASS_FontProviderMetaData meta = { .families = &family, .n_family = 1, .weight = 400 };
    if (f->provider && font->usable)
        ass_font_provider_add_font(f->provider, &meta, font->path, font->index, font);
}

// Where the system would take `code` from. False when it is in none of its fonts.
static bool droid_look(struct droid_fonts *f, uint32_t code, char *path, size_t path_len, int *index)
{
    // Made anew for each letter, which costs nothing to speak of: it is not to be passed to
    // another thread, and a gpu may be.
    void *matcher = g_droid_match.match ? g_droid_match.create() : NULL;
    if (matcher) {
        // Signs such as a heart as letters are, in one colour, and not as emoji.
        char tags[32];
        snprintf(tags, sizeof(tags), "%s%sund-Zsym", f->letters, f->letters[0] ? "," : "");
        g_droid_match.set_locales(matcher, tags);
        uint16_t text[2] = { (uint16_t) code };
        if (code >= 0x10000) {
            text[0] = (uint16_t) (0xD800 + ((code - 0x10000) >> 10));
            text[1] = (uint16_t) (0xDC00 + ((code - 0x10000) & 0x3FF));
        }
        uint32_t run = 0;
        AFont *font = g_droid_match.match(matcher, "sans-serif", text, code >= 0x10000 ? 2 : 1, &run);
        if (font) {
            snprintf(path, path_len, "%s", g_droid_match.path(font));
            *index = (int) g_droid_match.index(font);
            g_droid_match.close(font);
        }
        g_droid_match.destroy(matcher);
        return font != NULL;
    }
    // The fonts of the language first, then all of them in the list's order. Emoji and the
    // signs among them are looked for in the fonts of signs alone: emoji are coloured
    // pictures, which the list is given without, and to find that no other font has one, all
    // of its 140 files would have to be opened.
    bool sign = code >= 0x1F300 && code <= 0x1FAFF;
    char wanted[16];
    snprintf(wanted, sizeof(wanted), ",%s,", f->letters[0] && !sign ? f->letters : "und-Zsym");
    for (int pass = 0; pass < (sign ? 1 : 2); pass++) {
        for (int i = 0; f->faces && i < g_droid_listed_count; i++) {
            const struct droid_listed *listed = &g_droid_listed[i];
            bool of_the_language = strstr(listed->languages, wanted) != NULL;
            if (of_the_language != (pass == 0))
                continue;
            if (!f->tried[i]) {
                f->tried[i] = true;
                if (FT_New_Face(f->ft, listed->path, listed->index, &f->faces[i]))
                    f->faces[i] = NULL;
            }
            if (f->faces[i] && FT_Get_Char_Index(f->faces[i], code)) {
                snprintf(path, path_len, "%s", listed->path);
                *index = listed->index;
                return true;
            }
        }
    }
    return false;
}

// The number in `used` of the font for `code`, put there when it is new.
static int droid_font_for(struct droid_fonts *f, uint32_t code)
{
    char path[512];
    int index = 0;
    if (FT_Get_Char_Index(f->own, code) || !droid_look(f, code, path, sizeof(path), &index))
        return 0;
    for (int n = 0; n < f->count; n++) {
        if (f->used[n].index == index && !strcmp(f->used[n].path, path))
            return f->used[n].usable ? n : 0;
    }
    if (f->count == DROID_FONTS)
        return 0;
    struct droid_font *font = &f->used[f->count];
    *font = (struct droid_font) { .in = f, .path = strdup(path), .index = index };
    if (!font->path)
        return 0;
    // libass draws outlines: a font of coloured pictures would leave a gap in place of the box.
    FT_Face face;
    if (!FT_New_Face(f->ft, path, index, &face)) {
        font->usable = FT_IS_SCALABLE(face) && !FT_HAS_COLOR(face);
        FT_Done_Face(face);
    }
    droid_hand_over(f, font);
    f->count++;
    return font->usable ? f->count - 1 : 0;
}

static void droid_fonts_free(struct droid_fonts **fonts)
{
    struct droid_fonts *f = *fonts;
    *fonts = NULL;
    if (!f)
        return;
    if (f->provider)
        ass_font_provider_free(f->provider);
    for (int n = 0; n < f->count; n++)
        free(f->used[n].path);
    for (size_t p = 0; p < sizeof(f->of) / sizeof(f->of[0]); p++)
        free(f->of[p]);
    free(f->faces);
    free(f->tried);
    if (f->ft)
        FT_Done_FreeType(f->ft); // and every face opened with it
    free(f);
}

// Have `renderer` draw with these fonts, forgetting what it has chosen and drawn so far.
static void droid_fonts_give(struct droid_fonts *f, ASS_Renderer *renderer)
{
    static ASS_FontProviderFuncs funcs = { .check_glyph = droid_font_has, .destroy_font = droid_font_gone };
    if (f->provider)
        ass_font_provider_free(f->provider);
    ass_set_fonts(renderer, BSV_SUBTITLE_FONT_FILE, DROID_FAMILY, ASS_FONTPROVIDER_NONE, NULL, 1);
    f->provider = ass_create_font_provider(renderer, &funcs, NULL);
    for (int n = 0; n < f->count; n++)
        droid_hand_over(f, &f->used[n]);
}

// The fonts for a new renderer. NULL when even Roboto is not to be had: the renderer is then
// left with what libass does by itself.
static struct droid_fonts *droid_fonts_new(ASS_Renderer *renderer)
{
    struct droid_fonts *f = calloc(1, sizeof(*f));
    if (!f)
        return NULL;
    f->used[0] = (struct droid_font) { .in = f, .path = strdup(BSV_SUBTITLE_FONT_FILE), .usable = true };
    f->count = 1;
    if (!f->used[0].path || FT_Init_FreeType(&f->ft) || FT_New_Face(f->ft, BSV_SUBTITLE_FONT_FILE, 0, &f->own)) {
        droid_fonts_free(&f);
        return NULL;
    }
    if (g_droid_listed_count) {
        f->faces = calloc(g_droid_listed_count, sizeof(*f->faces));
        f->tried = calloc(g_droid_listed_count, sizeof(*f->tried));
        if (!f->tried) {
            free(f->faces);
            f->faces = NULL;
        }
    }
    // What libass has drawn it keeps, up to 192 MB unless told otherwise. A film in Chinese
    // or Japanese has some two thousand different letters, and a television little memory.
    ass_set_cache_limits(renderer, 0, 32);
    droid_fonts_give(f, renderer);
    return f;
}

// The language whose shapes the shared letters are drawn in, "" for whichever the system has
// first. What was chosen for another is chosen again.
static void droid_fonts_set_letters(struct droid_fonts *f, ASS_Renderer *renderer, const char *letters)
{
    if (!strcmp(f->letters, letters))
        return;
    snprintf(f->letters, sizeof(f->letters), "%s", letters);
    bool changed = false;
    for (uint32_t p = 0; p < sizeof(f->of) / sizeof(f->of[0]); p++) {
        for (uint32_t i = 0; f->of[p] && i < 256; i++) {
            if (f->of[p][i] > 1) {
                uint8_t number = (uint8_t) (droid_font_for(f, p << 8 | i) + 1);
                changed = changed || number != f->of[p][i];
                f->of[p][i] = number;
            }
        }
    }
    if (changed)
        droid_fonts_give(f, renderer);
}

// A track begins, in `letters` as far as the file says; "" when it does not. The same track
// begins again after each seek, and what its text has shown of it by then still holds.
static void droid_fonts_begin(struct droid_fonts *f, ASS_Renderer *renderer, const char *letters)
{
    if (!*letters)
        return;
    f->language = DROID_KNOWN;
    droid_fonts_set_letters(f, renderer, letters);
}

// The track is put away: the next may be in another language.
static void droid_fonts_end(struct droid_fonts *f)
{
    if (f)
        f->language = DROID_UNSEEN;
}

// Characters no font is looked for: those libass leaves out (marks of direction, choices
// between two forms of a letter) and those that mean nothing outside the font they were
// made for.
static bool droid_not_drawn(uint32_t code)
{
    return (code >= 0x200B && code <= 0x200F) || (code >= 0x202A && code <= 0x202E) || (code >= 0x2060 && code <= 0x206F)
        || (code >= 0xE000 && code <= 0xF8FF) || (code >= 0xFE00 && code <= 0xFE0F) || code == 0xFEFF || code == 0xFFFD
        || code >= 0xE0000;
}

// The next character of UTF-8 text; 0 at its end. A broken byte is passed over.
static uint32_t droid_next(const char **text)
{
    const unsigned char *s = (const unsigned char *) *text;
    while (*s) {
        int more = *s < 0x80 ? 0 : *s >= 0xF0 && *s < 0xF5 ? 3 : *s >= 0xE0 && *s < 0xF0 ? 2 : *s >= 0xC2 && *s < 0xE0 ? 1 : -1;
        uint32_t code = more <= 0 ? *s : *s & (0x3F >> more);
        s++;
        int i = 0;
        for (; i < more && (s[i] & 0xC0) == 0x80; i++)
            code = code << 6 | (s[i] & 0x3F);
        if (more >= 0 && i == more) {
            *text = (const char *) s + more;
            return code < 0x110000 ? code : 0xFFFD;
        }
    }
    *text = (const char *) s;
    return 0;
}

// Have a font ready for every letter of a line that is about to be given to `renderer`, as
// FFmpeg gives lines: "ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text".
static void droid_fonts_read(struct droid_fonts *f, ASS_Renderer *renderer, const char *line)
{
    const char *text = line;
    for (int i = 0; i < 8; i++) {
        const char *comma = strchr(text, ',');
        if (!comma)
            break;
        text = comma + 1;
    }
    if (f->language != DROID_KNOWN) {
        const char *seen = NULL;
        const char *at = text;
        for (uint32_t code; !(seen && *seen) && (code = droid_next(&at));) {
            // What is said, and not what is said of it: a font may have a Japanese name.
            const char *closed = code == '{' ? strchr(at, '}') : NULL;
            if (closed)
                at = closed + 1;
            // The middle dot among the kana is used in Chinese as well.
            else if ((code >= 0x3041 && code <= 0x30FF && code != 0x30FB) || (code >= 0xFF66 && code <= 0xFF9D))
                seen = "ja";
            else if ((code >= 0xAC00 && code <= 0xD7A3) || (code >= 0x1100 && code <= 0x11FF)
                     || (code >= 0x3131 && code <= 0x318E))
                seen = "ko";
            else if ((code >= 0x3400 && code <= 0x9FFF) || (code >= 0x20000 && code <= 0x3FFFF))
                seen = "";
        }
        if (seen && (*seen || f->language == DROID_UNSEEN)) {
            f->language = *seen ? DROID_KNOWN : DROID_SHARED;
            droid_fonts_set_letters(f, renderer, seen);
        }
    }
    for (uint32_t code; (code = droid_next(&text));) {
        if (code < 0x80 || droid_not_drawn(code))
            continue;
        uint8_t **page = &f->of[code >> 8];
        if (!*page && !(*page = calloc(256, 1)))
            continue;
        if (!(*page)[code & 0xFF])
            (*page)[code & 0xFF] = (uint8_t) (droid_font_for(f, code) + 1);
    }
}
