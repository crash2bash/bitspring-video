// Android: part of bsv.c, which includes this file in place of its libplacebo renderer.
//
// The picture goes from the device's own decoder (MediaCodec) straight into a window of the
// system's compositor, and nothing of ours touches it on the way. That is the one route on
// which a television enters its Dolby Vision mode: the decoder that does it belongs to the
// device, and takes the stream whole, metadata and all. FFmpeg still reads the file, so
// whatever container it reads can carry the video.
//
// Subtitles are drawn by the same code as everywhere else, into a second, see-through window
// that the application keeps above the first.
//
// One kind of picture does pass through our hands: SDR that is to be shown as HDR with its
// highlights raised (bsv_android_raise.inc).

#include <android/native_window.h>
#include <media/NdkMediaCodec.h>
#include <media/NdkMediaFormat.h>
#include <pthread.h>
#include <sys/system_properties.h>
#include <time.h>
#include <unistd.h>

#include <libavcodec/bsf.h>

// ---- What is known about the device ----------------------------------------------------------

static struct {
    pthread_mutex_t lock;
    ANativeWindow *window;    // where the decoder draws; held by a reference of its own
    int dolby_vision;         // decode Dolby Vision as such, when the file is and the device can
    int display_dolby_vision; // the display takes Dolby Vision
    int raise;                // SDR is to be shown as HDR, its highlights raised
} g_droid = { PTHREAD_MUTEX_INITIALIZER, NULL, 1, 0, 0 };

void bsv_android_set_display(int dolby_vision)
{
    pthread_mutex_lock(&g_droid.lock);
    g_droid.display_dolby_vision = dolby_vision != 0;
    pthread_mutex_unlock(&g_droid.lock);
}

void bsv_android_set_raise(int raise)
{
    pthread_mutex_lock(&g_droid.lock);
    g_droid.raise = raise != 0;
    pthread_mutex_unlock(&g_droid.lock);
}

static int64_t droid_now_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t) t.tv_sec * 1000000000 + t.tv_nsec;
}

#include "bsv_android_raise.inc"

// ---- Pictures --------------------------------------------------------------------------------
//
// A decoded picture never leaves the decoder: what is handed around is its number among the
// decoder's buffers, wrapped in an AVFrame so that the rest of the engine can pass it on, share
// it and free it like any other frame. Showing it tells the decoder when to put it on screen;
// freeing it unshown gives the buffer back.

// What a picture is, for the signal panel and for placing subtitles.
struct droid_look {
    int primaries, transfer;  // enum bsv_primaries / bsv_transfer
    float max_nits, min_nits; // mastering range
    float max_cll;
    int dolby_vision;         // decoded as Dolby Vision by the device
    int raised;               // SDR on its way to being drawn as HDR: the decoder draws into a reader
    int bits;
    double aspect;            // width over height, as shown
    double fps;
};

// The decoder as its pictures see it. It outlives the decoder object for as long as any
// picture is still held somewhere, with `codec` empty from the moment the decoder is closed.
struct droid_codec {
    pthread_mutex_t lock;
    AMediaCodec *codec;
    int serial; // goes up at each flush: buffers from before it are not ours to give back
    int refs;
    // For SDR raised to HDR: where the decoder draws in place of the window, and from where
    // each picture is taken to be drawn by us. Set when the decoder is opened, or never.
    AImageReader *reader;
    int direct; // raising could not be set up on this device: the decoder draws into the window after all
};

struct droid_picture {
    struct droid_codec *owner;
    size_t index;
    int serial;
    int released;
    struct droid_look look;
};

// Marks an AVFrame as one of these.
static const char droid_tag = 0;

static void droid_codec_unref(struct droid_codec *c)
{
    pthread_mutex_lock(&c->lock);
    int left = --c->refs;
    pthread_mutex_unlock(&c->lock);
    if (!left) {
        if (c->reader)
            AImageReader_delete(c->reader);
        pthread_mutex_destroy(&c->lock);
        free(c);
    }
}

// Where a decoder that shares `c` draws: the reader, for SDR that is raised, or the window.
// Held by a reference the caller gives back; NULL when there is no window yet.
static ANativeWindow *droid_window_for(const struct droid_codec *c)
{
    ANativeWindow *window = NULL;
    if (c->reader && !c->direct) {
        if (AImageReader_getWindow(c->reader, &window) != AMEDIA_OK)
            window = NULL;
    } else {
        pthread_mutex_lock(&g_droid.lock);
        window = g_droid.window;
        pthread_mutex_unlock(&g_droid.lock);
    }
    if (window)
        ANativeWindow_acquire(window);
    return window;
}

// Put the picture on screen at `at_ns` on the system's monotonic clock, or, with a negative
// time, give its buffer back unshown. Once only: later calls do nothing.
static void droid_show(struct droid_picture *p, int64_t at_ns)
{
    struct droid_codec *c = p->owner;
    pthread_mutex_lock(&c->lock);
    if (!p->released && c->codec && p->serial == c->serial) {
        if (at_ns >= 0)
            AMediaCodec_releaseOutputBufferAtTime(c->codec, p->index, at_ns);
        else
            AMediaCodec_releaseOutputBuffer(c->codec, p->index, false);
    }
    p->released = 1;
    pthread_mutex_unlock(&c->lock);
}

static void droid_picture_free(void *opaque, uint8_t *data)
{
    struct droid_picture *p = (struct droid_picture *) data;
    droid_show(p, -1);
    droid_codec_unref(p->owner);
    free(p);
}

static struct droid_picture *droid_picture_of(const AVFrame *frame)
{
    return frame && frame->opaque == &droid_tag ? (struct droid_picture *) frame->data[3] : NULL;
}

// ---- The decoder -----------------------------------------------------------------------------

#define DROID_PENDING 256
#define DROID_TIMES 64
// Packets kept until the decoder gives its first picture, and how long it is given to do so.
#define DROID_KEPT 96
#define DROID_SILENT_PACKETS 24
#define DROID_SILENT_NS 3000000000LL

struct droid_video {
    struct droid_codec *shared;
    AVBSFContext *bsf; // H.264 and HEVC as the decoder wants them: with start codes
    AVPacket *filtered;
    // Packets the decoder had no room for yet, oldest first.
    AVPacket *pending[DROID_PENDING];
    int pending_len;
    int end_wanted, end_sent, ended;
    // The decoder returns a picture's time but not how long it lasts.
    struct {
        int64_t us;
        double duration;
    } times[DROID_TIMES];
    int times_at;
    int64_t next_us;
    struct droid_look look;
    // A decoder that takes packets and gives no picture is replaced by the system's software
    // one, which starts from the same packets: what the first decoder was given is kept until
    // a picture has come out of it.
    AVPacket *kept[DROID_KEPT];
    int kept_len;
    int64_t first_in_ns; // when the first packet went in
    int64_t refused_ns;  // since when it has had no room for the packet that waits; 0: it has
    int gave;            // a picture has come out
    int replaced;        // the replacement is in place: there is no other after it
    const uint8_t *parameters; // what the decoder was started with, to start another
    int parameters_len;
    char name[96];
};

static int droid_primaries(int p)
{
    switch (p) {
    case AVCOL_PRI_BT2020: return BSV_PRIM_BT2020;
    case AVCOL_PRI_SMPTE431:
    case AVCOL_PRI_SMPTE432: return BSV_PRIM_DISPLAY_P3;
    default: return BSV_PRIM_BT709;
    }
}

static int droid_transfer(int t)
{
    switch (t) {
    case AVCOL_TRC_SMPTE2084: return BSV_TRC_PQ;
    case AVCOL_TRC_ARIB_STD_B67: return BSV_TRC_HLG;
    case AVCOL_TRC_IEC61966_2_1: return BSV_TRC_SRGB;
    default: return BSV_TRC_SDR_OTHER;
    }
}

