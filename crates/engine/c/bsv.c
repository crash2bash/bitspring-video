#if defined(__APPLE__)
#define VK_USE_PLATFORM_METAL_EXT
#endif
#if defined(_WIN32)
// COM from C: method macros, and the interface ids defined here rather than looked for in a library.
#define COBJMACROS
#define INITGUID
#include <initguid.h>
#endif

#include <float.h>
#include <limits.h>
#include <math.h>
#include <stdbool.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavfilter/avfilter.h>
#include <libavfilter/buffersink.h>
#include <libavfilter/buffersrc.h>
#include <libavutil/display.h>
#include <libavutil/dovi_meta.h>
#include <libavutil/hwcontext.h>
#include <libavutil/avstring.h>
#include <libavutil/channel_layout.h>
#include <libavutil/mastering_display_metadata.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include <libavutil/time.h>
#include <libswresample/swresample.h>

#include <ass/ass.h>

// On Android the picture goes from the device's own decoder straight to the screen (see
// bsv_android.inc): there is no renderer of ours in between, and no libplacebo.
#if !defined(__ANDROID__)
#include <libplacebo/log.h>
#include <libplacebo/options.h>
#include <libplacebo/renderer.h>
#include <libplacebo/utils/frame_queue.h>
#if defined(_WIN32)
#include <libplacebo/d3d11.h>
#include <dxgi1_3.h>
#else
#include <libplacebo/vulkan.h>
#endif

#define PL_LIBAV_IMPLEMENTATION 1
#include <libplacebo/utils/libav.h>
#endif

#include "bsv.h"
#include "between.h"
#include "expand.h"
#include "motion.h"
#include "sub_text.h"
#if defined(__APPLE__)
#include "vt_frames.h"
#endif
#if defined(_WIN32)
#include "d3d_frames.h"
#endif

// ---- Logging --------------------------------------------------------------------------------

static bsv_log_fn g_log_fn;
static void *g_log_user;
static int g_log_level = 2;

static void emit(int level, const char *message)
{
    if (!g_log_fn || level > g_log_level)
        return;
    g_log_fn(g_log_user, level, message);
}

static void emitf(int level, const char *fmt, ...)
{
    if (!g_log_fn || level > g_log_level)
        return;
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    g_log_fn(g_log_user, level, buf);
}

static void log_from_ffmpeg(void *avcl, int level, const char *fmt, va_list vl)
{
    int ours = level <= AV_LOG_ERROR ? 1 : level <= AV_LOG_WARNING ? 2 : level <= AV_LOG_INFO ? 3 : 4;
    if (!g_log_fn || ours > g_log_level || level > AV_LOG_VERBOSE)
        return;
    char buf[1024];
    int prefix = 1;
    av_log_format_line2(avcl, level, fmt, vl, buf, sizeof(buf), &prefix);
    size_t len = strlen(buf);
    while (len && (buf[len - 1] == '\n' || buf[len - 1] == '\r'))
        buf[--len] = 0;
    if (len)
        g_log_fn(g_log_user, ours, buf);
}

#if !defined(__ANDROID__)
static void log_from_placebo(void *priv, enum pl_log_level level, const char *message)
{
    emit(level <= PL_LOG_ERR ? 1 : level == PL_LOG_WARN ? 2 : level == PL_LOG_INFO ? 3 : 4, message);
}

static enum pl_log_level placebo_level(void)
{
    switch (g_log_level) {
    case 1: return PL_LOG_ERR;
    case 2: return PL_LOG_WARN;
    case 3: return PL_LOG_INFO;
    default: return PL_LOG_DEBUG;
    }
}
#endif

void bsv_set_log(bsv_log_fn fn, void *user, int max_level)
{
    g_log_fn = fn;
    g_log_user = user;
    g_log_level = max_level;
    av_log_set_callback(log_from_ffmpeg);
}

static void set_error(char *error, int error_len, const char *what, int averr)
{
    if (!error || error_len <= 0)
        return;
    if (averr) {
        char detail[128];
        av_strerror(averr, detail, sizeof(detail));
        snprintf(error, error_len, "%s: %s", what, detail);
    } else {
        snprintf(error, error_len, "%s", what);
    }
}

// ---- Reading --------------------------------------------------------------------------------

#if defined(__APPLE__)
#define BSV_HW_TYPE AV_HWDEVICE_TYPE_VIDEOTOOLBOX
#elif defined(_WIN32)
#define BSV_HW_TYPE AV_HWDEVICE_TYPE_D3D11VA
#else
#define BSV_HW_TYPE AV_HWDEVICE_TYPE_VAAPI
#endif

// The most packets a seek reads on to find the first of the picture: in a file that is put
// together as it should be, the sound of the same moment lies a few packets from it.
#define BSV_HELD_MOST 256
// The most times a seek goes further back to get before the place asked for.
#define BSV_SEEK_BACK_MOST 4
// A line of the subtitles that began before where a seek landed is gone back for (see
// lines_before): the most places in the file gone back to for one track, and the most
// packets read at one of them before it is given up.
#define BSV_EARLIER_PLACES 2
#define BSV_EARLIER_PACKETS 4096
// The most lines kept of one track from going back: a quarter of what a seek may keep, which
// leaves room for a second track.
#define BSV_EARLIER_KEPT (BSV_HELD_MOST / 4)
// The most things told once that are carried over packets a seek dropped: two kinds for
// each of the four streams that can be played at a time.
#define BSV_CONFIG_MOST 8

// What a packet that was read and then dropped told its decoder, and the demuxer will not
// tell again: a codec configuration or a palette (see keep_config).
struct bsv_config {
    int stream;
    enum AVPacketSideDataType type;
    uint8_t *data;
    size_t size;
};

struct bsv_source {
    AVFormatContext *fmt;
    AVStream *video;
    AVStream *audio;
    const AVCodec *audio_codec;
    AVStream *subtitle;
    AVStream *subtitle2; // a second subtitle track, shown at the same time
    AVIOContext *text; // a subtitle file made UTF-8, when it is something else (see open_text)
    // Time zero for every stream, so picture and sound share one timeline.
    double origin;
    double video_frame_time;
    // For an address on this machine (see bsv_source_open_stream): who to ask whether a read
    // that is waiting should give up, libavformat's own way of opening, and how many times
    // the reading has opened anything.
    bsv_stop_fn stop;
    void *stop_user;
    int (*io_open)(AVFormatContext *fmt, AVIOContext **pb, const char *url, int flags, AVDictionary **options);
    int opens;
    // A seek whose landing place is still to be looked at, which the first read after it
    // does (see look_back), and the place it was asked for, in the picture's time base.
    bool look;
    int64_t look_ts;
    // A seek after which the lines of the subtitles that began before its landing place are
    // still to be gone back for, which the first read after it does too (see lines_before).
    bool earlier;
    // What that look read, in the order it was read: handed out before anything more is read
    // from the file.
    AVPacket *held[BSV_HELD_MOST];
    int held_len, held_next;
    // A read or a seek that failed during the look: said by the read that comes to it.
    int held_error;
    // What the packets dropped told the decoders and now cannot (see keep_config).
    struct bsv_config config[BSV_CONFIG_MOST];
    int config_len;
};

// Formats that are lists of other files are not played, whatever the file is called.
static int refuse_lists(AVFormatContext **fmt)
{
    static const char *const lists[] = { "hls", "concat", "dash", "imf", "lavfi" };
    for (size_t i = 0; i < sizeof(lists) / sizeof(lists[0]); i++) {
        if (av_match_name(lists[i], (*fmt)->iformat->name)) {
            avformat_close_input(fmt);
            return AVERROR_INVALIDDATA;
        }
    }
    return 0;
}

// Open a file on this machine, and nothing else.
//
// A file handed to the player is not to be trusted: something named like a film can be a
// playlist that points FFmpeg at other files or at the network. So only the "file" protocol
// is allowed (whatever the file references, no connection is ever made), the path is marked
// as a path (a name like "concat:a|b" is not read as a protocol), and formats that are lists
// of other files are refused. `formats`, when given, limits what the file may be at all.
static int open_local(AVFormatContext **fmt, const char *path, const char *formats)
{
    char *url = strncmp(path, "file:", 5) == 0 ? av_strdup(path) : av_asprintf("file:%s", path);
    if (!url)
        return AVERROR(ENOMEM);
    AVDictionary *options = NULL;
    av_dict_set(&options, "protocol_whitelist", "file", 0);
    if (formats)
        av_dict_set(&options, "format_whitelist", formats, 0);
    int ret = avformat_open_input(fmt, url, NULL, &options);
    av_dict_free(&options);
    av_free(url);
    if (ret < 0)
        return ret;
    return refuse_lists(fmt);
}

// Asked by FFmpeg wherever a read may have to wait for the network.
static int stream_stopped(void *opaque)
{
    bsv_source *s = opaque;
    return s->stop && s->stop(s->stop_user);
}

// The one thing the reading of a stream may open is the address itself. What is served there
// is to be trusted no more than a file: were it a list of other addresses, FFmpeg would go on
// to open them, and with "http" allowed for this source it would reach them.
static int stream_open_once(AVFormatContext *fmt, AVIOContext **pb, const char *url, int flags,
                            AVDictionary **options)
{
    bsv_source *s = fmt->opaque;
    if (!s || s->opens++ > 0)
        return AVERROR(EPERM);
    return s->io_open(fmt, pb, url, flags, options);
}

// Open an address on this machine's own loopback interface: a video that another program of
// the person's is still downloading, and serves from there.
//
// This is the one case in which a connection is made, so it is made narrowly. "http" and
// "tcp" are allowed for this source alone; the caller has checked that the address names this
// machine (see `Loopback` in lib.rs) and that a person opened it, not a file or a playlist.
// The address is asked for directly: not through a proxy named in the environment, and not
// from wherever the server might send the player on to. Nothing else is opened in its name
// (stream_open_once), and lists of other files are refused as they are for a file.
static int open_stream(bsv_source *s, const char *url)
{
    s->fmt = avformat_alloc_context();
    if (!s->fmt)
        return AVERROR(ENOMEM);
    s->fmt->interrupt_callback = (AVIOInterruptCB) { stream_stopped, s };
    s->fmt->opaque = s;
    s->io_open = s->fmt->io_open;
    s->fmt->io_open = stream_open_once;

    AVDictionary *options = NULL;
    av_dict_set(&options, "protocol_whitelist", "file,http,tcp", 0);
    av_dict_set(&options, "http_proxy", "", 0);
    av_dict_set_int(&options, "max_redirects", 0, 0);
    int ret = avformat_open_input(&s->fmt, url, NULL, &options);
    av_dict_free(&options);
    if (ret < 0)
        return ret;
    return refuse_lists(&s->fmt);
}

// A read or a seek that was told to stop leaves the reader marked as failed and at its end.
// The source is used again (the caller seeks next), so the marks are taken off.
static int stream_result(bsv_source *s, int ret)
{
    if (ret < 0 && s->stop && s->fmt->pb && s->stop(s->stop_user)) {
        s->fmt->pb->eof_reached = 0;
        s->fmt->pb->error = 0;
    }
    return ret;
}

// Whether a stream is one of those being played.
static bool is_played(const bsv_source *s, int index)
{
    return (s->video && s->video->index == index) || (s->audio && s->audio->index == index) ||
           (s->subtitle && s->subtitle->index == index) || (s->subtitle2 && s->subtitle2->index == index);
}

// Tell the demuxer which streams are wanted; packets of the others are never read.
static void choose_streams(bsv_source *s)
{
    for (unsigned i = 0; i < s->fmt->nb_streams; i++) {
        AVStream *st = s->fmt->streams[i];
        bool wanted = st == s->video || st == s->audio || st == s->subtitle || st == s->subtitle2;
        st->discard = wanted ? AVDISCARD_DEFAULT : AVDISCARD_ALL;
    }
    // A codec configuration kept for a stream that is no longer read (see keep_config) is
    // let go: the demuxer goes on through a stream that is turned off and says nothing of
    // what changes in it, so by the time it is read again the one kept may be of another
    // part of the file. Its decoder is made anew then, as it is without any of this.
    int kept = 0;
    for (int i = 0; i < s->config_len; i++) {
        if (is_played(s, s->config[i].stream))
            s->config[kept++] = s->config[i];
        else
            av_free(s->config[i].data);
    }
    s->config_len = kept;
}

// An MP4 whose stream changes its codec configuration on the way (it has more than one
// sample description) says so once, with the first packet read after the change, and its
// demuxer does not say it again after a seek: it goes by the description it told last,
// wherever in the file that was. The palette of a paletted picture is told once too, with
// the stream's first packet. A packet that is dropped unread by its decoder must not take
// either with it: they are kept here, for the stream's next packet.
//
// This holds for MP4, and packets are only ever held for MP4 (see look_back). Other
// containers have the change at its place in the file (FLV, MPEG-TS) and tell it when that
// place is read: neither dropping it nor carrying it over a seek would be right for them.
static const enum AVPacketSideDataType told_once[] = { AV_PKT_DATA_NEW_EXTRADATA, AV_PKT_DATA_PALETTE };

static void keep_config(bsv_source *s, const AVPacket *pkt)
{
    // Not for a stream that was turned off since the packet was read (see choose_streams).
    if (!is_played(s, pkt->stream_index))
        return;
    for (size_t k = 0; k < FF_ARRAY_ELEMS(told_once); k++) {
        size_t size = 0;
        const uint8_t *data = av_packet_get_side_data(pkt, told_once[k], &size);
        uint8_t *copy = data && size ? av_memdup(data, size) : NULL;
        if (!copy)
            continue;
        int at = 0;
        while (at < s->config_len &&
               (s->config[at].stream != pkt->stream_index || s->config[at].type != told_once[k]))
            at++;
        if (at == BSV_CONFIG_MOST) {
            // No room, which the streams played cannot bring about: the one kept longest goes.
            av_free(s->config[0].data);
            memmove(s->config, s->config + 1, (BSV_CONFIG_MOST - 1) * sizeof(*s->config));
            at = --s->config_len;
        }
        if (at == s->config_len)
            s->config_len++;
        else
            av_free(s->config[at].data);
        s->config[at] = (struct bsv_config) { pkt->stream_index, told_once[k], copy, size };
    }
}

// Give a packet just read what is kept for its stream, unless it brings the same of its own:
// then the stream has changed again, and what is kept is out of date.
static void give_config(bsv_source *s, AVPacket *pkt)
{
    int kept = 0;
    for (int i = 0; i < s->config_len; i++) {
        struct bsv_config *c = &s->config[i];
        if (c->stream != pkt->stream_index) {
            s->config[kept++] = *c;
            continue;
        }
        if (!av_packet_get_side_data(pkt, c->type, NULL)) {
            uint8_t *side = av_packet_new_side_data(pkt, c->type, c->size);
            if (side)
                memcpy(side, c->data, c->size);
        }
        av_free(c->data);
    }
    s->config_len = kept;
}

static void drop_held(bsv_source *s)
{
    for (int i = s->held_next; i < s->held_len; i++) {
        keep_config(s, s->held[i]);
        av_packet_free(&s->held[i]);
    }
    s->held_len = s->held_next = 0;
    s->held_error = 0;
}

void bsv_source_close(bsv_source *s)
{
    if (!s)
        return;
    drop_held(s);
    for (int i = 0; i < s->config_len; i++)
        av_free(s->config[i].data);
    avformat_close_input(&s->fmt);
    if (s->text)
        av_freep(&s->text->buffer);
    avio_context_free(&s->text);
    av_free(s);
}

