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
#include <d3d11_1.h>
#include <dxgi1_3.h>
#else
#include <libplacebo/vulkan.h>
#endif

#define PL_LIBAV_IMPLEMENTATION 1
#include <libplacebo/utils/libav.h>
#endif

#include "bsv.h"
#include "between.h"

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

struct bsv_source {
    AVFormatContext *fmt;
    AVStream *video;
    AVStream *audio;
    const AVCodec *audio_codec;
    AVStream *subtitle;
    AVStream *subtitle2; // a second subtitle track, shown at the same time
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

// Tell the demuxer which streams are wanted; packets of the others are never read.
static void choose_streams(bsv_source *s)
{
    for (unsigned i = 0; i < s->fmt->nb_streams; i++) {
        AVStream *st = s->fmt->streams[i];
        bool wanted = st == s->video || st == s->audio || st == s->subtitle || st == s->subtitle2;
        st->discard = wanted ? AVDISCARD_DEFAULT : AVDISCARD_ALL;
    }
}

void bsv_source_close(bsv_source *s)
{
    if (!s)
        return;
    avformat_close_input(&s->fmt);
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

// A subtitle file that sits next to the video. Its times already count from the video's start.
bsv_source *bsv_source_open_sidecar(const char *url, char *error, int error_len)
{
    bsv_source *s = av_mallocz(sizeof(*s));
    if (!s)
        return NULL;
    int ret = open_local(&s->fmt, url, "srt,ass,webvtt");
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

int bsv_source_read(bsv_source *s, struct bsv_packet *out)
{
    AVPacket *pkt = av_packet_alloc();
    if (!pkt)
        return AVERROR(ENOMEM);
    for (;;) {
        int ret = av_read_frame(s->fmt, pkt);
        if (ret < 0) {
            av_packet_free(&pkt);
            return ret == AVERROR_EOF ? 0 : stream_result(s, ret);
        }
        const AVStream *st = NULL;
        if (s->video && pkt->stream_index == s->video->index)
            st = s->video;
        else if (s->audio && pkt->stream_index == s->audio->index)
            st = s->audio;
        else if (s->subtitle && pkt->stream_index == s->subtitle->index)
            st = s->subtitle;
        else if (s->subtitle2 && pkt->stream_index == s->subtitle2->index)
            st = s->subtitle2;
        if (!st) {
            av_packet_unref(pkt);
            continue;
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
}

int bsv_source_seek(bsv_source *s, double seconds)
{
    if (seconds < 0)
        seconds = 0;
    // Seeking by the video stream lands on a picture that can be decoded on its own.
    const AVStream *st = s->video ? s->video : s->audio;
    if (!st)
        return AVERROR(EINVAL);
    int64_t ts = llround((seconds + s->origin) / av_q2d(st->time_base));
    return stream_result(s, avformat_seek_file(s->fmt, st->index, INT64_MIN, ts, ts, 0));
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

struct bsv_subdec {
    AVCodecContext *dec;
    double time_base;
    double origin;
    int bitmap;
    int styled; // the stream is ASS/SSA: it brings its own styles
    int video_w, video_h;
};

void bsv_subdec_close(bsv_subdec *d)
{
    if (!d)
        return;
    avcodec_free_context(&d->dec);
    av_free(d);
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
    if ((ret = avcodec_open2(d->dec, codec, NULL)) < 0) {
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
    AVPacket *pkt = avpacket;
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
    // The hardware decoder does not take this stream: decode in software.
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
        if (av_hwdevice_ctx_create(&v->hw_device, BSV_HW_TYPE, NULL, NULL, 0) < 0)
            return;
        v->dec->hw_device_ctx = av_buffer_ref(v->hw_device);
        v->dec->get_format = pick_format;
        v->hw_format = config->pix_fmt;
        v->info.hardware = 1;
        return;
    }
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
    av_free(v);
}

// Make the decoder, on the hardware or not. Returns what went wrong in words, or NULL.
static const char *start_decoder(bsv_video *v, int hardware, int *code)
{
    const AVCodec *codec = avcodec_find_decoder(v->par->codec_id);
    *code = 0;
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
    // Film grain is synthesised on the GPU at output resolution rather than baked in by the decoder.
    v->dec->export_side_data |= AV_CODEC_EXPORT_DATA_FILM_GRAIN;
    v->info.hardware = 0;
    if (hardware)
        enable_hardware(v, codec);
    if ((*code = avcodec_open2(v->dec, codec, NULL)) < 0)
        return "cannot start the video decoder";
    return NULL;
}

bsv_video *bsv_video_open(const bsv_source *s, int hardware, char *error, int error_len)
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

// Hand the decoded frame to the caller, copied out of the video decoder's memory if needed.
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

    if (v->frame->hw_frames_ctx) {
        int ret = av_hwframe_transfer_data(frame, v->frame, 0);
        if (ret >= 0)
            ret = av_frame_copy_props(frame, v->frame);
        av_frame_unref(v->frame);
        if (ret < 0) {
            av_frame_free(&frame);
            return ret;
        }
    } else {
        av_frame_move_ref(frame, v->frame);
    }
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
#if defined(BSV_HAVE_RIFE)
    if (method == BSV_BETWEEN_NEURAL)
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
    free(m);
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

int bsv_between_make(bsv_between *m, void *avframe_a, void *avframe_b, void **out, float *moved, float *relit)
{
    const AVFrame *a = avframe_a, *b = avframe_b;
    *out = NULL;
    *moved = *relit = 0;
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
    s->dec->thread_count = 0;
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
};

// Where in the window a layer of subtitles goes.
struct sub_rect {
    float x0, y0, x1, y1;
};

#if defined(_WIN32)
// A picture the graphics driver has enlarged, as the renderer is given it: one NV12 texture
// the video processor writes into, and its two planes as textures of the renderer's.
struct driver_picture {
    ID3D11Texture2D *tex;
    ID3D11VideoProcessorOutputView *view;
    pl_tex planes[2];
    int w, h;
    unsigned made_for; // the processor its view belongs to: driver_scaler.generation then
};

// Pictures of one size are used over and over; so many are kept for the next one.
#define BSV_DRIVER_SPARE 8
// The most pictures the queue holds enlarged at one time; one more is scaled the usual way.
#define BSV_DRIVER_LIVE 16

// The graphics driver's own upscaler: see "The graphics driver's upscaler" below.
struct driver_scaler {
    bool wanted;  // the user chose it
    bool refused; // the driver would not, or cannot: said once, and the usual way from then on
    int maker;    // enum bsv_driver_upscaler, once looked for
    ID3D11VideoDevice *device;
    ID3D11VideoContext *context;
    // Made for pictures of one size, and made again for another.
    ID3D11VideoProcessorEnumerator *enumerator;
    ID3D11VideoProcessor *processor;
    ID3D11Texture2D *upload; // the decoded picture is written here...
    ID3D11Texture2D *input;  // ...and copied here, where the processor reads it
    ID3D11VideoProcessorInputView *input_view;
    int in_w, in_h;
    unsigned generation; // counts the processors made
    int space; // the DXGI_COLOR_SPACE_TYPE the processor was last told, -1 for none yet
    struct driver_picture spare[BSV_DRIVER_SPARE];
    int spares;
    pl_tex live[BSV_DRIVER_LIVE]; // the first plane of each picture now in the queue
    int lives;
};
#endif

// A decoded frame on its way through the renderer's queue.
struct queued {
    AVFrame *frame;
    struct bsv_gpu *gpu;
#if defined(_WIN32)
    struct driver_picture enlarged; // by the graphics driver, when it was
    bool was_enlarged;
#endif
};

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
    struct driver_scaler driver;
    int window_w, window_h; // the swapchain's size, in pixels
#else
    pl_vk_inst inst;
    VkSurfaceKHR surface;
    pl_vulkan vk;
#endif
    pl_gpu gpu;
    pl_cache cache; // compiled shaders, which the caller keeps in a file between runs
    pl_swapchain sw;
    pl_renderer rr;
    pl_queue queue;
    pl_options opts;
    bool ignore_dovi; // show a Dolby Vision file's base layer as it is, without its RPU

    // Upscaling by a small neural network: a shader in mpv's format that doubles the picture
    // before the renderer fits it to the window. `upscaler_hook` is what the renderer is
    // given: the parsed shader with our own functions in front of its, to see what it did.
    const struct pl_hook *upscaler;
    struct pl_hook upscaler_hook;
    const struct pl_hook *hooks[1];
    bool upscaler_failed;  // the shader could not be built or run here; said once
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

#if defined(_WIN32)
static void driver_close(bsv_gpu *g);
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
// system's own face, used wherever the subtitles bring no font of their own.
#if defined(__ANDROID__)
#define BSV_SUBTITLE_FONT_FILE "/system/fonts/Roboto-Regular.ttf"
#define BSV_SUBTITLE_FONT_PROVIDER ASS_FONTPROVIDER_NONE
#else
#define BSV_SUBTITLE_FONT_FILE NULL
#define BSV_SUBTITLE_FONT_PROVIDER ASS_FONTPROVIDER_AUTODETECT
#endif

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
    "0,0,0,0,100,100,0,0,1,2.6,1.2,2,140,140,62,1\n"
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

// A renderer for one layer of text, made the first time it is needed.
static ASS_Renderer *subs_renderer(bsv_gpu *g, ASS_Renderer **renderer)
{
    if (!*renderer && ensure_ass(g)) {
        *renderer = ass_renderer_init(g->ass);
        if (*renderer)
            ass_set_fonts(*renderer, BSV_SUBTITLE_FONT_FILE, BSV_SUBTITLE_FONT, BSV_SUBTITLE_FONT_PROVIDER, NULL, 1);
    }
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
    else
        ass_process_codec_private(track, DEFAULT_ASS_HEADER, (int) strlen(DEFAULT_ASS_HEADER));
    // The same line can arrive twice after a seek; libass then keeps one.
    ass_set_check_readorder(track, 1);
    return track;
}

void bsv_gpu_subs_begin(bsv_gpu *g, int kind, const char *header, int header_len, int video_w, int video_h)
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
    if (kind != 1)
        return;
    if (subs_renderer(g, &g->ass_renderer))
        g->ass_track = subs_new_track(g, header, header_len);
    if (!g->ass_track)
        g->subs_kind = 0;
}

void bsv_gpu_subs2_begin(bsv_gpu *g, int on, const char *header, int header_len, int video_w, int video_h)
{
    if (g->ass_track2) {
        ass_free_track(g->ass_track2);
        g->ass_track2 = NULL;
    }
    g->sub2.ready = false;
    g->sub2_plain = !(header && header_len > 0);
    g->subs_video_w = video_w;
    g->subs_video_h = video_h;
    if (on && subs_renderer(g, &g->ass_renderer2))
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

static void subs_add_text(ASS_Track *track, const bsv_sub_event *e)
{
    long long start = llround(e->start * 1000);
    long long duration = llround(e->duration * 1000);
    for (int i = 0; i < e->text_count; i++)
        ass_process_chunk(track, e->texts[i], (int) strlen(e->texts[i]), start, duration);
}

void bsv_gpu_subs_push(bsv_gpu *g, bsv_sub_event *e)
{
    if (g->subs_kind == 1 && g->ass_track) {
        subs_add_text(g->ass_track, e);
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
        subs_add_text(g->ass_track2, e);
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

void bsv_gpu_destroy(bsv_gpu *g)
{
    if (!g)
        return;
    subs_free(g);
    if (g->gpu)
        pl_tex_destroy(g->gpu, &g->sub.tex);
    if (g->gpu)
        pl_tex_destroy(g->gpu, &g->sub2.tex);
    pl_queue_destroy(&g->queue);
#if defined(_WIN32)
    if (g->gpu)
        driver_close(g);
#endif
    pl_renderer_destroy(&g->rr);
    pl_options_free(&g->opts);
    pl_mpv_user_shader_destroy(&g->upscaler);
    if (g->gpu)
        pl_gpu_set_cache(g->gpu, NULL);
    pl_swapchain_destroy(&g->sw);
#if defined(_WIN32)
    if (g->composition)
        IDXGISwapChain1_Release(g->composition);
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
bsv_gpu *bsv_gpu_create_metal(void *layer, char *error, int error_len)
{
    bsv_gpu *g = new_gpu();
    if (!g)
        return NULL;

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
    g->window_w = width > 8 ? width : 8;
    g->window_h = height > 8 ? height : 8;
    *swapchain = g->composition;
    return finish_gpu(g, g->d3d->software ? "Direct3D 11 (software)" : "Direct3D 11", error, error_len);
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
#if defined(_WIN32)
    // What the swapchain made of it: the size pictures are enlarged for.
    g->window_w = width;
    g->window_h = height;
#endif
}

int bsv_gpu_set_options(bsv_gpu *g, int preset, const char *options)
{
    const struct pl_render_params *base = preset == 0   ? &pl_render_fast_params
                                          : preset == 2 ? &pl_render_high_quality_params
                                                        : &pl_render_default_params;
    pl_options_reset(g->opts, base);
    g->opts->params.info_callback = count_pass;
    g->opts->params.info_priv = g;
    // Interlaced video (DVD, television) is made whole; progressive video is not touched.
    g->opts->params.deinterlace_params = &pl_deinterlace_default_params;
    put_upscaler(g);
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

// Nothing asked of the placing, and square pixels: the picture is fitted whole, in its own shape.
static bool picture_is_plain(const bsv_gpu *g, const struct pl_frame *ref)
{
    return !g->shape && !g->cut && !g->fill &&
           (ref->pixel_aspect_ratio <= 0 || fabsf(ref->pixel_aspect_ratio - 1) < 0.001f);
}

// The part of `in` that `part` is of `of`: the same part of a picture of another size.
static struct pl_rect2df same_part(const struct pl_rect2df *part, const struct pl_rect2df *of,
                                   const struct pl_rect2df *in)
{
    float ow = of->x1 - of->x0, oh = of->y1 - of->y0;
    if (!ow || !oh || !memcmp(of, in, sizeof(*of)))
        return *part;
    float kx = (in->x1 - in->x0) / ow, ky = (in->y1 - in->y0) / oh;
    return (struct pl_rect2df) {
        .x0 = in->x0 + (part->x0 - of->x0) * kx,
        .y0 = in->y0 + (part->y0 - of->y0) * ky,
        .x1 = in->x0 + (part->x1 - of->x0) * kx,
        .y1 = in->y0 + (part->y1 - of->y0) * ky,
    };
}

void bsv_gpu_set_dolby_vision(bsv_gpu *g, int use)
{
    g->ignore_dovi = !use;
}

int bsv_gpu_frames_in_line(const bsv_gpu *g)
{
    return pl_swapchain_latency(g->sw);
}

void bsv_gpu_reset(bsv_gpu *g)
{
    pl_queue_reset(g->queue);
    pl_renderer_flush_cache(g->rr);
}

#if defined(_WIN32)
// ---- The graphics driver's upscaler ---------------------------------------------------------
//
// NVIDIA's RTX Video Super Resolution and Intel's Video Super Resolution are networks inside
// the graphics driver that take away what compression left and then enlarge the picture.
// Neither has an interface of its own. A Direct3D 11 video processor is asked for it through
// a private extension and then scales as it always does; nothing documents the extension but
// the players that use it, which is where every number below comes from: mpv
// (video/filter/vf_d3d11vpp.c), MPC Video Renderer (Source/D3D11VP.cpp), VLC
// (modules/video_output/win32/d3d11_scaler.cpp) and Chromium (ui/gl/swap_chain_presenter.cc).
//
// A decoded picture is written into a texture, enlarged by the video processor to the size
// the window shows it at, and given to the renderer in place of the decoded one, which then
// has no scaling left to do. Both sides of the processor are NV12 in one and the same colour
// space, as in mpv: the driver is asked to enlarge and for nothing else, and everything about
// colour stays with the renderer, exactly as for a picture that did not go this way.
//
// What goes this way, and why no more than this:
//   8-bit SDR, 4:2:0.  MPC Video Renderer sent only 8-bit video "due to driver limitations"
//                      until 2025, sends 10-bit since unless Windows manages the display's
//                      colour, and HDR only with GeForce drivers from 572 on. None of that
//                      could be tried here, and a wrong HDR picture is worse than a soft one.
//   Up to 2560 x 1440. What MPC Video Renderer offers it for.
//   Whole frames.      Interlaced video is made whole by the renderer, which this would skip.
//   Upright.           A picture turned on its side is turned by the renderer.
//   Plain BT.601 or BT.709 with the colour samples where MPEG puts them: what the driver can
//                      be told of the picture. Film grain and Dolby Vision are the renderer's.
//   Shown larger than it is. Made smaller, it is the renderer's own filter that is the better.
// Everything else is scaled by the renderer as before, and so is everything once the driver
// has refused anything at all.
//
// Whether the driver's network really ran cannot be learned from here. NVIDIA's only works
// when it is switched on in the NVIDIA Control Panel, and a driver that has it switched off
// takes the request all the same and scales with its ordinary filter.

DEFINE_GUID(BSV_NVIDIA_PPE_INTERFACE, 0xd43ce1b3, 0x1f4b, 0x48ac, 0xba, 0xee, 0xc3, 0xc2, 0x53, 0x75, 0xe6, 0xf7);
DEFINE_GUID(BSV_INTEL_VPE_INTERFACE, 0xedd1d4b9, 0x8659, 0x4cbc, 0xa4, 0xd6, 0x98, 0x31, 0xa2, 0x16, 0x3a, 0xc3);

// The largest picture given to it, lying or standing.
#define BSV_DRIVER_MAX_LONG 2560
#define BSV_DRIVER_MAX_SHORT 1440
// The most the enlarged picture may be, in windows: a picture that fills the window is
// larger than it (a 4:3 one across a 32:9 screen, 2.7 times).
#define BSV_DRIVER_WINDOWS 3

static HRESULT driver_ask_nvidia(ID3D11VideoContext *context, ID3D11VideoProcessor *processor, bool on)
{
    // Version 1 of the interface, method 2 (super resolution), on or off.
    struct {
        UINT version, method, enable;
    } ask = { 1, 2, on ? 1 : 0 };
    return ID3D11VideoContext_VideoProcessorSetStreamExtension(context, processor, 0, &BSV_NVIDIA_PPE_INTERFACE,
                                                               sizeof(ask), &ask);
}

static HRESULT driver_ask_intel(ID3D11VideoContext *context, ID3D11VideoProcessor *processor, bool on)
{
    UINT value;
    struct {
        UINT function;
        void *param;
    } ask = { 0, &value };
    ask.function = 0x01, value = 3; // the interface's version
    HRESULT hr = ID3D11VideoContext_VideoProcessorSetOutputExtension(context, processor, &BSV_INTEL_VPE_INTERFACE,
                                                                     sizeof(ask), &ask);
    if (FAILED(hr))
        return hr;
    ask.function = 0x20, value = on ? 1 : 0; // its mode: work on the picture before it is scaled
    hr = ID3D11VideoContext_VideoProcessorSetOutputExtension(context, processor, &BSV_INTEL_VPE_INTERFACE,
                                                             sizeof(ask), &ask);
    if (FAILED(hr))
        return hr;
    ask.function = 0x37, value = on ? 2 : 0; // how it scales: super resolution
    return ID3D11VideoContext_VideoProcessorSetStreamExtension(context, processor, 0, &BSV_INTEL_VPE_INTERFACE,
                                                               sizeof(ask), &ask);
}

// Whose graphics card the device is on: one of enum bsv_driver_upscaler, 0 for anyone else's
// and for an NVIDIA driver older than the upscaler.
static int driver_maker(ID3D11Device *device)
{
    IDXGIDevice *dxgi = NULL;
    IDXGIAdapter *adapter = NULL;
    int maker = BSV_DRIVER_NONE;
    if (FAILED(ID3D11Device_QueryInterface(device, &IID_IDXGIDevice, (void **) &dxgi)))
        return maker;
    if (SUCCEEDED(IDXGIDevice_GetAdapter(dxgi, &adapter))) {
        DXGI_ADAPTER_DESC desc;
        LARGE_INTEGER version = { 0 };
        if (SUCCEEDED(IDXGIAdapter_GetDesc(adapter, &desc))) {
            if (desc.VendorId == 0x8086) {
                maker = BSV_DRIVER_INTEL;
            } else if (desc.VendorId == 0x10de &&
                       SUCCEEDED(IDXGIAdapter_CheckInterfaceSupport(adapter, &IID_IDXGIDevice, &version))) {
                // NVIDIA's own number is in the last two parts of the system's: 31.0.15.3179
                // is driver 531.79. VLC asks for more than 530.00.
                unsigned number = HIWORD(version.LowPart) * 10000u + LOWORD(version.LowPart);
                if (number > 153000)
                    maker = BSV_DRIVER_NVIDIA;
            }
        }
        IDXGIAdapter_Release(adapter);
    }
    IDXGIDevice_Release(dxgi);
    return maker;
}

// A video processor for pictures `w` by `h`, which must take NV12 and give NV12.
static bool driver_processor(ID3D11VideoDevice *device, int w, int h, ID3D11VideoProcessorEnumerator **enumerator,
                             ID3D11VideoProcessor **processor)
{
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC desc = {
        .InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        .InputWidth = (UINT) w,
        .InputHeight = (UINT) h,
        // The size scaled to is given with each picture and changes with the window; here it
        // only helps the driver choose. As in MPC Video Renderer.
        .OutputWidth = (UINT) w,
        .OutputHeight = (UINT) h,
        .Usage = D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    };
    UINT can = 0;
    *enumerator = NULL;
    *processor = NULL;
    if (FAILED(ID3D11VideoDevice_CreateVideoProcessorEnumerator(device, &desc, enumerator)))
        return false;
    const UINT both = D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT | D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT;
    if (FAILED(ID3D11VideoProcessorEnumerator_CheckVideoProcessorFormat(*enumerator, DXGI_FORMAT_NV12, &can)) ||
        (can & both) != both || FAILED(ID3D11VideoDevice_CreateVideoProcessor(device, *enumerator, 0, processor))) {
        ID3D11VideoProcessorEnumerator_Release(*enumerator);
        *enumerator = NULL;
        *processor = NULL;
        return false;
    }
    return true;
}

// Switch the upscaler on for a processor. NVIDIA's driver says first whether it has one;
// Intel's cannot be asked ("detection doesn't work", in VLC's words) and is taken at its word
// when it accepts.
static HRESULT driver_switch_on(int maker, ID3D11VideoContext *context, ID3D11VideoProcessor *processor)
{
    if (maker == BSV_DRIVER_NVIDIA) {
        UINT has = 0;
        HRESULT hr = ID3D11VideoContext_VideoProcessorGetStreamExtension(context, processor, 0,
                                                                         &BSV_NVIDIA_PPE_INTERFACE, sizeof(has), &has);
        if (FAILED(hr))
            return hr;
        if (!has)
            return E_NOTIMPL;
        return driver_ask_nvidia(context, processor, true);
    }
    if (maker == BSV_DRIVER_INTEL)
        return driver_ask_intel(context, processor, true);
    return E_NOTIMPL;
}

int bsv_driver_upscaler(void)
{
    ID3D11Device *device = NULL;
    ID3D11DeviceContext *context = NULL;
    ID3D11VideoDevice *video = NULL;
    ID3D11VideoContext *video_context = NULL;
    ID3D11VideoProcessorEnumerator *enumerator = NULL;
    ID3D11VideoProcessor *processor = NULL;
    int found = BSV_DRIVER_NONE;
    // The graphics card the renderer's own device is made on: the system's first.
    if (FAILED(D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, NULL, 0, D3D11_SDK_VERSION, &device, NULL,
                                 &context)))
        return found;
    int maker = driver_maker(device);
    if (maker && SUCCEEDED(ID3D11Device_QueryInterface(device, &IID_ID3D11VideoDevice, (void **) &video)) &&
        SUCCEEDED(ID3D11DeviceContext_QueryInterface(context, &IID_ID3D11VideoContext, (void **) &video_context)) &&
        driver_processor(video, 1280, 720, &enumerator, &processor) &&
        SUCCEEDED(driver_switch_on(maker, video_context, processor)))
        found = maker;
    if (processor)
        ID3D11VideoProcessor_Release(processor);
    if (enumerator)
        ID3D11VideoProcessorEnumerator_Release(enumerator);
    if (video_context)
        ID3D11VideoContext_Release(video_context);
    if (video)
        ID3D11VideoDevice_Release(video);
    ID3D11DeviceContext_Release(context);
    ID3D11Device_Release(device);
    return found;
}

static void driver_picture_free(bsv_gpu *g, struct driver_picture *p)
{
    pl_tex_destroy(g->gpu, &p->planes[0]);
    pl_tex_destroy(g->gpu, &p->planes[1]);
    if (p->view)
        ID3D11VideoProcessorOutputView_Release(p->view);
    if (p->tex)
        ID3D11Texture2D_Release(p->tex);
    memset(p, 0, sizeof(*p));
}

// Let go of everything made for pictures of one size. Pictures still in the queue keep their
// textures, and are freed when they leave it.
static void driver_drop_processor(bsv_gpu *g)
{
    struct driver_scaler *d = &g->driver;
    for (int i = 0; i < d->spares; i++)
        driver_picture_free(g, &d->spare[i]);
    d->spares = 0;
    if (d->input_view)
        ID3D11VideoProcessorInputView_Release(d->input_view);
    if (d->input)
        ID3D11Texture2D_Release(d->input);
    if (d->upload)
        ID3D11Texture2D_Release(d->upload);
    if (d->processor)
        ID3D11VideoProcessor_Release(d->processor);
    if (d->enumerator)
        ID3D11VideoProcessorEnumerator_Release(d->enumerator);
    d->input_view = NULL;
    d->input = d->upload = NULL;
    d->processor = NULL;
    d->enumerator = NULL;
    d->in_w = d->in_h = 0;
    d->generation++;
}

// Before the device goes, and after the queue has given back every picture.
static void driver_close(bsv_gpu *g)
{
    struct driver_scaler *d = &g->driver;
    driver_drop_processor(g);
    if (d->context)
        ID3D11VideoContext_Release(d->context);
    if (d->device)
        ID3D11VideoDevice_Release(d->device);
    d->context = NULL;
    d->device = NULL;
}

// The driver would not. Nothing is shown to the user: the picture is scaled as it was before
// there was any of this.
static bool driver_refuses(bsv_gpu *g, const char *what, HRESULT hr)
{
    struct driver_scaler *d = &g->driver;
    if (!d->refused && FAILED(hr))
        emitf(2, "the graphics driver's upscaler is not used (%s, 0x%08lx): the picture is scaled the usual way",
              what, (unsigned long) hr);
    else if (!d->refused)
        emitf(2, "the graphics driver's upscaler is not used (%s): the picture is scaled the usual way", what);
    d->refused = true;
    return false;
}

void bsv_gpu_set_driver_upscaler(bsv_gpu *g, int on)
{
    g->driver.wanted = on != 0;
    // Asked again, the driver is tried again.
    g->driver.refused = false;
    // Switched off, nothing kept for it is of use: the processor and the spare textures go
    // now, and the pictures still in the queue free theirs as they leave it.
    if (!on)
        driver_drop_processor(g);
}

// Whether a decoded picture is one the driver is given: see the list at the top.
static bool driver_takes(const AVFrame *f)
{
    if (f->format != AV_PIX_FMT_NV12 && f->format != AV_PIX_FMT_YUV420P && f->format != AV_PIX_FMT_YUVJ420P)
        return false;
    int longer = f->width > f->height ? f->width : f->height;
    int shorter = f->width > f->height ? f->height : f->width;
    if (shorter < 16 || longer > BSV_DRIVER_MAX_LONG || shorter > BSV_DRIVER_MAX_SHORT)
        return false;
    // NV12 has one colour sample for every two by two pixels: no odd sizes.
    if ((f->width | f->height) & 1)
        return false;
    if (f->crop_left || f->crop_right || f->crop_top || f->crop_bottom)
        return false;
    if (f->flags & AV_FRAME_FLAG_INTERLACED)
        return false;
    if (f->color_trc == AVCOL_TRC_SMPTE2084 || f->color_trc == AVCOL_TRC_ARIB_STD_B67)
        return false;
    if (f->chroma_location != AVCHROMA_LOC_UNSPECIFIED && f->chroma_location != AVCHROMA_LOC_LEFT)
        return false;
    static const enum AVFrameSideDataType renderers[] = {
        AV_FRAME_DATA_DOVI_METADATA,
        AV_FRAME_DATA_DOVI_RPU_BUFFER,
        AV_FRAME_DATA_FILM_GRAIN_PARAMS,
        AV_FRAME_DATA_ICC_PROFILE,
    };
    for (size_t i = 0; i < sizeof(renderers) / sizeof(renderers[0]); i++) {
        if (av_frame_get_side_data(f, renderers[i]))
            return false;
    }
    return true;
}

// The device's video side, and a processor with the upscaler on for pictures `w` by `h`.
static bool driver_ready(bsv_gpu *g, int w, int h)
{
    struct driver_scaler *d = &g->driver;
    HRESULT hr;
    if (!d->device) {
        d->maker = g->d3d->software ? BSV_DRIVER_NONE : driver_maker(g->d3d->device);
        if (!d->maker)
            return driver_refuses(g, "not an NVIDIA or Intel graphics card with a driver that has one", 0);
        ID3D11DeviceContext *context = NULL;
        ID3D11Device_GetImmediateContext(g->d3d->device, &context);
        hr = ID3D11DeviceContext_QueryInterface(context, &IID_ID3D11VideoContext, (void **) &d->context);
        ID3D11DeviceContext_Release(context);
        if (SUCCEEDED(hr))
            hr = ID3D11Device_QueryInterface(g->d3d->device, &IID_ID3D11VideoDevice, (void **) &d->device);
        if (FAILED(hr)) {
            if (d->context)
                ID3D11VideoContext_Release(d->context);
            d->context = NULL;
            d->device = NULL;
            return driver_refuses(g, "the device does not process video", hr);
        }
    }
    if (d->processor && d->in_w == w && d->in_h == h)
        return true;

    driver_drop_processor(g);
    if (!driver_processor(d->device, w, h, &d->enumerator, &d->processor))
        return driver_refuses(g, "no video processor for this picture", 0);
    ID3D11VideoContext_VideoProcessorSetStreamFrameFormat(d->context, d->processor, 0,
                                                          D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
    ID3D11VideoContext_VideoProcessorSetStreamOutputRate(d->context, d->processor, 0,
                                                         D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL, FALSE, NULL);
    // Whatever else the driver would do to a picture of its own accord, it is not to.
    ID3D11VideoContext_VideoProcessorSetStreamAutoProcessingMode(d->context, d->processor, 0, FALSE);
    hr = driver_switch_on(d->maker, d->context, d->processor);
    if (FAILED(hr))
        return driver_refuses(g, "the driver does not take the request", hr);

    // The processor does not read a texture the CPU may write (MPC Video Renderer), so the
    // picture is written into one and copied into another.
    D3D11_TEXTURE2D_DESC desc = {
        .Width = (UINT) w,
        .Height = (UINT) h,
        .MipLevels = 1,
        .ArraySize = 1,
        .Format = DXGI_FORMAT_NV12,
        .SampleDesc = { .Count = 1 },
        .Usage = D3D11_USAGE_DYNAMIC,
        .BindFlags = D3D11_BIND_SHADER_RESOURCE,
        .CPUAccessFlags = D3D11_CPU_ACCESS_WRITE,
    };
    hr = ID3D11Device_CreateTexture2D(g->d3d->device, &desc, NULL, &d->upload);
    if (SUCCEEDED(hr)) {
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = 0;
        hr = ID3D11Device_CreateTexture2D(g->d3d->device, &desc, NULL, &d->input);
    }
    if (SUCCEEDED(hr)) {
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC view = { .ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D };
        hr = ID3D11VideoDevice_CreateVideoProcessorInputView(d->device, (ID3D11Resource *) d->input, d->enumerator,
                                                             &view, &d->input_view);
    }
    if (FAILED(hr)) {
        driver_drop_processor(g);
        return driver_refuses(g, "no textures for the video processor", hr);
    }
    d->in_w = w;
    d->in_h = h;
    d->space = -1;
    return true;
}

// Tell the processor what the numbers in the picture mean, and to hand them back meaning the
// same: with both sides alike it has nothing to convert.
static void driver_colours(bsv_gpu *g, bool bt601, bool full)
{
    struct driver_scaler *d = &g->driver;
    DXGI_COLOR_SPACE_TYPE space =
        bt601 ? (full ? DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601 : DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601)
              : (full ? DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709 : DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
    if (d->space == (int) space)
        return;
    ID3D11VideoContext1 *context1 = NULL;
    if (SUCCEEDED(ID3D11VideoContext_QueryInterface(d->context, &IID_ID3D11VideoContext1, (void **) &context1))) {
        ID3D11VideoContext1_VideoProcessorSetStreamColorSpace1(context1, d->processor, 0, space);
        ID3D11VideoContext1_VideoProcessorSetOutputColorSpace1(context1, d->processor, space);
        ID3D11VideoContext1_Release(context1);
    } else {
        // Before Windows 10 there is less to say.
        D3D11_VIDEO_PROCESSOR_COLOR_SPACE old = {
            .YCbCr_Matrix = bt601 ? 0 : 1,
            .Nominal_Range = full ? D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255
                                  : D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235,
        };
        ID3D11VideoContext_VideoProcessorSetStreamColorSpace(d->context, d->processor, 0, &old);
        ID3D11VideoContext_VideoProcessorSetOutputColorSpace(d->context, d->processor, &old);
    }
    d->space = (int) space;
}

// Write the decoded picture where the processor reads it.
static HRESULT driver_upload(bsv_gpu *g, const AVFrame *f)
{
    struct driver_scaler *d = &g->driver;
    ID3D11DeviceContext *context = NULL;
    ID3D11Device_GetImmediateContext(g->d3d->device, &context);
    D3D11_MAPPED_SUBRESOURCE map;
    HRESULT hr = ID3D11DeviceContext_Map(context, (ID3D11Resource *) d->upload, 0, D3D11_MAP_WRITE_DISCARD, 0, &map);
    if (SUCCEEDED(hr)) {
        // Brightness first, then, below it, the two colours side by side at half the size.
        uint8_t *luma = map.pData;
        uint8_t *chroma = luma + (size_t) map.RowPitch * f->height;
        for (int y = 0; y < f->height; y++)
            memcpy(luma + (size_t) map.RowPitch * y, f->data[0] + (ptrdiff_t) f->linesize[0] * y, f->width);
        for (int y = 0; y < f->height / 2; y++) {
            uint8_t *to = chroma + (size_t) map.RowPitch * y;
            if (f->format == AV_PIX_FMT_NV12) {
                memcpy(to, f->data[1] + (ptrdiff_t) f->linesize[1] * y, f->width);
            } else {
                const uint8_t *u = f->data[1] + (ptrdiff_t) f->linesize[1] * y;
                const uint8_t *v = f->data[2] + (ptrdiff_t) f->linesize[2] * y;
                for (int x = 0; x < f->width / 2; x++) {
                    to[2 * x] = u[x];
                    to[2 * x + 1] = v[x];
                }
            }
        }
        ID3D11DeviceContext_Unmap(context, (ID3D11Resource *) d->upload, 0);
        ID3D11DeviceContext_CopyResource(context, (ID3D11Resource *) d->input, (ID3D11Resource *) d->upload);
    }
    ID3D11DeviceContext_Release(context);
    return hr;
}

// A texture `w` by `h` for the processor to write into: one used before, or a new one.
static bool driver_picture(bsv_gpu *g, int w, int h, struct driver_picture *out)
{
    struct driver_scaler *d = &g->driver;
    for (int i = 0; i < d->spares; i++) {
        if (d->spare[i].w == w && d->spare[i].h == h) {
            *out = d->spare[i];
            d->spare[i] = d->spare[--d->spares];
            return true;
        }
    }
    // None of that size: those kept are of a size the window no longer has.
    for (int i = 0; i < d->spares; i++)
        driver_picture_free(g, &d->spare[i]);
    d->spares = 0;

    struct driver_picture p = { .w = w, .h = h, .made_for = d->generation };
    D3D11_TEXTURE2D_DESC desc = {
        .Width = (UINT) w,
        .Height = (UINT) h,
        .MipLevels = 1,
        .ArraySize = 1,
        .Format = DXGI_FORMAT_NV12,
        .SampleDesc = { .Count = 1 },
        .Usage = D3D11_USAGE_DEFAULT,
        .BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
    };
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC view = { .ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D };
    HRESULT hr = ID3D11Device_CreateTexture2D(g->d3d->device, &desc, NULL, &p.tex);
    if (SUCCEEDED(hr))
        hr = ID3D11VideoDevice_CreateVideoProcessorOutputView(d->device, (ID3D11Resource *) p.tex, d->enumerator,
                                                              &view, &p.view);
    if (SUCCEEDED(hr)) {
        // The renderer reads the one texture as two: brightness, and colour at half the size.
        p.planes[0] = pl_d3d11_wrap(g->gpu, pl_d3d11_wrap_params(
            .tex = (ID3D11Resource *) p.tex,
            .fmt = DXGI_FORMAT_R8_UNORM,
            .w = w,
            .h = h,
        ));
        p.planes[1] = pl_d3d11_wrap(g->gpu, pl_d3d11_wrap_params(
            .tex = (ID3D11Resource *) p.tex,
            .fmt = DXGI_FORMAT_R8G8_UNORM,
            .w = w / 2,
            .h = h / 2,
        ));
    }
    if (FAILED(hr) || !p.planes[0] || !p.planes[1]) {
        driver_picture_free(g, &p);
        return false;
    }
    *out = p;
    return true;
}

// A picture has left the queue: its texture is kept for the next of that size.
static void driver_give_back(bsv_gpu *g, struct driver_picture *p)
{
    struct driver_scaler *d = &g->driver;
    for (int i = 0; i < d->lives; i++) {
        if (d->live[i] == p->planes[0]) {
            d->live[i] = d->live[--d->lives];
            break;
        }
    }
    // Its view belongs to the processor it was made for: with another it is no use.
    if (p->made_for == d->generation && d->processor && d->spares < BSV_DRIVER_SPARE)
        d->spare[d->spares++] = *p;
    else
        driver_picture_free(g, p);
    memset(p, 0, sizeof(*p));
}

// Whether the frame is a picture the driver enlarged.
static bool driver_made(const bsv_gpu *g, const struct pl_frame *frame)
{
    const struct driver_scaler *d = &g->driver;
    for (int i = 0; i < d->lives; i++) {
        if (d->live[i] == frame->planes[0].texture)
            return true;
    }
    return false;
}

// Have the driver enlarge a decoded picture to the size the window shows it at, and describe
// the result to the renderer. False when this picture is not one for the driver, or the
// driver would not: the caller then gives the renderer the decoded picture as before.
static bool driver_map(struct queued *q, struct pl_frame *out)
{
    bsv_gpu *g = q->gpu;
    struct driver_scaler *d = &g->driver;
    const AVFrame *f = q->frame;
    if (!d->wanted || d->refused || d->lives >= BSV_DRIVER_LIVE || g->window_w <= 0 || g->window_h <= 0)
        return false;
    if (!driver_takes(f))
        return false;

    // What the renderer would make of the decoded picture, and where it would put it.
    pl_frame_from_avframe(out, f);
    bool bt601 = out->repr.sys == PL_COLOR_SYSTEM_BT_601;
    // A picture that does not say which primaries it has is taken by the renderer for an SD or
    // an HD one by its size. It is about to be given a larger one: decide by the size decoded.
    if (!out->color.primaries)
        out->color.primaries = pl_color_primaries_guess(f->width, f->height);
    // The shape of the whole picture, pixels that are not square counted.
    double own_shape = (double) f->width * (out->pixel_aspect_ratio > 0 ? out->pixel_aspect_ratio : 1) / f->height;
    if ((!bt601 && out->repr.sys != PL_COLOR_SYSTEM_BT_709) || out->rotation != PL_ROTATION_0 ||
        pl_color_space_is_hdr(&out->color))
        return false;
    struct pl_rect2df src = out->crop;
    struct pl_rect2df dst = { 0, 0, (float) g->window_w, (float) g->window_h };
    if (picture_is_plain(g, out))
        pl_rect2df_aspect_copy_rot(&dst, &out->crop, 0.0, out->rotation);
    else
        place_picture(g, out, &src, &dst);
    float part_w = src.x1 - src.x0, part_h = src.y1 - src.y0;
    float shown_w = dst.x1 - dst.x0, shown_h = dst.y1 - dst.y0;
    if (part_w <= 0 || part_h <= 0 || shown_w <= 0 || shown_h <= 0)
        return false;
    // The whole picture at the scale its shown part has; even, as NV12 must be, and rounded
    // down so that it never comes out larger than the window.
    int w = (int) lround((double) f->width * shown_w / part_w) & ~1;
    int h = (int) lround((double) f->height * shown_h / part_h) & ~1;
    if (w < f->width || h < f->height || (w == f->width && h == f->height))
        return false;
    // Filling the window, or cut to a shape, the whole picture is larger than the window, and
    // by any amount: past what the device has textures for, or several windows' worth of
    // memory for each picture, this placing is not one for the driver. Not a refusal: the next
    // placing may be.
    int most = (int) g->gpu->limits.max_tex_2d_dim;
    if (w > most || h > most ||
        (int64_t) w * h > (int64_t) BSV_DRIVER_WINDOWS * g->window_w * g->window_h)
        return false;

    if (!driver_ready(g, f->width, f->height))
        return false;
    driver_colours(g, bt601, out->repr.levels == PL_COLOR_LEVELS_FULL);
    struct driver_picture p;
    if (!driver_picture(g, w, h, &p))
        return driver_refuses(g, "no texture to scale into", 0);
    HRESULT hr = driver_upload(g, f);
    if (SUCCEEDED(hr)) {
        RECT from = { 0, 0, f->width, f->height };
        RECT to = { 0, 0, w, h };
        ID3D11VideoContext_VideoProcessorSetStreamSourceRect(d->context, d->processor, 0, TRUE, &from);
        ID3D11VideoContext_VideoProcessorSetStreamDestRect(d->context, d->processor, 0, TRUE, &to);
        ID3D11VideoContext_VideoProcessorSetOutputTargetRect(d->context, d->processor, TRUE, &to);
        D3D11_VIDEO_PROCESSOR_STREAM stream = { .Enable = TRUE, .pInputSurface = d->input_view };
        hr = ID3D11VideoContext_VideoProcessorBlt(d->context, d->processor, p.view, 0, 1, &stream);
    }
    if (FAILED(hr)) {
        d->spare[d->spares++] = p; // room for it: one was just taken out, or all were freed
        return driver_refuses(g, "the video processor failed", hr);
    }

    // The same picture, larger: two planes as NV12 has them, nothing cut away. Its pixels
    // are square, the scaling made them so; unless another shape was asked for, and then the
    // picture has that shape now and its pixels say what its own is, for when the asking stops
    // while this picture is still on screen.
    out->num_planes = 2;
    out->planes[0] = (struct pl_plane) {
        .texture = p.planes[0],
        .components = 1,
        .component_mapping = { 0 },
    };
    out->planes[1] = (struct pl_plane) {
        .texture = p.planes[1],
        .components = 2,
        .component_mapping = { 1, 2 },
    };
    pl_frame_set_chroma_location(out, PL_CHROMA_LEFT);
    out->repr.bits = (struct pl_bit_encoding) { .sample_depth = 8, .color_depth = 8 };
    out->crop = (struct pl_rect2df) { 0, 0, (float) w, (float) h };
    out->pixel_aspect_ratio = g->shape > 0 ? (float) (own_shape * h / w) : 1;
    out->user_data = NULL;
    d->live[d->lives++] = p.planes[0];
    q->enlarged = p;
    q->was_enlarged = true;
    return true;
}

// A picture the driver enlarged is within a pixel of the size it is shown at, and the
// renderer would scale it by that hair. Make where it goes (`dst`) exactly the size of what
// is shown of it (`src`), both on whole pixels, so that the renderer copies it. `w` and `h`
// are the picture's size. False, and nothing changed, when the two are further apart: the
// window has changed size since the picture was enlarged, and the renderer does scale.
static bool one_to_one(struct pl_rect2df *src, struct pl_rect2df *dst, int w, int h)
{
    float sw = src->x1 - src->x0, sh = src->y1 - src->y0;
    float dw = dst->x1 - dst->x0, dh = dst->y1 - dst->y0;
    if (sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 || fabsf(sw - dw) > 1.5f || fabsf(sh - dh) > 1.5f)
        return false;
    float pw = fminf(roundf(sw), (float) w), ph = fminf(roundf(sh), (float) h);
    src->x0 = fminf(fmaxf(roundf(src->x0), 0), (float) w - pw);
    src->y0 = fminf(fmaxf(roundf(src->y0), 0), (float) h - ph);
    src->x1 = src->x0 + pw;
    src->y1 = src->y0 + ph;
    dst->x0 = roundf((dst->x0 + dst->x1 - pw) / 2);
    dst->y0 = roundf((dst->y0 + dst->y1 - ph) / 2);
    dst->x1 = dst->x0 + pw;
    dst->y1 = dst->y0 + ph;
    return true;
}
#endif

static bool map_frame(pl_gpu gpu, pl_tex *tex, const struct pl_source_frame *src, struct pl_frame *out)
{
    struct queued *q = src->frame_data;
#if defined(_WIN32)
    // Enlarged by the graphics driver first, when that is on and the picture is one for it.
    if (driver_map(q, out)) {
        av_frame_free(&q->frame);
        return true;
    }
#endif
    // Dolby Vision, HDR10+ and mastering metadata on the frame all become part of `out` here.
    bool ok = pl_map_avframe_ex(gpu, out, pl_avframe_params(
        .frame = q->frame,
        .tex = tex,
    ));
    av_frame_free(&q->frame); // the mapped frame holds its own reference
    if (!ok) {
        emit(1, "cannot upload a video frame to the GPU");
        free(q); // a frame that was never mapped is not unmapped either
    }
    return ok;
}

static void unmap_frame(pl_gpu gpu, struct pl_frame *frame, const struct pl_source_frame *src)
{
    struct queued *q = src->frame_data;
#if defined(_WIN32)
    if (q->was_enlarged) {
        driver_give_back(q->gpu, &q->enlarged);
        memset(frame, 0, sizeof(*frame));
        free(q);
        return;
    }
#endif
    pl_unmap_avframe(gpu, frame);
    free(q);
}

static void discard_frame(const struct pl_source_frame *src)
{
    struct queued *q = src->frame_data;
    av_frame_free(&q->frame);
    free(q);
}

struct pull_ctx {
    bsv_pull_fn pull;
    void *user;
    bsv_gpu *gpu;
    bool ignore_dovi;
};

static enum pl_queue_status pull_frame(struct pl_source_frame *out, const struct pl_queue_params *params)
{
    struct pull_ctx *ctx = params->priv;
    struct bsv_frame f = { 0 };
    switch (ctx->pull(ctx->user, &f)) {
    case BSV_PULL_FRAME:
        // Without its RPU the frame is what its base layer says: HDR10 with the stream's own
        // mastering metadata, HLG or SDR.
        if (ctx->ignore_dovi) {
            av_frame_remove_side_data(f.avframe, AV_FRAME_DATA_DOVI_METADATA);
            av_frame_remove_side_data(f.avframe, AV_FRAME_DATA_DOVI_RPU_BUFFER);
        }
        // The frame travels through the queue with a note of whose it is.
        struct queued *q = calloc(1, sizeof(*q));
        if (!q) {
            bsv_frame_free(f.avframe);
            return PL_QUEUE_ERR;
        }
        q->frame = f.avframe;
        q->gpu = ctx->gpu;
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
    // The light levels must not be left at zero: macOS reads zero as "no highlights" and gives no headroom.
    const struct pl_hdr_metadata *src = &ref->color.hdr;
    signal.hdr.max_cll = src->max_cll > 0 ? fminf(src->max_cll, target->max_nits) : target->max_nits;
    signal.hdr.max_fall = src->max_fall > 0 ? fminf(src->max_fall, signal.hdr.max_cll) : signal.hdr.max_cll;
    return signal;
}

int bsv_gpu_render(bsv_gpu *g, double pts, double vsync, const struct bsv_target *target,
                   bsv_pull_fn pull, void *user, struct bsv_render_stats *stats)
{
    memset(stats, 0, sizeof(*stats));
    const struct pl_render_params *params = &g->opts->params;

    struct pull_ctx ctx = { pull, user, g, g->ignore_dovi };
    struct pl_frame_mix mix = { 0 };
    enum pl_queue_status status = pl_queue_update(g->queue, &mix, pl_queue_params(
        .pts = pts,
        .radius = pl_frame_mix_radius(params),
        .vsync_duration = vsync,
        // The time asked for is the sound's, and is to be taken as given. Left at its default
        // the queue moves that time onto a frame's own whenever the two come within a
        // millisecond, and keeps every move it has made: at 23.976 frames on a 120 Hz display
        // they meet on every frame, so the picture ran at 24 and left the sound behind by a
        // millisecond a second.
        .drift_compensation = 0,
        .get_frame = pull_frame,
        .priv = &ctx,
    ));
    if (status == PL_QUEUE_ERR)
        return BSV_RENDER_ERROR;
    if (!mix.num_frames)
        return status == PL_QUEUE_EOF ? BSV_RENDER_EOF : BSV_RENDER_WAIT;

    const struct pl_frame *ref = pl_frame_mix_current(&mix);
    if (!ref)
        ref = mix.frames[0];
    describe_source(ref, stats);
    stats->fps = pl_queue_estimate_fps(g->queue);

    // The system switches the surface between SDR and HDR on the next frame after a new request.
    struct pl_color_space signal = choose_signal(target, ref);
    pl_swapchain_colorspace_hint(g->sw, &signal);

    struct pl_swapchain_frame surface;
    if (!pl_swapchain_start_frame(g->sw, &surface))
        return BSV_RENDER_WAIT;

    struct pl_frame out;
    pl_frame_from_swapchain(&out, &surface);
    if (pl_color_space_is_hdr(&out.color)) {
        // The range libplacebo maps into. For passthrough it equals the source's, so nothing moves.
        out.color.hdr = signal.hdr;
    }
    // The frames of the mix are copied when part of the picture is cut away: the queue's own
    // are not to be changed.
    struct pl_frame cut_frames[16];
    const struct pl_frame *cut_refs[16];
    struct pl_rect2df src = ref->crop;
    bool plain = picture_is_plain(g, ref);
    if (plain)
        pl_rect2df_aspect_copy_rot(&out.crop, &ref->crop, 0.0, ref->rotation);
    else
        place_picture(g, ref, &src, &out.crop);
#if defined(_WIN32)
    g->window_w = out.planes[0].texture->params.w;
    g->window_h = out.planes[0].texture->params.h;
    // A picture the graphics driver enlarged has the size it is shown at already.
    const struct pl_tex_params *enlarged = driver_made(g, ref) ? &ref->planes[0].texture->params : NULL;
    if (enlarged && one_to_one(&src, &out.crop, enlarged->w, enlarged->h))
        plain = !memcmp(&src, &ref->crop, sizeof(src));
#endif
    if (!plain && mix.num_frames <= 16) {
        // The same part of every frame; they are of one size, but for a moment after the
        // window's has changed, when the driver has enlarged some for the old and some for the new.
        for (int i = 0; i < mix.num_frames; i++) {
            cut_frames[i] = *mix.frames[i];
            cut_frames[i].crop = same_part(&src, &ref->crop, &mix.frames[i]->crop);
            cut_refs[i] = &cut_frames[i];
        }
        mix.frames = cut_refs;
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
        out.overlays = subtitles;
        out.num_overlays = shown;
        stats->subtitle_shown = 1;
    }

    stats->out_primaries = primaries_out(out.color.primaries);
    stats->out_transfer = transfer_out(out.color.transfer);
    stats->out_max_nits = out.color.hdr.max_luma;
    stats->out_min_nits = out.color.hdr.min_luma;
    stats->out_bits = out.repr.bits.color_depth;

    g->pass_ns = 0;
    g->frame_begun = false;
    g->frame_upscaled = false;
    bool ok = pl_render_image_mix(g->rr, &mix, &out, params);
    if (g->frame_begun)
        g->upscaled = g->frame_upscaled;
    stats->upscaled = g->upscaler && g->upscaled;
#if defined(_WIN32)
    if (enlarged) {
        stats->driver_scaled = g->driver.maker;
        stats->driver_width = enlarged->w;
        stats->driver_height = enlarged->h;
    }
#endif
    stats->new_picture = g->frame_begun;
    stats->gpu_ms = g->pass_ns / 1e6f;
    if (!pl_swapchain_submit_frame(g->sw))
        ok = false;
    pl_swapchain_swap_buffers(g->sw);

    if (!ok)
        return BSV_RENDER_ERROR;
    return status == PL_QUEUE_EOF ? BSV_RENDER_EOF : BSV_RENDER_OK;
}
#endif