static const char *droid_mime(enum AVCodecID id)
{
    switch (id) {
    case AV_CODEC_ID_H264: return "video/avc";
    case AV_CODEC_ID_HEVC: return "video/hevc";
    case AV_CODEC_ID_AV1: return "video/av01";
    case AV_CODEC_ID_VP9: return "video/x-vnd.on2.vp9";
    case AV_CODEC_ID_VP8: return "video/x-vnd.on2.vp8";
    case AV_CODEC_ID_MPEG2VIDEO: return "video/mpeg2";
    case AV_CODEC_ID_MPEG4: return "video/mp4v-es";
    case AV_CODEC_ID_VC1: return "video/wvc1";
    case AV_CODEC_ID_H263: return "video/3gpp";
    default: return NULL;
    }
}

// Android's numbers for a Dolby Vision profile (MediaCodecInfo.CodecProfileLevel), 0 when it
// has none for this one.
static int droid_dolby_profile(int profile)
{
    switch (profile) {
    case 4: return 0x10;   // dvhe.dtr
    case 5: return 0x20;   // dvhe.stn
    case 7: return 0x80;   // dvhe.dtb
    case 8: return 0x100;  // dvhe.st
    case 9: return 0x200;  // dvav.se
    case 10: return 0x400; // dav1
    default: return 0;
    }
}

// The next unit of a stream with start codes at or after `at`: where its contents begin, and
// in `*end` where they stop. NULL when there is none.
static const uint8_t *droid_next_unit(const uint8_t *at, const uint8_t *limit, const uint8_t **end)
{
    const uint8_t *p = at;
    for (; p + 3 <= limit; p++) {
        if (p[0] == 0 && p[1] == 0 && p[2] == 1)
            break;
    }
    if (p + 3 > limit)
        return NULL;
    const uint8_t *start = p + 3, *q = start;
    for (; q + 3 <= limit; q++) {
        if (q[0] == 0 && q[1] == 0 && (q[2] == 1 || (q[2] == 0 && q + 4 <= limit && q[3] == 1)))
            break;
    }
    *end = q + 3 <= limit ? q : limit;
    return start;
}

// What the decoder is to know before the first packet: the parameter sets. H.264's go in two
// parts (sequence, then picture), everything else in one.
static void droid_put_parameters(AMediaFormat *format, enum AVCodecID id, const uint8_t *data, int size)
{
    if (!data || size <= 0)
        return;
    if (id == AV_CODEC_ID_AV1) {
        // The container's record is four bytes of header, then the units themselves.
        if (size > 4 && (data[0] & 0x80))
            AMediaFormat_setBuffer(format, "csd-0", data + 4, size - 4);
        return;
    }
    if (id != AV_CODEC_ID_H264) {
        AMediaFormat_setBuffer(format, "csd-0", data, size);
        return;
    }
    // Each unit is written with a start code of four bytes where the stream may have had
    // three, so the copies can come out longer than what they are made from: by a byte a
    // unit, and a unit with its start code is four bytes at least. The data is the file's
    // own, so nothing is taken on trust: what would not fit is left out.
    size_t room = (size_t) size + (size_t) size / 4 + 8;
    uint8_t *sequence = av_malloc(room), *picture = av_malloc(room);
    size_t sequence_len = 0, picture_len = 0;
    if (sequence && picture) {
        const uint8_t *limit = data + size, *end;
        for (const uint8_t *unit = droid_next_unit(data, limit, &end); unit; unit = droid_next_unit(end, limit, &end)) {
            if (end <= unit)
                continue;
            size_t length = (size_t) (end - unit);
            int kind = unit[0] & 0x1F;
            uint8_t *into = kind == 7 ? sequence : kind == 8 ? picture : NULL;
            size_t *filled = kind == 7 ? &sequence_len : &picture_len;
            if (!into || length + 4 > room - *filled)
                continue;
            memcpy(into + *filled, "\0\0\0\1", 4);
            memcpy(into + *filled + 4, unit, length);
            *filled += 4 + length;
        }
        if (sequence_len)
            AMediaFormat_setBuffer(format, "csd-0", sequence, sequence_len);
        if (picture_len)
            AMediaFormat_setBuffer(format, "csd-1", picture, picture_len);
    }
    av_free(sequence);
    av_free(picture);
}

// The colour the stream is tagged with and its HDR10 mastering data, for decoders that take
// them from the container rather than from inside the stream.
static void droid_put_colour(AMediaFormat *format, const AVCodecParameters *par)
{
    int standard = par->color_primaries == AVCOL_PRI_BT2020 ? 6 : par->color_primaries == AVCOL_PRI_BT709 ? 1 : 0;
    int transfer = par->color_trc == AVCOL_TRC_SMPTE2084      ? 6
                   : par->color_trc == AVCOL_TRC_ARIB_STD_B67 ? 7
                   : par->color_trc == AVCOL_TRC_BT709        ? 3
                                                              : 0;
    int range = par->color_range == AVCOL_RANGE_JPEG ? 1 : par->color_range == AVCOL_RANGE_MPEG ? 2 : 0;
    if (standard)
        AMediaFormat_setInt32(format, "color-standard", standard);
    if (transfer)
        AMediaFormat_setInt32(format, "color-transfer", transfer);
    if (range)
        AMediaFormat_setInt32(format, "color-range", range);

    const AVPacketSideData *sd = av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data,
                                                         AV_PKT_DATA_MASTERING_DISPLAY_METADATA);
    if (!sd)
        return;
    const AVMasteringDisplayMetadata *m = (const AVMasteringDisplayMetadata *) sd->data;
    if (!m->has_primaries || !m->has_luminance)
        return;
    const AVPacketSideData *light = av_packet_side_data_get(par->coded_side_data, par->nb_coded_side_data,
                                                            AV_PKT_DATA_CONTENT_LIGHT_LEVEL);
    const AVContentLightMetadata *c = light ? (const AVContentLightMetadata *) light->data : NULL;
    // CTA-861.3's static metadata, type 1: sixteen-bit numbers, low byte first.
    uint16_t values[12] = {
        (uint16_t) lrint(av_q2d(m->display_primaries[0][0]) * 50000),
        (uint16_t) lrint(av_q2d(m->display_primaries[0][1]) * 50000),
        (uint16_t) lrint(av_q2d(m->display_primaries[1][0]) * 50000),
        (uint16_t) lrint(av_q2d(m->display_primaries[1][1]) * 50000),
        (uint16_t) lrint(av_q2d(m->display_primaries[2][0]) * 50000),
        (uint16_t) lrint(av_q2d(m->display_primaries[2][1]) * 50000),
        (uint16_t) lrint(av_q2d(m->white_point[0]) * 50000),
        (uint16_t) lrint(av_q2d(m->white_point[1]) * 50000),
        (uint16_t) FFMIN(lrint(av_q2d(m->max_luminance)), 65535),
        (uint16_t) FFMIN(lrint(av_q2d(m->min_luminance) * 10000), 65535),
        (uint16_t) (c ? FFMIN(c->MaxCLL, 65535) : 0),
        (uint16_t) (c ? FFMIN(c->MaxFALL, 65535) : 0),
    };
    uint8_t packed[25] = { 0 };
    for (int i = 0; i < 12; i++) {
        packed[1 + i * 2] = values[i] & 0xFF;
        packed[2 + i * 2] = values[i] >> 8;
    }
    AMediaFormat_setBuffer(format, "hdr-static-info", packed, sizeof(packed));
}