// What a video's source is made of once it is open, whichever way it was opened.
static bsv_source *source_ready(bsv_source *s, char *error, int error_len)
{
    int ret;
    if ((ret = avformat_find_stream_info(s->fmt, NULL)) < 0) {
        set_error(error, error_len, "cannot read the file's streams", ret);
        goto fail;
    }
    int video = av_find_best_stream(s->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (video >= 0)
        s->video = s->fmt->streams[video];
    int audio = av_find_best_stream(s->fmt, AVMEDIA_TYPE_AUDIO, -1, video, &s->audio_codec, 0);
    if (audio >= 0 && s->audio_codec)
        s->audio = s->fmt->streams[audio];
    if (!s->video && !s->audio) {
        set_error(error, error_len, "nothing in the file this build can play", 0);
        goto fail;
    }
    choose_streams(s);

    if (s->fmt->start_time != AV_NOPTS_VALUE)
        s->origin = s->fmt->start_time / (double) AV_TIME_BASE;
    if (s->video) {
        AVRational rate = av_guess_frame_rate(s->fmt, s->video, NULL);
        s->video_frame_time = rate.num > 0 && rate.den > 0 ? av_q2d(av_inv_q(rate)) : 0.04;
    }
    return s;

fail:
    bsv_source_close(s);
    return NULL;
}

bsv_source *bsv_source_open(const char *url, char *error, int error_len)
{
    bsv_source *s = av_mallocz(sizeof(*s));
    if (!s)
        return NULL;
    int ret = open_local(&s->fmt, url, NULL);
    if (ret < 0) {
        set_error(error, error_len, "cannot open the file", ret);
        bsv_source_close(s);
        return NULL;
    }
    return source_ready(s, error, error_len);
}

bsv_source *bsv_source_open_stream(const char *url, bsv_stop_fn stop, void *user, char *error, int error_len)
{
    bsv_source *s = av_mallocz(sizeof(*s));
    if (!s)
        return NULL;
    s->stop = stop;
    s->stop_user = user;
    int ret = open_stream(s, url);
    if (ret < 0) {
        set_error(error, error_len, "cannot open the address", ret);
        bsv_source_close(s);
        return NULL;
    }
    return source_ready(s, error, error_len);
}

static const char *charset_name(enum bsv_charset set)
{
    return set == BSV_CHARSET_CP1251    ? "Windows-1251"
           : set == BSV_CHARSET_CP1252  ? "Windows-1252"
           : set == BSV_CHARSET_UTF16LE ? "UTF-16, little-endian"
           : set == BSV_CHARSET_UTF16BE ? "UTF-16, big-endian"
                                        : "UTF-8";
}

// The most that is read of a subtitle file to see what it is written in: far above any, those
// with fonts inside them included.
#define BSV_TEXT_MOST (64 << 20)

// All that is in a file on this machine, to be freed with av_free.
static int read_text(const char *path, uint8_t **text, int *len)
{
    char *url = strncmp(path, "file:", 5) == 0 ? av_strdup(path) : av_asprintf("file:%s", path);
    if (!url)
        return AVERROR(ENOMEM);
    AVIOContext *file = NULL;
    AVDictionary *options = NULL;
    av_dict_set(&options, "protocol_whitelist", "file", 0);
    int ret = avio_open2(&file, url, AVIO_FLAG_READ, NULL, &options);
    av_dict_free(&options);
    av_free(url);
    if (ret < 0)
        return ret;
    int64_t size = avio_size(file);
    if (size <= 0 || size > BSV_TEXT_MOST)
        ret = AVERROR(EFBIG);
    else if (!(*text = av_malloc((size_t) size)))
        ret = AVERROR(ENOMEM);
    else if ((ret = avio_read(file, *text, (int) size)) < 0)
        av_freep(text);
    avio_closep(&file);
    *len = ret;
    return FFMIN(ret, 0);
}

// Open text already in memory, made UTF-8, as the file `path` would be: its name still helps
// to tell the format. `utf8` is the source's from here on, whatever comes of it.
static int open_from_memory(bsv_source *s, const char *path, uint8_t *utf8, int len, const char *formats)
{
    if (!utf8 || !(s->text = avio_alloc_context(utf8, len, 0, NULL, NULL, NULL, NULL))) {
        av_free(utf8);
        return AVERROR(ENOMEM);
    }
    // All of it is in the buffer already, and there is nothing to read more of it from.
    s->text->buf_end = s->text->buffer + len;
    if (!(s->fmt = avformat_alloc_context()))
        return AVERROR(ENOMEM);
    s->fmt->pb = s->text;
    AVDictionary *options = NULL;
    av_dict_set(&options, "protocol_whitelist", "file", 0);
    av_dict_set(&options, "format_whitelist", formats, 0);
    int ret = avformat_open_input(&s->fmt, path, NULL, &options);
    av_dict_free(&options);
    return ret < 0 ? ret : refuse_lists(&s->fmt);
}

// Open a file of text on this machine as open_local does. UTF-16 is made UTF-8 first, whole,
// and read from memory: FFmpeg's own reading of it loses letters (see sub_text.h).
static int open_text(bsv_source *s, const char *path, const char *formats)
{
    uint8_t *text = NULL;
    int len = 0;
    if (read_text(path, &text, &len) < 0)
        return open_local(&s->fmt, path, formats);
    enum bsv_charset set = bsv_text_mark(text, len);
    if (set == BSV_CHARSET_UTF8) {
        av_free(text);
        return open_local(&s->fmt, path, formats);
    }
    av_log(NULL, AV_LOG_INFO, "the subtitle file is not UTF-8: read as %s\n", charset_name(set));
    uint8_t *utf8 = av_malloc((size_t) len * 3);
    if (utf8)
        len = bsv_text_to_utf8(text, len, set, utf8);
    av_free(text);
    return open_from_memory(s, path, utf8, len, formats);
}

// A subtitle file that sits next to the video. Its times already count from the video's start.
bsv_source *bsv_source_open_sidecar(const char *url, const char *text, int text_len, char *error, int error_len)
{
    static const char formats[] = "srt,ass,webvtt";
    bsv_source *s = av_mallocz(sizeof(*s));
    if (!s)
        return NULL;
    int ret = text ? open_from_memory(s, url, av_memdup(text, (size_t) text_len), text_len, formats)
                   : open_text(s, url, formats);
    if (ret < 0) {
        set_error(error, error_len, "cannot open the subtitle file", ret);
        goto fail;
    }
    if ((ret = avformat_find_stream_info(s->fmt, NULL)) < 0) {
        set_error(error, error_len, "cannot read the subtitle file", ret);
        goto fail;
    }
    int index = av_find_best_stream(s->fmt, AVMEDIA_TYPE_SUBTITLE, -1, -1, NULL, 0);
    if (index < 0 || !avcodec_find_decoder(s->fmt->streams[index]->codecpar->codec_id)) {
        set_error(error, error_len, "no subtitles in the file", 0);
        goto fail;
    }
    s->subtitle = s->fmt->streams[index];
    choose_streams(s);
    return s;

fail:
    bsv_source_close(s);
    return NULL;
}

// A sound file that sits next to the video: only its sound is read. Its times are taken as
// they are written, counting from the video's start: a track that begins late says so itself.
bsv_source *bsv_source_open_sound(const char *url, char *error, int error_len)
{
    bsv_source *s = av_mallocz(sizeof(*s));
    if (!s)
        return NULL;
    int ret = open_local(&s->fmt, url, NULL);
    if (ret < 0) {
        set_error(error, error_len, "cannot open the sound file", ret);
        goto fail;
    }
    if ((ret = avformat_find_stream_info(s->fmt, NULL)) < 0) {
        set_error(error, error_len, "cannot read the sound file", ret);
        goto fail;
    }
    int audio = av_find_best_stream(s->fmt, AVMEDIA_TYPE_AUDIO, -1, -1, &s->audio_codec, 0);
    if (audio < 0 || !s->audio_codec) {
        set_error(error, error_len, "no sound in the file this build can play", 0);
        goto fail;
    }
    s->audio = s->fmt->streams[audio];
    choose_streams(s);
    return s;

fail:
    bsv_source_close(s);
    return NULL;
}

// A video's sound alone, for listening to it beside playback: its picture and subtitles are
// never read, though the picture's stream still guides seeking. Times are on the player's
// timeline. `duration` receives the file's length in seconds, 0 when unknown.
bsv_source *bsv_source_open_listening(const char *url, double *duration, char *error, int error_len)
{
    bsv_source *s = bsv_source_open(url, error, error_len);
    if (!s)
        return NULL;
    if (!s->audio) {
        set_error(error, error_len, "the file has no sound", 0);
        bsv_source_close(s);
        return NULL;
    }
    s->subtitle = NULL;
    for (unsigned i = 0; i < s->fmt->nb_streams; i++)
        s->fmt->streams[i]->discard = s->fmt->streams[i] == s->audio ? AVDISCARD_DEFAULT : AVDISCARD_ALL;
    *duration = s->fmt->duration > 0 ? s->fmt->duration / (double) AV_TIME_BASE : 0;
    return s;
}

int bsv_source_has_video(const bsv_source *s)
{
    return s->video != NULL;
}

int bsv_source_audio_info(const bsv_source *s, struct bsv_audio_info *out)
{
    memset(out, 0, sizeof(*out));
    if (!s->audio)
        return 0;
    const AVCodecParameters *par = s->audio->codecpar;
    snprintf(out->codec, sizeof(out->codec), "%s", avcodec_get_name(par->codec_id));
    const char *profile = avcodec_profile_name(par->codec_id, par->profile);
    if (profile)
        snprintf(out->profile, sizeof(out->profile), "%s", profile);
    av_channel_layout_describe(&par->ch_layout, out->layout, sizeof(out->layout));
    const AVDictionaryEntry *language = av_dict_get(s->audio->metadata, "language", NULL, 0);
    if (language)
        snprintf(out->language, sizeof(out->language), "%s", language->value);
    out->sample_rate = par->sample_rate;
    out->channels = par->ch_layout.nb_channels;
    return 1;
}

const uint8_t *bsv_packet_data(void *avpacket, int *size)
{
    const AVPacket *pkt = avpacket;
    *size = pkt->size > 0 ? pkt->size : 0;
    return pkt->data;
}

void bsv_packet_free(void *avpacket)
{
    AVPacket *pkt = avpacket;
    av_packet_free(&pkt);
}

// The stream a packet belongs to, if it is one of those being played.
static const AVStream *played_stream(const bsv_source *s, const AVPacket *pkt)
{
    if (s->video && pkt->stream_index == s->video->index)
        return s->video;
    if (s->audio && pkt->stream_index == s->audio->index)
        return s->audio;
    if (s->subtitle && pkt->stream_index == s->subtitle->index)
        return s->subtitle;
    if (s->subtitle2 && pkt->stream_index == s->subtitle2->index)
        return s->subtitle2;
    return NULL;
}

// The next packet of a stream being played, from the file. Returns 0, or FFmpeg's error:
// AVERROR_EOF at the end.
static int read_wanted(bsv_source *s, AVPacket *pkt)
{
    for (;;) {
        int ret = av_read_frame(s->fmt, pkt);
        if (ret < 0)
            return ret == AVERROR_EOF ? ret : stream_result(s, ret);
        if (played_stream(s, pkt)) {
            give_config(s, pkt);
            return 0;
        }
        av_packet_unref(pkt);
    }
}

// Read on from where a seek landed, as far as the first packet of the picture, keeping what
// is read. Returns that packet, which stays among those kept, or NULL when none was reached:
// the file ended or a read failed first, or the picture lies too far on.
//
// With `every`, every track that can be chosen is read for this, the ones that are not
// played too. A track can be chosen while packets are still kept, and it is owed what lies
// after the place the caller has read to, as it would get it straight from the file: read
// past unkept, that would be gone. What is kept of a stream that is not played when its
// turn comes is left out then. Streams nobody can choose (a second picture, data) stay
// unread: theirs would only be read through, and a second picture begins at a keyframe of
// its own that may lie hundreds of packets before this one.
static bool is_track(const AVStream *st);

static const AVPacket *first_of_picture(bsv_source *s, bool every)
{
    const AVPacket *first = NULL;
    for (unsigned i = 0; every && i < s->fmt->nb_streams; i++)
        if (is_track(s->fmt->streams[i]))
            s->fmt->streams[i]->discard = AVDISCARD_DEFAULT;
    while (!first && s->held_len < BSV_HELD_MOST) {
        AVPacket *pkt = av_packet_alloc();
        if (!pkt)
            break;
        // The end of the file comes again when it is read for. A read that failed or was
        // called off is kept, for the read that gets as far as this one did.
        int ret = every ? av_read_frame(s->fmt, pkt) : read_wanted(s, pkt);
        if (ret < 0) {
            av_packet_free(&pkt);
            if (ret != AVERROR_EOF)
                s->held_error = stream_result(s, ret);
            break;
        }
        if (every && played_stream(s, pkt))
            give_config(s, pkt);
        s->held[s->held_len++] = pkt;
        if (pkt->stream_index == s->video->index)
            first = pkt;
    }
    if (every)
        choose_streams(s);
    return first;
}

// Look at the first packet of the picture where a seek to `ts` landed, and while it is a
// keyframe shown later than that, seek back to before where it lies in the file. False when,
// with every track being read, a read failed on the way or the picture was not reached in
// as many packets as are kept.
static bool land_before(bsv_source *s, const AVStream *st, int64_t ts, bool every)
{
    int64_t landed = INT64_MAX;
    int64_t to = ts;
    for (int back = 0; back < BSV_SEEK_BACK_MOST; back++) {
        const AVPacket *first = first_of_picture(s, every);
        if (!first && every && (s->held_error || s->held_len >= BSV_HELD_MOST))
            return false;
        if (!first || !(first->flags & AV_PKT_FLAG_KEY) || first->pts == AV_NOPTS_VALUE || first->pts <= ts)
            break;
        // No earlier than the last one: there is nothing before it to land on.
        if (first->pts >= landed)
            break;
        landed = first->pts;
        int64_t before = FFMIN(first->dts != AV_NOPTS_VALUE ? first->dts : first->pts, to) - 1;
        drop_held(s);
        if (stream_result(s, avformat_seek_file(s->fmt, st->index, INT64_MIN, before, before, 0)) < 0) {
            // Nowhere to go back to: as the seek was, then. If that fails now, the read says so.
            int ret = stream_result(s, avformat_seek_file(s->fmt, st->index, INT64_MIN, ts, ts, 0));
            if (ret < 0)
                s->held_error = ret;
            break;
        }
        to = before;
    }
    return true;
}

// The keyframe a seek lands on is not always at or before the place asked for. The MP4
// demuxer looks its keyframes up in the order they lie in the file, and a keyframe may lie
// there before pictures that are shown before it: the last few of the stretch before, which
// lean on it (an "open" group of pictures, as x265 cuts them unless told not to). Asked for
// one of those, it lands on the keyframe after them. Decoding from there cannot make them,
// the decoder leaves them out, and the first picture to come out is one from after the place
// asked for. So the first packet of the picture is looked at, and while it is a keyframe
// shown later than asked, the seek goes back to before where that one lies in the file: to
// the keyframe before it, from which the picture asked for is decoded.
//
// For MP4 alone, where this was met. Reading on and dropping what was read is not without
// effect in every container: FLV tells a change of codec configuration with the packet read
// after it, once, and a packet dropped here would take it along. Elsewhere the seek is left
// as the demuxer makes it, and a first picture that comes out late is shown as it is (the
// player moves its clock up to it).
static void look_back(bsv_source *s)
{
    const AVStream *st = s->video;
    int64_t ts = s->look_ts;
    s->look = false;
    if (!st || st->discard >= AVDISCARD_ALL)
        return;
    if (land_before(s, st, ts, true))
        return;
    // A read failed, and it may have been of a track that is not played: a broken packet
    // there is nothing to a film played without that track, and must not stop it. Or the
    // tracks that are not played filled all the room there is before the picture came.
    // Unless the reading was called off, the look is made over with the played streams
    // alone, from where the seek went. A failure of theirs comes again then and is kept.
    // All that is given up is this: a track chosen while packets of this look are still
    // kept starts at the first picture and not a few packets before it.
    if (s->stop && s->stop(s->stop_user))
        return;
    drop_held(s);
    int ret = stream_result(s, avformat_seek_file(s->fmt, st->index, INT64_MIN, ts, ts, 0));
    if (ret < 0)
        s->held_error = ret;
    else
        land_before(s, st, ts, false);
}

// Subtitles that are text: each line is a packet of its own, whole, with how long it stays.
static bool is_text(const AVStream *st)
{
    const AVCodecDescriptor *codec = avcodec_descriptor_get(st->codecpar->codec_id);
    return codec && (codec->props & AV_CODEC_PROP_TEXT_SUB);
}

// How many of the places a demuxer knows of in `st` lie at or before `ts`.
static int index_upto(const AVStream *st, int64_t ts)
{
    int from = 0, to = avformat_index_get_entries_count(st);
    while (from < to) {
        int mid = from + (to - from) / 2;
        const AVIndexEntry *e = avformat_index_get_entry((AVStream *) st, mid);
        if (e && e->timestamp <= ts)
            from = mid + 1;
        else
            to = mid;
    }
    return from;
}

// The first place in the file after `pos` that the index of `st` knows of, looking from its
// entry `i` on; `none` when it knows of none before that.
static int64_t index_after(const AVStream *st, int i, int64_t pos, int64_t none)
{
    int count = avformat_index_get_entries_count(st);
    for (i = FFMAX(i, 0); i < count; i++) {
        const AVIndexEntry *e = avformat_index_get_entry((AVStream *) st, i);
        if (e && e->pos > pos)
            return FFMIN(e->pos, none);
    }
    return none;
}

// Keep a line found by going back, among those of its track kept from `first` on. A track
// is given so much room and no more. When that is used up, the earliest line that is over
// by `ts` makes way: such lines are kept for what they may still be on screen for (see
// lines_of), and the later one is the likelier. Returns whether the line was kept.
static bool keep_line(bsv_source *s, int first, AVPacket *pkt, int64_t ts)
{
    if (s->held_len - first >= BSV_EARLIER_KEPT) {
        for (int i = first; i < s->held_len; i++) {
            const AVPacket *kept = s->held[i];
            if (kept->duration <= 0 || kept->pts + kept->duration > ts)
                continue;
            av_packet_free(&s->held[i]);
            memmove(s->held + i, s->held + i + 1, (s->held_len - i - 1) * sizeof(s->held[0]));
            s->held_len--;
            break;
        }
    }
    if (s->held_len - first >= BSV_EARLIER_KEPT || s->held_len >= BSV_HELD_MOST)
        return false;
    s->held[s->held_len++] = pkt;
    return true;
}

// Go back for the lines of the text track `st` that began before where a seek landed
// (`landed`, in the file), the place it was asked for being `ts` in the track's time base.
// They are kept, to be handed out before anything else. Returns whether the reading was
// moved: the caller seeks again.
static bool lines_of(bsv_source *s, const AVStream *st, int64_t ts, int64_t landed)
{
    const AVStream *by = s->video;
    // The lines to go back to, the latest first: the last one that began before the landing
    // place, and the last one before the keyframe that one is reached from. Going to a line
    // is going to a keyframe that lies before it in the file and reading on, which passes
    // whatever lines lie between the two. What the file's index says is all there is to go
    // by: it does not say how long a line stays, so the latest are tried, a line being more
    // likely to be on still the later it began. Each stretch read ends where the next
    // begins, so that no line is read twice.
    struct {
        int64_t line; // when the line gone back for begins
        int64_t from; // the keyframe to seek to, in the picture's time base
        int64_t stop; // where in the file the reading ends, if not sooner
    } place[BSV_EARLIER_PLACES];
    int places = 0;
    int64_t upto = landed;
    for (int i = index_upto(st, ts) - 1; i >= 0 && places < BSV_EARLIER_PLACES; i--) {
        const AVIndexEntry *e = avformat_index_get_entry((AVStream *) st, i);
        // From there on, everything is read anyway.
        if (!e || e->pos < 0 || e->pos >= upto)
            continue;
        // The keyframe before the line in the file, which is not always the last one before
        // it in time: a line that begins with a keyframe may lie just before it.
        int64_t at = av_rescale_q(e->timestamp, st->time_base, by->time_base);
        const AVIndexEntry *key = NULL;
        int k = index_upto(by, at) - 1;
        for (; k >= 0; k--) {
            key = avformat_index_get_entry((AVStream *) by, k);
            if (key && key->pos >= 0 && key->pos <= e->pos)
                break;
            key = NULL;
        }
        // The line lies somewhere in the stretch the index has it in: the reading need go
        // no further than the next place the index knows of. A picture's time says nothing
        // of that: pictures lie in the file in the order they are decoded in.
        int64_t stop = index_after(st, i, e->pos, upto);
        stop = index_after(by, k, e->pos, stop);
        place[places].line = e->timestamp;
        place[places].from = key ? key->timestamp : at;
        place[places++].stop = stop;
        upto = key ? key->pos : e->pos;
    }
    if (!places)
        return false;

    // Only this track is read there, and the picture: the seek goes by it.
    for (unsigned i = 0; i < s->fmt->nb_streams; i++)
        s->fmt->streams[i]->discard = s->fmt->streams[i] == st || s->fmt->streams[i] == by ? AVDISCARD_DEFAULT : AVDISCARD_ALL;
    int first = s->held_len;
    for (int p = places - 1; p >= 0; p--) {
        int64_t from = place[p].from;
        if (stream_result(s, avformat_seek_file(s->fmt, by->index, INT64_MIN, from, from, 0)) < 0)
            break;
        bool failed = false;
        for (int read = 0; read < BSV_EARLIER_PACKETS; read++) {
            AVPacket *pkt = av_packet_alloc();
            if (!pkt || stream_result(s, av_read_frame(s->fmt, pkt)) < 0) {
                av_packet_free(&pkt);
                failed = true;
                break;
            }
            // As far as the line gone back for and those that begin with it (the layers of
            // a sign lie one after another), and never into what is read after this.
            bool done = pkt->pos >= place[p].stop;
            if (!done && pkt->stream_index == st->index && pkt->pts != AV_NOPTS_VALUE) {
                done = pkt->pts > place[p].line;
                // Every line met on the way is kept, one that is over as well: it is not
                // drawn, and with the subtitles set to come later than the film has them
                // (a delay) it may not be over on screen. One that begins after the place
                // asked for is not to be had here: it is read in its turn.
                if (pkt->pts <= ts && keep_line(s, first, pkt, ts))
                    pkt = NULL;
            }
            av_packet_free(&pkt);
            if (done)
                break;
        }
        // Called off, or the file cannot be read there: the seek made next says which.
        if (failed)
            break;
    }
    return true;
}

// A seek lands on a keyframe and the file is read on from there. A line of the subtitles
// that began before that keyframe lies before it in the file, and is never read: the film
// went on without it until the next line began, however long it was to stay (a song, a sign
// that stands for a whole scene, a line seeked into the middle of). The lines of the text
// tracks being played that began before the landing place are gone back for, the latest of
// them (see lines_of), and handed out first.
//
// For Matroska alone, where this was met and where it can be done: its index says where
// the lines of a track lie, and nothing a packet says there is said once only (see
// look_back for where that is not so). An MP4 seeks each track to its own place and brings
// such a line itself. Picture subtitles are left as they are: theirs come in parts that
// lean on each other.
//
// Not for a film that is being sent from another machine: the part gone back to may not
// have come yet, and a read there waits until it has, with the film standing still.
static void lines_before(bsv_source *s)
{
    s->earlier = false;
    const AVStream *by = s->video;
    const AVStream *track[2] = { s->subtitle, s->subtitle2 != s->subtitle ? s->subtitle2 : NULL };
    if (!by || by->discard >= AVDISCARD_ALL || !s->fmt->pb || s->stop)
        return;
    int64_t landed = avio_tell(s->fmt->pb);
    bool moved = false;
    for (int i = 0; i < 2 && landed > 0; i++) {
        if (!track[i] || !is_text(track[i]))
            continue;
        moved |= lines_of(s, track[i], av_rescale_q(s->look_ts, by->time_base, track[i]->time_base), landed);
    }
    if (!moved)
        return;
    choose_streams(s);
    // Back to where the seek went. If that fails now, the read that comes to it says so,
    // after the lines found.
    int ret = stream_result(s, avformat_seek_file(s->fmt, by->index, INT64_MIN, s->look_ts, s->look_ts, 0));
    if (ret < 0)
        s->held_error = ret;
}

int bsv_source_read(bsv_source *s, struct bsv_packet *out)
{
    AVPacket *pkt = NULL;
    const AVStream *st = NULL;
    if (s->earlier)
        lines_before(s);
    if (s->look)
        look_back(s);
    // What the look after a seek has read comes first. A stream that was turned off since is
    // left out.
    while (!st && s->held_next < s->held_len) {
        pkt = s->held[s->held_next++];
        if (s->held_next == s->held_len)
            s->held_len = s->held_next = 0;
        if (!(st = played_stream(s, pkt)))
            av_packet_free(&pkt);
    }
    if (!st) {
        // Then the failure the seek met after them, where the file would have said it. A
        // demuxer does not always fail twice in the same place: unsaid here, it would be lost.
        if (s->held_error) {
            int failed = s->held_error;
            s->held_error = 0;
            return failed;
        }
        if (!(pkt = av_packet_alloc()))
            return AVERROR(ENOMEM);
        int ret = read_wanted(s, pkt);
        if (ret < 0) {
            av_packet_free(&pkt);
            return ret == AVERROR_EOF ? 0 : ret;
        }
        st = played_stream(s, pkt);
    }
    out->avpacket = pkt;
    out->kind = st == s->video      ? BSV_PACKET_VIDEO
                : st == s->audio    ? BSV_PACKET_AUDIO
                : st == s->subtitle ? BSV_PACKET_SUBTITLE
                                    : BSV_PACKET_SUBTITLE2;
    out->duration = pkt->duration > 0 ? pkt->duration * av_q2d(st->time_base)
                                      : st == s->video ? s->video_frame_time : 0.02;
    out->pts = pkt->pts != AV_NOPTS_VALUE ? pkt->pts * av_q2d(st->time_base) - s->origin : NAN;
    return 1;
}

int bsv_source_seek(bsv_source *s, double seconds)
{
    if (seconds < 0)
        seconds = 0;
    // Seeking by the video stream lands on a picture that can be decoded on its own.
    const AVStream *st = s->video ? s->video : s->audio;
    if (!st)
        return AVERROR(EINVAL);
    drop_held(s);
    s->look = false;
    s->earlier = false;
    int64_t ts = llround((seconds + s->origin) / av_q2d(st->time_base));
    int ret = stream_result(s, avformat_seek_file(s->fmt, st->index, INT64_MIN, ts, ts, 0));
    if (ret < 0)
        return ret;
    // Where an MP4 landed is looked at by the first read (see look_back), and not here: the
    // streams to read may still be chosen between a seek and that read, and what is read
    // before they are is lost to the ones chosen after.
    s->look = s->video && av_match_name("mov", s->fmt->iformat->name);
    s->look_ts = ts;
    s->earlier = s->video && av_match_name("matroska", s->fmt->iformat->name);
    return ret;
}

// ---- Tracks ---------------------------------------------------------------------------------

// A stream the user can choose: sound or subtitles this build can decode.
static bool is_track(const AVStream *st)
{
    enum AVMediaType type = st->codecpar->codec_type;
    if (type != AVMEDIA_TYPE_AUDIO && type != AVMEDIA_TYPE_SUBTITLE)
        return false;
    return avcodec_find_decoder(st->codecpar->codec_id) != NULL;
}

int bsv_source_track_count(const bsv_source *s)
{
    int count = 0;
    for (unsigned i = 0; i < s->fmt->nb_streams; i++)
        count += is_track(s->fmt->streams[i]);
    return count;
}

int bsv_source_track(const bsv_source *s, int n, struct bsv_track *out)
{
    memset(out, 0, sizeof(*out));
    for (unsigned i = 0; i < s->fmt->nb_streams; i++) {
        const AVStream *st = s->fmt->streams[i];
        if (!is_track(st) || n-- > 0)
            continue;
        const AVCodecParameters *par = st->codecpar;
        out->index = st->index;
        out->kind = par->codec_type == AVMEDIA_TYPE_AUDIO ? BSV_PACKET_AUDIO : BSV_PACKET_SUBTITLE;
        snprintf(out->codec, sizeof(out->codec), "%s", avcodec_get_name(par->codec_id));
        const char *profile = avcodec_profile_name(par->codec_id, par->profile);
        if (profile)
            snprintf(out->profile, sizeof(out->profile), "%s", profile);
        const AVDictionaryEntry *entry;
        if ((entry = av_dict_get(st->metadata, "language", NULL, 0)))
            snprintf(out->language, sizeof(out->language), "%s", entry->value);
        if ((entry = av_dict_get(st->metadata, "title", NULL, 0)))
            snprintf(out->title, sizeof(out->title), "%s", entry->value);
        if (out->kind == BSV_PACKET_AUDIO) {
            av_channel_layout_describe(&par->ch_layout, out->layout, sizeof(out->layout));
            out->channels = par->ch_layout.nb_channels;
            out->sample_rate = par->sample_rate;
        } else {
            const AVCodecDescriptor *desc = avcodec_descriptor_get(par->codec_id);
            out->bitmap = desc && (desc->props & AV_CODEC_PROP_BITMAP_SUB);
        }
        out->is_default = !!(st->disposition & AV_DISPOSITION_DEFAULT);
        out->forced = !!(st->disposition & AV_DISPOSITION_FORCED);
        out->hearing_impaired = !!(st->disposition & AV_DISPOSITION_HEARING_IMPAIRED);
        return 1;
    }
    return 0;
}

// ---- Chapters -------------------------------------------------------------------------------

int bsv_source_chapter_count(const bsv_source *s)
{
    return (int) s->fmt->nb_chapters;
}

int bsv_source_chapter(const bsv_source *s, int n, struct bsv_chapter *out)
{
    memset(out, 0, sizeof(*out));
    if (n < 0 || (unsigned) n >= s->fmt->nb_chapters)
        return 0;
    const AVChapter *c = s->fmt->chapters[n];
    double unit = av_q2d(c->time_base);
    // Chapters count from the file's own zero; everything the player shows counts from `origin`.
    out->start = c->start * unit - s->origin;
    if (c->end > c->start && c->end != AV_NOPTS_VALUE)
        out->end = c->end * unit - s->origin;
    const AVDictionaryEntry *entry = av_dict_get(c->metadata, "title", NULL, 0);
    if (entry)
        snprintf(out->title, sizeof(out->title), "%s", entry->value);
    return 1;
}

int bsv_source_audio_index(const bsv_source *s)
{
    return s->audio ? s->audio->index : -1;
}

int bsv_source_subtitle_index(const bsv_source *s)
{
    return s->subtitle ? s->subtitle->index : -1;
}

static AVStream *stream_of(const bsv_source *s, int index, enum AVMediaType type)
{
    if (index < 0 || (unsigned) index >= s->fmt->nb_streams)
        return NULL;
    AVStream *st = s->fmt->streams[index];
    return st->codecpar->codec_type == type && is_track(st) ? st : NULL;
}

int bsv_source_select_audio(bsv_source *s, int index)
{
    AVStream *st = index < 0 ? NULL : stream_of(s, index, AVMEDIA_TYPE_AUDIO);
    if (index >= 0 && !st)
        return -1;
    s->audio = st;
    s->audio_codec = st ? avcodec_find_decoder(st->codecpar->codec_id) : NULL;
    choose_streams(s);
    return 0;
}

int bsv_source_select_subtitle(bsv_source *s, int index)
{
    AVStream *st = index < 0 ? NULL : stream_of(s, index, AVMEDIA_TYPE_SUBTITLE);
    if (index >= 0 && !st)
        return -1;
    s->subtitle = st;
    choose_streams(s);
    return 0;
}

int bsv_source_select_subtitle2(bsv_source *s, int index)
{
    AVStream *st = index < 0 ? NULL : stream_of(s, index, AVMEDIA_TYPE_SUBTITLE);
    if (index >= 0 && !st)
        return -1;
    s->subtitle2 = st;
    choose_streams(s);
    return 0;
}

// Fonts shipped inside the file (Matroska attachments), which styled subtitles rely on.
int bsv_source_font(const bsv_source *s, int n, const char **name, const void **data, int *len)
{
    for (unsigned i = 0; i < s->fmt->nb_streams; i++) {
        const AVStream *st = s->fmt->streams[i];
        const AVCodecParameters *par = st->codecpar;
        if (par->codec_type != AVMEDIA_TYPE_ATTACHMENT || par->extradata_size <= 0)
            continue;
        const AVDictionaryEntry *mime = av_dict_get(st->metadata, "mimetype", NULL, 0);
        bool font = par->codec_id == AV_CODEC_ID_TTF || par->codec_id == AV_CODEC_ID_OTF ||
                    (mime && (strstr(mime->value, "font") || strstr(mime->value, "truetype")));
        if (!font || n-- > 0)
            continue;
        const AVDictionaryEntry *file = av_dict_get(st->metadata, "filename", NULL, 0);
        *name = file ? file->value : "font";
        *data = par->extradata;
        *len = par->extradata_size;
        return 1;
    }
    return 0;
}

// ---- Subtitle decoding ----------------------------------------------------------------------

struct sub_picture {
    int x, y, w, h;
    uint8_t *rgba; // premultiplied, 4 bytes per pixel
};

struct bsv_sub_event {
    double start;
    double duration;    // negative: until the next event
    char **texts;       // ASS event lines
    int text_count;
    struct sub_picture *pictures;
    int picture_count;
    int canvas_w, canvas_h;
};

void bsv_sub_event_free(bsv_sub_event *e)
{
    if (!e)
        return;
    for (int i = 0; i < e->text_count; i++)
        av_free(e->texts[i]);
    av_free(e->texts);
    for (int i = 0; i < e->picture_count; i++)
        av_free(e->pictures[i].rgba);
    av_free(e->pictures);
    av_free(e);
}

const char *bsv_sub_event_text(const bsv_sub_event *e, int n)
{
    return n >= 0 && n < e->text_count ? e->texts[n] : NULL;
}

struct bsv_subdec {
    AVCodecContext *dec;
    double time_base;
    double origin;
    int bitmap;
    int styled; // the stream is ASS/SSA: it brings its own styles
    int video_w, video_h;
    bool bare_text;            // its packets are lines of text and nothing else
    struct bsv_text_look look; // of what came in an 8-bit character set so far
    bool charset_said;
};

void bsv_subdec_close(bsv_subdec *d)
{
    if (!d)
        return;
    avcodec_free_context(&d->dec);
    av_free(d);
}

// Subtitles whose packets are lines of text and nothing else, with no word of what character
// set they are in. (An MP4's text has its length and its styling in the packet, and says when
// it is not UTF-8.)
static bool is_bare_text(enum AVCodecID id)
{
    return id == AV_CODEC_ID_SUBRIP || id == AV_CODEC_ID_ASS || id == AV_CODEC_ID_SSA ||
           id == AV_CODEC_ID_WEBVTT || id == AV_CODEC_ID_TEXT;
}

// What a piece of a track's text is written in. A line of its own may be too short to tell one
// 8-bit set from another by: those that came before it help.
static enum bsv_charset charset_of(bsv_subdec *d, const uint8_t *text, int len)
{
    struct bsv_text_look look = bsv_text_look(text, len);
    if (!look.strays)
        return BSV_CHARSET_UTF8;
    if (!bsv_text_is_8bit(&look))
        return BSV_CHARSET_UTF8_DAMAGED;
    d->look.cyrillic += look.cyrillic;
    d->look.latin += look.latin;
    enum bsv_charset set = bsv_text_8bit_set(&d->look);
    if (!d->charset_said) {
        d->charset_said = true;
        av_log(NULL, AV_LOG_INFO, "the subtitles are not UTF-8: read as %s\n", charset_name(set));
    }
    return set;
}

// The header of a styled track names its styles and fonts, in the set its lines are in.
static int header_to_utf8(bsv_subdec *d)
{
    uint8_t *text = d->dec->extradata;
    int len = d->dec->extradata_size;
    if (!d->styled || !text || len <= 0)
        return 0;
    enum bsv_charset set = charset_of(d, text, len);
    if (set == BSV_CHARSET_UTF8)
        return 0;
    uint8_t *utf8 = av_mallocz((size_t) len * 3 + AV_INPUT_BUFFER_PADDING_SIZE);
    if (!utf8)
        return AVERROR(ENOMEM);
    d->dec->extradata_size = bsv_text_to_utf8(text, len, set, utf8);
    d->dec->extradata = utf8;
    av_free(text);
    return 0;
}

// The packet with its text in UTF-8: itself when it is that already, or when there is no
// memory for another.
static AVPacket *packet_to_utf8(bsv_subdec *d, AVPacket *pkt)
{
    if (!d->bare_text || !pkt->data || pkt->size <= 0 || pkt->size > INT_MAX / 4)
        return pkt;
    enum bsv_charset set = charset_of(d, pkt->data, pkt->size);
    if (set == BSV_CHARSET_UTF8)
        return pkt;
    AVPacket *utf8 = av_packet_alloc();
    if (!utf8 || av_new_packet(utf8, pkt->size * 3) < 0 || av_packet_copy_props(utf8, pkt) < 0) {
        av_packet_free(&utf8);
        return pkt;
    }
    av_shrink_packet(utf8, bsv_text_to_utf8(pkt->data, pkt->size, set, utf8->data));
    av_packet_free(&pkt);
    return utf8;
}

// A decoder for one of the source's subtitle tracks.
static bsv_subdec *subdec_open(const bsv_source *s, const AVStream *track, char *error, int error_len)
{
    if (!track) {
        set_error(error, error_len, "no subtitle track is selected", 0);
        return NULL;
    }
    bsv_subdec *d = av_mallocz(sizeof(*d));
    if (!d)
        return NULL;
    const AVCodecParameters *par = track->codecpar;
    const AVCodec *codec = avcodec_find_decoder(par->codec_id);
    const AVCodecDescriptor *desc = avcodec_descriptor_get(par->codec_id);
    d->time_base = av_q2d(track->time_base);
    d->origin = s->origin;
    d->bitmap = desc && (desc->props & AV_CODEC_PROP_BITMAP_SUB);
    d->styled = par->codec_id == AV_CODEC_ID_ASS || par->codec_id == AV_CODEC_ID_SSA;
    d->bare_text = is_bare_text(par->codec_id);
    if (s->video) {
        d->video_w = s->video->codecpar->width;
        d->video_h = s->video->codecpar->height;
    }

    int ret = 0;
    d->dec = codec ? avcodec_alloc_context3(codec) : NULL;
    if (!d->dec || (ret = avcodec_parameters_to_context(d->dec, par)) < 0) {
        set_error(error, error_len, "cannot set up the subtitle decoder", ret);
        goto fail;
    }
    d->dec->pkt_timebase = track->time_base;
    if ((ret = header_to_utf8(d)) < 0 || (ret = avcodec_open2(d->dec, codec, NULL)) < 0) {
        set_error(error, error_len, "cannot start the subtitle decoder", ret);
        goto fail;
    }
    return d;

fail:
    bsv_subdec_close(d);
    return NULL;
}

bsv_subdec *bsv_subdec_open(const bsv_source *s, char *error, int error_len)
{
    return subdec_open(s, s->subtitle, error, error_len);
}

bsv_subdec *bsv_subdec_open2(const bsv_source *s, char *error, int error_len)
{
    return subdec_open(s, s->subtitle2, error, error_len);
}

int bsv_subdec_is_bitmap(const bsv_subdec *d)
{
    return d->bitmap;
}

const char *bsv_subdec_header(const bsv_subdec *d, int *len)
{
    // Only a real ASS stream's header is worth keeping; for plain text formats FFmpeg invents
    // one in a 1990s style, and the renderer's own default looks better.
    if (!d->styled || !d->dec->subtitle_header) {
        *len = 0;
        return NULL;
    }
    *len = d->dec->subtitle_header_size;
    return (const char *) d->dec->subtitle_header;
}

// A palette picture as premultiplied RGBA.
static uint8_t *picture_rgba(const AVSubtitleRect *rect)
{
    uint8_t *out = av_malloc((size_t) rect->w * rect->h * 4);
    if (!out)
        return NULL;
    const uint32_t *palette = (const uint32_t *) rect->data[1];
    for (int y = 0; y < rect->h; y++) {
        const uint8_t *src = rect->data[0] + y * rect->linesize[0];
        uint8_t *dst = out + (size_t) y * rect->w * 4;
        for (int x = 0; x < rect->w; x++) {
            uint32_t argb = palette[src[x]];
            unsigned a = argb >> 24;
            dst[x * 4 + 0] = (uint8_t) (((argb >> 16) & 0xFF) * a / 255);
            dst[x * 4 + 1] = (uint8_t) (((argb >> 8) & 0xFF) * a / 255);
            dst[x * 4 + 2] = (uint8_t) ((argb & 0xFF) * a / 255);
            dst[x * 4 + 3] = (uint8_t) a;
        }
    }
    return out;
}

bsv_sub_event *bsv_subdec_decode(bsv_subdec *d, void *avpacket)
{
    AVPacket *pkt = packet_to_utf8(d, avpacket);
    AVSubtitle sub = { 0 };
    int got = 0;
    int ret = avcodec_decode_subtitle2(d->dec, &sub, &got, pkt);
    double start = pkt->pts != AV_NOPTS_VALUE ? pkt->pts * d->time_base - d->origin : 0;
    double packet_duration = pkt->duration > 0 ? pkt->duration * d->time_base : -1;
    av_packet_free(&pkt);
    if (ret < 0 || !got)
        return NULL;

    bsv_sub_event *e = av_mallocz(sizeof(*e));
    if (!e) {
        avsubtitle_free(&sub);
        return NULL;
    }
    e->start = start + sub.start_display_time / 1000.0;
    bool timed = sub.end_display_time != 0 && sub.end_display_time != UINT32_MAX &&
                 sub.end_display_time > sub.start_display_time;
    if (d->bitmap) {
        // Picture subtitles stay up until the next one replaces or clears them.
        e->duration = timed ? (sub.end_display_time - sub.start_display_time) / 1000.0 : -1;
        e->canvas_w = d->dec->width > 0 ? d->dec->width : d->video_w;
        e->canvas_h = d->dec->height > 0 ? d->dec->height : d->video_h;
        e->pictures = av_calloc(sub.num_rects ? sub.num_rects : 1, sizeof(*e->pictures));
    } else {
        e->duration = timed ? (sub.end_display_time - sub.start_display_time) / 1000.0
                            : packet_duration > 0 ? packet_duration : 5.0;
        e->texts = av_calloc(sub.num_rects ? sub.num_rects : 1, sizeof(*e->texts));
    }
    for (unsigned i = 0; i < sub.num_rects; i++) {
        const AVSubtitleRect *rect = sub.rects[i];
        if (rect->type == SUBTITLE_ASS && rect->ass && e->texts) {
            e->texts[e->text_count++] = av_strdup(rect->ass);
        } else if (rect->type == SUBTITLE_BITMAP && rect->w > 0 && rect->h > 0 && e->pictures) {
            uint8_t *rgba = picture_rgba(rect);
            if (rgba)
                e->pictures[e->picture_count++] = (struct sub_picture) { rect->x, rect->y, rect->w, rect->h, rgba };
        }
    }
    avsubtitle_free(&sub);
    // A text event with nothing in it says nothing; an empty picture event clears the screen.
    if (!d->bitmap && e->text_count == 0) {
        bsv_sub_event_free(e);
        return NULL;
    }
    return e;
}

// ---- Video decoding -------------------------------------------------------------------------

struct bsv_video {
    AVCodecContext *dec;
    AVCodecParameters *par; // what the decoder was made from, to make another
    AVRational stream_time_base;
    AVBufferRef *hw_device;
    enum AVPixelFormat hw_format;
    AVFrame *frame;
    double time_base;
    double origin;
    double next_pts;    // where a frame without a timestamp goes
    double skip_before; // after a seek: frames that end before this are not wanted
    bool hardware_only; // the decoder in use has no software of its own to decode with
    struct bsv_media_info info;

    // While the hardware decodes, the packets it was given since the keyframe before the last
    // one are kept, so that software can take over from there if the hardware gives up.
    AVPacket **recent;
    int recent_len, recent_cap;
    int recent_key;    // where in `recent` the last keyframe is
    int replay;        // software is catching up: the next of `recent` to give it; else -1
    int end_waiting;   // the file ended while it was catching up
    double handed_out; // the time of the last frame handed out
    double not_again;  // frames up to this time were handed out by the hardware already
    int64_t fell_at;   // when the hardware gave up, on the system's clock
#if defined(_WIN32)
    // The renderer's own device, when the pictures are for it: they then stay on the card.
    AVBufferRef *shared;
    struct bsv_d3d_shelf shelf;
    bool shelf_said; // which way they go was said in the log
#endif
#if defined(__ANDROID__)
    // The device's own decoder, drawing straight into the window: when there is one, it does
    // the work and `dec` stays empty.
    struct droid_video *droid;
#endif
};

#if defined(__ANDROID__)
static struct droid_video *droid_video_open(bsv_video *v, const bsv_source *s);
static void droid_video_close(struct droid_video *d);
static int droid_video_send(bsv_video *v, AVPacket *pkt);
static int droid_video_receive(bsv_video *v, struct bsv_frame *out);
static void droid_video_flush(bsv_video *v);
static int droid_video_waiting(const struct droid_video *d);
#endif

// The most packets kept: a stream that marks no keyframes would otherwise keep them all.
#define BSV_RECENT_MAX 4096

static enum AVPixelFormat pick_format(AVCodecContext *ctx, const enum AVPixelFormat *formats)
{
    bsv_video *v = ctx->opaque;
    for (const enum AVPixelFormat *p = formats; *p != AV_PIX_FMT_NONE; p++) {
        if (*p == v->hw_format)
            return *p;
    }
    // The hardware decoder does not take this stream: decode in software. A decoder that
    // cannot stays marked as on the hardware: its first picture fails, and that is what
    // brings on the one that can.
    if (!v->hardware_only)
        v->info.hardware = 0;
    for (const enum AVPixelFormat *p = formats; *p != AV_PIX_FMT_NONE; p++) {
        const AVPixFmtDescriptor *desc = av_pix_fmt_desc_get(*p);
        if (desc && !(desc->flags & AV_PIX_FMT_FLAG_HWACCEL))
            return *p;
    }
    return AV_PIX_FMT_NONE;
}

static void enable_hardware(bsv_video *v, const AVCodec *codec)
{
    for (int i = 0;; i++) {
        const AVCodecHWConfig *config = avcodec_get_hw_config(codec, i);
        if (!config)
            return;
        if (!(config->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX) || config->device_type != BSV_HW_TYPE)
            continue;
#if defined(_WIN32)
        if (v->shared && !(v->hw_device = av_buffer_ref(v->shared)))
            return;
#endif
        if (!v->hw_device && av_hwdevice_ctx_create(&v->hw_device, BSV_HW_TYPE, NULL, NULL, 0) < 0)
            return;
        v->dec->hw_device_ctx = av_buffer_ref(v->hw_device);
        v->dec->get_format = pick_format;
        v->hw_format = config->pix_fmt;
        v->info.hardware = 1;
        return;
    }
}

// How far a file says its picture is to be turned to stand upright: clockwise, in quarter
// turns (0, 90, 180, 270). The file gives a matrix, of which only whole quarters are taken.
static int turn_of(const AVCodecParameters *par)
{
    const AVPacketSideData *sd =
        av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX);
    if (!sd || sd->size < 9 * sizeof(int32_t))
        return 0;
    // The matrix turns the picture counterclockwise by this much.
    double angle = av_display_rotation_get((const int32_t *) sd->data);
    if (isnan(angle))
        return 0;
    int quarters = (int) lrint(-angle / 90.0);
    return ((quarters % 4) + 4) % 4 * 90;
}

// What a file says of its picture before any of it is decoded.
static void fill_info_of(struct bsv_media_info *info, AVFormatContext *fmt, AVStream *video)
{
    const AVCodecParameters *par = video->codecpar;
    const AVPixFmtDescriptor *desc = av_pix_fmt_desc_get(par->format);

    info->width = par->width;
    info->height = par->height;
    AVRational sar = av_guess_sample_aspect_ratio(fmt, video, NULL);
    info->pixel_aspect = sar.num > 0 && sar.den > 0 ? av_q2d(sar) : 1;
    info->rotation = turn_of(par);
    info->bit_depth = desc ? desc->comp[0].depth : 8;
    AVRational rate = av_guess_frame_rate(fmt, video, NULL);
    info->fps = rate.num > 0 && rate.den > 0 ? av_q2d(rate) : 0;
    info->duration = fmt->duration != AV_NOPTS_VALUE ? fmt->duration / (double) AV_TIME_BASE : 0;
    snprintf(info->codec, sizeof(info->codec), "%s", avcodec_get_name(par->codec_id));
    snprintf(info->pixel_format, sizeof(info->pixel_format), "%s", desc ? desc->name : "unknown");
    info->primaries = par->color_primaries;
    info->transfer = par->color_trc;
    info->matrix = par->color_space;
    info->range = par->color_range;

    const AVPacketSideData *sd;
    sd = av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data,
                                 AV_PKT_DATA_MASTERING_DISPLAY_METADATA);
    if (sd) {
        const AVMasteringDisplayMetadata *m = (const AVMasteringDisplayMetadata *) sd->data;
        if (m->has_luminance) {
            info->mastering_min = (float) av_q2d(m->min_luminance);
            info->mastering_max = (float) av_q2d(m->max_luminance);
        }
    }
    sd = av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data,
                                 AV_PKT_DATA_CONTENT_LIGHT_LEVEL);
    if (sd) {
        const AVContentLightMetadata *c = (const AVContentLightMetadata *) sd->data;
        info->max_cll = (float) c->MaxCLL;
        info->max_fall = (float) c->MaxFALL;
    }
    sd = av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data, AV_PKT_DATA_DOVI_CONF);
    if (sd) {
        const AVDOVIDecoderConfigurationRecord *dv = (const AVDOVIDecoderConfigurationRecord *) sd->data;
        info->dv_profile = dv->dv_profile;
        info->dv_level = dv->dv_level;
        info->dv_bl_compatibility = dv->dv_bl_signal_compatibility_id;
        info->dv_el_present = dv->el_present_flag;
    }
}

static void fill_info(bsv_video *v, const bsv_source *s)
{
    fill_info_of(&v->info, s->fmt, s->video);
}

static void forget_recent(bsv_video *v)
{
    for (int i = 0; i < v->recent_len; i++)
        av_packet_free(&v->recent[i]);
    v->recent_len = 0;
    v->recent_key = 0;
    v->replay = -1;
    v->end_waiting = 0;
}

void bsv_video_close(bsv_video *v)
{
    if (!v)
        return;
#if defined(__ANDROID__)
    droid_video_close(v->droid);
#endif
    forget_recent(v);
    av_free(v->recent);
    av_frame_free(&v->frame);
    avcodec_free_context(&v->dec);
    avcodec_parameters_free(&v->par);
    av_buffer_unref(&v->hw_device);
#if defined(_WIN32)
    bsv_d3d_shelf_clear(&v->shelf);
    av_buffer_unref(&v->shared);
#endif
    av_free(v);
}

// Make the decoder, on the hardware or not. Returns what went wrong in words, or NULL.
static const char *start_decoder(bsv_video *v, int hardware, int *code)
{
    const AVCodec *codec = avcodec_find_decoder(v->par->codec_id);
    *code = 0;
    v->hardware_only = false;
#if defined(__APPLE__)
    // The first AV1 decoder FFmpeg has is dav1d, which is software and nothing else, so AV1
    // never went to the video decoder of a Mac that has one for it. FFmpeg's own AV1
    // decoder is the other way about: it only decodes on hardware. It is taken where the
    // Mac decodes AV1, and dav1d takes over should it refuse a file (see fall_back). In an
    // FFmpeg built without dav1d it is the first one too, and is known for what it is.
    if (v->par->codec_id == AV_CODEC_ID_AV1) {
        const AVCodec *own = avcodec_find_decoder_by_name("av1");
        if (hardware && own && bsv_vt_decodes_av1())
            codec = own;
        v->hardware_only = own && codec == own;
    }
#endif
    if (!codec)
        return "no decoder for this video in this build";
    v->dec = avcodec_alloc_context3(codec);
    if (!v->dec)
        return "cannot set up the video decoder";
    if ((*code = avcodec_parameters_to_context(v->dec, v->par)) < 0)
        return "cannot set up the video decoder";
    v->dec->pkt_timebase = v->stream_time_base;
    v->dec->opaque = v;
    v->dec->thread_count = 0;
    // Film grain is synthesised on the GPU at output resolution rather than baked in by the
    // decoder. The Mac's AV1 decoder bakes it in whatever it is told: asked for the grain's
    // description as well, the renderer would add the grain a second time (measured on a
    // grey picture: noise of 11.6 against 8.1, which is the square root of two times it).
    if (!v->hardware_only)
        v->dec->export_side_data |= AV_CODEC_EXPORT_DATA_FILM_GRAIN;
    v->info.hardware = 0;
    if (hardware)
        enable_hardware(v, codec);
    // A decoder with no software of its own is of no use where the hardware could not be
    // set up for it after all (that the Mac decodes AV1 does not say this FFmpeg was built
    // to ask it to), or where it will not start: the one that decodes in software is taken.
    bool no_use = v->hardware_only && !v->info.hardware;
    if (!no_use && (*code = avcodec_open2(v->dec, codec, NULL)) < 0) {
        if (!v->hardware_only)
            return "cannot start the video decoder";
        no_use = true;
    }
    if (no_use) {
        avcodec_free_context(&v->dec);
        av_buffer_unref(&v->hw_device);
        v->hw_format = AV_PIX_FMT_NONE;
        // Asked for software already, and this is all there is: nothing decodes it.
        if (!hardware)
            return "no decoder in this build decodes this video in software";
        return start_decoder(v, 0, code);
    }
    return NULL;
}

#if defined(_WIN32)
static AVBufferRef *gpu_device(const bsv_gpu *g);
#endif

bsv_video *bsv_video_open(const bsv_source *s, int hardware, const bsv_gpu *shown_by, char *error, int error_len)
{
    if (!s->video) {
        set_error(error, error_len, "the file has no video", 0);
        return NULL;
    }
    bsv_video *v = av_mallocz(sizeof(*v));
    if (!v)
        return NULL;
    v->hw_format = AV_PIX_FMT_NONE;
    v->stream_time_base = s->video->time_base;
    v->time_base = av_q2d(s->video->time_base);
    v->origin = s->origin;
    v->replay = -1;
    v->handed_out = v->not_again = -DBL_MAX;
#if defined(_WIN32)
    AVBufferRef *device = shown_by ? gpu_device(shown_by) : NULL;
    if (device)
        v->shared = av_buffer_ref(device);
#endif

    if (!(v->par = avcodec_parameters_alloc()) || avcodec_parameters_copy(v->par, s->video->codecpar) < 0) {
        set_error(error, error_len, "cannot set up the video decoder", 0);
        goto fail;
    }
#if defined(__ANDROID__)
    fill_info(v, s);
    if ((v->droid = droid_video_open(v, s)))
        return v;
    // No decoder of the device's for this video: FFmpeg's own, whose pictures the window
    // cannot be given yet.
    hardware = 0;
#endif
    int code;
    const char *problem = start_decoder(v, hardware, &code);
    if (problem) {
        set_error(error, error_len, problem, code);
        goto fail;
    }
    if (!(v->frame = av_frame_alloc()))
        goto fail;
    fill_info(v, s);
    return v;

fail:
    bsv_video_close(v);
    return NULL;
}

void bsv_video_info(const bsv_video *v, struct bsv_media_info *out)
{
    *out = v->info;
}

void bsv_frame_free(void *avframe)
{
    AVFrame *frame = avframe;
    av_frame_free(&frame);
}

// Some files carry their HDR metadata only inside the video bitstream, not in the container.
// The first decoded frame then completes what `fill_info` could not find.
static void learn_from_frame(bsv_video *v, const AVFrame *frame)
{
    struct bsv_media_info *info = &v->info;
    // Colour tags inside the bitstream are what the decoder acts on; containers often omit them.
    if (frame->color_primaries != AVCOL_PRI_UNSPECIFIED)
        info->primaries = frame->color_primaries;
    if (frame->color_trc != AVCOL_TRC_UNSPECIFIED)
        info->transfer = frame->color_trc;
    if (frame->colorspace != AVCOL_SPC_UNSPECIFIED)
        info->matrix = frame->colorspace;
    if (frame->color_range != AVCOL_RANGE_UNSPECIFIED)
        info->range = frame->color_range;

    const AVFrameSideData *sd;
    if (info->mastering_max <= 0 &&
        (sd = av_frame_get_side_data(frame, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA))) {
        const AVMasteringDisplayMetadata *m = (const AVMasteringDisplayMetadata *) sd->data;
        if (m->has_luminance) {
            info->mastering_min = (float) av_q2d(m->min_luminance);
            info->mastering_max = (float) av_q2d(m->max_luminance);
        }
    }
    if (info->max_cll <= 0 && (sd = av_frame_get_side_data(frame, AV_FRAME_DATA_CONTENT_LIGHT_LEVEL))) {
        const AVContentLightMetadata *c = (const AVContentLightMetadata *) sd->data;
        info->max_cll = (float) c->MaxCLL;
        info->max_fall = (float) c->MaxFALL;
    }
}

// A picture copied out of the video decoder's memory into the processor's. Takes the frame.
static AVFrame *copied_out(AVFrame *hw)
{
    AVFrame *frame = av_frame_alloc();
    if (frame && (av_hwframe_transfer_data(frame, hw, 0) < 0 || av_frame_copy_props(frame, hw) < 0))
        av_frame_free(&frame);
    av_frame_free(&hw);
    return frame;
}

// A picture whose points can be read here: the frame itself or, for one that still lies with
// the video decoder, a view of that memory. Nothing is copied, except on Windows, where the
// graphics card's memory cannot be looked into. To be freed like any frame.
static AVFrame *readable(const AVFrame *frame)
{
    AVFrame *view = av_frame_alloc();
    if (!view)
        return NULL;
    int ret = frame->hw_frames_ctx ? av_hwframe_map(view, frame, AV_HWFRAME_MAP_READ) : av_frame_ref(view, frame);
#if defined(_WIN32)
    if (ret < 0 && frame->hw_frames_ctx) {
        av_frame_unref(view);
        if ((ret = av_hwframe_transfer_data(view, frame, 0)) >= 0)
            ret = av_frame_copy_props(view, frame);
    }
#endif
    if (ret < 0)
        av_frame_free(&view);
    return view;
}

// Hand the decoded frame to the caller. On the Mac a picture from the video decoder is handed
// on where it lies, for the renderer to draw from (see vt_frames.h); on Windows it is moved
// aside within the graphics card's memory (see d3d_frames.h) when it is the renderer's own card
// that decodes; elsewhere it is copied out of the decoder's memory first.
// Returns 1, or 3 when the frame lies before the seek target and was dropped without copying.
static int produce(bsv_video *v, struct bsv_frame *out)
{
    double duration = v->frame->duration > 0 ? v->frame->duration * v->time_base
                                             : v->info.fps > 0 ? 1.0 / v->info.fps : 0.04;
    double pts = v->frame->best_effort_timestamp != AV_NOPTS_VALUE
                     ? v->frame->best_effort_timestamp * v->time_base - v->origin
                     : v->next_pts;
    v->next_pts = pts + duration;
    if (pts + duration <= v->skip_before || pts <= v->not_again) {
        av_frame_unref(v->frame);
        return 3;
    }

    AVFrame *frame = av_frame_alloc();
    if (!frame)
        return AVERROR(ENOMEM);
    av_frame_move_ref(frame, v->frame);
#if defined(_WIN32)
    bool aside = false;
    if (v->shared && frame->format == AV_PIX_FMT_D3D11) {
        int trc = frame->color_trc != AVCOL_TRC_UNSPECIFIED ? (int) frame->color_trc : v->info.transfer;
        AVFrame *ours = bsv_d3d_put_aside(&v->shelf, frame, trc != AVCOL_TRC_SMPTE2084 && trc != AVCOL_TRC_ARIB_STD_B67);
        if ((aside = ours != NULL)) {
            av_frame_free(&frame);
            frame = ours;
        }
        if (!v->shelf_said) {
            v->shelf_said = true;
            av_log(NULL, AV_LOG_INFO, "%s\n", aside ? "pictures stay in the graphics card's memory from decoder to screen"
                                                    : "pictures are copied out of the video decoder's memory to be drawn");
        }
    }
    if (!aside && frame->hw_frames_ctx && !(frame = copied_out(frame)))
        return AVERROR(EIO);
#elif !defined(__APPLE__)
    if (frame->hw_frames_ctx && !(frame = copied_out(frame)))
        return AVERROR(EIO);
#endif
    learn_from_frame(v, frame);

    out->avframe = frame;
    out->pts = pts;
    out->duration = duration;
    v->handed_out = pts;
    return 1;
}

// Add a packet to those kept. Takes the packet.
static void keep(bsv_video *v, AVPacket *pkt)
{
    if (v->recent_len == v->recent_cap) {
        int cap = v->recent_cap ? v->recent_cap * 2 : 256;
        AVPacket **grown = av_realloc_array(v->recent, cap, sizeof(*grown));
        if (!grown) {
            av_packet_free(&pkt);
            return;
        }
        v->recent = grown;
        v->recent_cap = cap;
    }
    v->recent[v->recent_len++] = pkt;
}

// Keep a packet the hardware is about to be given. A picture may lean on the pictures of the
// stretch before its own keyframe, so two stretches are kept: from the keyframe before last.
static void remember(bsv_video *v, const AVPacket *pkt)
{
    if (v->recent_len >= BSV_RECENT_MAX)
        forget_recent(v);
    if (pkt->flags & AV_PKT_FLAG_KEY) {
        int gone = v->recent_key;
        for (int i = 0; i < gone; i++)
            av_packet_free(&v->recent[i]);
        memmove(v->recent, v->recent + gone, (v->recent_len - gone) * sizeof(*v->recent));
        v->recent_len -= gone;
        v->recent_key = v->recent_len;
    }
    AVPacket *copy = av_packet_clone(pkt);
    if (copy)
        keep(v, copy);
}

// The hardware decoder has refused part of the stream. It does that for whole stretches a
// software decoder reads without complaint, and a film should not stop for it: decode the rest
// in software, starting again from the packets kept, and hand out only what was not handed out
// before. Returns 0 when software has taken over.
static int fall_back(bsv_video *v, int reason)
{
    char why[AV_ERROR_MAX_STRING_SIZE];
    av_strerror(reason, why, sizeof(why));
    if (v->handed_out > -DBL_MAX)
        av_log(NULL, AV_LOG_WARNING,
               "the hardware decoder gave up after the picture at %.3f s (%s): decoding in software from here\n",
               v->handed_out, why);
    else
        av_log(NULL, AV_LOG_WARNING,
               "the hardware decoder gave up before its first picture (%s): decoding in software\n", why);

    avcodec_free_context(&v->dec);
    av_buffer_unref(&v->hw_device);
    v->hw_format = AV_PIX_FMT_NONE;
    int code;
    if (start_decoder(v, 0, &code)) {
        // No decoder at all now: the calls below answer with an error from here on.
        avcodec_free_context(&v->dec);
        forget_recent(v);
        return -1;
    }
    v->not_again = v->handed_out;
    // From the keyframe before last, unless the last one has itself been handed out: then so
    // has every picture that leans on the stretch before it, and it is enough to start there.
    v->replay = 0;
    if (v->recent_key < v->recent_len) {
        const AVPacket *key = v->recent[v->recent_key];
        if ((key->flags & AV_PKT_FLAG_KEY) && key->pts != AV_NOPTS_VALUE &&
            key->pts * v->time_base - v->origin <= v->handed_out)
            v->replay = v->recent_key;
    }
    v->fell_at = av_gettime_relative();
    return 0;
}

// After a seek the pictures before the one asked for are decoded only for later ones to lean
// on. Those nothing leans on (most of the pictures between two others, in a film) are told
// apart by the decoder before it does any work on them: leaving them out takes a seek to
// the end of ten seconds without a keyframe from half a second to a quarter.
static void decode_what_is_needed(bsv_video *v, const AVPacket *pkt)
{
    bool wanted = true;
    if (pkt && pkt->pts != AV_NOPTS_VALUE) {
        double length = pkt->duration > 0 ? pkt->duration * v->time_base
                                           : v->info.fps > 0 ? 1.0 / v->info.fps : 0.04;
        // As `produce` tells a picture that is not wanted, were it decoded.
        wanted = pkt->pts * v->time_base - v->origin + length > v->skip_before;
    }
    v->dec->skip_frame = wanted ? AVDISCARD_DEFAULT : AVDISCARD_NONREF;
}

int bsv_video_send(bsv_video *v, void *avpacket)
{
    AVPacket *pkt = avpacket;
#if defined(__ANDROID__)
    if (v->droid)
        return droid_video_send(v, pkt);
#endif
    if (!v->dec) {
        av_packet_free(&pkt);
        return AVERROR_DECODER_NOT_FOUND;
    }
    if (v->replay >= 0) {
        // Software is still going through the packets kept; this one waits its turn behind them.
        if (pkt)
            keep(v, pkt);
        else
            v->end_waiting = 1;
        return 0;
    }
    if (v->info.hardware && pkt)
        remember(v, pkt);
    decode_what_is_needed(v, pkt);
    int ret = avcodec_send_packet(v->dec, pkt);
    av_packet_free(&pkt);
    // A damaged packet is skipped; the decoder recovers at the next keyframe.
    if (ret == AVERROR_INVALIDDATA || ret == AVERROR(EAGAIN) || ret == AVERROR_EOF)
        return 0;
    if (ret < 0 && v->info.hardware && fall_back(v, ret) == 0)
        return 0;
    return ret;
}

// While software catches up: give it the next packet kept. Returns 0 when there are no more.
static int replay_one(bsv_video *v)
{
    if (v->replay < v->recent_len) {
        if (avcodec_send_packet(v->dec, v->recent[v->replay]) != AVERROR(EAGAIN))
            v->replay++;
        return 1;
    }
    int ended = v->end_waiting;
    av_log(NULL, AV_LOG_INFO, "software caught up with the film %.0f ms after the hardware gave up\n",
           (av_gettime_relative() - v->fell_at) / 1000.0);
    forget_recent(v);
    if (ended)
        avcodec_send_packet(v->dec, NULL);
    return ended;
}

int bsv_video_receive(bsv_video *v, struct bsv_frame *out)
{
#if defined(__ANDROID__)
    if (v->droid)
        return droid_video_receive(v, out);
#endif
    if (!v->dec)
        return AVERROR_DECODER_NOT_FOUND;
    for (;;) {
        int ret = avcodec_receive_frame(v->dec, v->frame);
        if (ret == AVERROR(EAGAIN)) {
            if (v->replay >= 0 && replay_one(v))
                continue;
            return 0;
        }
        if (ret == AVERROR_EOF)
            return 2;
        if (ret < 0) {
            if (v->info.hardware && fall_back(v, ret) == 0)
                continue;
            return ret;
        }
        ret = produce(v, out);
        if (ret != 3)
            return ret;
    }
}

int bsv_video_is_hardware(const bsv_video *v)
{
    return v->info.hardware;
}

int bsv_video_waiting(const bsv_video *v)
{
#if defined(__ANDROID__)
    if (v->droid)
        return droid_video_waiting(v->droid);
#endif
    return 0;
}

void bsv_video_flush(bsv_video *v, double seconds)
{
#if defined(__ANDROID__)
    if (v->droid)
        droid_video_flush(v);
#endif
    if (v->dec)
        avcodec_flush_buffers(v->dec);
    forget_recent(v);
    v->handed_out = v->not_again = -DBL_MAX;
    v->next_pts = seconds;
    v->skip_before = seconds;
}

// ---- Sound decoding -------------------------------------------------------------------------

struct bsv_audio {
    AVCodecContext *dec;
    SwrContext *swr;
    AVFrame *frame;
    double time_base;
    double origin;
    int out_rate;
    AVChannelLayout out_layout;

    // What the converter is currently set up for.
    AVChannelLayout in_layout;
    enum AVSampleFormat in_format;
    int in_rate;

    float *buffer;
    int buffer_frames;
    double next_pts;
    int draining;
    // Folding channels down, the centre (where the voices are) goes in louder and the rest
    // quieter.
    int clear_speech;
};

void bsv_audio_close(bsv_audio *a)
{
    if (!a)
        return;
    av_frame_free(&a->frame);
    swr_free(&a->swr);
    avcodec_free_context(&a->dec);
    av_channel_layout_uninit(&a->in_layout);
    av_channel_layout_uninit(&a->out_layout);
    av_free(a->buffer);
    av_free(a);
}