// Make and start a decoder of the device's for `mime`, drawing into `window`. NULL when the
// device has none, or none that takes this video.
static AMediaCodec *droid_start(const bsv_video *v, const char *mime, const char *name, const uint8_t *parameters,
                                int parameters_len, int dolby_profile, ANativeWindow *window)
{
    // For finding out what a device's decoders do: `adb shell setprop debug.bsv.decoder <name>`
    // has that decoder used for every video, whatever the system would pick.
    char named[PROP_VALUE_MAX] = "";
    if (!name) {
        __system_property_get("debug.bsv.decoder", named);
        name = named[0] ? named : NULL;
    }
    AMediaCodec *codec = name ? AMediaCodec_createCodecByName(name) : AMediaCodec_createDecoderByType(mime);
    if (!codec)
        return NULL;
    AMediaFormat *format = AMediaFormat_new();
    AMediaFormat_setString(format, "mime", mime);
    AMediaFormat_setInt32(format, "width", v->par->width);
    AMediaFormat_setInt32(format, "height", v->par->height);
    // Room for the largest packet: a 4K picture at a Blu-ray's bitrate runs to megabytes.
    // Between two and sixty-four megabytes, whatever size the file claims for its picture.
    int64_t room = (int64_t) v->par->width * v->par->height * 3 / 4;
    AMediaFormat_setInt32(format, "max-input-size", (int32_t) av_clip64(room, 2 << 20, 64 << 20));
    // A picture filmed lying on its side is stood up by the device as it shows it.
    int turn = turn_of(v->par);
    if (turn)
        AMediaFormat_setInt32(format, "rotation-degrees", turn);
    droid_put_parameters(format, v->par->codec_id, parameters, parameters_len);
    droid_put_colour(format, v->par);
    if (dolby_profile) {
        AMediaFormat_setInt32(format, "profile", dolby_profile);
        if (v->info.dv_level >= 1 && v->info.dv_level <= 13)
            AMediaFormat_setInt32(format, "level", 1 << (v->info.dv_level - 1));
    }
    media_status_t status = AMediaCodec_configure(codec, format, window, NULL, 0);
    AMediaFormat_delete(format);
    if (status == AMEDIA_OK)
        status = AMediaCodec_start(codec);
    if (status != AMEDIA_OK) {
        emitf(3, "the device's decoder for %s does not take this video (%d)", mime, (int) status);
        AMediaCodec_delete(codec);
        return NULL;
    }
    return codec;
}

// The system's own software decoders carry these names; anything else is the chip's.
static int droid_is_software(const char *name)
{
    return !strncmp(name, "c2.android.", 11) || !strncmp(name, "OMX.google.", 11);
}

// The system's software decoder for a kind of video, by name; NULL when it has none.
static const char *droid_software_decoder(enum AVCodecID id)
{
    switch (id) {
    case AV_CODEC_ID_H264: return "c2.android.avc.decoder";
    case AV_CODEC_ID_HEVC: return "c2.android.hevc.decoder";
    case AV_CODEC_ID_AV1: return "c2.android.av1.decoder";
    case AV_CODEC_ID_VP9: return "c2.android.vp9.decoder";
    case AV_CODEC_ID_VP8: return "c2.android.vp8.decoder";
    case AV_CODEC_ID_MPEG4: return "c2.android.mpeg4.decoder";
    case AV_CODEC_ID_H263: return "c2.android.h263.decoder";
    default: return NULL;
    }
}

// How many of its pictures a reader lets be held at once: the one on screen, which is kept
// to be drawn again, two that taking the latest needs for a moment, and one to spare. Each
// more is another picture the decoder has to have memory for, and buys nothing: at 4K and 60
// pictures a second on a Shield, four, five and six were as even as one another.
#define DROID_READER_HOLDS 4

static struct droid_video *droid_video_open(bsv_video *v, const bsv_source *s)
{
    const char *mime = droid_mime(v->par->codec_id);
    if (!mime)
        return NULL;

    // The screen's window, kept aside while the decoder is tried with a reader's.
    ANativeWindow *screen = NULL;
    pthread_mutex_lock(&g_droid.lock);
    ANativeWindow *window = g_droid.window;
    if (window)
        ANativeWindow_acquire(window);
    int dolby = g_droid.dolby_vision && g_droid.display_dolby_vision;
    int raise = g_droid.raise;
    pthread_mutex_unlock(&g_droid.lock);
    if (!window)
        return NULL;

    struct droid_video *d = av_mallocz(sizeof(*d));
    struct droid_codec *shared = calloc(1, sizeof(*shared));
    if (!d || !shared)
        goto fail;
    pthread_mutex_init(&shared->lock, NULL);
    shared->refs = 1;
    d->shared = shared;

    // SDR that is to be raised is drawn by us, so its decoder draws into a reader. Anything
    // already HDR, and anything Dolby Vision, goes to the window as ever. So does what is in
    // wider colours than BT.709's: the drawing here takes those for granted, SDR seldom has
    // others, and a file that says BT.2020 and no more may well be HDR that has lost its label.
    int sdr = droid_transfer(v->par->color_trc) != BSV_TRC_PQ && droid_transfer(v->par->color_trc) != BSV_TRC_HLG &&
              droid_primaries(v->par->color_primaries) == BSV_PRIM_BT709 && !v->info.dv_profile;
    // Nor is a picture filmed on its side raised: the device stands it up only on its way to
    // the window, and the drawing here would show it lying.
    if (raise && sdr && !turn_of(v->par) && droid_can_raise() &&
        AImageReader_newWithUsage(FFMAX(v->par->width, 16), FFMAX(v->par->height, 16), AIMAGE_FORMAT_PRIVATE,
                                  AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE, DROID_READER_HOLDS, &shared->reader) == AMEDIA_OK) {
        ANativeWindow *into = droid_window_for(shared);
        if (into) {
            screen = window;
            window = into;
        } else {
            AImageReader_delete(shared->reader);
            shared->reader = NULL;
        }
    }

    // H.264 and HEVC lie in MP4 and Matroska with a length before each unit; the decoder wants
    // start codes, and the parameter sets in the same form. A stream that has them already
    // (transport streams) passes through unchanged.
    const uint8_t *parameters = v->par->extradata;
    int parameters_len = v->par->extradata_size;
    const char *filter = v->par->codec_id == AV_CODEC_ID_H264   ? "h264_mp4toannexb"
                         : v->par->codec_id == AV_CODEC_ID_HEVC ? "hevc_mp4toannexb"
                                                                : NULL;
    if (filter) {
        const AVBitStreamFilter *f = av_bsf_get_by_name(filter);
        if (!f || av_bsf_alloc(f, &d->bsf) < 0)
            goto fail;
        if (avcodec_parameters_copy(d->bsf->par_in, v->par) < 0)
            goto fail;
        d->bsf->time_base_in = v->stream_time_base;
        if (av_bsf_init(d->bsf) < 0)
            goto fail;
        parameters = d->bsf->par_out->extradata;
        parameters_len = d->bsf->par_out->extradata_size;
    }
    if (!(d->filtered = av_packet_alloc()))
        goto fail;

    // Dolby Vision as Dolby Vision, where the file is, the device has the decoder and the
    // display takes it. Otherwise the layer underneath, which for most files is HDR10.
    int dolby_profile = v->info.dv_profile ? droid_dolby_profile(v->info.dv_profile) : 0;
    if (dolby_profile && dolby) {
        shared->codec = droid_start(v, "video/dolby-vision", NULL, parameters, parameters_len, dolby_profile, window);
        d->look.dolby_vision = shared->codec != NULL;
    }
    if (!shared->codec) {
        if (v->info.dv_profile == 5)
            emit(2, "this Dolby Vision file has no plain layer underneath (profile 5): without the device's "
                    "Dolby Vision decoder its colours will be wrong");
        shared->codec = droid_start(v, mime, NULL, parameters, parameters_len, 0, window);
        if (!shared->codec && screen) {
            // The decoder will not draw into a reader: straight to the screen then, as SDR,
            // which is better than no picture.
            emit(2, "the decoder does not draw into a texture: SDR is shown as it is");
            ANativeWindow_release(window);
            window = screen;
            screen = NULL;
            AImageReader_delete(shared->reader);
            shared->reader = NULL;
            shared->codec = droid_start(v, mime, NULL, parameters, parameters_len, 0, window);
        }
    }
    if (screen)
        ANativeWindow_release(screen);
    screen = NULL;
    ANativeWindow_release(window);
    window = NULL;
    if (!shared->codec)
        goto fail;

    d->parameters = parameters;
    d->parameters_len = parameters_len;
    char *name = NULL;
    AMediaCodec_getName(shared->codec, &name);
    snprintf(d->name, sizeof(d->name), "%s", name ? name : "the device's decoder");
    if (name)
        AMediaCodec_releaseName(shared->codec, name);
    v->info.hardware = !droid_is_software(d->name);
    if (d->look.dolby_vision)
        emitf(3, "decoder: %s, as Dolby Vision profile %d", d->name, v->info.dv_profile);
    else
        emitf(3, "decoder: %s (%s)%s", d->name, mime, shared->reader ? ", into a texture: SDR is drawn as HDR" : "");
    d->look.raised = shared->reader != NULL;

    const struct bsv_media_info *info = &v->info;
    d->look.primaries = droid_primaries(info->primaries);
    d->look.transfer = droid_transfer(info->transfer);
    if (info->dv_profile == 5) {
        d->look.primaries = BSV_PRIM_BT2020;
        d->look.transfer = BSV_TRC_PQ;
    }
    d->look.max_nits = info->mastering_max;
    d->look.min_nits = info->mastering_min;
    d->look.max_cll = info->max_cll;
    d->look.bits = info->bit_depth;
    d->look.aspect = info->height > 0 ? info->width * (info->pixel_aspect > 0 ? info->pixel_aspect : 1) / info->height : 0;
    if (info->rotation % 180 && d->look.aspect > 0)
        d->look.aspect = 1 / d->look.aspect;
    d->look.fps = info->fps;
    return d;

fail:
    if (screen)
        ANativeWindow_release(screen);
    if (window)
        ANativeWindow_release(window);
    if (d) {
        av_bsf_free(&d->bsf);
        av_packet_free(&d->filtered);
        av_free(d);
    }
    if (shared) {
        if (shared->codec)
            AMediaCodec_delete(shared->codec);
        if (shared->reader)
            AImageReader_delete(shared->reader);
        pthread_mutex_destroy(&shared->lock);
        free(shared);
    }
    return NULL;
}

static void droid_drop_pending(struct droid_video *d)
{
    for (int i = 0; i < d->pending_len; i++)
        av_packet_free(&d->pending[i]);
    d->pending_len = 0;
    d->refused_ns = 0;
}

static void droid_drop_kept(struct droid_video *d)
{
    for (int i = 0; i < d->kept_len; i++)
        av_packet_free(&d->kept[i]);
    d->kept_len = 0;
    d->first_in_ns = 0;
}

static void droid_video_close(struct droid_video *d)
{
    if (!d)
        return;
    droid_drop_kept(d);
    // The window is free for the next decoder only once this one is gone, so it goes now;
    // pictures still held somewhere find `codec` empty and have nothing left to give back.
    struct droid_codec *c = d->shared;
    pthread_mutex_lock(&c->lock);
    AMediaCodec *codec = c->codec;
    c->codec = NULL;
    pthread_mutex_unlock(&c->lock);
    if (codec) {
        AMediaCodec_stop(codec);
        AMediaCodec_delete(codec);
    }
    droid_codec_unref(c);
    droid_drop_pending(d);
    av_bsf_free(&d->bsf);
    av_packet_free(&d->filtered);
    av_free(d);
}

static int droid_video_waiting(const struct droid_video *d)
{
    return d->pending_len + (d->end_wanted && !d->ended ? 1 : 0);
}

// Give the decoder as many of the waiting packets as it has room for.
static void droid_feed(bsv_video *v)
{
    struct droid_video *d = v->droid;
    AMediaCodec *codec = d->shared->codec;
    if (!codec)
        return;
    while (d->pending_len) {
        ssize_t at = AMediaCodec_dequeueInputBuffer(codec, 0);
        if (at < 0) {
            if (!d->refused_ns)
                d->refused_ns = droid_now_ns();
            return;
        }
        d->refused_ns = 0;
        size_t room = 0;
        uint8_t *buffer = AMediaCodec_getInputBuffer(codec, (size_t) at, &room);
        AVPacket *pkt = d->pending[0];
        size_t size = (size_t) pkt->size;
        if (!buffer || size > room) {
            emitf(2, "a packet of %zu bytes is larger than the decoder takes (%zu): passed over", size, room);
            size = 0;
        } else {
            memcpy(buffer, pkt->data, size);
        }
        int64_t stamp = pkt->pts != AV_NOPTS_VALUE ? pkt->pts : pkt->dts;
        int64_t us = stamp != AV_NOPTS_VALUE ? llround((stamp * v->time_base - v->origin) * 1e6) : d->next_us;
        double duration = pkt->duration > 0 ? pkt->duration * v->time_base : v->info.fps > 0 ? 1.0 / v->info.fps : 0.04;
        d->next_us = us + llround(duration * 1e6);
        d->times[d->times_at].us = us;
        d->times[d->times_at].duration = duration;
        d->times_at = (d->times_at + 1) % DROID_TIMES;
        AMediaCodec_queueInputBuffer(codec, (size_t) at, 0, size, (uint64_t) us, 0);
        // Until a picture comes out, what went in is kept: see droid_replace.
        if (!d->gave) {
            if (!d->first_in_ns)
                d->first_in_ns = droid_now_ns();
            if (d->kept_len < DROID_KEPT) {
                d->kept[d->kept_len++] = pkt;
                pkt = NULL;
            }
        }
        av_packet_free(&pkt);
        d->pending_len--;
        memmove(d->pending, d->pending + 1, d->pending_len * sizeof(d->pending[0]));
    }
    if (d->end_wanted && !d->end_sent) {
        ssize_t at = AMediaCodec_dequeueInputBuffer(codec, 0);
        if (at >= 0) {
            AMediaCodec_queueInputBuffer(codec, (size_t) at, 0, 0, 0, AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM);
            d->end_sent = 1;
        }
    }
}

// Whether the decoder has been given enough, for long enough, and has shown nothing for it.
static int droid_silent(const struct droid_video *d)
{
    if (d->gave || d->replaced || d->kept_len <= 0 || !d->first_in_ns)
        return 0;
    int64_t now = droid_now_ns();
    if (now - d->first_in_ns <= DROID_SILENT_NS)
        return 0;
    // Counting what it has not even taken in: a decoder that is stuck stops taking packets.
    if (d->kept_len + d->pending_len >= DROID_SILENT_PACKETS)
        return 1;
    // One that stops taking them early never gets that far: the caller sends no more while
    // some wait (bsv_video_waiting). Full for as long, with nothing to show for it, is as stuck.
    return d->pending_len > 0 && d->refused_ns && now - d->refused_ns > DROID_SILENT_NS;
}