bsv_audio *bsv_audio_open(const bsv_source *s, int out_rate, int out_channels, char *error, int error_len)
{
    if (!s->audio) {
        set_error(error, error_len, "the file has no sound", 0);
        return NULL;
    }
    bsv_audio *a = av_mallocz(sizeof(*a));
    if (!a)
        return NULL;
    a->time_base = av_q2d(s->audio->time_base);
    a->origin = s->origin;
    a->out_rate = out_rate;
    a->in_format = AV_SAMPLE_FMT_NONE;
    av_channel_layout_default(&a->out_layout, out_channels);

    int ret = 0;
    a->dec = avcodec_alloc_context3(s->audio_codec);
    if (!a->dec || (ret = avcodec_parameters_to_context(a->dec, s->audio->codecpar)) < 0) {
        set_error(error, error_len, "cannot set up the sound decoder", ret);
        goto fail;
    }
    a->dec->pkt_timebase = s->audio->time_base;
    if ((ret = avcodec_open2(a->dec, s->audio_codec, NULL)) < 0) {
        set_error(error, error_len, "cannot start the sound decoder", ret);
        goto fail;
    }
    if (!(a->frame = av_frame_alloc()))
        goto fail;
    return a;

fail:
    bsv_audio_close(a);
    return NULL;
}

int bsv_audio_send(bsv_audio *a, void *avpacket)
{
    AVPacket *pkt = avpacket;
    if (!pkt)
        a->draining = 1;
    int ret = avcodec_send_packet(a->dec, pkt);
    av_packet_free(&pkt);
    if (ret == AVERROR_INVALIDDATA || ret == AVERROR(EAGAIN) || ret == AVERROR_EOF)
        return 0;
    return ret;
}

// (Re)build the converter when the decoder's output format is new or has changed mid-stream.
static int prepare_converter(bsv_audio *a, const AVFrame *frame)
{
    AVChannelLayout layout = { 0 };
    if (frame->ch_layout.order == AV_CHANNEL_ORDER_UNSPEC)
        av_channel_layout_default(&layout, frame->ch_layout.nb_channels);
    else
        av_channel_layout_copy(&layout, &frame->ch_layout);

    if (a->swr && a->in_format == frame->format && a->in_rate == frame->sample_rate &&
        av_channel_layout_compare(&a->in_layout, &layout) == 0) {
        av_channel_layout_uninit(&layout);
        return 0;
    }
    swr_free(&a->swr);
    int ret = swr_alloc_set_opts2(&a->swr, &a->out_layout, AV_SAMPLE_FMT_FLT, a->out_rate,
                                  &layout, frame->format, frame->sample_rate, 0, NULL);
    if (ret >= 0) {
        // When channels are folded down, scale so the sum cannot clip.
        av_opt_set_double(a->swr, "rematrix_maxval", 1.0, 0);
        if (a->clear_speech) {
            // The usual fold puts the centre in at -3 dB, the surrounds at -3 and the bass
            // channel not at all; here the centre goes in at +3 and the surrounds at -6.
            av_opt_set_double(a->swr, "center_mix_level", 1.4125, 0);
            av_opt_set_double(a->swr, "surround_mix_level", 0.5, 0);
        }
        ret = swr_init(a->swr);
    }
    av_channel_layout_uninit(&a->in_layout);
    a->in_layout = layout;
    a->in_format = frame->format;
    a->in_rate = frame->sample_rate;
    return ret;
}

static int ensure_buffer(bsv_audio *a, int frames)
{
    if (frames <= a->buffer_frames)
        return 0;
    av_free(a->buffer);
    a->buffer = av_malloc_array((size_t) frames * a->out_layout.nb_channels, sizeof(float));
    a->buffer_frames = a->buffer ? frames : 0;
    return a->buffer ? 0 : AVERROR(ENOMEM);
}

int bsv_audio_receive(bsv_audio *a, const float **samples, int *frames, double *pts)
{
    int ret = avcodec_receive_frame(a->dec, a->frame);
    if (ret == AVERROR(EAGAIN))
        return 0;
    if (ret == AVERROR_EOF) {
        // The converter may still hold a tail of samples.
        if (!a->swr || !a->draining)
            return 2;
        a->draining = 0;
        int left = (int) swr_get_delay(a->swr, a->out_rate) + 32;
        if (ensure_buffer(a, left) < 0)
            return AVERROR(ENOMEM);
        uint8_t *out = (uint8_t *) a->buffer;
        int n = swr_convert(a->swr, &out, left, NULL, 0);
        if (n <= 0)
            return 2;
        *samples = a->buffer;
        *frames = n;
        *pts = a->next_pts;
        a->next_pts += n / (double) a->out_rate;
        return 1;
    }
    if (ret < 0)
        return ret;

    if ((ret = prepare_converter(a, a->frame)) < 0) {
        av_frame_unref(a->frame);
        return ret;
    }
    // Samples still inside the converter belong before this frame.
    double delay = swr_get_delay(a->swr, a->in_rate) / (double) a->in_rate;
    double frame_pts = a->frame->best_effort_timestamp != AV_NOPTS_VALUE
                           ? a->frame->best_effort_timestamp * a->time_base - a->origin - delay
                           : a->next_pts;

    int capacity = swr_get_out_samples(a->swr, a->frame->nb_samples);
    if (ensure_buffer(a, capacity) < 0) {
        av_frame_unref(a->frame);
        return AVERROR(ENOMEM);
    }
    uint8_t *out = (uint8_t *) a->buffer;
    int n = swr_convert(a->swr, &out, capacity, (const uint8_t **) a->frame->extended_data, a->frame->nb_samples);
    av_frame_unref(a->frame);
    if (n < 0)
        return n;

    *samples = a->buffer;
    *frames = n;
    *pts = frame_pts;
    a->next_pts = frame_pts + n / (double) a->out_rate;
    return 1;
}

void bsv_audio_set_clear_speech(bsv_audio *a, int on)
{
    if (a->clear_speech == !!on)
        return;
    a->clear_speech = !!on;
    // Made again with the new mix for the next frame.
    swr_free(&a->swr);
    a->in_format = AV_SAMPLE_FMT_NONE;
}

void bsv_audio_flush(bsv_audio *a)
{
    avcodec_flush_buffers(a->dec);
    a->draining = 0;
    // Dropping the converter also drops the samples it was holding from before the seek.
    swr_free(&a->swr);
    a->in_format = AV_SAMPLE_FMT_NONE;
}

// ---- Frames in between ----------------------------------------------------------------------

struct bsv_between {
    int method;
    int width, height;
    void *maker;
};

int bsv_between_built(int method)
{
#if defined(__APPLE__)
    if (method == BSV_BETWEEN_SYSTEM)
        return 1;
#endif
#if defined(BSV_HAVE_RIFE) && defined(_WIN32)
    // There the network finds the movement, and whole pictures are not made by it: that took
    // too long for large ones, and could be done with 8-bit ones only.
    if (method == BSV_BETWEEN_MOTION)
        return 1;
#elif defined(BSV_HAVE_RIFE)
    if (method == BSV_BETWEEN_NEURAL)
        return 1;
#endif
#if defined(__APPLE__)
    if (method == BSV_BETWEEN_MOTION)
        return 1;
#endif
    return 0;
}

bsv_between *bsv_between_open(int method, int width, int height, const char *param, const void *model,
                              size_t model_len, char *error, int error_len)
{
    bsv_between *m = calloc(1, sizeof(*m));
    if (!m)
        return NULL;
    m->method = method;
    m->width = width;
    m->height = height;
    switch (method) {
#if defined(__APPLE__)
    case BSV_BETWEEN_SYSTEM:
        m->maker = bsv_between_vt_open(width, height, error, error_len);
        break;
#endif
#if defined(BSV_HAVE_RIFE)
    case BSV_BETWEEN_NEURAL:
        m->maker = bsv_between_rife_open(width, height, param, model, model_len, error, error_len);
        break;
#endif
#if defined(__APPLE__)
    case BSV_BETWEEN_MOTION:
        m->maker = bsv_motion_vt_open(error, error_len);
        break;
#elif defined(_WIN32) && defined(BSV_HAVE_RIFE)
    case BSV_BETWEEN_MOTION:
        m->maker = bsv_motion_rife_open(param, model, model_len, error, error_len);
        break;
#endif
    default:
        set_error(error, error_len, "this way of making frames in between is not built for this system", 0);
    }
    if (!m->maker) {
        free(m);
        return NULL;
    }
    return m;
}

void bsv_between_close(bsv_between *m)
{
    if (!m)
        return;
#if defined(__APPLE__)
    if (m->method == BSV_BETWEEN_SYSTEM)
        bsv_between_vt_close(m->maker);
#endif
#if defined(BSV_HAVE_RIFE)
    if (m->method == BSV_BETWEEN_NEURAL)
        bsv_between_rife_close(m->maker);
#endif
#if defined(__APPLE__)
    if (m->method == BSV_BETWEEN_MOTION)
        bsv_motion_vt_close(m->maker);
#elif defined(_WIN32) && defined(BSV_HAVE_RIFE)
    if (m->method == BSV_BETWEEN_MOTION)
        bsv_motion_rife_close(m->maker);
#endif
    free(m);
}

int bsv_between_note(bsv_between *m, void *avframe, int fresh, float *astray)
{
    *astray = 0;
#if defined(__APPLE__)
    if (m->method == BSV_BETWEEN_MOTION && avframe) {
        float apart = 0;
        int result = bsv_motion_vt_note(m->maker, avframe, fresh != 0, astray, &apart);
        emitf(4, "movement: at %lld, astray %.2f, apart %.4f%s", (long long) ((AVFrame *) avframe)->pts, *astray, apart,
              result == BSV_MOTION_FOUND ? "" : fresh ? " (a fresh picture)" : " (nothing drawn between)");
        return result == BSV_MOTION_FOUND ? BSV_BETWEEN_MADE
             : result == BSV_MOTION_NONE ? BSV_BETWEEN_NONE
             : result == BSV_MOTION_UNSUITED ? BSV_BETWEEN_UNSUITED : BSV_BETWEEN_FAILED;
    }
#elif defined(_WIN32) && defined(BSV_HAVE_RIFE)
    if (m->method == BSV_BETWEEN_MOTION && avframe) {
        float unlike = 0, relit = 0;
        int result = bsv_motion_rife_note(m->maker, avframe, fresh != 0, &unlike, &relit);
        emitf(4, "movement: at %lld, unlike %.4f, relit %.3f%s", (long long) ((AVFrame *) avframe)->pts, unlike, relit,
              result == BSV_MOTION_FOUND ? "" : fresh ? " (a fresh picture)" : " (nothing drawn between)");
        *astray = unlike;
        return result == BSV_MOTION_FOUND ? BSV_BETWEEN_MADE
             : result == BSV_MOTION_NONE ? BSV_BETWEEN_NONE
             : result == BSV_MOTION_UNSUITED ? BSV_BETWEEN_UNSUITED : BSV_BETWEEN_FAILED;
    }
#endif
    return BSV_BETWEEN_FAILED;
}

// How unlike two pictures are, from every eighth point of their brightness: the mean
// difference (0 to 255), and how much of the picture sits at other levels than before (0 to
// 1). Movement changes the first and hardly the second; another shot changes both.
static void unlikeness(const AVFrame *a, const AVFrame *b, float *moved, float *relit)
{
    enum { STEP = 8, LEVELS = 32 };
    long counts_a[LEVELS] = { 0 }, counts_b[LEVELS] = { 0 };
    long long sum = 0;
    long points = 0;
    for (int y = STEP / 2; y < a->height; y += STEP) {
        const uint8_t *row_a = a->data[0] + (ptrdiff_t) y * a->linesize[0];
        const uint8_t *row_b = b->data[0] + (ptrdiff_t) y * b->linesize[0];
        for (int x = STEP / 2; x < a->width; x += STEP) {
            int pa = row_a[x], pb = row_b[x];
            sum += abs(pa - pb);
            counts_a[pa * LEVELS / 256]++;
            counts_b[pb * LEVELS / 256]++;
            points++;
        }
    }
    long changed = 0;
    for (int i = 0; i < LEVELS; i++)
        changed += labs(counts_a[i] - counts_b[i]);
    *moved = points ? (float) sum / points : 0;
    *relit = points ? (float) changed / (2.0f * points) : 0;
}

static int between_make(bsv_between *m, const AVFrame *a, const AVFrame *b, void **out, float *moved, float *relit);

int bsv_between_make(bsv_between *m, void *avframe_a, void *avframe_b, void **out, float *moved, float *relit)
{
    *out = NULL;
    *moved = *relit = 0;
    // The pictures' points are read here, wherever the pictures lie.
    AVFrame *a = readable(avframe_a), *b = readable(avframe_b);
    int result = a && b ? between_make(m, a, b, out, moved, relit) : BSV_BETWEEN_FAILED;
    av_frame_free(&a);
    av_frame_free(&b);
    return result;
}

static int between_make(bsv_between *m, const AVFrame *a, const AVFrame *b, void **out, float *moved, float *relit)
{
    if (m->method == BSV_BETWEEN_MOTION)
        return BSV_BETWEEN_FAILED; // that maker makes no frames: see bsv_between_note
    bool known = (a->format == AV_PIX_FMT_NV12 || a->format == AV_PIX_FMT_YUV420P) && b->format == a->format;
    if (!known || a->color_range == AVCOL_RANGE_JPEG || a->width != m->width || a->height != m->height
        || b->width != m->width || b->height != m->height)
        return BSV_BETWEEN_UNSUITED;

    // Between the last picture of one shot and the first of the next there is nothing to
    // make: every method draws the two melted into each other. The first picture is then
    // simply held, as it is without any of this.
    unlikeness(a, b, moved, relit);
    // Measured on a film on 2026-11-25: across cuts the two figures were 22 to 59 and 0.17
    // to 0.75; within the busiest shots (a screenful of text sliding by) 18 and 0.02. A cut
    // taken for movement shows a melted picture; movement taken for a cut only holds one
    // picture a moment longer, so the doubtful ones are called cuts.
    bool cut = *relit > 0.30f || *moved > 28.0f || (*moved > 16.0f && *relit > 0.12f);
    emitf(4, "between: moved %.1f, relit %.3f%s", *moved, *relit, cut ? " (a cut: nothing made)" : "");
    if (cut)
        return BSV_BETWEEN_NONE;

    AVFrame *made = av_frame_alloc();
    if (!made)
        return BSV_BETWEEN_FAILED;
    made->format = AV_PIX_FMT_NV12;
    made->width = m->width;
    made->height = m->height;
    int ret = av_frame_get_buffer(made, 0);
    if (ret >= 0)
        ret = av_frame_copy_props(made, b);
    if (ret >= 0) {
        ret = -1;
#if defined(__APPLE__)
        if (m->method == BSV_BETWEEN_SYSTEM)
            ret = bsv_between_vt_make(m->maker, a, b, made);
#endif
#if defined(BSV_HAVE_RIFE)
        if (m->method == BSV_BETWEEN_NEURAL)
            ret = bsv_between_rife_make(m->maker, a, b, made);
#endif
    }
    if (ret < 0) {
        av_frame_free(&made);
        return BSV_BETWEEN_FAILED;
    }
    *out = made;
    return BSV_BETWEEN_MADE;
}

void *bsv_frame_share(void *avframe)
{
    return av_frame_clone(avframe);
}

// ---- Still pictures -------------------------------------------------------------------------
//
// A picture of the video taken apart from playback, with a reader and a decoder of its own: the
// small ones shown over the seek bar, and a frame saved whole. HDR is brought down to SDR here,
// since a PNG is SDR: the light is mapped below the white of a page with a gentle shoulder, and
// BT.2020 colour is turned into BT.709.

struct bsv_still {
    AVFormatContext *fmt;
    AVStream *st;
    AVCodecContext *dec;
    AVPacket *pkt;
    double origin;
};

void bsv_still_close(bsv_still *s)
{
    if (!s)
        return;
    avcodec_free_context(&s->dec);
    av_packet_free(&s->pkt);
    avformat_close_input(&s->fmt);
    av_free(s);
}

bsv_still *bsv_still_open(const char *path, char *error, int error_len)
{
    bsv_still *s = av_mallocz(sizeof(*s));
    if (!s)
        return NULL;
    const AVCodec *codec = NULL;
    int ret = open_local(&s->fmt, path, NULL);
    if (ret < 0 || (ret = avformat_find_stream_info(s->fmt, NULL)) < 0) {
        set_error(error, error_len, "cannot open the file", ret);
        goto fail;
    }
    int index = av_find_best_stream(s->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, &codec, 0);
    if (index < 0 || !codec) {
        set_error(error, error_len, "the file has no video", 0);
        goto fail;
    }
    s->st = s->fmt->streams[index];
    for (unsigned i = 0; i < s->fmt->nb_streams; i++)
        s->fmt->streams[i]->discard = (int) i == index ? AVDISCARD_DEFAULT : AVDISCARD_ALL;
    // The same zero as the player's own reading, so a time means the same picture.
    if (s->fmt->start_time != AV_NOPTS_VALUE)
        s->origin = s->fmt->start_time / (double) AV_TIME_BASE;
    s->dec = avcodec_alloc_context3(codec);
    s->pkt = av_packet_alloc();
    if (!s->dec || !s->pkt) {
        set_error(error, error_len, "out of memory", 0);
        goto fail;
    }
    avcodec_parameters_to_context(s->dec, s->st->codecpar);
    s->dec->pkt_timebase = s->st->time_base;
    // A hover needs just one picture. Auto frame threading can retain a full
    // 4K decoder pool per CPU and decode far past the requested keyframe.
    s->dec->thread_count = 3;
    if ((ret = avcodec_open2(s->dec, codec, NULL)) < 0) {
        set_error(error, error_len, "cannot start the decoder", ret);
        goto fail;
    }
    return s;

fail:
    bsv_still_close(s);
    return NULL;
}

void bsv_still_info(const bsv_still *s, struct bsv_media_info *out)
{
    memset(out, 0, sizeof(*out));
    fill_info_of(out, s->fmt, s->st);
}

// The picture at `seconds`: the one on screen then (exact), or the nearest keyframe before.
static AVFrame *still_decode(bsv_still *s, double seconds, int exact)
{
    double unit = av_q2d(s->st->time_base);
    int64_t ts = llround((seconds + s->origin) / unit);
    if (avformat_seek_file(s->fmt, s->st->index, INT64_MIN, ts, ts, 0) < 0)
        return NULL;
    avcodec_flush_buffers(s->dec);
    AVFrame *got = av_frame_alloc(), *kept = NULL;
    bool draining = false;
    for (int decoded = 0; got && decoded < 1200;) {
        int ret = avcodec_receive_frame(s->dec, got);
        if (ret == 0) {
            decoded++;
            int64_t when = got->best_effort_timestamp != AV_NOPTS_VALUE ? got->best_effort_timestamp : got->pts;
            double at = when == AV_NOPTS_VALUE ? seconds : when * unit - s->origin;
            if (kept && at > seconds + 0.001)
                break; // the one kept was on screen at `seconds`
            av_frame_free(&kept);
            kept = av_frame_clone(got);
            av_frame_unref(got);
            if (!exact || at > seconds + 0.001)
                break;
            continue;
        }
        if (ret == AVERROR_EOF)
            break;
        if (ret != AVERROR(EAGAIN))
            break;
        if (draining)
            break;
        ret = av_read_frame(s->fmt, s->pkt);
        if (ret < 0) {
            avcodec_send_packet(s->dec, NULL);
            draining = true;
            continue;
        }
        if (s->pkt->stream_index == s->st->index)
            avcodec_send_packet(s->dec, s->pkt);
        av_packet_unref(s->pkt);
    }
    av_frame_free(&got);
    return kept;
}

// The frame made `width` x `height` RGB, 16 bits a channel, as it is coded (still PQ or HLG for
// HDR); woven fields made whole first.
static AVFrame *still_scale(AVFrame *in, int width, int height)
{
    AVFilterGraph *graph = avfilter_graph_alloc();
    AVFrame *out = av_frame_alloc();
    AVFilterContext *src = NULL, *sink = NULL, *last = NULL, *f = NULL;
    char args[256];
    int ret = graph && out ? 0 : AVERROR(ENOMEM);
    AVRational sar = in->sample_aspect_ratio.num > 0 ? in->sample_aspect_ratio : (AVRational){ 1, 1 };
    snprintf(args, sizeof(args), "video_size=%dx%d:pix_fmt=%d:time_base=1/1000:pixel_aspect=%d/%d:colorspace=%d:range=%d",
             in->width, in->height, in->format, sar.num, sar.den, in->colorspace, in->color_range);
#if LIBAVFILTER_VERSION_INT >= AV_VERSION_INT(12, 5, 100)
    // FFmpeg now negotiates chroma siting as part of the filter graph.
    size_t used = strlen(args);
    snprintf(args + used, sizeof(args) - used, ":chroma_location=%d", in->chroma_location);
#endif
    if (ret >= 0)
        ret = avfilter_graph_create_filter(&src, avfilter_get_by_name("buffer"), "in", args, NULL, graph);
    last = src;
    if (ret >= 0 && (in->flags & AV_FRAME_FLAG_INTERLACED)) {
        ret = avfilter_graph_create_filter(&f, avfilter_get_by_name("yadif"), "fields", "mode=send_frame:deint=interlaced", NULL, graph);
        if (ret >= 0)
            ret = avfilter_link(last, 0, f, 0);
        last = f;
    }
    if (ret >= 0) {
        snprintf(args, sizeof(args), "w=%d:h=%d:flags=bicubic", width, height);
        ret = avfilter_graph_create_filter(&f, avfilter_get_by_name("scale"), "size", args, NULL, graph);
        if (ret >= 0)
            ret = avfilter_link(last, 0, f, 0);
        last = f;
    }
    if (ret >= 0) {
        ret = avfilter_graph_create_filter(&f, avfilter_get_by_name("format"), "rgb", "pix_fmts=rgb48le", NULL, graph);
        if (ret >= 0)
            ret = avfilter_link(last, 0, f, 0);
        last = f;
    }
    if (ret >= 0)
        ret = avfilter_graph_create_filter(&sink, avfilter_get_by_name("buffersink"), "out", NULL, NULL, graph);
    if (ret >= 0)
        ret = avfilter_link(last, 0, sink, 0);
    if (ret >= 0)
        ret = avfilter_graph_config(graph, NULL);
    if (ret >= 0) {
        in->pts = 0;
        ret = av_buffersrc_add_frame_flags(src, in, AV_BUFFERSRC_FLAG_KEEP_REF);
    }
    if (ret >= 0)
        ret = av_buffersrc_add_frame(src, NULL);
    if (ret >= 0)
        ret = av_buffersink_get_frame(sink, out);
    avfilter_graph_free(&graph);
    if (ret < 0)
        av_frame_free(&out);
    return out;
}

static float srgb_encode(float v)
{
    v = v < 0 ? 0 : v > 1 ? 1 : v;
    return v <= 0.0031308f ? 12.92f * v : 1.055f * powf(v, 1 / 2.4f) - 0.055f;
}

// 16-bit RGB as coded into 8-bit sRGB. HDR (PQ, HLG) is turned into light, mapped below the
// white of an SDR page (203 cd/m²) with highlights eased in up to the content's peak, and its
// BT.2020 colour into BT.709; SDR is passed as it is.
static void still_to_sdr(const AVFrame *rgb, uint8_t *out, int out_stride, enum AVColorTransferCharacteristic trc,
                         enum AVColorPrimaries primaries, float peak_nits)
{
    bool pq = trc == AVCOL_TRC_SMPTE2084, hlg = trc == AVCOL_TRC_ARIB_STD_B67;
    float *light = NULL;
    if (pq || hlg) {
        light = av_malloc(65536 * sizeof(float));
        if (!light)
            pq = hlg = false;
    }
    if (light) {
        for (int i = 0; i < 65536; i++) {
            float e = i / 65535.0f;
            if (pq) {
                const float m1 = 0.1593017578125f, m2 = 78.84375f, c1 = 0.8359375f, c2 = 18.8515625f, c3 = 18.6875f;
                float p = powf(e, 1 / m2);
                light[i] = 10000 * powf(fmaxf(p - c1, 0) / (c2 - c3 * p), 1 / m1);
            } else {
                // Scene light; the system gamma of a 1000 cd/m² display is applied per pixel below.
                const float a = 0.17883277f, b = 0.28466892f, c = 0.55991073f;
                light[i] = e <= 0.5f ? e * e / 3 : (expf((e - c) / a) + b) / 12;
            }
        }
    }
    const float white = 203;
    float top = (peak_nits > white ? peak_nits : 1000) / white;
    bool wide = primaries == AVCOL_PRI_BT2020 || pq || hlg;
    for (int y = 0; y < rgb->height; y++) {
        const uint16_t *row = (const uint16_t *) (rgb->data[0] + (size_t) y * rgb->linesize[0]);
        uint8_t *dst = out + (size_t) y * out_stride;
        for (int x = 0; x < rgb->width; x++) {
            if (!light) {
                dst[3 * x] = row[3 * x] >> 8;
                dst[3 * x + 1] = row[3 * x + 1] >> 8;
                dst[3 * x + 2] = row[3 * x + 2] >> 8;
                continue;
            }
            float r = light[row[3 * x]], g = light[row[3 * x + 1]], b = light[row[3 * x + 2]];
            if (hlg) {
                float ys = 0.2627f * r + 0.6780f * g + 0.0593f * b;
                float k = 1000 * powf(fmaxf(ys, 1e-6f), 0.2f);
                r *= k, g *= k, b *= k;
            }
            r /= white, g /= white, b /= white;
            // The brightest channel is eased under 1, the others kept in proportion: hue stays.
            float m = fmaxf(r, fmaxf(g, b));
            if (m > 0) {
                float eased = m * (1 + m / (top * top)) / (1 + m);
                float k = eased / m;
                r *= k, g *= k, b *= k;
            }
            if (wide) {
                float r7 = 1.6605f * r - 0.5876f * g - 0.0728f * b;
                float g7 = -0.1246f * r + 1.1329f * g - 0.0083f * b;
                float b7 = -0.0182f * r - 0.1006f * g + 1.1187f * b;
                r = r7, g = g7, b = b7;
            }
            dst[3 * x] = (uint8_t) lroundf(srgb_encode(r) * 255);
            dst[3 * x + 1] = (uint8_t) lroundf(srgb_encode(g) * 255);
            dst[3 * x + 2] = (uint8_t) lroundf(srgb_encode(b) * 255);
        }
    }
    av_free(light);
}

static int write_png(const uint8_t *rgb, int width, int height, const char *path)
{
    const AVCodec *codec = avcodec_find_encoder(AV_CODEC_ID_PNG);
    AVCodecContext *enc = codec ? avcodec_alloc_context3(codec) : NULL;
    AVFrame *frame = av_frame_alloc();
    AVPacket *pkt = av_packet_alloc();
    int ret = enc && frame && pkt ? 0 : AVERROR(ENOMEM);
    if (ret >= 0) {
        enc->width = width;
        enc->height = height;
        enc->pix_fmt = AV_PIX_FMT_RGB24;
        enc->time_base = (AVRational){ 1, 25 };
        ret = avcodec_open2(enc, codec, NULL);
    }
    if (ret >= 0) {
        frame->format = AV_PIX_FMT_RGB24;
        frame->width = width;
        frame->height = height;
        frame->data[0] = (uint8_t *) rgb;
        frame->linesize[0] = width * 3;
        ret = avcodec_send_frame(enc, frame);
    }
    if (ret >= 0)
        ret = avcodec_send_frame(enc, NULL);
    if (ret >= 0)
        ret = avcodec_receive_packet(enc, pkt);
    if (ret >= 0) {
        // Written beside and then put in place, so nobody reads half a file.
        char *part = av_asprintf("%s.part", path);
        FILE *f = part ? fopen(part, "wb") : NULL;
        if (!f || fwrite(pkt->data, 1, pkt->size, f) != (size_t) pkt->size)
            ret = AVERROR(EIO);
        if (f && fclose(f) != 0)
            ret = AVERROR(EIO);
#if defined(_WIN32)
        if (ret >= 0)
            remove(path);
#endif
        if (ret >= 0 && rename(part, path) != 0)
            ret = AVERROR(EIO);
        if (ret < 0 && part)
            remove(part);
        av_free(part);
    }
    av_packet_free(&pkt);
    av_frame_free(&frame);
    avcodec_free_context(&enc);
    return ret;
}

int bsv_still_save(bsv_still *s, double seconds, int width, int exact, const char *path, char *error, int error_len)
{
    AVFrame *frame = still_decode(s, seconds, exact);
    if (!frame) {
        set_error(error, error_len, "no picture there", 0);
        return -1;
    }
    // As shown: pixels that are not square (a DVD, HDV) made so.
    double sar = frame->sample_aspect_ratio.num > 0 ? av_q2d(frame->sample_aspect_ratio) : 1;
    double shown_w = frame->width * sar, shown_h = frame->height;
    int w = width > 0 ? width : (int) lround(shown_w);
    int h = (int) lround(w * shown_h / shown_w);
    w += w & 1, h += h & 1;

    float peak = 0;
    const AVFrameSideData *sd = av_frame_get_side_data(frame, AV_FRAME_DATA_CONTENT_LIGHT_LEVEL);
    if (sd)
        peak = ((const AVContentLightMetadata *) sd->data)->MaxCLL;
    if (!peak && (sd = av_frame_get_side_data(frame, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA))) {
        const AVMasteringDisplayMetadata *m = (const AVMasteringDisplayMetadata *) sd->data;
        if (m->has_luminance)
            peak = av_q2d(m->max_luminance);
    }
    enum AVColorTransferCharacteristic trc = frame->color_trc;
    enum AVColorPrimaries primaries = frame->color_primaries;

    AVFrame *rgb = still_scale(frame, w, h);
    av_frame_free(&frame);
    if (!rgb) {
        set_error(error, error_len, "cannot convert the picture", 0);
        return -1;
    }
    uint8_t *pixels = av_malloc((size_t) rgb->width * rgb->height * 3);
    int ret = pixels ? 0 : AVERROR(ENOMEM);
    if (pixels) {
        still_to_sdr(rgb, pixels, rgb->width * 3, trc, primaries, peak);
        ret = write_png(pixels, rgb->width, rgb->height, path);
    }
    av_free(pixels);
    av_frame_free(&rgb);
    if (ret < 0) {
        set_error(error, error_len, "cannot write the picture", ret);
        return -1;
    }
    return 0;
}

// ---- Sound at another speed --------------------------------------------------------------
//
// FFmpeg's atempo: the sound is cut into short overlapping pieces that are laid down closer
// together or further apart, so that it goes faster or slower and keeps its pitch.

struct bsv_tempo {
    AVFilterGraph *graph;
    AVFilterContext *in, *out;
    AVFrame *frame;     // the last one handed out, kept until the next call
    AVChannelLayout layout;
    int rate;
    int64_t sent;
};

void bsv_tempo_close(bsv_tempo *t)
{
    if (!t)
        return;
    avfilter_graph_free(&t->graph);
    av_frame_free(&t->frame);
    av_channel_layout_uninit(&t->layout);
    av_free(t);
}

// Night: quiet passages raised and loud ones brought down towards the speech, so that speech
// is heard without the explosions being too loud. On ten minutes of an action film this
// halved the loudness range (12.8 LU to 5.8) at much the same average loudness; a compressor
// alone barely narrowed it. A limiter keeps the peaks under full scale; it looks a
// millisecond ahead, and nothing else in the chain looks ahead at all.
#define NIGHT_FILTERS "compand=attacks=0.02:decays=0.3:points=-80/-80|-50/-36|-30/-22|-15/-16|0/-12:soft-knee=6:gain=3," \
                      "alimiter=limit=0.9:attack=1:release=80:level=0"

bsv_tempo *bsv_tempo_open(int rate, int channels, double speed, int night, char *error, int error_len)
{
    bsv_tempo *t = av_mallocz(sizeof(*t));
    if (!t)
        return NULL;
    t->rate = rate;
    av_channel_layout_default(&t->layout, channels);
    char layout[64];
    av_channel_layout_describe(&t->layout, layout, sizeof(layout));

    char in_args[160], chain[512];
    snprintf(in_args, sizeof(in_args), "time_base=1/%d:sample_rate=%d:sample_fmt=flt:channel_layout=%s",
             rate, rate, layout);
    // At its own speed the sound does not go through atempo at all: nothing of it is moved.
    char tempo[48] = "";
    if (speed > 0 && fabs(speed - 1) > 1e-3)
        snprintf(tempo, sizeof(tempo), "atempo=tempo=%.6f,", speed);
    snprintf(chain, sizeof(chain), "%s%s%saformat=sample_fmts=flt:sample_rates=%d:channel_layouts=%s",
             night ? NIGHT_FILTERS : "", night ? "," : "", tempo, rate, layout);

    AVFilterInOut *inputs = avfilter_inout_alloc(), *outputs = avfilter_inout_alloc();
    int ret;
    t->graph = avfilter_graph_alloc();
    t->frame = av_frame_alloc();
    if (!t->graph || !t->frame || !inputs || !outputs) {
        ret = AVERROR(ENOMEM);
        goto fail;
    }
    if ((ret = avfilter_graph_create_filter(&t->in, avfilter_get_by_name("abuffer"), "in", in_args, NULL, t->graph)) < 0 ||
        (ret = avfilter_graph_create_filter(&t->out, avfilter_get_by_name("abuffersink"), "out", NULL, NULL, t->graph)) < 0)
        goto fail;
    // The chain is written out as text: the source feeds its first filter, the last feeds the sink.
    outputs->name = av_strdup("in");
    outputs->filter_ctx = t->in;
    inputs->name = av_strdup("out");
    inputs->filter_ctx = t->out;
    if ((ret = avfilter_graph_parse_ptr(t->graph, chain, &inputs, &outputs, NULL)) < 0 ||
        (ret = avfilter_graph_config(t->graph, NULL)) < 0)
        goto fail;
    avfilter_inout_free(&inputs);
    avfilter_inout_free(&outputs);
    return t;

fail:
    avfilter_inout_free(&inputs);
    avfilter_inout_free(&outputs);
    set_error(error, error_len, "cannot set up the sound's filters", ret);
    bsv_tempo_close(t);
    return NULL;
}

int bsv_tempo_send(bsv_tempo *t, const float *samples, int frames)
{
    if (frames <= 0)
        return av_buffersrc_add_frame(t->in, NULL);
    AVFrame *f = av_frame_alloc();
    if (!f)
        return AVERROR(ENOMEM);
    f->format = AV_SAMPLE_FMT_FLT;
    f->sample_rate = t->rate;
    f->nb_samples = frames;
    f->pts = t->sent;
    int ret = av_channel_layout_copy(&f->ch_layout, &t->layout);
    if (ret >= 0)
        ret = av_frame_get_buffer(f, 0);
    if (ret >= 0) {
        memcpy(f->data[0], samples, (size_t) frames * t->layout.nb_channels * sizeof(float));
        t->sent += frames;
        ret = av_buffersrc_add_frame(t->in, f);
    }
    av_frame_free(&f);
    return ret;
}

int bsv_tempo_receive(bsv_tempo *t, const float **samples, int *frames)
{
    av_frame_unref(t->frame);
    int ret = av_buffersink_get_frame(t->out, t->frame);
    if (ret == AVERROR(EAGAIN))
        return 0;
    if (ret == AVERROR_EOF)
        return 2;
    if (ret < 0)
        return ret;
    *samples = (const float *) t->frame->data[0];
    *frames = t->frame->nb_samples;
    return 1;
}

// ---- Rendering ------------------------------------------------------------------------------

#define BSV_SUB_EVENTS 32

// What one layer of subtitles has drawn, ready for the screen.
struct sub_canvas {
#if defined(__ANDROID__)
    unsigned serial; // goes up each time the contents change
#else
    pl_tex tex;
#endif
    uint8_t *buffer;
    size_t buffer_size;
    int x, y, w, h;       // where the texture's contents go
    int frame_w, frame_h; // the size text was last laid out for
    bool ready;
};

// Where the picture is in the window, in the window's pixels, and how large the window is.
struct sub_view {
    float left, top, width, height;
    int window_w, window_h;
    // The share of the picture's width and of its height that is shown, when part of it is
    // cut away; 0 where that is not said, and the whole picture is taken to be there.
    float across, down;
};

// Where in the window a layer of subtitles goes.
struct sub_rect {
    float x0, y0, x1, y1;
};

#if !defined(__ANDROID__)
// Pictures of moments between two of the video's: see motion_draw.inc.
struct queued;
#define BSV_MAPPED 32
#define MOTION_STEPS 16

struct motion_draw {
    bool on;
    float curve[MOTION_STEPS + 1]; // the moment drawn for the true moment, at even steps
    pl_dispatch dp;
    pl_tex moved, share;
    pl_tex planes[4];
    bool failed; // the drawing does not run on this graphics card; said once
    bool said;
    int unread;  // fields that could not be put before the renderer, one after another
    int unfit;   // pairs whose planes the drawing does not take, one after another
    uint64_t ns; // what the drawing took of the GPU, for the refresh being drawn
    // A picture is drawn anew at every `every`-th refresh only, and stands for the ones
    // between (bsv_gpu_set_motion_every). `held` says what stands: nothing, a picture drawn
    // here, or one of the film's own, known by `held_serial`. `since` counts the refreshes.
    int every, since;
    enum { MOTION_HELD_NONE, MOTION_HELD_MADE, MOTION_HELD_WHOLE } held;
    uint64_t held_signature, held_serial;
    // For scripts/motion-check.sh: a folder the first plane of every picture drawn half-way
    // between two is written to, named by the time of the later of the two as its frame
    // has it; and the last written, by that picture's number.
    const char *check;
    uint64_t checked;
};
#endif

struct bsv_gpu {
#if defined(__ANDROID__)
    struct droid_out *out; // the windows the decoder and the subtitles draw into
#else
    pl_log log;
    // The graphics API underneath: Direct3D 11 on Windows, Vulkan elsewhere (over Metal on the
    // Mac). Everything after `gpu` is the same for both.
#if defined(_WIN32)
    pl_d3d11 d3d;
    IDXGISwapChain1 *composition; // our own swapchain, when drawing into an application's panel
    bsv_d3d *pictures; // pictures in this device's memory, and RTX Video; NULL: copied to it
    bool rtx_upscaling;        // RTX Video Super Resolution is asked for
    float window_w, window_h;  // the surface drawn to last
#else
    pl_vk_inst inst;
    VkSurfaceKHR surface;
    pl_vulkan vk;
#if defined(__APPLE__)
#endif
#endif
#if defined(__APPLE__)
    // Pictures of the system's video decoder drawn from where they lie; NULL where the
    // graphics device cannot, and they are copied instead.
    bsv_vt *vt;
    struct vt_mapped *vt_retired; // pictures the queue is done with, the GPU perhaps not
    void *metal_layer; // borrowed for the lifetime of the GPU
    struct bsv_refresh *refresh;
    bool clocked, can_repeat, explicit_peak;
    uint64_t last_signature;
    struct bsv_render_stats last_stats;
    bool vt_said; // which of the two was said in the log
#endif
    pl_gpu gpu;
    pl_cache cache; // compiled shaders, which the caller keeps in a file between runs
    pl_swapchain sw;
    pl_renderer rr;
    pl_queue queue;
    // The frames of one drawing as the renderer is given them when SDR is raised: the
    // queue's own, each with where its white is on this display written in (bsv_gpu_render).
    struct pl_frame *raised;
    const struct pl_frame **raised_at;
    int raised_room;
    float raised_white; // the white last written in
    int not_raised;                   // drawings in a row that were to be raised and were not
    pl_options opts;
    // Pictures of moments between two of the video's (motion_draw.inc), and the pictures the
    // renderer holds mapped just now, which carry what those are drawn from.
    struct motion_draw motion;
    struct queued *mapped[BSV_MAPPED];
    bool ignore_dovi; // show a Dolby Vision file's base layer as it is, without its RPU
    bool took_later;  // of two pictures sharing a refresh, the later one was shown last time
    double asked_for; // the moment the last refresh was drawn for

    // Upscaling by a small neural network: a shader in mpv's format that doubles the picture
    // before the renderer fits it to the window. `upscaler_hook` is what the renderer is
    // given: the parsed shader with our own functions in front of its, to see what it did.
    const struct pl_hook *upscaler;
    struct pl_hook upscaler_hook;
    const struct pl_hook *hooks[1];
    bool upscaler_failed;  // the shader could not be built or run here; said once
    bool downscaler_chosen; // the options name a filter for making a picture smaller
    bool linear_chosen;     // the options say whether pictures are scaled in linear light
    bool frame_begun;      // the renderer drew a picture during this call...
    bool frame_upscaled;   // ...and the shader gave it a larger one
    bool upscaled;         // so for the picture on screen
    uint64_t pass_ns;      // GPU time of the passes run during this call
    // The user's brightness, contrast and saturation for the picture.
    struct pl_color_adjustment adjust;
#endif

    // Subtitles. Text is drawn by libass; pictures come ready-made from the decoder.
    int subs_kind; // 0 off, 1 text, 2 pictures
    int subs_video_w, subs_video_h;
    ASS_Library *ass;
    ASS_Renderer *ass_renderer;
    ASS_Renderer *ass_renderer2; // the second track's: each keeps its own settings
#if defined(__ANDROID__)
    struct droid_fonts *fonts, *fonts2; // each renderer's (bsv_android_fonts.inc)
#endif
    ASS_Track *ass_track;
    bsv_sub_event *sub_events[BSV_SUB_EVENTS]; // picture events, in the order they start
    int sub_event_count;
    const bsv_sub_event *sub_shown; // the picture event now in the texture
    struct sub_canvas sub;
    // A second track, of text only, shown at the top: two languages at once.
    ASS_Track *ass_track2;
    bool sub2_plain;
    struct sub_canvas sub2;
    float sub_lift; // pixels at the bottom of the window that subtitles keep clear of
    double sub_delay; // seconds subtitles are shown after the moment they are timed for
    // How the picture is placed: a shape other than its own (width over height, 0 for its
    // own), a shape it is cut down to (0 for none), and whether it fills the window.
    double shape, cut;
    bool fill;
    float sub_scale; // text size, 1 = as styled
    float sub_nits;  // how bright subtitle white is, cd/m²; 0 = SDR white
    // The user's look for plain text subtitles (those without styling of their own): yellow
    // rather than white, on a box rather than outlined. For every kind: how far above the
    // bottom (a fraction of the picture's height), and text in the black bars below a
    // picture narrower than the window's shape rather than over the picture.
    bool sub_plain;
    bool sub_yellow, sub_boxed, sub_in_bars;
    float sub_height;
    // The look last given to each layer's renderer (the bottom one's, the top one's), 0 for
    // none yet: see subs_override.
    unsigned sub_look_given[2];
};

#if !defined(__ANDROID__)
static void motion_close(bsv_gpu *g);
#endif

#if !defined(__ANDROID__)
// ---- Upscaling ------------------------------------------------------------------------------

// The renderer calls these in place of the shader's own, which they pass everything on to.
// A picture is drawn once and then kept by the renderer for every refresh it is on screen, so
// "upscaled" is noted when a picture is drawn and holds until the next one is.
static void upscaler_reset(void *priv)
{
    bsv_gpu *g = priv;
    if (g->upscaler->reset)
        g->upscaler->reset(g->upscaler->priv);
}

static struct pl_hook_res upscaler_run(void *priv, const struct pl_hook_params *params)
{
    bsv_gpu *g = priv;
    struct pl_hook_res res = g->upscaler->hook(g->upscaler->priv, params);
    if (res.failed) {
        if (!g->upscaler_failed)
            emit(2, "the upscaling shader does not run on this graphics card: the picture is scaled the usual way");
        g->upscaler_failed = true;
    } else if (res.output == PL_HOOK_SIG_TEX && res.tex && params->tex
               && res.tex->params.w > params->tex->params.w) {
        g->frame_upscaled = true;
    }
    return res;
}

// The renderer's options after they were reset or the shader changed: ours is the only hook,
// and the picture is adjusted as the user asked.
static void put_upscaler(bsv_gpu *g)
{
    g->hooks[0] = &g->upscaler_hook;
    g->opts->params.hooks = g->hooks;
    g->opts->params.num_hooks = g->upscaler ? 1 : 0;
    g->opts->params.color_adjustment = &g->adjust;
}

void bsv_gpu_set_adjustment(bsv_gpu *g, float brightness, float contrast, float saturation)
{
    g->adjust.brightness = brightness;
    g->adjust.contrast = contrast;
    g->adjust.saturation = saturation;
}

static void count_pass(void *priv, const struct pl_render_info *info)
{
    bsv_gpu *g = priv;
    g->pass_ns += info->pass->last;
    if (info->stage == PL_RENDER_STAGE_FRAME)
        g->frame_begun = true;
}

int bsv_gpu_set_upscaler(bsv_gpu *g, const char *shader, size_t len)
{
    if (g->upscaler) {
        const struct pl_hook *old = g->upscaler;
        g->upscaler = NULL;
        put_upscaler(g);
        pl_mpv_user_shader_destroy(&old);
    }
    g->upscaled = false;
    g->upscaler_failed = false;
    // A shader that failed is left out by the renderer from then on; a new one starts clean.
    pl_renderer_reset_errors(g->rr, &(struct pl_render_errors) { .errors = PL_RENDER_ERR_HOOKS });
    // Pictures already drawn are kept by the renderer as they were drawn: draw them again.
    pl_renderer_flush_cache(g->rr);
    if (!shader || !len)
        return 0;

    const struct pl_hook *parsed = pl_mpv_user_shader_parse(g->gpu, shader, len);
    if (!parsed)
        return -1;
    g->upscaler = parsed;
    g->upscaler_hook = *parsed;
    g->upscaler_hook.priv = g;
    g->upscaler_hook.reset = upscaler_reset;
    g->upscaler_hook.hook = upscaler_run;
    put_upscaler(g);
    return 0;
}

int bsv_gpu_cache_load(bsv_gpu *g, const void *data, size_t len)
{
    return pl_cache_load(g->cache, data, len);
}

size_t bsv_gpu_cache_save(bsv_gpu *g, void *data, size_t size)
{
    return pl_cache_save(g->cache, data, size);
}

uint64_t bsv_gpu_cache_signature(bsv_gpu *g)
{
    return pl_cache_signature(g->cache);
}

#endif

// ---- Subtitles on the GPU's side -------------------------------------------------------------

// Plain-text subtitles (SRT, WebVTT, MP4 text) carry no styling of their own. This is theirs:
// laid out for a 1080-line picture and scaled with it, slightly off-white so a line of text is
// not the brightest thing in a dark scene.
// A plain, well-made face that every installation of the system has.
#if defined(_WIN32)
#define BSV_SUBTITLE_FONT "Segoe UI"
#elif defined(__ANDROID__)
#define BSV_SUBTITLE_FONT "Roboto"
#else
#define BSV_SUBTITLE_FONT "Helvetica Neue"
#endif
// Android has nothing libass can ask for a font by name, so it is given the file of the
// system's own face, used wherever the subtitles bring no font of their own, and the system's
// other fonts for the letters that one lacks (bsv_android_fonts.inc).
#if defined(__ANDROID__)
#define BSV_SUBTITLE_FONT_FILE "/system/fonts/Roboto-Regular.ttf"
#define BSV_SUBTITLE_FONT_PROVIDER ASS_FONTPROVIDER_NONE
#else
#define BSV_SUBTITLE_FONT_FILE NULL
#define BSV_SUBTITLE_FONT_PROVIDER ASS_FONTPROVIDER_AUTODETECT
#endif

#if defined(__ANDROID__)
#include "bsv_android_fonts.inc"
#endif

// The style of text that brings none. Its last field, Encoding, is -1 for each line to be set in
// the direction of its own first letter: any other value sets them all from left to right, as
// ASS files expect, and the question mark closing a line of Hebrew then stands at its beginning.
static const char DEFAULT_ASS_HEADER[] =
    "[Script Info]\n"
    "ScriptType: v4.00+\n"
    "PlayResX: 1920\n"
    "PlayResY: 1080\n"
    "WrapStyle: 0\n"
    "ScaledBorderAndShadow: yes\n"
    "\n"
    "[V4+ Styles]\n"
    "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, "
    "Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, "
    "Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n"
    "Style: Default," BSV_SUBTITLE_FONT ",60,&H00E6E6E6,&H00E6E6E6,&H00101010,&H78000000,"
    "0,0,0,0,100,100,0,0,1,2.6,1.2,2,140,140,62,-1\n"
    "\n"
    "[Events]\n"
    "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";

static void quiet_ass(int level, const char *fmt, va_list args, void *data)
{
    if (level > 2 || !g_log_fn)
        return;
    char buf[512];
    vsnprintf(buf, sizeof(buf), fmt, args);
    emit(2, buf);
}

static bool ensure_ass(bsv_gpu *g)
{
    if (g->ass)
        return true;
    g->ass = ass_library_init();
    if (!g->ass)
        return false;
    ass_set_message_cb(g->ass, quiet_ass, NULL);
    ass_set_extract_fonts(g->ass, 1);
    return true;
}

static void subs_drop_events(bsv_gpu *g)
{
    for (int i = 0; i < g->sub_event_count; i++)
        bsv_sub_event_free(g->sub_events[i]);
    g->sub_event_count = 0;
    g->sub_shown = NULL;
    g->sub.ready = false;
}

static void subs_free(bsv_gpu *g)
{
    subs_drop_events(g);
    if (g->ass_track)
        ass_free_track(g->ass_track);
    if (g->ass_track2)
        ass_free_track(g->ass_track2);
#if defined(__ANDROID__)
    // Before the renderers they were made for.
    droid_fonts_free(&g->fonts);
    droid_fonts_free(&g->fonts2);
#endif
    if (g->ass_renderer)
        ass_renderer_done(g->ass_renderer);
    if (g->ass_renderer2)
        ass_renderer_done(g->ass_renderer2);
    if (g->ass)
        ass_library_done(g->ass);
    g->ass_track = NULL;
    g->ass_track2 = NULL;
    g->ass_renderer = NULL;
    g->ass_renderer2 = NULL;
    g->ass = NULL;
    g->sub_look_given[0] = g->sub_look_given[1] = 0;
    av_freep(&g->sub.buffer);
    g->sub.buffer_size = 0;
    av_freep(&g->sub2.buffer);
    g->sub2.buffer_size = 0;
}

void bsv_gpu_subs_add_font(bsv_gpu *g, const char *name, const void *data, int len)
{
    if (ensure_ass(g))
        ass_add_font(g->ass, name, data, len);
}

// The renderer for one layer of text (the bottom one's, or the `second`), made the first time
// it is needed, for a track in `letters` (see bsv_gpu_subs_begin).
static ASS_Renderer *subs_renderer(bsv_gpu *g, bool second, const char *letters)
{
    ASS_Renderer **renderer = second ? &g->ass_renderer2 : &g->ass_renderer;
#if defined(__ANDROID__)
    struct droid_fonts **fonts = second ? &g->fonts2 : &g->fonts;
#endif
    if (!*renderer && ensure_ass(g)) {
        *renderer = ass_renderer_init(g->ass);
#if defined(__ANDROID__)
        if (*renderer && (*fonts = droid_fonts_new(*renderer))) {
            droid_fonts_begin(*fonts, *renderer, letters);
            return *renderer;
        }
#endif
        if (*renderer)
            ass_set_fonts(*renderer, BSV_SUBTITLE_FONT_FILE, BSV_SUBTITLE_FONT, BSV_SUBTITLE_FONT_PROVIDER, NULL, 1);
    }
#if defined(__ANDROID__)
    else if (*fonts)
        droid_fonts_begin(*fonts, *renderer, letters);
#endif
    return *renderer;
}

// A track of text, styled by `header`, or by the built-in style when there is none.
static ASS_Track *subs_new_track(bsv_gpu *g, const char *header, int header_len)
{
    if (!ensure_ass(g))
        return NULL;
    ASS_Track *track = ass_new_track(g->ass);
    if (!track)
        return NULL;
    if (header && header_len > 0)
        ass_process_codec_private(track, header, header_len);
    else {
        ass_process_codec_private(track, DEFAULT_ASS_HEADER, (int) strlen(DEFAULT_ASS_HEADER));
        // Brackets are turned in pairs: without this "WALL-E (2008)" inside a line of Hebrew has
        // its closing one before the W.
        ass_track_set_feature(track, ASS_FEATURE_BIDI_BRACKETS, 1);
    }
    // The same line can arrive twice after a seek; libass then keeps one.
    ass_set_check_readorder(track, 1);
    return track;
}

void bsv_gpu_subs_begin(bsv_gpu *g, int kind, const char *header, int header_len, const char *letters, int video_w,
                        int video_h)
{
    subs_drop_events(g);
    if (g->ass_track) {
        ass_free_track(g->ass_track);
        g->ass_track = NULL;
    }
    g->subs_kind = kind;
    g->sub_plain = !(header && header_len > 0);
    g->subs_video_w = video_w;
    g->subs_video_h = video_h;
#if defined(__ANDROID__)
    if (kind != 1)
        droid_fonts_end(g->fonts);
#endif
    if (kind != 1)
        return;
    if (subs_renderer(g, false, letters))
        g->ass_track = subs_new_track(g, header, header_len);
    if (!g->ass_track)
        g->subs_kind = 0;
}

void bsv_gpu_subs2_begin(bsv_gpu *g, int on, const char *header, int header_len, const char *letters, int video_w,
                         int video_h)
{
    if (g->ass_track2) {
        ass_free_track(g->ass_track2);
        g->ass_track2 = NULL;
    }
    g->sub2.ready = false;
    g->sub2_plain = !(header && header_len > 0);
    g->subs_video_w = video_w;
    g->subs_video_h = video_h;
#if defined(__ANDROID__)
    if (!on)
        droid_fonts_end(g->fonts2);
#endif
    if (on && subs_renderer(g, true, letters))
        g->ass_track2 = subs_new_track(g, header, header_len);
}

void bsv_gpu_subs_set_look(bsv_gpu *g, float scale, float nits)
{
    g->sub_scale = scale;
    g->sub_nits = nits;
}

void bsv_gpu_subs_set_style(bsv_gpu *g, int yellow, int boxed, float height, int in_bars)
{
    g->sub_yellow = yellow;
    g->sub_boxed = boxed;
    g->sub_height = height < 0 ? 0 : height > 0.5f ? 0.5f : height;
    g->sub_in_bars = in_bars;
    g->sub.ready = false;
    g->sub2.ready = false;
}

// The user's colour and background for plain text, put over the built-in style; and for the
// second track, its place at the top.
static void subs_override(bsv_gpu *g, ASS_Renderer *renderer, bool plain, bool top)
{
    // libass forgets everything it has drawn whenever it is handed a style, changed or not.
    // Handed one only when the look changes, it draws a line of text once and not again for
    // every picture the line stays up.
    int wanted = (plain ? ASS_OVERRIDE_BIT_COLORS | ASS_OVERRIDE_BIT_BORDER : 0) | (top ? ASS_OVERRIDE_BIT_ALIGNMENT : 0);
    unsigned look = 0x80000000u | (unsigned) wanted << 2 | (g->sub_yellow ? 1u : 0u) | (g->sub_boxed ? 2u : 0u);
    unsigned *given = &g->sub_look_given[top ? 1 : 0];
    if (*given == look)
        return;
    *given = look;
    // libass colours are 0xRRGGBBAA, AA counting transparency. It copies the names, so they
    // must be there, though only the flagged fields apply.
    ASS_Style style = {
        .Name = "Default",
        .FontName = BSV_SUBTITLE_FONT,
        .FontSize = 60,
        .ScaleX = 1,
        .ScaleY = 1,
        .PrimaryColour = g->sub_yellow ? 0xF2D85A00 : 0xE6E6E600,
        .SecondaryColour = g->sub_yellow ? 0xF2D85A00 : 0xE6E6E600,
        // Boxed: a dark box drawn in the outline's colour, behind the text.
        .OutlineColour = g->sub_boxed ? 0x0000004C : 0x10101000,
        .BackColour = 0x00000078,
        .BorderStyle = g->sub_boxed ? 3 : 1,
        .Outline = g->sub_boxed ? 9 : 2.6,
        .Shadow = g->sub_boxed ? 0 : 1.2,
        // Top, centred, in libass's own terms (VALIGN_TOP | HALIGN_CENTER), not a file's.
        .Alignment = 4 | 2,
    };
    int bits = (plain ? ASS_OVERRIDE_BIT_COLORS | ASS_OVERRIDE_BIT_BORDER : 0) | (top ? ASS_OVERRIDE_BIT_ALIGNMENT : 0);
    if (bits)
        ass_set_selective_style_override(renderer, &style);
    ass_set_selective_style_override_enabled(renderer, bits ? bits : ASS_OVERRIDE_DEFAULT);
}

void bsv_gpu_subs_set_lift(bsv_gpu *g, float pixels)
{
    g->sub_lift = pixels > 0 ? pixels : 0;
}