// The decoder took its packets and gave no picture. Some do that with a stream they claim to
// read, and a black screen with the sound running is no answer: the system's software decoder
// is put in its place and given the same packets from the first. Returns 1 when it is in place.
static int droid_replace(bsv_video *v)
{
    struct droid_video *d = v->droid;
    struct droid_codec *c = d->shared;
    d->replaced = 1;
    const char *software = droid_software_decoder(v->par->codec_id);
    const char *mime = droid_mime(v->par->codec_id);
    ANativeWindow *window = droid_window_for(c);
    if (!software || !mime || !window || droid_is_software(d->name)) {
        emitf(1, "%s took %d packets and gave no picture", d->name, d->kept_len + d->pending_len);
        if (window)
            ANativeWindow_release(window);
        return 0;
    }
    // The window is free for another decoder only once this one is gone.
    pthread_mutex_lock(&c->lock);
    AMediaCodec *old = c->codec;
    c->codec = NULL;
    c->serial++;
    pthread_mutex_unlock(&c->lock);
    AMediaCodec_stop(old);
    AMediaCodec_delete(old);
    AMediaCodec *codec = droid_start(v, mime, software, d->parameters, d->parameters_len, 0, window);
    ANativeWindow_release(window);
    if (!codec) {
        emitf(1, "%s took %d packets and gave no picture, and %s could not be started in its place", d->name,
              d->kept_len + d->pending_len, software);
        return 0;
    }
    emitf(2, "%s took %d packets and gave no picture: %s decodes instead, in software", d->name,
          d->kept_len + d->pending_len, software);
    pthread_mutex_lock(&c->lock);
    c->codec = codec;
    pthread_mutex_unlock(&c->lock);
    snprintf(d->name, sizeof(d->name), "%s", software);
    v->info.hardware = 0;
    d->look.dolby_vision = 0;
    // The same packets again, ahead of those that were still waiting.
    int kept = FFMIN(d->kept_len, DROID_PENDING - d->pending_len);
    memmove(d->pending + kept, d->pending, d->pending_len * sizeof(d->pending[0]));
    memcpy(d->pending, d->kept, kept * sizeof(d->pending[0]));
    for (int i = kept; i < d->kept_len; i++)
        av_packet_free(&d->kept[i]);
    d->pending_len += kept;
    d->kept_len = 0;
    d->first_in_ns = 0;
    d->refused_ns = 0;
    d->end_sent = 0;
    return 1;
}

static void droid_keep(bsv_video *v, AVPacket *pkt)
{
    struct droid_video *d = v->droid;
    // The caller holds off while packets wait (bsv_video_waiting), so this is never reached
    // in practice; if it is, the decoder is given a moment and then the oldest is let go.
    for (int tries = 0; d->pending_len == DROID_PENDING && tries < 200; tries++) {
        droid_feed(v);
        if (d->pending_len == DROID_PENDING)
            usleep(5000);
    }
    if (d->pending_len == DROID_PENDING) {
        av_packet_free(&d->pending[0]);
        d->pending_len--;
        memmove(d->pending, d->pending + 1, d->pending_len * sizeof(d->pending[0]));
    }
    d->pending[d->pending_len++] = pkt;
}

static int droid_video_send(bsv_video *v, AVPacket *pkt)
{
    struct droid_video *d = v->droid;
    if (!pkt) {
        d->end_wanted = 1;
        droid_feed(v);
        return 0;
    }
    if (!d->bsf) {
        droid_keep(v, pkt);
    } else {
        int ret = av_bsf_send_packet(d->bsf, pkt);
        av_packet_free(&pkt);
        // A damaged packet is passed over; the decoder recovers at the next keyframe.
        if (ret < 0)
            return 0;
        while (av_bsf_receive_packet(d->bsf, d->filtered) >= 0) {
            AVPacket *out = av_packet_alloc();
            if (!out) {
                av_packet_unref(d->filtered);
                return AVERROR(ENOMEM);
            }
            av_packet_move_ref(out, d->filtered);
            droid_keep(v, out);
        }
    }
    droid_feed(v);
    return 0;
}

static double droid_duration_of(const struct droid_video *d, int64_t us, double otherwise)
{
    for (int i = 0; i < DROID_TIMES; i++) {
        if (d->times[i].us == us && d->times[i].duration > 0)
            return d->times[i].duration;
    }
    return otherwise;
}

static int droid_video_receive(bsv_video *v, struct bsv_frame *out)
{
    struct droid_video *d = v->droid;
    struct droid_codec *c = d->shared;
    for (;;) {
        if (d->ended)
            return 2;
        if (!c->codec)
            return AVERROR_DECODER_NOT_FOUND;
        droid_feed(v);
        AMediaCodecBufferInfo info;
        // Wait a moment only when the decoder owes us something; otherwise ask and go.
        ssize_t at = AMediaCodec_dequeueOutputBuffer(c->codec, &info, droid_video_waiting(d) ? 2000 : 0);
        if (at == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED || at == AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED)
            continue;
        if (at == AMEDIACODEC_INFO_TRY_AGAIN_LATER) {
            if (droid_silent(d) && droid_replace(v))
                continue;
            return 0;
        }
        if (at < 0) {
            // One that fails before its first picture is replaced like one that stays silent.
            if (!d->gave && !d->replaced && droid_replace(v))
                continue;
            return AVERROR_EXTERNAL;
        }
        if (!d->gave) {
            d->gave = 1;
            droid_drop_kept(d);
        }
        if (info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM) {
            d->ended = 1;
            if (info.size <= 0) {
                AMediaCodec_releaseOutputBuffer(c->codec, (size_t) at, false);
                return 2;
            }
        }
        double pts = info.presentationTimeUs / 1e6;
        double duration = droid_duration_of(d, info.presentationTimeUs, v->info.fps > 0 ? 1.0 / v->info.fps : 0.04);
        // After a seek the decoder starts at a keyframe before the target.
        if (pts + duration <= v->skip_before) {
            AMediaCodec_releaseOutputBuffer(c->codec, (size_t) at, false);
            continue;
        }

        struct droid_picture *p = calloc(1, sizeof(*p));
        AVFrame *frame = av_frame_alloc();
        if (p && frame)
            frame->buf[0] = av_buffer_create((uint8_t *) p, sizeof(*p), droid_picture_free, NULL, 0);
        if (!p || !frame || !frame->buf[0]) {
            AMediaCodec_releaseOutputBuffer(c->codec, (size_t) at, false);
            av_frame_free(&frame);
            free(p);
            return AVERROR(ENOMEM);
        }
        pthread_mutex_lock(&c->lock);
        c->refs++;
        p->serial = c->serial;
        pthread_mutex_unlock(&c->lock);
        p->owner = c;
        p->index = (size_t) at;
        p->look = d->look;
        frame->data[3] = (uint8_t *) p;
        frame->opaque = (void *) &droid_tag;
        frame->width = v->info.width;
        frame->height = v->info.height;

        out->avframe = frame;
        out->pts = pts;
        out->duration = duration;
        v->handed_out = pts;
        return 1;
    }
}

static void droid_video_flush(bsv_video *v)
{
    struct droid_video *d = v->droid;
    struct droid_codec *c = d->shared;
    pthread_mutex_lock(&c->lock);
    if (c->codec)
        AMediaCodec_flush(c->codec);
    c->serial++;
    pthread_mutex_unlock(&c->lock);
    droid_drop_pending(d);
    // What was kept belongs to the place left behind; a decoder already heard from stays trusted.
    droid_drop_kept(d);
    if (d->bsf)
        av_bsf_flush(d->bsf);
    d->end_wanted = d->end_sent = d->ended = 0;
}

// ---- The screen ------------------------------------------------------------------------------

#define DROID_LINE 4
// Pictures are handed to the system this long before they are due, with the moment to show
// them at: it puts each on the refresh nearest that moment, which no loop of ours could time.
#define DROID_AHEAD 0.05