void bsv_gpu_subs_set_delay(bsv_gpu *g, double seconds)
{
    if (seconds != g->sub_delay) {
        g->sub.ready = false;
        g->sub2.ready = false;
    }
    g->sub_delay = seconds;
}

void bsv_gpu_subs_clear(bsv_gpu *g)
{
    subs_drop_events(g);
    if (g->ass_track)
        ass_flush_events(g->ass_track);
}

void bsv_gpu_subs2_clear(bsv_gpu *g)
{
    g->sub2.ready = false;
    if (g->ass_track2)
        ass_flush_events(g->ass_track2);
}

static void subs_add_text(bsv_gpu *g, bool second, const bsv_sub_event *e)
{
    long long start = llround(e->start * 1000);
    long long duration = llround(e->duration * 1000);
    for (int i = 0; i < e->text_count; i++) {
#if defined(__ANDROID__)
        struct droid_fonts *fonts = second ? g->fonts2 : g->fonts;
        if (fonts)
            droid_fonts_read(fonts, second ? g->ass_renderer2 : g->ass_renderer, e->texts[i]);
#endif
        ass_process_chunk(second ? g->ass_track2 : g->ass_track, e->texts[i], (int) strlen(e->texts[i]), start, duration);
    }
}

void bsv_gpu_subs_push(bsv_gpu *g, bsv_sub_event *e)
{
    if (g->subs_kind == 1 && g->ass_track) {
        subs_add_text(g, false, e);
        g->sub.ready = false;
        bsv_sub_event_free(e);
    } else if (g->subs_kind == 2) {
        if (g->sub_event_count == BSV_SUB_EVENTS) {
            if (g->sub_shown == g->sub_events[0])
                g->sub_shown = NULL;
            bsv_sub_event_free(g->sub_events[0]);
            memmove(g->sub_events, g->sub_events + 1, (BSV_SUB_EVENTS - 1) * sizeof(g->sub_events[0]));
            g->sub_event_count--;
        }
        g->sub_events[g->sub_event_count++] = e;
    } else {
        bsv_sub_event_free(e);
    }
}

void bsv_gpu_subs2_push(bsv_gpu *g, bsv_sub_event *e)
{
    if (g->ass_track2) {
        subs_add_text(g, true, e);
        g->sub2.ready = false;
    }
    bsv_sub_event_free(e);
}

static bool subs_buffer(struct sub_canvas *c, int w, int h)
{
    size_t need = (size_t) w * h * 4;
    if (need > c->buffer_size) {
        av_freep(&c->buffer);
        c->buffer = av_malloc(need);
        c->buffer_size = c->buffer ? need : 0;
    }
    if (!c->buffer)
        return false;
    memset(c->buffer, 0, need);
    c->w = w;
    c->h = h;
    return true;
}

// The canvas has been drawn anew: have it ready for the screen.
#if defined(__ANDROID__)
static bool subs_finish(bsv_gpu *g, struct sub_canvas *c)
{
    c->serial++;
    return true;
}
#else
static bool subs_finish(bsv_gpu *g, struct sub_canvas *c)
{
    pl_gpu gpu = g->gpu;
    pl_fmt fmt = pl_find_named_fmt(gpu, "rgba8");
    if (!fmt)
        return false;
    bool ok = pl_tex_recreate(gpu, &c->tex, pl_tex_params(
        .w = c->w,
        .h = c->h,
        .format = fmt,
        .sampleable = true,
        .host_writable = true,
    ));
    return ok && pl_tex_upload(gpu, pl_tex_transfer_params(
        .tex = c->tex,
        .ptr = c->buffer,
        .row_pitch = (size_t) c->w * 4,
    ));
}
#endif

// Blend libass's list of single-colour alpha bitmaps into one premultiplied RGBA picture.
static bool subs_draw_text(bsv_gpu *g, struct sub_canvas *c, const ASS_Image *images)
{
    int x0 = INT_MAX, y0 = INT_MAX, x1 = INT_MIN, y1 = INT_MIN;
    for (const ASS_Image *im = images; im; im = im->next) {
        if (im->w <= 0 || im->h <= 0)
            continue;
        x0 = FFMIN(x0, im->dst_x);
        y0 = FFMIN(y0, im->dst_y);
        x1 = FFMAX(x1, im->dst_x + im->w);
        y1 = FFMAX(y1, im->dst_y + im->h);
    }
    if (x1 <= x0 || y1 <= y0 || !subs_buffer(c, x1 - x0, y1 - y0))
        return false;
    c->x = x0;
    c->y = y0;

    for (const ASS_Image *im = images; im; im = im->next) {
        if (im->w <= 0 || im->h <= 0)
            continue;
        unsigned r = im->color >> 24, gr = (im->color >> 16) & 0xFF, b = (im->color >> 8) & 0xFF;
        unsigned opacity = 255 - (im->color & 0xFF);
        for (int y = 0; y < im->h; y++) {
            const uint8_t *src = im->bitmap + (size_t) y * im->stride;
            uint8_t *dst = c->buffer + ((size_t) (im->dst_y - y0 + y) * c->w + (im->dst_x - x0)) * 4;
            for (int x = 0; x < im->w; x++, dst += 4) {
                unsigned a = src[x] * opacity / 255;
                if (!a)
                    continue;
                unsigned keep = 255 - a;
                dst[0] = (uint8_t) ((r * a + dst[0] * keep) / 255);
                dst[1] = (uint8_t) ((gr * a + dst[1] * keep) / 255);
                dst[2] = (uint8_t) ((b * a + dst[2] * keep) / 255);
                dst[3] = (uint8_t) (a + dst[3] * keep / 255);
            }
        }
    }
    return subs_finish(g, c);
}

static bool subs_draw_pictures(bsv_gpu *g, struct sub_canvas *c, const bsv_sub_event *e)
{
    int x0 = INT_MAX, y0 = INT_MAX, x1 = INT_MIN, y1 = INT_MIN;
    for (int i = 0; i < e->picture_count; i++) {
        const struct sub_picture *p = &e->pictures[i];
        x0 = FFMIN(x0, p->x);
        y0 = FFMIN(y0, p->y);
        x1 = FFMAX(x1, p->x + p->w);
        y1 = FFMAX(y1, p->y + p->h);
    }
    if (x1 <= x0 || y1 <= y0 || !subs_buffer(c, x1 - x0, y1 - y0))
        return false;
    c->x = x0;
    c->y = y0;
    for (int i = 0; i < e->picture_count; i++) {
        const struct sub_picture *p = &e->pictures[i];
        for (int y = 0; y < p->h; y++) {
            memcpy(c->buffer + ((size_t) (p->y - y0 + y) * c->w + (p->x - x0)) * 4,
                   p->rgba + (size_t) y * p->w * 4, (size_t) p->w * 4);
        }
    }
    return subs_finish(g, c);
}

// Lay out the text of `track` due at `pts` into `c`. `left` and `top` come in as where the
// picture is in the window and go out as where the canvas's own coordinates begin. `second`:
// the top layer, which keeps no chosen height (that is the bottom one's).
static bool subs_text(bsv_gpu *g, ASS_Renderer *renderer, ASS_Track *track, bool plain, bool second,
                      struct sub_canvas *c, double pts, const struct sub_view *view, float *left, float *top,
                      float width, float height)
{
    // Text is laid out at the size the picture has on screen, so it is as sharp as the display.
    int w = (int) lroundf(width), h = (int) lroundf(height);
    if (g->sub_in_bars) {
        // Laid out over the whole window, the picture's place in it given as margins: lines
        // go into the bars, signs placed on the picture stay on it.
        int window_w = view->window_w, window_h = view->window_h;
        int t = (int) lroundf(*top), l = (int) lroundf(*left);
        ass_set_frame_size(renderer, window_w, window_h);
        ass_set_margins(renderer, t, FFMAX(window_h - t - h, 0), l, FFMAX(window_w - l - w, 0));
        ass_set_use_margins(renderer, 1);
        w = window_w;
        h = window_h;
        *left = 0;
        *top = 0;
    } else {
        ass_set_frame_size(renderer, w, h);
        ass_set_margins(renderer, 0, 0, 0, 0);
        ass_set_use_margins(renderer, 0);
    }
    ass_set_storage_size(renderer, g->subs_video_w, g->subs_video_h);
    // libass takes the place given it to hold the whole picture, and where the two differ in
    // shape draws its letters as squeezed as the picture would have to be. A picture with
    // part of it cut away is not squeezed: its pixels are as wide as the part shown makes them.
    double kept_w = g->subs_video_w * (view->across > 0 ? view->across : 1.0);
    double kept_h = g->subs_video_h * (view->down > 0 ? view->down : 1.0);
    bool part = (view->across > 0 && view->across < 0.999f) || (view->down > 0 && view->down < 0.999f);
    ass_set_pixel_aspect(renderer,
                         part && kept_w > 0 && kept_h > 0 && height > 0 ? (width / height) / (kept_w / kept_h) : 0);
    ass_set_font_scale(renderer, g->sub_scale > 0 ? g->sub_scale : 1.0);
    ass_set_line_position(renderer, second ? 0 : g->sub_height * 100);
    subs_override(g, renderer, plain, second);
    int changed = 0;
    ASS_Image *images = ass_render_frame(renderer, track, llround(pts * 1000), &changed);
    if (!images) {
        c->ready = false;
        return false;
    }
    if (changed || !c->ready || w != c->frame_w || h != c->frame_h) {
        c->frame_w = w;
        c->frame_h = h;
        c->ready = subs_draw_text(g, c, images);
    }
    return c->ready;
}

// Where `c` goes in the window, its own coordinates starting at (`left`, `top`) and drawn
// `scale` times larger.
static void subs_place(bsv_gpu *g, struct sub_canvas *c, float left, float top, float scale, bool second,
                       const struct sub_view *view, struct sub_rect *rect)
{
    float x = left + c->x * scale, y = top + c->y * scale;
    float w = c->w * scale, h = c->h * scale;
    if (second) {
        // Never above the top of the window, nor under the row of controls there while they
        // are showing: about three quarters of the height kept clear at the bottom.
        y = fmaxf(y, g->sub_lift * 0.75f);
    } else {
        // Never below the bottom of the window, nor under the controls while they are showing.
        float bottom = (float) view->window_h - g->sub_lift;
        if (y + h > bottom)
            y = fmaxf(bottom - h, 0);
    }
    *rect = (struct sub_rect) { x, y, x + w, y + h };
}

// Draw the main track's layer for time `pts`, if a subtitle is due, and say where in the
// window it goes.
static bool subs_prepare(bsv_gpu *g, double pts, const struct sub_view *view, struct sub_rect *rect)
{
    float left = view->left, top = view->top;
    float width = view->width, height = view->height;
    if (width < 16 || height < 16)
        return false;
    float scale = 1;

    if (g->subs_kind == 1 && g->ass_track && g->ass_renderer) {
        if (!subs_text(g, g->ass_renderer, g->ass_track, g->sub_plain, false, &g->sub, pts, view, &left, &top,
                       width, height))
            return false;
    } else if (g->subs_kind == 2) {
        // The event on screen is the last one that has started.
        while (g->sub_event_count >= 2 && g->sub_events[1]->start <= pts) {
            if (g->sub_shown == g->sub_events[0])
                g->sub_shown = NULL;
            bsv_sub_event_free(g->sub_events[0]);
            memmove(g->sub_events, g->sub_events + 1, (g->sub_event_count - 1) * sizeof(g->sub_events[0]));
            g->sub_event_count--;
        }
        const bsv_sub_event *e = g->sub_event_count ? g->sub_events[0] : NULL;
        if (!e || e->start > pts || e->picture_count == 0 || (e->duration > 0 && pts > e->start + e->duration))
            return false;
        if (e != g->sub_shown) {
            g->sub.ready = subs_draw_pictures(g, &g->sub, e);
            g->sub_shown = e;
        }
        // Picture subtitles are drawn for their own canvas, usually the full 16:9 frame even
        // when the video has had its black bars cut off: fit by width, centre vertically.
        if (e->canvas_w > 0 && e->canvas_h > 0) {
            scale = width / e->canvas_w;
            top += (height - e->canvas_h * scale) / 2;
        }
        // Raised as text is, by the same share of the picture's height.
        top -= g->sub_height * height;
    } else {
        return false;
    }
    if (!g->sub.ready)
        return false;
    subs_place(g, &g->sub, left, top, scale, false, view, rect);
    return true;
}

// The same for the second track, at the top.
static bool subs2_prepare(bsv_gpu *g, double pts, const struct sub_view *view, struct sub_rect *rect)
{
    float left = view->left, top = view->top;
    float width = view->width, height = view->height;
    if (width < 16 || height < 16 || !g->ass_track2 || !g->ass_renderer2)
        return false;
    if (!subs_text(g, g->ass_renderer2, g->ass_track2, g->sub2_plain, true, &g->sub2, pts, view, &left, &top,
                   width, height))
        return false;
    subs_place(g, &g->sub2, left, top, 1, true, view, rect);
    return true;
}

#if defined(__ANDROID__)
#include "bsv_android.inc"
#else

// The overlay that puts the layer `c` on the frame at `rect`.
static void subs_overlay(bsv_gpu *g, struct sub_canvas *c, const struct sub_rect *rect, struct pl_overlay *overlay,
                         struct pl_overlay_part *part)
{
    *part = (struct pl_overlay_part) {
        .src = { 0, 0, (float) c->w, (float) c->h },
        .dst = { rect->x0, rect->y0, rect->x1, rect->y1 },
    };
    *overlay = (struct pl_overlay) {
        .tex = c->tex,
        .mode = PL_OVERLAY_NORMAL,
        .coords = PL_OVERLAY_COORDS_DST_FRAME,
        .repr = pl_color_repr_rgb,
        // Tagged sRGB: on an HDR surface libplacebo then places subtitle white at SDR white,
        // not at the display's peak.
        .color = pl_color_space_srgb,
        .parts = part,
        .num_parts = 1,
    };
    overlay->repr.alpha = PL_ALPHA_PREMULTIPLIED;
    // A different white level for the subtitles alone, leaving the picture untouched.
    if (g->sub_nits > 0)
        overlay->color.hdr.max_luma = g->sub_nits;
}

#if defined(__APPLE__)
static void vt_release_retired(bsv_gpu *g, bool all);
#endif

void bsv_gpu_destroy(bsv_gpu *g)
{
    if (!g)
        return;
    subs_free(g);
    if (g->gpu)
        pl_tex_destroy(g->gpu, &g->sub.tex);
    if (g->gpu)
        pl_tex_destroy(g->gpu, &g->sub2.tex);
    // Emptying the queue gives back the pictures it holds, which `vt` must still be there for.
    pl_queue_destroy(&g->queue);
    free(g->raised);
    free(g->raised_at);
#if defined(__APPLE__)
    if (g->vt_retired && g->gpu)
        pl_gpu_finish(g->gpu);
    vt_release_retired(g, true);
    bsv_refresh_close(g->refresh);
    bsv_vt_close(g->vt);
#endif
    motion_close(g);
    pl_renderer_destroy(&g->rr);
    pl_options_free(&g->opts);
    pl_mpv_user_shader_destroy(&g->upscaler);
    if (g->gpu)
        pl_gpu_set_cache(g->gpu, NULL);
    pl_swapchain_destroy(&g->sw);
#if defined(_WIN32)
    if (g->composition)
        IDXGISwapChain1_Release(g->composition);
    bsv_d3d_close(g->pictures);
    pl_d3d11_destroy(&g->d3d);
#else
    pl_vulkan_destroy(&g->vk);
    if (g->surface && g->inst) {
        PFN_vkDestroySurfaceKHR destroy =
            (PFN_vkDestroySurfaceKHR) g->inst->get_proc_addr(g->inst->instance, "vkDestroySurfaceKHR");
        if (destroy)
            destroy(g->inst->instance, g->surface, NULL);
    }
    pl_vk_inst_destroy(&g->inst);
#endif
    pl_cache_destroy(&g->cache);
    pl_log_destroy(&g->log);
    free(g);
}

static bsv_gpu *new_gpu(void)
{
    bsv_gpu *g = calloc(1, sizeof(*g));
    if (g) {
        g->adjust = pl_color_adjustment_neutral;
        g->log = pl_log_create(PL_API_VER, pl_log_params(
            .log_cb = log_from_placebo,
            .log_level = placebo_level(),
        ));
    }
    return g;
}

// Everything after the device and its swapchain exist: the same on every system.
static bsv_gpu *finish_gpu(bsv_gpu *g, const char *api, char *error, int error_len)
{
    if (!g->sw) {
        set_error(error, error_len, "cannot create the swapchain", 0);
        goto fail;
    }
    // Compiling a shader is slow, the upscaler's most of all: what was compiled is kept, and
    // the caller may carry it from one run to the next (bsv_gpu_cache_load and _save).
    g->cache = pl_cache_create(pl_cache_params(
        .log = g->log,
        .max_total_size = 64 << 20,
    ));
    pl_gpu_set_cache(g->gpu, g->cache);
    g->rr = pl_renderer_create(g->log, g->gpu);
    g->queue = pl_queue_create(g->gpu);
    bsv_gpu_set_motion(g, 0, NULL, 0);
    g->motion.every = 1;
    g->opts = pl_options_alloc(g->log);
    if (!g->rr || !g->queue || !g->opts) {
        set_error(error, error_len, "cannot create the renderer", 0);
        goto fail;
    }
    pl_options_reset(g->opts, &pl_render_high_quality_params);
    g->opts->params.info_callback = count_pass;
    g->opts->params.info_priv = g;
    // Interlaced video (DVD, television) is made whole; progressive video is not touched.
    g->opts->params.deinterlace_params = &pl_deinterlace_default_params;
    emitf(3, "renderer: libplacebo %s on %s%s", pl_version(), api, g->gpu->glsl.compute ? " (compute)" : "");
    return g;

fail:
    bsv_gpu_destroy(g);
    return NULL;
}

#if defined(__APPLE__)
// Take HDR metadata off a layer whose content is SDR.
//
bsv_gpu *bsv_gpu_create_metal(void *layer, char *error, int error_len)
{
    bsv_gpu *g = new_gpu();
    if (!g)
        return NULL;

    g->metal_layer = layer;
    const char *extensions[] = { VK_KHR_SURFACE_EXTENSION_NAME, VK_EXT_METAL_SURFACE_EXTENSION_NAME };
    g->inst = pl_vk_inst_create(g->log, pl_vk_inst_params(
        .extensions = extensions,
        .num_extensions = 2,
    ));
    if (!g->inst) {
        set_error(error, error_len, "cannot start Vulkan (is MoltenVK installed?)", 0);
        bsv_gpu_destroy(g);
        return NULL;
    }
    PFN_vkCreateMetalSurfaceEXT create =
        (PFN_vkCreateMetalSurfaceEXT) g->inst->get_proc_addr(g->inst->instance, "vkCreateMetalSurfaceEXT");
    VkMetalSurfaceCreateInfoEXT info = {
        .sType = VK_STRUCTURE_TYPE_METAL_SURFACE_CREATE_INFO_EXT,
        .pLayer = layer,
    };
    if (!create || create(g->inst->instance, &info, NULL, &g->surface) != VK_SUCCESS) {
        set_error(error, error_len, "cannot attach Vulkan to the window", 0);
        bsv_gpu_destroy(g);
        return NULL;
    }
    g->vk = pl_vulkan_create(g->log, pl_vulkan_params(
        .instance = g->inst->instance,
        .get_proc_addr = g->inst->get_proc_addr,
        .surface = g->surface,
    ));
    if (!g->vk) {
        set_error(error, error_len, "no usable Vulkan device", 0);
        bsv_gpu_destroy(g);
        return NULL;
    }
    g->gpu = g->vk->gpu;
    // BSV_COPY_PICTURES=1 goes back to copying each picture, should a graphics device draw
    // them wrong from where they lie.
    const char *copy = getenv("BSV_COPY_PICTURES");
    if (!copy || !*copy || *copy == '0')
        g->vt = bsv_vt_open(g->vk);
    g->sw = pl_vulkan_create_swapchain(g->vk, pl_vulkan_swapchain_params(
        .surface = g->surface,
        .present_mode = VK_PRESENT_MODE_FIFO_KHR,
    ));
    return finish_gpu(g, "Vulkan", error, error_len);
}
#endif

#if defined(_WIN32)
// Direct3D 11 is the dependable way to an HDR surface on Windows: the swapchain is told the
// colour space (BT.2020 PQ) and the HDR10 metadata, and the system's compositor takes it from
// there. A machine without a GPU gets the software device, so the player still starts.
bsv_gpu *bsv_gpu_create_win32(void *hwnd, char *error, int error_len)
{
    bsv_gpu *g = new_gpu();
    if (!g)
        return NULL;
    g->d3d = pl_d3d11_create(g->log, pl_d3d11_params(
        .allow_software = true,
    ));
    if (!g->d3d) {
        set_error(error, error_len, "cannot start Direct3D 11", 0);
        bsv_gpu_destroy(g);
        return NULL;
    }
    g->gpu = g->d3d->gpu;
    g->pictures = bsv_d3d_open(g->gpu, g->d3d, emit);
    g->sw = pl_d3d11_create_swapchain(g->d3d, pl_d3d11_swapchain_params(
        .window = (HWND) hwnd,
    ));
    return finish_gpu(g, g->d3d->software ? "Direct3D 11 (software)" : "Direct3D 11", error, error_len);
}

// For an application that composes its own window (WinUI): a swapchain that belongs to no
// window. The application puts it into one of its panels and draws its controls above it;
// we render into it exactly as into a window's. `*swapchain` receives an IDXGISwapChain1*,
// owned by the gpu: the application takes its own reference when it adopts it.
bsv_gpu *bsv_gpu_create_composition(int width, int height, void **swapchain, char *error, int error_len)
{
    bsv_gpu *g = new_gpu();
    if (!g)
        return NULL;
    g->d3d = pl_d3d11_create(g->log, pl_d3d11_params(
        .allow_software = true,
    ));
    if (!g->d3d) {
        set_error(error, error_len, "cannot start Direct3D 11", 0);
        bsv_gpu_destroy(g);
        return NULL;
    }
    g->gpu = g->d3d->gpu;
    g->pictures = bsv_d3d_open(g->gpu, g->d3d, emit);

    IDXGIDevice *device = NULL;
    IDXGIAdapter *adapter = NULL;
    IDXGIFactory2 *factory = NULL;
    HRESULT hr = ID3D11Device_QueryInterface(g->d3d->device, &IID_IDXGIDevice, (void **) &device);
    if (SUCCEEDED(hr))
        hr = IDXGIDevice_GetAdapter(device, &adapter);
    if (SUCCEEDED(hr))
        hr = IDXGIAdapter_GetParent(adapter, &IID_IDXGIFactory2, (void **) &factory);
    if (SUCCEEDED(hr)) {
        DXGI_SWAP_CHAIN_DESC1 desc = {
            .Width = width > 8 ? (UINT) width : 8,
            .Height = height > 8 ? (UINT) height : 8,
            // Ten bits: enough for HDR10, and for SDR without banding.
            .Format = DXGI_FORMAT_R10G10B10A2_UNORM,
            .SampleDesc = { .Count = 1 },
            // What libplacebo asks of the swapchains it makes itself. Without the last of
            // these it cannot clear the bars beside a picture narrower than the panel.
            .BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT | DXGI_USAGE_SHADER_INPUT | DXGI_USAGE_UNORDERED_ACCESS,
            .BufferCount = 2,
            .Scaling = DXGI_SCALING_STRETCH,
            .SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD,
            .AlphaMode = DXGI_ALPHA_MODE_IGNORE,
        };
        if (ID3D11Device_GetFeatureLevel(g->d3d->device) < D3D_FEATURE_LEVEL_11_0)
            desc.BufferUsage &= ~DXGI_USAGE_UNORDERED_ACCESS;
        hr = IDXGIFactory2_CreateSwapChainForComposition(factory, (IUnknown *) g->d3d->device, &desc, NULL,
                                                         &g->composition);
        if (FAILED(hr) && (desc.BufferUsage & DXGI_USAGE_UNORDERED_ACCESS)) {
            desc.BufferUsage &= ~DXGI_USAGE_UNORDERED_ACCESS;
            hr = IDXGIFactory2_CreateSwapChainForComposition(factory, (IUnknown *) g->d3d->device, &desc, NULL,
                                                             &g->composition);
        }
    }
    if (factory)
        IDXGIFactory2_Release(factory);
    if (adapter)
        IDXGIAdapter_Release(adapter);
    if (device)
        IDXGIDevice_Release(device);
    if (FAILED(hr) || !g->composition) {
        set_error(error, error_len, "cannot create a swapchain for the application's panel", 0);
        bsv_gpu_destroy(g);
        return NULL;
    }
    g->sw = pl_d3d11_create_swapchain(g->d3d, pl_d3d11_swapchain_params(
        .swapchain = (IDXGISwapChain *) g->composition,
    ));
    *swapchain = g->composition;
    return finish_gpu(g, g->d3d->software ? "Direct3D 11 (software)" : "Direct3D 11", error, error_len);
}

static AVBufferRef *gpu_device(const bsv_gpu *g)
{
    return bsv_d3d_device(g->pictures);
}

int bsv_gpu_set_rtx_upscaling(bsv_gpu *g, int on)
{
    g->rtx_upscaling = on != 0;
    return !on || (bsv_rtx_has(g->pictures) & BSV_RTX_SUPER_RESOLUTION) ? 0 : -1;
}

// A panel lays its swapchain out in its own units; tell it how many pixels one unit is, so a
// swapchain sized in pixels is shown one to one on a scaled display.
void bsv_gpu_set_scale(bsv_gpu *g, float scale)
{
    if (!g->composition || scale <= 0)
        return;
    IDXGISwapChain2 *sc = NULL;
    if (SUCCEEDED(IDXGISwapChain1_QueryInterface(g->composition, &IID_IDXGISwapChain2, (void **) &sc))) {
        DXGI_MATRIX_3X2_F inverse = { ._11 = 1.0f / scale, ._22 = 1.0f / scale };
        IDXGISwapChain2_SetMatrixTransform(sc, &inverse);
        IDXGISwapChain2_Release(sc);
    }
}
#endif

void bsv_gpu_resize(bsv_gpu *g, int width, int height)
{
    pl_swapchain_resize(g->sw, &width, &height);
#if defined(__APPLE__)
    g->can_repeat = false;
#endif
}

// Whether `options` ("key=value,key=value") sets `key`, or one of its parts ("key_param1").
static bool names_option(const char *options, const char *key)
{
    size_t n = strlen(key);
    const char *between = " ,;:\r\n\t"; // what pl_options_load takes between two of them
    for (const char *o = options; o && *o; o += strcspn(o, between)) {
        o += strspn(o, between);
        if (!strncmp(o, key, n) && (o[n] == '=' || o[n] == '_' || !o[n] || strchr(between, o[n])))
            return true;
    }
    return false;
}

int bsv_gpu_set_options(bsv_gpu *g, int preset, const char *options)
{
    const struct pl_render_params *base = preset == 0   ? &pl_render_fast_params
                                          : preset == 2 ? &pl_render_high_quality_params
                                                        : &pl_render_default_params;
    pl_options_reset(g->opts, base);
    g->opts->params.info_callback = count_pass;
    g->opts->params.info_priv = g;
    // The fastest preset leaves dithering out, which shows as bands wherever more bits are
    // drawn than the surface has (ten-bit video in an eight-bit window). It costs one
    // lookup for each pixel.
    if (!g->opts->params.dither_params)
        g->opts->params.dither_params = &pl_dither_default_params;
    // Interlaced video (DVD, television) is made whole; progressive video is not touched.
    g->opts->params.deinterlace_params = &pl_deinterlace_default_params;
    put_upscaler(g);
    g->downscaler_chosen = names_option(options, "downscaler");
    g->linear_chosen = names_option(options, "disable_linear_scaling");
#if defined(__APPLE__)
    g->explicit_peak = names_option(options, "peak_detect");
    g->can_repeat = false;
#endif
    if (options && *options && !pl_options_load(g->opts, options))
        return -1;
    return 0;
}

void bsv_gpu_set_picture(bsv_gpu *g, double shape, double cut, int fill)
{
    g->shape = shape > 0 ? shape : 0;
    g->cut = cut > 0 ? cut : 0;
    g->fill = fill != 0;
    // Pictures drawn for the old placing are not to be shown again.
    pl_renderer_flush_cache(g->rr);
}