struct droid_out {
    ANativeWindow *video;   // the decoder's
    ANativeWindow *overlay; // subtitles, above it
    int width, height;      // of the overlay
    struct {
        AVFrame *frame;
        double pts, duration;
    } line[DROID_LINE];
    int waiting;
    int end;       // no more pictures are coming
    int shown;     // a picture has gone to the screen since the last reset
    double moment; // the time last asked for
    double speed;
    struct droid_look look; // of the picture last shown
    // What the overlay window holds now, so that it is drawn again only when that changes.
    int drawn[2];
    unsigned drawn_serial[2];
    struct sub_rect drawn_rect[2];
    struct sub_rect drawn_mask; // the part left see-through when the rest is covered; none when all zero
    int said_software;
    struct droid_gl gl; // for SDR raised to HDR, made when the first such picture comes
    int raised_misses;  // pictures in a row that never came out of the decoder's reader
    float raised_to;    // the last such picture's peak, cd/m²; 0 when the last was not one
    float raised_most;
    // The last such picture itself, kept so that it can be drawn again when how far highlights
    // are raised changes while the film stands still. With it its decoder, whose reader the
    // picture belongs to, and what it was last drawn for: the most light there is, SDR's
    // white and the knee.
    AImage *kept;
    struct droid_codec *kept_of;
    float kept_for[3];
    // What was last asked for, drawn or not, and the drawings of the kept picture that have
    // failed since it was: each change of setting has its own few tries.
    float asked_for[3];
    int kept_tries;
};

// Keep `image`, of the decoder `c`, as the picture on screen; the one kept before is let go.
// With no image, only that.
static void droid_keep_shown(struct droid_out *o, AImage *image, struct droid_codec *c)
{
    if (o->kept) {
        AImage_delete(o->kept);
        droid_codec_unref(o->kept_of);
    }
    o->kept = image;
    o->kept_of = NULL;
    if (image) {
        pthread_mutex_lock(&c->lock);
        c->refs++;
        pthread_mutex_unlock(&c->lock);
        o->kept_of = c;
    }
}

static void droid_kept_for(struct droid_out *o, const struct bsv_target *target)
{
    o->kept_for[0] = target->max_nits;
    o->kept_for[1] = target->expand_white;
    o->kept_for[2] = target->expand_knee;
    o->kept_tries = 0;
}

bsv_gpu *bsv_gpu_create_android(void *video_window, void *overlay_window, char *error, int error_len)
{
    bsv_gpu *g = calloc(1, sizeof(*g));
    struct droid_out *o = calloc(1, sizeof(*o));
    if (!g || !o || !video_window) {
        set_error(error, error_len, "no window to show the video in", 0);
        free(g);
        free(o);
        return NULL;
    }
    g->out = o;
    o->speed = 1;
    o->moment = -DBL_MAX;
    o->drawn[0] = o->drawn[1] = -1; // nothing drawn yet: the first look clears the window
    o->video = video_window;
    ANativeWindow_acquire(o->video);
    if (overlay_window) {
        o->overlay = overlay_window;
        ANativeWindow_acquire(o->overlay);
        o->width = ANativeWindow_getWidth(o->overlay);
        o->height = ANativeWindow_getHeight(o->overlay);
        ANativeWindow_setBuffersGeometry(o->overlay, 0, 0, WINDOW_FORMAT_RGBA_8888);
    }
    pthread_mutex_lock(&g_droid.lock);
    if (g_droid.window)
        ANativeWindow_release(g_droid.window);
    g_droid.window = o->video;
    ANativeWindow_acquire(g_droid.window);
    pthread_mutex_unlock(&g_droid.lock);
    emit(3, "renderer: the device's decoder, straight to the screen");
    return g;
}

static void droid_empty_line(struct droid_out *o)
{
    for (int i = 0; i < o->waiting; i++)
        av_frame_free(&o->line[i].frame);
    o->waiting = 0;
}

void bsv_gpu_destroy(bsv_gpu *g)
{
    if (!g)
        return;
    struct droid_out *o = g->out;
    droid_empty_line(o);
    subs_free(g);
    droid_keep_shown(o, NULL, NULL);
    droid_gl_free(&o->gl, o->video);
    pthread_mutex_lock(&g_droid.lock);
    if (g_droid.window == o->video) {
        ANativeWindow_release(g_droid.window);
        g_droid.window = NULL;
    }
    pthread_mutex_unlock(&g_droid.lock);
    ANativeWindow_release(o->video);
    if (o->overlay)
        ANativeWindow_release(o->overlay);
    free(o);
    free(g);
}

void bsv_gpu_resize(bsv_gpu *g, int width, int height)
{
    struct droid_out *o = g->out;
    if (width <= 0 || height <= 0 || (width == o->width && height == o->height))
        return;
    o->width = width;
    o->height = height;
    o->drawn[0] = o->drawn[1] = -1; // drawn for another size: draw again
}

void bsv_gpu_set_speed(bsv_gpu *g, double speed)
{
    g->out->speed = speed > 0 ? speed : 1;
}

// The picture is the decoder's from end to end: there is nothing here to tune, enlarge or
// adjust, and nothing compiled to keep.
int bsv_gpu_set_options(bsv_gpu *g, int preset, const char *options)
{
    return 0;
}

int bsv_gpu_set_upscaler(bsv_gpu *g, const char *shader, size_t len)
{
    return 0;
}

void bsv_gpu_set_adjustment(bsv_gpu *g, float brightness, float contrast, float saturation)
{
}

int bsv_gpu_motion_draws(const bsv_gpu *g)
{
    (void) g;
    return 0;
}

void bsv_gpu_set_motion_every(bsv_gpu *g, int every)
{
    (void) g;
    (void) every;
}

void bsv_gpu_set_motion(bsv_gpu *g, int on, const float *curve, int count)
{
}

int bsv_gpu_cache_load(bsv_gpu *g, const void *data, size_t len)
{
    return 0;
}

size_t bsv_gpu_cache_save(bsv_gpu *g, void *data, size_t size)
{
    return 0;
}

uint64_t bsv_gpu_cache_signature(bsv_gpu *g)
{
    return 0;
}

void bsv_gpu_set_picture(bsv_gpu *g, double shape, double cut, int fill)
{
    g->shape = shape > 0 ? shape : 0;
    g->cut = cut > 0 ? cut : 0;
    g->fill = fill != 0;
}

// Holds for the next decoder opened: the caller decodes again from where it is.
void bsv_gpu_set_dolby_vision(bsv_gpu *g, int use)
{
    pthread_mutex_lock(&g_droid.lock);
    g_droid.dolby_vision = use != 0;
    pthread_mutex_unlock(&g_droid.lock);
}

// Each picture is given the moment it is due at, so none stands in line here.
int bsv_gpu_frames_in_line(const bsv_gpu *g)
{
    return 0;
}

void bsv_gpu_reset(bsv_gpu *g)
{
    struct droid_out *o = g->out;
    droid_empty_line(o);
    o->end = 0;
    o->shown = 0;
    o->moment = -DBL_MAX;
    // The picture on screen is not drawn again from here on, and the next may be long in
    // coming, or never come: the decoder has its picture back.
    droid_keep_shown(o, NULL, NULL);
}

// Copy a layer of subtitles into the window's buffer at `rect`, made larger or smaller when
// the two differ in size (picture subtitles drawn for another resolution).
static void droid_blit(ANativeWindow_Buffer *buffer, const struct sub_canvas *c, const struct sub_rect *rect)
{
    int x0 = (int) lroundf(rect->x0), y0 = (int) lroundf(rect->y0);
    int w = (int) lroundf(rect->x1 - rect->x0), h = (int) lroundf(rect->y1 - rect->y0);
    if (w <= 0 || h <= 0 || c->w <= 0 || c->h <= 0)
        return;
    uint8_t *bits = buffer->bits;
    size_t pitch = (size_t) buffer->stride * 4;
    bool same = w == c->w && h == c->h;
    for (int y = FFMAX(0, -y0); y < h && y0 + y < buffer->height; y++) {
        uint8_t *to = bits + (size_t) (y0 + y) * pitch;
        int from_x = FFMAX(0, -x0), to_x = FFMIN(w, buffer->width - x0);
        if (to_x <= from_x)
            return;
        if (same) {
            memcpy(to + (size_t) (x0 + from_x) * 4, c->buffer + ((size_t) y * c->w + from_x) * 4,
                   (size_t) (to_x - from_x) * 4);
            continue;
        }
        // Between the four nearest points of the layer, in sixteenths.
        int sy = (int) (((int64_t) y * c->h * 16 + c->h * 8) / h) - 8;
        sy = FFMAX(sy, 0);
        int ya = FFMIN(sy >> 4, c->h - 1), yb = FFMIN(ya + 1, c->h - 1), fy = sy & 15;
        const uint8_t *row_a = c->buffer + (size_t) ya * c->w * 4, *row_b = c->buffer + (size_t) yb * c->w * 4;
        for (int x = from_x; x < to_x; x++) {
            int sx = (int) (((int64_t) x * c->w * 16 + c->w * 8) / w) - 8;
            sx = FFMAX(sx, 0);
            int xa = FFMIN(sx >> 4, c->w - 1), xb = FFMIN(xa + 1, c->w - 1), fx = sx & 15;
            uint8_t *px = to + (size_t) (x0 + x) * 4;
            for (int k = 0; k < 4; k++) {
                int top = row_a[xa * 4 + k] * (16 - fx) + row_a[xb * 4 + k] * fx;
                int bottom = row_b[xa * 4 + k] * (16 - fx) + row_b[xb * 4 + k] * fx;
                px[k] = (uint8_t) ((top * (16 - fy) + bottom * fy + 128) >> 8);
            }
        }
    }
}

// Draw the subtitles due at `pts` into the window above the video, if they are not the ones
// already there. Returns whether any is showing.
static int droid_subtitles(bsv_gpu *g, double pts)
{
    struct droid_out *o = g->out;
    if (!o->overlay || o->width <= 0 || o->height <= 0)
        return 0;
    // The picture fills the window as far as its shape allows, in the middle of it.
    double shape = g->shape > 0 ? g->shape : o->look.aspect > 0 ? o->look.aspect : 16.0 / 9.0;
    double screen = (double) o->width / o->height;
    // Cut down to a shape, and cut again to fill the screen, the picture that shows has that
    // shape and is that share of the whole (the application lays the picture's window out by
    // the same reckoning: `windowFor`).
    double across = 1, down = 1;
    if (g->cut > 0 && fabs(g->cut - shape) > 0.01) {
        if (g->cut > shape)
            down = shape / g->cut;
        else
            across = g->cut / shape;
        shape = g->cut;
    }
    if (g->fill && fabs(screen - shape) > 0.001) {
        if (shape > screen)
            across *= screen / shape;
        else
            down *= shape / screen;
        shape = screen;
    }
    struct sub_view view = { .window_w = o->width, .window_h = o->height, .across = (float) across, .down = (float) down };
    if (shape >= screen) {
        view.width = (float) o->width;
        view.height = (float) (o->width / shape);
    } else {
        view.height = (float) o->height;
        view.width = (float) (o->height * shape);
    }
    view.left = (o->width - view.width) / 2;
    view.top = (o->height - view.height) / 2;
    // A picture cut down and not made to fill the screen: the decoder draws all of it all the
    // same, and what was cut away may still lie on the screen. This window is above the
    // picture's, so it covers that in black, under the subtitles that are put there.
    struct sub_rect mask = { 0 };
    if (g->cut > 0 && !g->fill)
        mask = (struct sub_rect) { view.left, view.top, view.left + view.width, view.top + view.height };

    struct sub_rect rect[2] = { { 0 }, { 0 } };
    int on[2];
    on[0] = g->subs_kind && subs_prepare(g, pts, &view, &rect[0]);
    on[1] = g->ass_track2 && subs2_prepare(g, pts, &view, &rect[1]);
    const struct sub_canvas *layers[2] = { &g->sub, &g->sub2 };

    bool same = memcmp(&mask, &o->drawn_mask, sizeof(mask)) == 0;
    for (int i = 0; i < 2; i++) {
        if (on[i] != o->drawn[i])
            same = false;
        else if (on[i] && (layers[i]->serial != o->drawn_serial[i] ||
                           memcmp(&rect[i], &o->drawn_rect[i], sizeof(rect[i])) != 0))
            same = false;
    }
    if (same)
        return on[0] || on[1];

    ANativeWindow_setBuffersGeometry(o->overlay, o->width, o->height, WINDOW_FORMAT_RGBA_8888);
    ANativeWindow_Buffer buffer;
    if (ANativeWindow_lock(o->overlay, &buffer, NULL) != 0)
        return on[0] || on[1];
    for (int y = 0; y < buffer.height; y++)
        memset((uint8_t *) buffer.bits + (size_t) y * buffer.stride * 4, 0, (size_t) buffer.width * 4);
    for (int i = 0; i < 2; i++) {
        if (on[i])
            droid_blit(&buffer, layers[i], &rect[i]);
        o->drawn[i] = on[i];
        o->drawn_serial[i] = layers[i]->serial;
        o->drawn_rect[i] = rect[i];
    }
    if (mask.x1 > mask.x0) {
        // Black under whatever is there: the colours here are already multiplied by how
        // solid they are, so being wholly solid is all that black underneath adds.
        int left = av_clip((int) lroundf(mask.x0), 0, buffer.width), right = av_clip((int) lroundf(mask.x1), 0, buffer.width);
        int top = av_clip((int) lroundf(mask.y0), 0, buffer.height), bottom = av_clip((int) lroundf(mask.y1), 0, buffer.height);
        for (int y = 0; y < buffer.height; y++) {
            uint8_t *row = (uint8_t *) buffer.bits + (size_t) y * buffer.stride * 4;
            bool inside = y >= top && y < bottom;
            for (int x = 0; x < (inside ? left : buffer.width); x++)
                row[x * 4 + 3] = 255;
            for (int x = inside ? right : buffer.width; x < buffer.width; x++)
                row[x * 4 + 3] = 255;
        }
    }
    o->drawn_mask = mask;
    ANativeWindow_unlockAndPost(o->overlay);
    return on[0] || on[1];
}

// An SDR picture that is to be raised: out of the decoder into its reader, from there drawn
// into the window, to be on screen at `at_ns`. Returns whether a picture went up; one that
// did not is lost, and the next is to be shown in its place.
static int droid_show_raised(struct droid_out *o, struct droid_picture *p, int64_t at_ns,
                              const struct bsv_target *target, double seconds, int fresh)
{
    struct droid_codec *c = p->owner;
    int sent = 0;
    pthread_mutex_lock(&c->lock);
    if (!p->released && c->codec && p->serial == c->serial)
        sent = AMediaCodec_releaseOutputBuffer(c->codec, p->index, true) == AMEDIA_OK;
    p->released = 1;
    pthread_mutex_unlock(&c->lock);
    if (!sent)
        return 0;
    // The picture arrives in the reader a moment after the decoder is told to let it go.
    AImage *image = NULL;
    int broken = 0;
    for (int tries = 0; tries < 200 && !image && !broken; tries++) {
        media_status_t got = AImageReader_acquireLatestImage(c->reader, &image);
        if (got == AMEDIA_OK && image)
            break;
        image = NULL;
        if (got != AMEDIA_OK && got != AMEDIA_IMGREADER_NO_BUFFER_AVAILABLE)
            broken = 1;
        else
            usleep(500);
    }
    if (image) {
        o->raised_misses = 0;
        AHardwareBuffer *buffer = NULL;
        AImageCropRect part = { 0 };
        AImage_getCropRect(image, &part);
        int drawn = !o->gl.failed && AImage_getHardwareBuffer(image, &buffer) == AMEDIA_OK && buffer &&
                    droid_gl_draw(&o->gl, o->video, buffer, &part, at_ns, target, seconds, fresh);
        droid_gl_end(&o->gl);
        if (drawn) {
            droid_keep_shown(o, image, c);
            droid_kept_for(o, target);
            o->raised_to = o->gl.peak;
            o->raised_most = FFMAX(target->max_nits, o->gl.peak);
            return 1;
        }
        AImage_delete(image);
    } else if (!broken && ++o->raised_misses < 3) {
        // Late this once: the next picture takes its place.
        return 0;
    }
    // This device cannot draw it after all, or its decoder's pictures do not come out of the
    // reader: the window is given to the decoder, and the picture is SDR as it would have
    // been. No film is tried again: the application, which sees that in
    // bsv_android_can_raise, opens this one anew, straight to the screen.
    int first = !o->gl.failed;
    if (first) {
        o->gl.failed = 1;
        droid_raise_known = 0;
        emit(2, "SDR cannot be drawn as HDR on this device: it is shown as it is");
    }
    droid_keep_shown(o, NULL, NULL);
    o->raised_to = 0;
    droid_gl_free(&o->gl, o->video);
    pthread_mutex_lock(&c->lock);
    if (c->codec && !c->direct && AMediaCodec_setOutputSurface(c->codec, o->video) == AMEDIA_OK)
        c->direct = 1;
    int direct = c->direct;
    pthread_mutex_unlock(&c->lock);
    if (direct)
        return 0;
    // Nor will the decoder turn to the screen. Time is let go on, so that the film is not
    // held where it is; the application opens it again, and it goes to the screen from the start.
    if (first)
        emit(2, "the decoder will not turn to the screen either: the film has no picture until it is opened again");
    return 1;
}