// Keep `keep` of the picture's part `src` across its middle (`across`) or down it.
static void keep_middle(struct pl_rect2df *src, bool across, double keep)
{
    if (across) {
        float c = (src->x0 + src->x1) / 2, half = (float) ((src->x1 - src->x0) * keep / 2);
        src->x0 = c - half, src->x1 = c + half;
    } else {
        float c = (src->y0 + src->y1) / 2, half = (float) ((src->y1 - src->y0) * keep / 2);
        src->y0 = c - half, src->y1 = c + half;
    }
}

// Where the picture goes in the window, and which part of it: its own shape (pixels that are
// not square made so), or the shape asked for; cut down to a shape; and, to fill the window,
// cut at the sides or the top and bottom. `src` is the part of the picture shown.
static void place_picture(const bsv_gpu *g, const struct pl_frame *ref, struct pl_rect2df *src, struct pl_rect2df *dst)
{
    *src = ref->crop;
    float w = fabsf(src->x1 - src->x0), h = fabsf(src->y1 - src->y0);
    float dw = fabsf(dst->x1 - dst->x0), dh = fabsf(dst->y1 - dst->y0);
    if (w <= 0 || h <= 0 || dw <= 0 || dh <= 0)
        return;
    double par = ref->pixel_aspect_ratio > 0 ? ref->pixel_aspect_ratio : 1;
    double shape = g->shape > 0 ? g->shape : w * par / h;
    // Turned a quarter, the picture's width runs down the screen.
    bool turned = ref->rotation % 2 != 0;
    if (g->cut > 0 && fabs(g->cut - shape) > 0.01) {
        if (g->cut > shape)
            keep_middle(src, false, shape / g->cut); // wider: the bars above and below go
        else
            keep_middle(src, true, g->cut / shape); // narrower: the bars at the sides go
        shape = g->cut;
    }
    double on_screen = turned ? 1 / shape : shape;
    double window = dw / dh;
    if (g->fill && fabs(window - on_screen) > 0.001) {
        // What does not fit goes: at the sides of a wider picture, top and bottom of a taller one.
        bool sides = on_screen > window;
        keep_middle(src, sides != turned, sides ? window / on_screen : on_screen / window);
        on_screen = window;
    }
    float cx = (dst->x0 + dst->x1) / 2, cy = (dst->y0 + dst->y1) / 2;
    float fw = dw, fh = dh;
    if (on_screen > window)
        fh = (float) (dw / on_screen);
    else
        fw = (float) (dh * on_screen);
    dst->x0 = cx - fw / 2, dst->x1 = cx + fw / 2;
    dst->y0 = cy - fh / 2, dst->y1 = cy + fh / 2;
}

void bsv_gpu_set_dolby_vision(bsv_gpu *g, int use)
{
    g->ignore_dovi = !use;
}

#if defined(__APPLE__)
// With no present on repeated frames, the swapchain alone cannot pace the
// queue. Wait for the actual display and continue asking for every refresh.
int bsv_gpu_wait_refresh(bsv_gpu *g, uint32_t screen, double hz, int redraw)
{
    if (redraw || !screen)
        g->can_repeat = false;
    g->clocked = bsv_refresh_wait(&g->refresh, screen, hz);
    return g->clocked;
}
#endif

int bsv_gpu_frames_in_line(const bsv_gpu *g)
{
#if defined(__APPLE__)
    if (g->clocked)
        return 2; // display-link tick to visible frame, measured at 120 Hz
#endif
    return pl_swapchain_latency(g->sw);
}

void bsv_gpu_reset(bsv_gpu *g)
{
#if defined(__APPLE__)
    g->can_repeat = false;
#endif
    pl_queue_reset(g->queue);
    pl_renderer_flush_cache(g->rr);
    // What stood for the last refresh is of the place the film was at.
    g->motion.held = MOTION_HELD_NONE;
}

// The curve an SDR picture's highlights are raised by: expand.c.
extern const struct pl_tone_map_function bsv_expand_function;

// A frame waiting in the renderer's queue, and what was made of it when its turn came.
struct queued {
    AVFrame *frame; // until it is mapped
    bsv_gpu *g;
    float expand_share; // how far its white is to go of the way to the display's most, 0 to 1
#if defined(__APPLE__)
    struct vt_mapped *vt; // a picture drawn from where the video decoder left it
    struct bsv_vt_plane held[2]; // what keeps the fields' textures
#endif
#if defined(_WIN32)
    AVFrame *picture; // in the graphics card's memory; one in the processor's until it is needed there
    pl_tex planes[2]; // the renderer's view of it, when it was decoded there
    struct pl_dovi_metadata dovi;
    struct bsv_rtx_made made; // what the driver made of it last
#endif
    // While mapped: the movement found from the picture before to this one (motion.h), its
    // two fields as textures, and the texture of the picture's first plane, by which the
    // renderer's frame is known for this one.
    AVBufferRef *tag;
    pl_tex fields[2];
    pl_tex key;
};

#include "motion_draw.inc"

// A picture has been mapped: note it, with the movement it carries. `tag` is ours to keep.
static void mapped_add(struct queued *q, AVBufferRef *tag, const struct pl_frame *out)
{
    bsv_gpu *g = q->g;
    q->tag = tag;
    q->key = out->num_planes > 0 ? out->planes[0].texture : NULL;
    const struct bsv_motion_tag *found = motion_tag(tag);
#if defined(__APPLE__)
    if (found && found->from && g->motion.on && g->vt) {
        if (bsv_vt_field_map(g->vt, g->gpu, found->forward, &q->held[0])
            && bsv_vt_field_map(g->vt, g->gpu, found->backward, &q->held[1])) {
            q->fields[0] = q->held[0].tex;
            q->fields[1] = q->held[1].tex;
            g->motion.unread = 0;
        } else {
            bsv_vt_plane_unmap(g->gpu, &q->held[0]);
            // One after another: the fields do not come before this graphics card at all.
            if (++g->motion.unread >= 8 && !g->motion.failed) {
                g->motion.failed = true;
                emit(2, "the movement between two pictures cannot be read on this graphics card: pictures are shown as they are");
            }
        }
    }
#elif defined(_WIN32)
    if (found && found->from && found->halfway && g->motion.on) {
        const enum pl_fmt_caps needed = PL_FMT_CAP_SAMPLEABLE | PL_FMT_CAP_LINEAR;
        const pl_fmt formats[2] = {
            pl_find_fmt(g->gpu, PL_FMT_FLOAT, 4, 16, 16, needed),
            pl_find_fmt(g->gpu, PL_FMT_UNORM, 1, 8, 8, needed),
        };
        const void *data[2] = { found->forward, found->backward };
        for (int i = 0; i < 2; i++)
            if (formats[i])
                q->fields[i] = pl_tex_create(g->gpu, pl_tex_params(
                    .w = found->width,
                    .h = found->height,
                    .format = formats[i],
                    .sampleable = true,
                    .initial_data = data[i],
                ));
        if (q->fields[0] && q->fields[1]) {
            g->motion.unread = 0;
        } else if (++g->motion.unread >= 8 && !g->motion.failed) {
            g->motion.failed = true;
            emit(2, "the movement between two pictures cannot be read on this graphics card: pictures are shown as they are");
        }
    }
#else
    (void) found;
#endif
    for (int i = 0; i < BSV_MAPPED; i++) {
        if (!g->mapped[i]) {
            g->mapped[i] = q;
            return;
        }
    }
}

static void mapped_remove(pl_gpu gpu, struct queued *q)
{
    bsv_gpu *g = q->g;
    for (int i = 0; i < BSV_MAPPED; i++)
        if (g->mapped[i] == q)
            g->mapped[i] = NULL;
#if defined(__APPLE__)
    bsv_vt_plane_unmap(gpu, &q->held[0]);
    bsv_vt_plane_unmap(gpu, &q->held[1]);
#elif defined(_WIN32)
    pl_tex_destroy(gpu, &q->fields[0]);
    pl_tex_destroy(gpu, &q->fields[1]);
#endif
    q->fields[0] = q->fields[1] = NULL;
    av_buffer_unref(&q->tag);
}

#if defined(__APPLE__)
struct vt_mapped {
    AVFrame *frame; // keeps the picture's memory
    struct pl_dovi_metadata dovi;
    struct bsv_vt_plane planes[4];
    int count;
    struct vt_mapped *next; // once retired
};

// The queue is done with a picture when no later refresh will show it, which is not when
// the GPU is done reading it: the frame it was last drawn into may still be under way. Its
// memory is the decoder's, and given back too soon the decoder writes the next picture
// into it under the GPU's eyes. So a picture the queue gives back is only set aside here.
static void vt_retire(bsv_gpu *g, struct vt_mapped *m)
{
    m->next = g->vt_retired;
    g->vt_retired = m;
}

// Give back the pictures set aside that the GPU has finished with, or `all` of them (when
// nothing is being drawn any more). The renderer says of each texture whether drawing that
// reads it is still under way, which is asked at every refresh, shown or not: a window the
// system gives no frames to still has its pictures given back.
static void vt_release_retired(bsv_gpu *g, bool all)
{
    for (struct vt_mapped **at = &g->vt_retired; *at;) {
        struct vt_mapped *m = *at;
        bool read = false;
        for (int p = 0; p < m->count && !all && !read; p++)
            read = m->planes[p].tex && pl_tex_poll(g->gpu, m->planes[p].tex, 0);
        if (read) {
            at = &m->next;
            continue;
        }
        *at = m->next;
        for (int p = 0; p < m->count; p++)
            bsv_vt_plane_unmap(g->gpu, &m->planes[p]);
        av_frame_free(&m->frame);
        av_free(m);
    }
}

// Describe a picture of the system's video decoder to the renderer with its planes as
// textures over the picture's own memory. NULL when that cannot be done for this picture
// (the frame is then still the caller's); otherwise the frame is kept until vt_unmap.
static struct vt_mapped *vt_map(bsv_gpu *g, AVFrame *frame, struct pl_frame *out)
{
    if (!g->vt || !frame->hw_frames_ctx || !frame->data[3])
        return NULL;
    const AVHWFramesContext *frames = (const AVHWFramesContext *) frame->hw_frames_ctx->data;
    struct pl_plane_data data[4] = { 0 };
    struct pl_bit_encoding bits = { 0 };
    int planes = pl_plane_data_from_pixfmt(data, &bits, frames->sw_format);
    if (planes < 1 || planes > 4 || !bits.sample_depth)
        return NULL;
    struct vt_mapped *m = av_mallocz(sizeof(*m));
    if (!m)
        return NULL;

    // Colour, the HDR metadata (HDR10, HDR10+), the part shown, film grain: all as for a
    // picture in the processor's memory.
    pl_frame_from_avframe(out, frame);
    if (out->num_planes != planes)
        goto fail;
    out->repr.bits = bits;
    for (int p = 0; p < planes; p++) {
        pl_fmt format = pl_plane_find_fmt(g->gpu, NULL, &data[p]);
        if (!format || !bsv_vt_plane_map(g->vt, g->gpu, frame->data[3], p, format, &m->planes[p]))
            goto fail;
        m->count++;
        out->planes[p].texture = m->planes[p].tex;
    }
#ifdef PL_HAVE_LAV_DOLBY_VISION
    const AVFrameSideData *sd = av_frame_get_side_data(frame, AV_FRAME_DATA_DOVI_METADATA);
    if (sd)
        pl_map_avdovi_metadata(&out->color, &out->repr, &m->dovi, (const AVDOVIMetadata *) sd->data);
#endif
    m->frame = frame;
    return m;

fail:
    for (int p = 0; p < m->count; p++)
        bsv_vt_plane_unmap(g->gpu, &m->planes[p]);
    av_free(m);
    memset(out, 0, sizeof(*out));
    return NULL;
}
#endif

#if defined(_WIN32)
// Describe a picture in the graphics card's memory to the renderer. Takes the frame when it
// succeeds; it is kept until the picture is unmapped.
static bool d3d_map(struct queued *q, AVFrame *frame, struct pl_frame *out)
{
    const AVHWFramesContext *frames = (const AVHWFramesContext *) frame->hw_frames_ctx->data;
    struct pl_plane_data data[4] = { 0 };
    struct pl_bit_encoding bits = { 0 };
    if (pl_plane_data_from_pixfmt(data, &bits, frames->sw_format) != 2 || !bits.sample_depth)
        return false;
    // Colour, HDR metadata, the part shown, film grain: as for a picture in the processor's
    // memory.
    pl_frame_from_avframe(out, frame);
    if (out->num_planes != 2 || !bsv_d3d_planes(q->g->pictures, frame, q->planes)) {
        memset(out, 0, sizeof(*out));
        return false;
    }
    out->repr.bits = bits;
    for (int p = 0; p < 2; p++)
        out->planes[p].texture = q->planes[p];
#ifdef PL_HAVE_LAV_DOLBY_VISION
    const AVFrameSideData *sd = av_frame_get_side_data(frame, AV_FRAME_DATA_DOVI_METADATA);
    if (sd)
        pl_map_avdovi_metadata(&out->color, &out->repr, &q->dovi, (const AVDOVIMetadata *) sd->data);
#endif
    q->picture = frame;
    return true;
}
#endif

// The frame carries how far its own highlights go to the curve (see expand_table), and the
// curve is made for the display as it is given when the frame is drawn. It has that with it
// whether or not SDR is being raised just now: nothing reads it otherwise, and a picture
// standing still when raising is turned on is then raised like any other. Where its white is
// on this display is not written here but as it is drawn (raise_frames): a frame that said
// so itself would be darkened when raising is turned off under it.
static void carry_expand_share(const struct queued *q, struct pl_frame *out)
{
    if (!pl_color_transfer_is_hdr(out->color.transfer))
        out->color.hdr.ootf.target_luma = q->expand_share;
}

static bool map_frame(pl_gpu gpu, pl_tex *tex, const struct pl_source_frame *src, struct pl_frame *out)
{
    struct queued *q = src->frame_data;
    AVFrame *frame = q->frame;
    q->frame = NULL;
    AVBufferRef *tag = motion_tag(frame->opaque_ref) ? av_buffer_ref(frame->opaque_ref) : NULL;
#if defined(__APPLE__)
    if (frame->format == AV_PIX_FMT_VIDEOTOOLBOX) {
        q->vt = vt_map(q->g, frame, out);
        if (!q->g->vt_said) {
            q->g->vt_said = true;
            emit(3, q->vt ? "pictures are drawn from the video decoder's own memory: none is copied"
                          : "pictures are copied out of the video decoder's memory to be drawn");
        }
        if (q->vt) {
            carry_expand_share(q, out);
            mapped_add(q, tag, out);
            return true;
        }
        // Not a picture that can be drawn from where it lies: copied out, as on other systems.
        frame = copied_out(frame);
    }
#endif
#if defined(_WIN32)
    if (frame->format == AV_PIX_FMT_D3D11) {
        if (d3d_map(q, frame, out)) {
            carry_expand_share(q, out);
            mapped_add(q, tag, out);
            return true;
        }
        frame = copied_out(frame);
    }
    // One made by the processor (a frame in between, a video decoded in software) is held on
    // to for RTX Video, which wants it in the graphics card's memory in another form.
    if (frame && q->g->pictures && bsv_rtx_has(q->g->pictures) && bsv_d3d_uploads(frame))
        q->picture = av_frame_clone(frame);
#endif
    // Dolby Vision, HDR10+ and mastering metadata on the frame all become part of `out` here.
    bool ok = frame && pl_map_avframe_ex(gpu, out, pl_avframe_params(
        .frame = frame,
        .tex = tex,
    ));
    if (ok)
        carry_expand_share(q, out);
    av_frame_free(&frame); // the mapped frame holds its own reference
    if (!ok) {
        emit(1, "cannot upload a video frame to the GPU");
        av_buffer_unref(&tag);
#if defined(_WIN32)
        av_frame_free(&q->picture);
#endif
        av_free(q); // a frame that could not be mapped is not asked about again
    } else {
        mapped_add(q, tag, out);
    }
    return ok;
}

static void unmap_frame(pl_gpu gpu, struct pl_frame *frame, const struct pl_source_frame *src)
{
    struct queued *q = src->frame_data;
    mapped_remove(gpu, q);
#if defined(__APPLE__)
    if (q->vt) {
        vt_retire(q->g, q->vt);
        memset(frame, 0, sizeof(*frame));
        av_free(q);
        return;
    }
#endif
#if defined(_WIN32)
    bsv_rtx_unmake(q->g->pictures, &q->made);
    av_frame_free(&q->picture);
    if (q->planes[0]) {
        // The card finishes what it was asked to draw before anything is written over the
        // picture: Direct3D keeps the order, and keeps the texture until then.
        pl_tex_destroy(gpu, &q->planes[0]);
        pl_tex_destroy(gpu, &q->planes[1]);
        memset(frame, 0, sizeof(*frame));
        av_free(q);
        return;
    }
#endif
    pl_unmap_avframe(gpu, frame);
    av_free(q);
}

static void discard_frame(const struct pl_source_frame *src)
{
    struct queued *q = src->frame_data;
    av_frame_free(&q->frame);
    av_free(q);
}

struct pull_ctx {
    bsv_pull_fn pull;
    void *user;
    bsv_gpu *g;
};

// The frames of this drawing with SDR's place on the display written into each: its white at
// `white` cd/m², and its black a thousandth of that, as it is taken to be when SDR is shown
// as SDR. Left unsaid, the renderer takes the HDR display's own black for it, and on a
// display whose black is far darker that bends every shadow and mid-tone downwards: the
// picture below its highlights would not be the one seen with raising turned off.
//
// The thousandth holds on a Mac display with deep blacks as well, where the plan shows SDR
// by the curve for an ideal black: shown as SDR the picture goes to the system as it is
// coded, whichever curve it is read and written by, and it is the thousandth that puts a
// raised picture's shadows where the system puts those (measured in a capture of the
// window, 2026-12-18: a 10% grey read 0.094 as SDR, 0.094 raised with this black and 0.047
// with the ideal one).
//
// Copies are given to the renderer, for this drawing only: the queue's own frames say
// nothing of it, so the same frame is right again the moment raising is turned off.
#define NOT_RAISED_MOST 60 // drawings an HDR surface is waited for: half a second at 120 Hz

static void raise_frames(bsv_gpu *g, struct pl_frame_mix *mix, float white)
{
    if (mix->num_frames > g->raised_room) {
        struct pl_frame *frames = realloc(g->raised, mix->num_frames * sizeof(*frames));
        if (frames)
            g->raised = frames;
        const struct pl_frame **at = realloc(g->raised_at, mix->num_frames * sizeof(*at));
        if (at)
            g->raised_at = at;
        if (!frames || !at)
            return; // drawn with the usual white, for want of memory
        g->raised_room = mix->num_frames;
    }
    for (int i = 0; i < mix->num_frames; i++) {
        g->raised_at[i] = mix->frames[i];
        if (pl_color_transfer_is_hdr(mix->frames[i]->color.transfer))
            continue;
        g->raised[i] = *mix->frames[i];
        g->raised[i].color.hdr.max_luma = white;
        g->raised[i].color.hdr.min_luma = white / PL_COLOR_SDR_CONTRAST;
        g->raised_at[i] = &g->raised[i];
    }
    mix->frames = g->raised_at;
}

static enum pl_queue_status pull_frame(struct pl_source_frame *out, const struct pl_queue_params *params)
{
    struct pull_ctx *ctx = params->priv;
    struct bsv_frame f = { 0 };
    switch (ctx->pull(ctx->user, &f)) {
    case BSV_PULL_FRAME: {
        // Without its RPU the frame is what its base layer says: HDR10 with the stream's own
        // mastering metadata, HLG or SDR.
        if (ctx->g->ignore_dovi) {
            av_frame_remove_side_data(f.avframe, AV_FRAME_DATA_DOVI_METADATA);
            av_frame_remove_side_data(f.avframe, AV_FRAME_DATA_DOVI_RPU_BUFFER);
        }
        struct queued *q = av_mallocz(sizeof(*q));
        if (!q) {
            bsv_frame_free(f.avframe);
            return PL_QUEUE_ERR;
        }
        q->frame = f.avframe;
        q->g = ctx->g;
        q->expand_share = f.expand_share < 0 ? 0 : f.expand_share > 1 ? 1 : f.expand_share;
        *out = (struct pl_source_frame) {
            .pts = f.pts,
            .duration = f.duration,
            .first_field = pl_field_from_avframe(f.avframe),
            .frame_data = q,
            .map = map_frame,
            .unmap = unmap_frame,
            .discard = discard_frame,
        };
        return PL_QUEUE_OK;
    }
    case BSV_PULL_EOF:
        return PL_QUEUE_EOF;
    default:
        return PL_QUEUE_MORE;
    }
}

static int primaries_out(enum pl_color_primaries p)
{
    switch (p) {
    case PL_COLOR_PRIM_BT_709: return BSV_PRIM_BT709;
    case PL_COLOR_PRIM_DISPLAY_P3: return BSV_PRIM_DISPLAY_P3;
    case PL_COLOR_PRIM_BT_2020: return BSV_PRIM_BT2020;
    default: return 0;
    }
}

static int transfer_out(enum pl_color_transfer t)
{
    switch (t) {
    case PL_COLOR_TRC_UNKNOWN: return 0;
    case PL_COLOR_TRC_SRGB: return BSV_TRC_SRGB;
    case PL_COLOR_TRC_PQ: return BSV_TRC_PQ;
    case PL_COLOR_TRC_HLG: return BSV_TRC_HLG;
    default: return BSV_TRC_SDR_OTHER;
    }
}

static enum pl_color_primaries primaries_in(int p)
{
    switch (p) {
    case BSV_PRIM_DISPLAY_P3: return PL_COLOR_PRIM_DISPLAY_P3;
    case BSV_PRIM_BT2020: return PL_COLOR_PRIM_BT_2020;
    default: return PL_COLOR_PRIM_BT_709;
    }
}

static void describe_source(const struct pl_frame *ref, struct bsv_render_stats *stats)
{
    const struct pl_hdr_metadata *hdr = &ref->color.hdr;
    stats->src_primaries = primaries_out(ref->color.primaries);
    stats->src_transfer = transfer_out(ref->color.transfer);
    stats->src_max_nits = hdr->max_luma;
    stats->src_min_nits = hdr->min_luma;
    stats->src_max_cll = hdr->max_cll;
    stats->src_dolby_vision = ref->repr.sys == PL_COLOR_SYSTEM_DOLBYVISION || ref->repr.dovi != NULL;
    stats->src_hdr10_plus = hdr->scene_max[0] > 0 || hdr->ootf.num_anchors > 0;
    if (hdr->max_pq_y > 0) {
        stats->src_scene_max_nits = pl_hdr_rescale(PL_HDR_PQ, PL_HDR_NITS, hdr->max_pq_y);
    } else if (stats->src_hdr10_plus) {
        stats->src_scene_max_nits = fmaxf(hdr->scene_max[0], fmaxf(hdr->scene_max[1], hdr->scene_max[2]));
    }
}

// The signal to ask the system for, given the frame about to be shown.
static struct pl_color_space choose_signal(const struct bsv_target *target, const struct pl_frame *ref)
{
    struct pl_color_space signal = { 0 };
    if (target->transfer != BSV_TRC_PQ) {
        signal.primaries = primaries_in(target->primaries);
        signal.transfer = PL_COLOR_TRC_SRGB;
        return signal;
    }
    if (target->passthrough && pl_color_space_is_hdr(&ref->color)) {
        // The source's own primaries, transfer and static metadata; the display maps it.
        signal.primaries = ref->color.primaries;
        signal.transfer = ref->color.transfer;
        signal.hdr.prim = ref->color.hdr.prim;
        signal.hdr.min_luma = ref->color.hdr.min_luma;
        signal.hdr.max_luma = ref->color.hdr.max_luma;
        signal.hdr.max_cll = ref->color.hdr.max_cll;
        signal.hdr.max_fall = ref->color.hdr.max_fall;
        return signal;
    }
    // Mapped here: tell the display the picture already fits its range.
    signal.primaries = PL_COLOR_PRIM_BT_2020;
    signal.transfer = PL_COLOR_TRC_PQ;
    signal.hdr.prim = ref->color.hdr.prim.red.x > 0 ? ref->color.hdr.prim
                                                    : *pl_raw_primaries_get(PL_COLOR_PRIM_DISPLAY_P3);
    signal.hdr.max_luma = target->max_nits;
    signal.hdr.min_luma = target->min_nits;
    // After mapping nothing is brighter than the display's peak, or than the content was to begin with.
    // Supply nonzero light levels to backends that forward this metadata.
    const struct pl_hdr_metadata *src = &ref->color.hdr;
    signal.hdr.max_cll = src->max_cll > 0 ? fminf(src->max_cll, target->max_nits) : target->max_nits;
    signal.hdr.max_fall = src->max_fall > 0 ? fminf(src->max_fall, signal.hdr.max_cll) : signal.hdr.max_cll;
    return signal;
}

// Whether the part of the picture that is shown (`src`, turned by `rotation`) is shown larger
// than it is, in both directions: what is left to do after the upscaling network has doubled
// it can then only be bringing it down a little.
static bool enlarged(const struct pl_rect2df *src, pl_rotation rotation, const struct pl_rect2df *dst)
{
    float sw = fabsf(pl_rect_w(*src)), sh = fabsf(pl_rect_h(*src));
    float dw = fabsf(pl_rect_w(*dst)), dh = fabsf(pl_rect_h(*dst));
    if (pl_rotation_normalize(rotation) % PL_ROTATION_180) {
        float t = sw;
        sw = sh;
        sh = t;
    }
    return sw > 0 && sh > 0 && dw > sw && dh > sh;
}

// Whether the network's doubled picture is then brought down: the part shown is larger than
// it is by more than the 1.3 times from which the network's shaders run at all (their `WHEN`
// line) and by less than twice, in both directions.
static bool brought_down(const struct pl_rect2df *src, pl_rotation rotation, const struct pl_rect2df *dst)
{
    float sw = fabsf(pl_rect_w(*src)), sh = fabsf(pl_rect_h(*src));
    float dw = fabsf(pl_rect_w(*dst)), dh = fabsf(pl_rect_h(*dst));
    if (pl_rotation_normalize(rotation) % PL_ROTATION_180) {
        float t = sw;
        sw = sh;
        sh = t;
    }
    return sw > 0 && sh > 0 && dw > 1.3f * sw && dh > 1.3f * sh && dw < 2 * sw && dh < 2 * sh;
}

// How far the display's refreshes for one picture may be from a whole number, as a share of
// that number, for pictures still to be shown whole. Half a part in a hundred takes in film
// at 23.976 on 120 Hz (5.005 refreshes each) and television at 59.94 on 60 Hz, where the
// places slip by one refresh every forty seconds or so; wider than that, slips come every
// few seconds and are easier on the eye mixed.
#define WHOLE_WITHIN 0.005

// Whether a refresh that two pictures share shows one of them alone. Mixed, the two are seen
// through each other for that refresh: right where no whole number of refreshes fits a
// picture (24 frames on 60 Hz), since each is then on screen for its true length; but
// where a whole number fits, every picture can have its refreshes to itself.
static bool shown_whole(const struct pl_render_params *params, double refreshes)
{
    // Without a mixer the renderer draws one of the two anyway, and takes the nearer in
    // time, which is the later picture for up to half its length before it is due.
    if (!params->frame_mixer)
        return true;
    double whole = round(refreshes);
    return whole >= 1 && fabs(refreshes - whole) <= whole * WHOLE_WITHIN;
}

#if defined(_WIN32)
// The frames of one drawing with what NVIDIA's driver made of them in place of their own planes.
#define RTX_FRAMES 16
struct rtx_drawing {
    struct pl_frame frames[RTX_FRAMES];
    const struct pl_frame *refs[RTX_FRAMES];
    uint64_t signatures[RTX_FRAMES];
};

// The brightest RTX Video HDR makes anything, cd/m². The picture does not say; measured on an
// RTX 5080 on 2026-12-29, white came out at 999.
#define RTX_HDR_NITS 1000.0f