// The picture on screen once more, for a film that stands still while how far its highlights
// are raised is changed: without this the change would show only when the film went on.
static void droid_show_kept(struct droid_out *o, const struct bsv_target *target)
{
    AHardwareBuffer *buffer = NULL;
    AImageCropRect part = { 0 };
    AImage_getCropRect(o->kept, &part);
    // The same picture of the same scene, with no time gone by: what was settled for the
    // scene stands, and is carried over to the new setting.
    int drawn = AImage_getHardwareBuffer(o->kept, &buffer) == AMEDIA_OK && buffer &&
                droid_gl_draw(&o->gl, o->video, buffer, &part, droid_now_ns(), target, 0, 0);
    droid_gl_end(&o->gl);
    if (drawn) {
        o->raised_to = o->gl.peak;
        o->raised_most = FFMAX(target->max_nits, o->gl.peak);
    }
    // One that did not go up is tried again, a few times: after that the change waits for
    // the film to go on, where a drawing that fails is dealt with.
    if (drawn || ++o->kept_tries >= 3)
        droid_kept_for(o, target);
}

int bsv_gpu_render(bsv_gpu *g, double pts, double vsync, const struct bsv_target *target,
                   bsv_pull_fn pull, void *user, struct bsv_render_stats *stats)
{
    struct droid_out *o = g->out;
    memset(stats, 0, sizeof(*stats));

    while (o->waiting < DROID_LINE && !o->end) {
        struct bsv_frame f = { 0 };
        int got = pull(user, &f);
        if (got == BSV_PULL_EOF)
            o->end = 1;
        if (got != BSV_PULL_FRAME)
            break;
        if (!droid_picture_of(f.avframe)) {
            // Decoded by FFmpeg, in memory: the decoder's window cannot be given such a picture.
            if (!o->said_software) {
                emit(1, "this video has no decoder on the device, and pictures decoded in software "
                        "cannot be shown on Android yet");
                o->said_software = 1;
            }
            bsv_frame_free(f.avframe);
            continue;
        }
        o->line[o->waiting].frame = f.avframe;
        o->line[o->waiting].pts = f.pts;
        o->line[o->waiting].duration = f.duration;
        o->waiting++;
    }

    // While time stands still (paused, or held after a seek) only the picture for that very
    // moment is shown; while it runs, each is handed over a little before it is due.
    bool running = pts > o->moment;
    o->moment = pts;
    double speed = o->speed > 0 ? o->speed : 1;
    double ahead = running ? DROID_AHEAD * speed : 0;
    int64_t now = droid_now_ns();
    // The first picture after a start or a seek goes up at once, wherever its own time lies:
    // time stands still until there is a picture, and would stand for ever waiting for one
    // whose time is a little later than the place asked for.
    while (o->waiting && (o->line[0].pts <= pts + ahead || !o->shown)) {
        struct droid_picture *p = droid_picture_of(o->line[0].frame);
        // One whose successor is due as well has missed its turn: passed over.
        bool missed = o->waiting > 1 && o->line[1].pts <= pts;
        if (missed) {
            droid_show(p, -1);
        } else {
            double wait = (o->line[0].pts - pts) / speed;
            int64_t at = now + (int64_t) (FFMAX(wait, 0) * 1e9);
            // A raised picture that never came up leaves the one before it on screen, and
            // what is known of that one stands.
            int up = 1;
            if (p->look.raised && !p->owner->direct) {
                up = droid_show_raised(o, p, at, target, o->line[0].duration, !o->shown);
            } else {
                droid_show(p, at);
                o->raised_to = 0;
            }
            if (up) {
                o->look = p->look;
                o->shown = 1;
                stats->new_picture = 1;
            }
        }
        av_frame_free(&o->line[0].frame);
        o->waiting--;
        memmove(o->line, o->line + 1, o->waiting * sizeof(o->line[0]));
    }

    if (!o->shown)
        return o->end && !o->waiting ? BSV_RENDER_EOF : BSV_RENDER_WAIT;

    const float asked[3] = { target->max_nits, target->expand_white, target->expand_knee };
    if (memcmp(asked, o->asked_for, sizeof(asked))) {
        memcpy(o->asked_for, asked, sizeof(asked));
        o->kept_tries = 0;
    }
    // Only while time stands still: a film that is going has its next picture on the way,
    // and the one on screen may not even be the last one handed over. And only for another
    // strength: with raising turned off the film is opened again without it (a film that is
    // over is not, and keeps the picture it ended on).
    if (!running && !stats->new_picture && o->kept && o->raised_to > 0 && !o->gl.failed &&
        target->expand_knee > 0 &&
        (target->max_nits != o->kept_for[0] || target->expand_white != o->kept_for[1] ||
         target->expand_knee != o->kept_for[2]))
        droid_show_kept(o, target);

    stats->subtitle_shown = droid_subtitles(g, pts - g->sub_delay);

    // The signal is the file's own, handed on as it is: what becomes of it is the device's
    // and the television's affair, and they do not say.
    stats->src_primaries = stats->out_primaries = o->look.primaries;
    stats->src_transfer = stats->out_transfer = o->look.transfer;
    stats->src_max_nits = stats->out_max_nits = o->look.max_nits;
    stats->src_min_nits = stats->out_min_nits = o->look.min_nits;
    stats->src_max_cll = o->look.max_cll;
    stats->src_dolby_vision = o->look.dolby_vision;
    stats->out_bits = o->look.bits;
    stats->fps = o->look.fps;
    if (o->raised_to > 0) {
        // Ours: SDR laid out in BT.2020 PQ, its white raised to `raised_to` in this picture.
        stats->out_primaries = BSV_PRIM_BT2020;
        stats->out_transfer = BSV_TRC_PQ;
        stats->out_max_nits = o->raised_most;
        stats->out_min_nits = 0;
        stats->src_max_nits = 0;
        stats->out_bits = o->gl.bits;
        stats->expanded = target->expand_knee > 0;
        stats->expand_nits = o->raised_to;
    }

    // Not a wait for the display, which shows each picture at its own moment: only a pause
    // before asking again.
    usleep(4000);
    return o->end && !o->waiting ? BSV_RENDER_EOF : BSV_RENDER_OK;
}