// How many times larger than it is a picture is shown in the window: the larger of the two
// directions, for a video whose pixels are not square.
static double shown_larger(const bsv_gpu *g, const struct pl_frame *frame)
{
    struct pl_rect2df src, dst = { 0, 0, g->window_w, g->window_h };
    place_picture(g, frame, &src, &dst);
    double sw = fabsf(pl_rect_w(src)), sh = fabsf(pl_rect_h(src));
    double dw = fabsf(pl_rect_w(dst)), dh = fabsf(pl_rect_h(dst));
    if (sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0)
        return 1;
    if (pl_rotation_normalize(frame->rotation) % PL_ROTATION_180) {
        double t = dw;
        dw = dh;
        dh = t;
    }
    return fmax(dw / sw, dh / sh);
}

// How the video processor is to read a picture; false for one it cannot (Dolby Vision's own
// colours, RGB), or that has more to it than its points (film grain to add, two fields).
static bool rtx_kind(const struct pl_frame *frame, struct bsv_rtx_kind *kind)
{
    if (frame->first_field != PL_FIELD_NONE || frame->film_grain.type != PL_FILM_GRAIN_NONE || frame->repr.dovi)
        return false;
    enum pl_color_system sys = frame->repr.sys;
    if (sys == PL_COLOR_SYSTEM_UNKNOWN)
        sys = pl_color_system_guess_ycbcr((int) fabsf(pl_rect_w(frame->crop)), (int) fabsf(pl_rect_h(frame->crop)));
    switch (sys) {
    case PL_COLOR_SYSTEM_BT_601: kind->matrix = 601; break;
    case PL_COLOR_SYSTEM_BT_709: kind->matrix = 709; break;
    case PL_COLOR_SYSTEM_BT_2020_NC: kind->matrix = 2020; break;
    default: return false;
    }
    kind->full = frame->repr.levels == PL_COLOR_LEVELS_FULL;
    kind->light = frame->color.transfer == PL_COLOR_TRC_PQ    ? BSV_RTX_FROM_PQ
                  : frame->color.transfer == PL_COLOR_TRC_HLG ? BSV_RTX_FROM_HLG
                                                              : BSV_RTX_FROM_SDR;
    return true;
}

// Have the driver make what is asked of it (`asked`, bits of BSV_RTX_*) of each frame about to
// be drawn, and put that in the frame's place. Done as a frame is drawn and not as it is taken
// in: a window made larger, or a setting changed, shows at once, on a paused film as well. What
// was made is kept with the frame, for all the refreshes it is on screen.
// Returns what was done to the frame on screen; `refused` is what it was meant to get and the
// driver does not do.
static int rtx_draw(bsv_gpu *g, int asked, struct pl_frame_mix *mix, struct rtx_drawing *as, int *refused)
{
    *refused = 0;
    if (!g->pictures || !(asked & bsv_rtx_has(g->pictures)) || mix->num_frames > RTX_FRAMES)
        return 0;
    const struct pl_frame *on_screen = pl_frame_mix_current(mix);
    int did = 0;
    for (int i = 0; i < mix->num_frames; i++) {
        const struct pl_frame *frame = mix->frames[i];
        as->refs[i] = frame;
        as->signatures[i] = mix->signatures[i];
        struct queued *q = motion_mapped(g, frame);
        struct bsv_rtx_kind kind;
        if (!q || !q->picture || !rtx_kind(frame, &kind))
            continue;
        int wanted = asked & bsv_rtx_has(g->pictures);
        double larger = g->window_w > 0 ? shown_larger(g, frame) : 1;
        if (larger < 1.02)
            wanted &= ~BSV_RTX_SUPER_RESOLUTION;
        // The driver takes all SDR for BT.709: of BT.2020's it would make paler colours.
        if (kind.light != BSV_RTX_FROM_SDR || kind.matrix == 2020)
            wanted &= ~BSV_RTX_HDR;
        if (!wanted)
            continue;
        if (q->picture->format != AV_PIX_FMT_D3D11) {
            AVFrame *up = bsv_d3d_upload(g->pictures, q->picture);
            av_frame_free(&q->picture);
            if (!(q->picture = up))
                continue;
        }
        // Four times is as far as it is taken; the renderer does the rest.
        int own_w = (q->picture->width + 1) & ~1, own_h = (q->picture->height + 1) & ~1;
        larger = fmin(larger, 4);
        int w = ((int) lrint(own_w * larger) + 1) & ~1, h = ((int) lrint(own_h * larger) + 1) & ~1;
        bool made = bsv_rtx_make(g->pictures, q->picture, &kind, wanted, w, h, frame == on_screen, &q->made);
        int now = q->made.did;
        if (frame == on_screen)
            *refused = wanted & ~now;
        if (!made)
            continue;
        struct pl_frame *f = &as->frames[i];
        *f = *frame;
        w = q->made.made_width, h = q->made.made_height;
        float x = (float) w / own_w, y = (float) h / own_h;
        f->crop = (pl_rect2df) { frame->crop.x0 * x, frame->crop.y0 * y, frame->crop.x1 * x, frame->crop.y1 * y };
        if (now & BSV_RTX_HDR) {
            memset(f->planes, 0, sizeof(f->planes));
            f->num_planes = 1;
            f->planes[0] = (struct pl_plane) {
                .texture = q->made.planes[0],
                .components = 3,
                .component_mapping = { 0, 1, 2 },
            };
            f->repr = (struct pl_color_repr) {
                .sys = PL_COLOR_SYSTEM_RGB,
                .levels = PL_COLOR_LEVELS_FULL,
                .bits = { .sample_depth = 10, .color_depth = 10 },
            };
            f->color = (struct pl_color_space) {
                .primaries = PL_COLOR_PRIM_BT_2020,
                .transfer = PL_COLOR_TRC_PQ,
                .hdr = { .max_luma = RTX_HDR_NITS },
            };
        } else {
            f->planes[0].texture = q->made.planes[0];
            f->planes[1].texture = q->made.planes[1];
        }
        as->refs[i] = f;
        // Another picture to the renderer, which knows them by these numbers.
        as->signatures[i] = (mix->signatures[i] ^ (uint64_t) now) * 0x9E3779B97F4A7C15ull + ((uint64_t) w << 20) + h;
        if (frame == on_screen)
            did = now;
    }
    mix->frames = as->refs;
    mix->signatures = as->signatures;
    return did;
}
#endif

int bsv_gpu_render(bsv_gpu *g, double pts, double vsync, const struct bsv_target *target,
                   bsv_pull_fn pull, void *user, struct bsv_render_stats *stats)
{
    memset(stats, 0, sizeof(*stats));
    const struct pl_render_params *params = &g->opts->params;
#if defined(__APPLE__)
    vt_release_retired(g, false);
#endif

    bool expanding = target->transfer == BSV_TRC_PQ && target->expand_knee > 0;
    struct pull_ctx ctx = { pull, user, g };
    struct pl_frame_mix mix = { 0 };
    enum pl_queue_status status = pl_queue_update(g->queue, &mix, pl_queue_params(
        .pts = pts,
        // Both neighbours of the moment are wanted when the picture between them is drawn.
        .radius = g->motion.on ? fmax(pl_frame_mix_radius(params), 1.0) : pl_frame_mix_radius(params),
        .vsync_duration = vsync,
        // The time asked for is the sound's, and is to be taken as given. Left at its default
        // the queue moves that time onto a frame's own whenever the two come within a
        // millisecond, and keeps every move it has made: at 23.976 frames on a 120 Hz display
        // they meet on every frame, so the picture ran at 24 and left the sound behind by a
        // millisecond a second.
        .drift_compensation = 0,
        // Where there is a picture for every refresh the queue would hand over the one
        // nearest in time, by itself. That one changes back and forth for as long as the
        // pictures fall due about halfway through a refresh, which with the sound's clock
        // a few parts in a million off the display's lasts for seconds: one picture shown
        // twice, the next not at all, and again. Asked never to do so, it gives both
        // neighbours, and the choice between them is made below, where it holds.
        .interpolation_threshold = -1,
        .get_frame = pull_frame,
        .priv = &ctx,
    ));
    if (status == PL_QUEUE_ERR)
        return BSV_RENDER_ERROR;
    if (!mix.num_frames) {
        // The queue shows no picture before its time. Where the first one there is lies
        // after the moment asked for, the caller is told, or it would wait for a picture of
        // that moment which is not coming: after a seek its clock stands until one is shown.
        struct pl_source_frame first;
        if (pl_queue_peek(g->queue, 0, &first) && first.pts > pts)
            stats->first_ahead = first.pts;
        return status == PL_QUEUE_EOF ? BSV_RENDER_EOF : BSV_RENDER_WAIT;
    }

#if defined(_WIN32)
    // What the driver is to make of the pictures: of the one on screen, below, or, where
    // others are drawn between them, of both neighbours here first. Those drawn between are
    // then like the pictures they stand beside, and the driver has its work once a picture
    // and not once a refresh.
    struct rtx_drawing rtx;
    int rtx_asked = (g->rtx_upscaling ? BSV_RTX_SUPER_RESOLUTION : 0)
                    | (target->transfer == BSV_TRC_PQ && target->rtx_nits > 0 ? BSV_RTX_HDR : 0);
    int rtx_refused = 0, rtx_did = 0;
    const bool rtx_first = rtx_asked && g->motion.on;
    if (rtx_first) {
        const struct pl_frame *current = pl_frame_mix_current(&mix);
        describe_source(current ? current : mix.frames[0], stats);
        rtx_did = rtx_draw(g, rtx_asked, &mix, &rtx, &rtx_refused);
    }
#endif

    // A refresh between two pictures that carry the movement between them gets the picture
    // of its own moment, drawn here; the renderer is then given that one picture.
    struct pl_frame made;
    const struct pl_frame *made_frame = &made;
    uint64_t made_signature;
    const double made_at = 0;
    bool between = false;
    // A film that stands shows a picture of its own, not one drawn: what passes in movement
    // does not always bear being looked at.
    g->motion.ns = 0;
    if (g->motion.on && mix.num_frames >= 2) {
        const bool standing = pts == g->asked_for;
        if (g->motion.dp)
            pl_dispatch_reset_frame(g->motion.dp);
        int pair = -1;
        for (int i = 0; i + 1 < mix.num_frames; i++) {
            if (!(mix.timestamps[i] <= 0 && mix.timestamps[i + 1] > 0))
                continue;
            pair = i;
            if (standing)
                break;
            // The two fields of an interlaced picture come as two pictures with one
            // picture's planes: shown each at its own time, as without any of this.
            if (mix.frames[i]->first_field != PL_FIELD_NONE || mix.frames[i + 1]->first_field != PL_FIELD_NONE) {
                g->motion.held = MOTION_HELD_NONE;
                break;
            }
            // Where the GPU has no time to draw one for every refresh, the last one stands
            // for as many refreshes as it was said to: each for as long as the others, so
            // that what moves moves evenly.
            if (g->motion.every > 1 && g->motion.held && g->motion.since + 1 < g->motion.every) {
                if (g->motion.held == MOTION_HELD_MADE && motion_fits(g, mix.frames[i])) {
                    made = *mix.frames[i];
                    for (int p = 0; p < made.num_planes; p++)
                        made.planes[p].texture = g->motion.planes[p];
                    made_signature = g->motion.held_signature;
                    between = true;
                } else if (g->motion.held == MOTION_HELD_WHOLE) {
                    for (int j = 0; j < mix.num_frames && !between; j++) {
                        const struct queued *q = motion_mapped(g, mix.frames[j]);
                        const struct bsv_motion_tag *tag = q ? motion_tag(q->tag) : NULL;
                        if (tag && tag->serial == g->motion.held_serial) {
                            made_frame = mix.frames[j];
                            made_signature = mix.signatures[j];
                            between = true;
                        }
                    }
                }
                if (between) {
                    g->motion.since++;
                    break;
                }
            }
            g->motion.held = MOTION_HELD_NONE;
            g->motion.since = 0;
            // How far this refresh is from the first of the two towards the second.
            double t = -mix.timestamps[i] / (mix.timestamps[i + 1] - mix.timestamps[i]);
            float moment = g->motion.check ? 0.5f : motion_moment(g, t);
            // Within a fiftieth of a picture, the picture itself: nothing is drawn anew.
            const struct pl_frame *whole = moment < 0.02f ? mix.frames[i] : moment > 0.98f ? mix.frames[i + 1] : NULL;
            const struct queued *qa = motion_mapped(g, mix.frames[i]), *qb = motion_mapped(g, mix.frames[i + 1]);
            const struct bsv_motion_tag *ta = qa ? motion_tag(qa->tag) : NULL, *tb = qb ? motion_tag(qb->tag) : NULL;
            bool carried = ta && tb && tb->from && tb->from == ta->serial;
            if (whole && carried) {
                made_frame = whole;
                made_signature = mix.signatures[whole == mix.frames[i] ? i : i + 1];
                between = true;
                g->motion.held = MOTION_HELD_WHOLE;
                g->motion.held_serial = whole == mix.frames[i] ? ta->serial : tb->serial;
            } else if (!whole && motion_draw(g, mix.frames[i], mix.frames[i + 1], moment, &made)) {
                // A picture of its own to the renderer: not to be taken for the one it was drawn from.
                made_signature = mix.signatures[i] * 0x9E3779B97F4A7C15ull + (uint64_t) (moment * 65536.0f) + 1;
                between = true;
                stats->between = 1;
                g->motion.held = MOTION_HELD_MADE;
                g->motion.held_signature = made_signature;
                if (g->motion.check && tb && tb->serial != g->motion.checked) {
                    g->motion.checked = tb->serial;
                    motion_check(g, tb->pts);
                }
            }
            break;
        }
        if (between) {
            mix.frames = &made_frame;
            mix.signatures = &made_signature;
            mix.timestamps = &made_at;
            mix.num_frames = 1;
        } else if (pair >= 0 && mix.num_frames > 2 && pl_frame_mix_radius(params) < 1.0) {
            // Nothing to draw from: the two neighbours alone, as when none of this is on.
            // (More were asked of the queue than the settings' own mixing reaches for; one
            // that reaches further keeps all it was given.)
            mix.frames += pair;
            mix.signatures += pair;
            mix.timestamps += pair;
            mix.num_frames = 2;
        }
    }
    // A refresh that shows one of the film's own pictures ends what stood (`every`): the
    // picture kept is of an earlier moment than the one just seen, and shown after it
    // would be a step back.
    if (!between)
        g->motion.held = MOTION_HELD_NONE;

    // Two pictures: the one due before this refresh begins, and the next. The queue gives
    // their times in pictures, by its own count of how long one lasts.
    const struct pl_frame *whole_frame;
    uint64_t whole_signature;
    const double whole_at = 0;
    double pictures_a_second = pl_queue_estimate_fps(g->queue);
    // Asked for the same moment again: the film is paused. A picture that stands is never
    // two seen through each other.
    bool still = pts == g->asked_for;
    g->asked_for = pts;
    if (mix.num_frames == 2 && pictures_a_second > 0 && vsync > 0) {
        // In seconds of the film: how long a picture lasts, and until the next is due. The
        // first is the queue's count over many pictures, not the distance between these
        // two: a Matroska file gives its times in whole milliseconds, 41 here and 42 there.
        double apart = 1.0 / pictures_a_second;
        double until = mix.timestamps[1] / pictures_a_second;
        if (still || shown_whole(params, apart / vsync)) {
            // The share of this refresh the later one is due for.
            double later = 1.0 - until / vsync;
            bool next = false;
            if (later > 0) {
                // The one due for most of the refresh. Near half each, what was chosen the
                // last time stands: the two taking turns would give one picture a refresh
                // more and the next a refresh less.
                next = later > (g->took_later ? 0.4 : 0.6);
                g->took_later = next;
            }
            whole_frame = mix.frames[next];
            whole_signature = mix.signatures[next];
            mix.frames = &whole_frame;
            mix.signatures = &whole_signature;
            mix.timestamps = &whole_at;
            mix.num_frames = 1;
        }
    }

    float sdr_white = target->expand_white > 0 ? target->expand_white : PL_COLOR_SDR_WHITE;

    const struct pl_frame *ref = pl_frame_mix_current(&mix);
    if (!ref)
        ref = mix.frames[0];
#if defined(_WIN32)
    if (!rtx_first)
#endif
        describe_source(ref, stats);
    stats->fps = pl_queue_estimate_fps(g->queue);

#if defined(_WIN32)
    // From here on the pictures are what the driver made of them, where it was asked to and did.
    struct bsv_target brighter;
    if (rtx_asked && !rtx_first)
        rtx_did = rtx_draw(g, rtx_asked, &mix, &rtx, &rtx_refused);
    if (rtx_did) {
        ref = pl_frame_mix_current(&mix);
        if (!ref)
            ref = mix.frames[0];
    }
    if (rtx_did & BSV_RTX_HDR) {
        // An HDR picture now, for all the display has.
        brighter = *target;
        brighter.max_nits = target->rtx_nits;
        target = &brighter;
        stats->expanded = 1;
        stats->expand_nits = fminf(RTX_HDR_NITS, target->max_nits);
    }
    stats->rtx_upscaled = rtx_did & BSV_RTX_SUPER_RESOLUTION ? 1 : rtx_refused & BSV_RTX_SUPER_RESOLUTION ? 2 : 0;
    stats->rtx_hdr = rtx_did & BSV_RTX_HDR ? 1 : rtx_refused & BSV_RTX_HDR ? 2 : 0;
#endif

#if defined(__APPLE__)
    // Only an identical, whole progressive picture without subtitle tracks
    // can be reused. Blends and timed overlays still run at display rate.
    bool reusable = g->clocked && status == PL_QUEUE_OK && mix.num_frames == 1 &&
                    !g->subs_kind && !g->ass_track2 && ref->first_field == PL_FIELD_NONE;
    if (reusable && g->can_repeat && mix.signatures[0] == g->last_signature) {
        *stats = g->last_stats;
        stats->new_picture = 0;
        stats->gpu_ms = 0;
        stats->fps = pictures_a_second;
        return BSV_RENDER_OK;
    }
    g->can_repeat = false;
#endif

    // An SDR picture on an HDR display, with its highlights raised: the renderer is told to
    // map upwards, by our curve, and to leave colours as they are.
    struct pl_render_params raised;
    struct pl_color_map_params raised_map;
    const float file_max_nits = stats->src_max_nits;
    if (expanding && !pl_color_transfer_is_hdr(ref->color.transfer)) {
        raised = *params;
        raised_map = params->color_map_params ? *params->color_map_params : pl_color_map_default_params;
        raised_map.inverse_tone_mapping = true;
        raised_map.tone_mapping_function = &bsv_expand_function;
        raised_map.tone_constants.linear_knee = target->expand_knee;
        // The curve on the brightest colour of a pixel, the others scaled with it: no colour
        // turns towards white, as the renderer otherwise makes bright ones do.
        raised_map.film_strength = 0;
        raised.color_map_params = &raised_map;
        // Eight bits were enough for the steps between SDR's levels as they were; stretched,
        // the steps in a sky show as bands. They are smoothed before the picture is raised.
        if (!raised.deband_params)
            raised.deband_params = &pl_deband_default_params;
        params = &raised;
        stats->expanded = 1;
        // As the curve works it out (expand_table).
        stats->expand_nits = target->max_nits > sdr_white
            ? sdr_white * powf(target->max_nits / sdr_white, ref->color.hdr.ootf.target_luma)
            : sdr_white;
        // The white it was given is ours, not the file's.
        stats->src_max_nits = 0;
    }

    // The system switches the surface between SDR and HDR on the next frame after a new request.
    struct pl_color_space signal = choose_signal(target, ref);
    pl_swapchain_colorspace_hint(g->sw, &signal);
#if defined(__APPLE__)
    // Finish any format change before acquiring the first drawable. MoltenVK
    // can restore HDR metadata on recreation, including after a resize.
    int width = 0, height = 0;
    if (!pl_swapchain_resize(g->sw, &width, &height))
        return BSV_RENDER_WAIT;
    bsv_metal_prepare_layer(g->metal_layer, target->transfer == BSV_TRC_SRGB);
#endif

    struct pl_swapchain_frame surface;
    if (!pl_swapchain_start_frame(g->sw, &surface))
        return BSV_RENDER_WAIT;

    struct pl_frame out;
    pl_frame_from_swapchain(&out, &surface);
#if defined(_WIN32)
    g->window_w = fabsf(pl_rect_w(out.crop));
    g->window_h = fabsf(pl_rect_h(out.crop));
#endif
    // Asked to be raised and drawn as it is: such a drawing is not the one to stand for the
    // refreshes that follow. Not for ever: a system that goes on refusing has the plain
    // picture stand like any other.
    bool not_raised = false;
    (void) not_raised; // read on the Mac only
    if (params != &raised || pl_color_space_is_hdr(&out.color))
        g->not_raised = 0;
    if (params == &raised && !pl_color_space_is_hdr(&out.color)) {
        // The system gave an SDR surface after all (it switches a frame late, or refused):
        // the picture is drawn as it is, and nothing says it was raised.
        not_raised = g->not_raised < NOT_RAISED_MOST;
        if (not_raised)
            g->not_raised++;
        params = &g->opts->params;
        stats->expanded = 0;
        stats->expand_nits = 0;
        stats->src_max_nits = file_max_nits;
    } else if (params == &raised) {
        // The renderer knows a frame it has drawn by its number, not by what is written in
        // it: with another white (Windows, when the user moves SDR brightness) the pictures
        // it keeps are drawn again.
        if (sdr_white != g->raised_white) {
            g->raised_white = sdr_white;
            pl_renderer_flush_cache(g->rr);
        }
        raise_frames(g, &mix, sdr_white);
    }
    if (pl_color_space_is_hdr(&out.color)) {
        // The range libplacebo maps into. For passthrough it equals the source's, so nothing moves.
        out.color.hdr = signal.hdr;
    } else if (target->transfer == BSV_TRC_SRGB && target->min_nits > 0 &&
               ref->color.transfer == PL_COLOR_TRC_BT_1886) {
        // BT.1886 takes its black point from the output when the source
        // leaves it unspecified. Leave explicit mastering values alone.
        out.color.hdr.min_luma = target->min_nits;
    }
#if defined(__APPLE__)
    // Scene peak detection changes midtones even on PQ titles that fit.
    // Keep it for unknown/over-range titles and HDR to SDR conversion.
    struct pl_render_params stable;
    float peak = ref->color.hdr.max_cll > 0 ? ref->color.hdr.max_cll : ref->color.hdr.max_luma;
    bool fits = ref->color.transfer == PL_COLOR_TRC_PQ &&
                !stats->src_dolby_vision && !stats->src_hdr10_plus &&
                peak > 0 && peak <= target->max_nits;
    if (!g->explicit_peak && pl_color_space_is_hdr(&out.color) && (target->passthrough || fits)) {
        stable = *params;
        stable.peak_detect_params = NULL;
        params = &stable;
    }
#endif
    // The frames of the mix are copied when part of the picture is cut away: the queue's own
    // are not to be changed.
    struct pl_frame cut_frames[16];
    const struct pl_frame *cut_refs[16];
    bool plain = !g->shape && !g->cut && !g->fill &&
                 (ref->pixel_aspect_ratio <= 0 || fabsf(ref->pixel_aspect_ratio - 1) < 0.001f);
    struct pl_rect2df part = ref->crop; // the part of the picture that goes to the window
    if (plain) {
        pl_rect2df_aspect_copy_rot(&out.crop, &ref->crop, 0.0, ref->rotation);
    } else {
        struct pl_rect2df src;
        place_picture(g, ref, &src, &out.crop);
        part = src;
        if (mix.num_frames <= 16) {
            for (int i = 0; i < mix.num_frames; i++) {
                cut_frames[i] = *mix.frames[i];
                cut_frames[i].crop = src;
                cut_refs[i] = &cut_frames[i];
            }
            mix.frames = cut_refs;
        }
    }
    stats->interlaced = ref->first_field != PL_FIELD_NONE;

    struct pl_overlay subtitles[2];
    struct pl_overlay_part subtitle_parts[2];
    int shown = 0;
    struct sub_view view = {
        .left = fminf(out.crop.x0, out.crop.x1),
        .top = fminf(out.crop.y0, out.crop.y1),
        .width = fabsf(out.crop.x1 - out.crop.x0),
        .height = fabsf(out.crop.y1 - out.crop.y0),
        .window_w = out.planes[0].texture->params.w,
        .window_h = out.planes[0].texture->params.h,
    };
    struct sub_rect rect;
    if (g->subs_kind && subs_prepare(g, pts - g->sub_delay, &view, &rect) && g->sub.tex) {
        subs_overlay(g, &g->sub, &rect, &subtitles[shown], &subtitle_parts[shown]);
        shown++;
    }
    if (g->ass_track2 && subs2_prepare(g, pts - g->sub_delay, &view, &rect) && g->sub2.tex) {
        subs_overlay(g, &g->sub2, &rect, &subtitles[shown], &subtitle_parts[shown]);
        shown++;
    }
    if (shown) {
        // Beside a raised SDR picture, subtitle white is measured from the picture's white,
        // not from HDR's: text as bright as the user chose against a picture as bright as it
        // was, whichever way the picture is sent.
        if (stats->expanded) {
            float white = target->expand_white > 0 ? target->expand_white : PL_COLOR_SDR_WHITE;
            float asked = g->sub_nits > 0 ? g->sub_nits / PL_COLOR_SDR_WHITE : 1;
            for (int i = 0; i < shown; i++)
                subtitles[i].color.hdr.max_luma = white * asked;
        }
        out.overlays = subtitles;
        out.num_overlays = shown;
        stats->subtitle_shown = 1;
    }

    stats->out_primaries = primaries_out(out.color.primaries);
    stats->out_transfer = transfer_out(out.color.transfer);
    stats->out_max_nits = out.color.hdr.max_luma;
    stats->out_min_nits = out.color.hdr.min_luma;
    stats->out_bits = out.repr.bits.color_depth;

    // A picture the network doubled is often larger than its place in the window (1080p on a
    // 2560x1440 or a laptop's screen is doubled to 2160p, then brought down), and the
    // presets' filter for making a picture smaller is a soft one, chosen for film much larger
    // than the window. After the network it gave away more than the network had added:
    // measured on 2026-12-11 over eight 4K film frames (1080p to 1440p, VMAF) 94.0 against
    // 95.3 for no network at all, and 97.2 with Lanczos here, the same from 1.3 to 1.8 times.
    // Only a picture being made larger overall gets this: one truly larger than the window is
    // not touched by the network, and keeps the preset's filter. A filter named in the
    // options is somebody's own choice, and stays.
    //
    // And it is brought down on the values the file holds, not in linear light as the renderer
    // otherwise makes a picture smaller: the network was taught to give those values, as a
    // file's picture was made from its master on them, and what it draws at the size of a
    // pixel comes out wrong when averaged as light. Measured on 2026-12-12 over thirty-eight
    // film frames (1080p to 1440p): 45.81 dB against 45.19, VMAF the same (98.5 and 98.6);
    // on two soft, textured ones 44.47 dB against 39.75, with Lanczos and no network at 43.01.
    // A picture made larger still after the network keeps the renderer's way, and so does
    // everything when the options say which way pictures are to be scaled.
    struct pl_render_params sharp;
    if (g->upscaler && !g->upscaler_failed && !g->downscaler_chosen && enlarged(&part, ref->rotation, &out.crop)) {
        sharp = *params;
        sharp.downscaler = &pl_filter_lanczos;
        if (!g->linear_chosen && brought_down(&part, ref->rotation, &out.crop))
            sharp.disable_linear_scaling = true;
        params = &sharp;
    }

    g->pass_ns = 0;
    g->frame_begun = false;
    g->frame_upscaled = false;
    bool ok = pl_render_image_mix(g->rr, &mix, &out, params);
    if (g->frame_begun)
        g->upscaled = g->frame_upscaled;
    stats->upscaled = (g->upscaler && g->upscaled) || stats->rtx_upscaled == 1;
    stats->new_picture = g->frame_begun;
    stats->gpu_ms = (g->pass_ns + g->motion.ns) / 1e6f;
    if (!pl_swapchain_submit_frame(g->sw))
        ok = false;
    pl_swapchain_swap_buffers(g->sw);
#if defined(__APPLE__)
    bsv_vt_tidy(g->vt);
    if (ok && reusable && !not_raised) {
        g->can_repeat = true;
        g->last_signature = mix.signatures[0];
        g->last_stats = *stats;
    }
#endif

    if (!ok)
        return BSV_RENDER_ERROR;
    return status == PL_QUEUE_EOF ? BSV_RENDER_EOF : BSV_RENDER_OK;
}
#endif
