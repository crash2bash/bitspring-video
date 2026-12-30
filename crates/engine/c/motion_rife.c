// The movement between neighbouring pictures, found by a neural network: RIFE (see
// between_rife.cpp), of which only the movement is taken. See motion.h.
//
// RIFE makes a whole picture between two, and for a large one that takes longer than a film
// leaves: on an RTX 5080 (2026-12-30) a picture at 3840x2160 was not made in time for 24 a
// second. But what it works out first is where each part of the picture in the middle comes
// from in either of the two, and that bears being found on a small copy. So every picture is
// brought to 960x544, whatever its size, depth or shape, and the renderer moves the points of
// the picture itself by what was found there (motion_draw.inc).
//
// Unlike the system's finder on the Mac, which gives the movement from each picture to the
// other, this gives it as seen from the moment half-way between them, with how much of each
// part is to be taken from which.
#if defined(_WIN32)
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <libavutil/buffer.h>
#include <libavutil/frame.h>
#include <libavutil/mem.h>
#include <libavutil/pixdesc.h>

#include "between.h"
#include "d3d_frames.h"
#include "motion.h"

// Sides the network takes: they divide by 32.
enum { SMALL_W = 960, SMALL_H = 544, SPOTS = SMALL_W * SMALL_H };

struct finder {
    void *net;
    struct bsv_d3d_small *copier;
    float *before, *now; // the small copies: red, green, blue, one plane after another, 0 to 1
    float *found;        // what the network says: five planes
    bool has_before;
    uint64_t serial;
};

void bsv_motion_rife_close(void *opaque)
{
    struct finder *m = opaque;
    if (!m)
        return;
    bsv_between_rife_close(m->net);
    bsv_d3d_small_close(m->copier);
    av_free(m->before);
    av_free(m->now);
    av_free(m->found);
    av_free(m);
}

void *bsv_motion_rife_open(const char *param, const void *model, size_t model_len, char *error, int error_len)
{
    struct finder *m = av_mallocz(sizeof(*m));
    if (m) {
        m->before = av_malloc_array(3 * SPOTS, sizeof(float));
        m->now = av_malloc_array(3 * SPOTS, sizeof(float));
        m->found = av_malloc_array(5 * SPOTS, sizeof(float));
    }
    if (!m || !m->before || !m->now || !m->found) {
        snprintf(error, (size_t) error_len, "no memory for the pictures");
        bsv_motion_rife_close(m);
        return NULL;
    }
    m->net = bsv_flow_rife_open(SMALL_W, SMALL_H, param, model, model_len, error, error_len);
    if (!m->net) {
        bsv_motion_rife_close(m);
        return NULL;
    }
    return m;
}

// ---- The small copy -------------------------------------------------------------------------

// One sample of a picture in the processor's memory, as a number from 0 to 1 of its depth.
static inline float sample_at(const AVFrame *f, const AVComponentDescriptor *c, int x, int y)
{
    const uint8_t *p = f->data[c->plane] + (ptrdiff_t) y * f->linesize[c->plane] + (ptrdiff_t) x * c->step + c->offset;
    const unsigned most = (1u << c->depth) - 1;
    unsigned v = c->depth > 8 || c->shift ? (unsigned) (p[0] | p[1] << 8) >> c->shift : p[0];
    return (float) (v & most) / (float) most;
}

static int within(int v, int count)
{
    return v < 0 ? 0 : v < count ? v : count - 1;
}

static float share(float v)
{
    return v < 0 ? 0 : v > 1 ? 1 : v;
}

// A picture in the processor's memory (brightness and two colours, 8 to 16 bits) made small
// and RGB, as motion_vt.m does it. False for any other kind of picture.
static bool small_from_planes(const AVFrame *f, float *to)
{
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(f->format);
    const int unknown = AV_PIX_FMT_FLAG_RGB | AV_PIX_FMT_FLAG_PAL | AV_PIX_FMT_FLAG_HWACCEL | AV_PIX_FMT_FLAG_BE
                        | AV_PIX_FMT_FLAG_BITSTREAM | AV_PIX_FMT_FLAG_BAYER | AV_PIX_FMT_FLAG_FLOAT;
    if (!d || (d->flags & unknown) || d->nb_components < 3 || d->comp[0].depth > 16 || f->width < 16 || f->height < 16)
        return false;
    for (int i = 0; i < 3; i++)
        if (!f->data[d->comp[i].plane] || d->comp[i].step > 8)
            return false;

    const bool sd = f->colorspace == AVCOL_SPC_BT470BG || f->colorspace == AVCOL_SPC_SMPTE170M
                    || (f->colorspace == AVCOL_SPC_UNSPECIFIED && f->height <= 576);
    const bool wide = f->colorspace == AVCOL_SPC_BT2020_NCL || f->colorspace == AVCOL_SPC_BT2020_CL;
    const float kr = sd ? 0.299f : wide ? 0.2627f : 0.2126f, kb = sd ? 0.114f : wide ? 0.0593f : 0.0722f;
    const float kg = 1 - kr - kb;
    const bool full = f->color_range == AVCOL_RANGE_JPEG;
    const float y_low = full ? 0 : 16 / 255.f, y_span = full ? 1 : 219 / 255.f, c_span = full ? 1 : 224 / 255.f;
    const int cw = AV_CEIL_RSHIFT(f->width, d->log2_chroma_w), ch = AV_CEIL_RSHIFT(f->height, d->log2_chroma_h);
    const float step_x = (float) f->width / SMALL_W, step_y = (float) f->height / SMALL_H;
    for (int py = 0; py < SMALL_H; py++) {
        const int y0 = within((int) ((py + 0.25f) * step_y), f->height);
        const int y1 = within((int) ((py + 0.75f) * step_y), f->height);
        const int yc = within((int) ((py + 0.5f) * step_y) >> d->log2_chroma_h, ch);
        float *r = to + (size_t) py * SMALL_W, *g = r + SPOTS, *b = g + SPOTS;
        for (int px = 0; px < SMALL_W; px++) {
            const int x0 = within((int) ((px + 0.25f) * step_x), f->width);
            const int x1 = within((int) ((px + 0.75f) * step_x), f->width);
            const int xc = within((int) ((px + 0.5f) * step_x) >> d->log2_chroma_w, cw);
            float yy = 0.25f * (sample_at(f, &d->comp[0], x0, y0) + sample_at(f, &d->comp[0], x1, y0)
                                + sample_at(f, &d->comp[0], x0, y1) + sample_at(f, &d->comp[0], x1, y1));
            yy = (yy - y_low) / y_span;
            const float cb = (sample_at(f, &d->comp[1], xc, yc) - 128 / 255.f) / c_span;
            const float cr = (sample_at(f, &d->comp[2], xc, yc) - 128 / 255.f) / c_span;
            const float rr = yy + 2 * (1 - kr) * cr, bb = yy + 2 * (1 - kb) * cb;
            r[px] = share(rr);
            g[px] = share((yy - kr * rr - kb * bb) / kg);
            b[px] = share(bb);
        }
    }
    return true;
}

static bool small_copy(struct finder *m, const AVFrame *frame, float *to)
{
    if (frame->format != AV_PIX_FMT_D3D11)
        return !frame->hw_frames_ctx && small_from_planes(frame, to);
    return bsv_d3d_small_copy(&m->copier, frame, SMALL_W, SMALL_H, to);
}

// ---- Whether the two are of one shot -----------------------------------------------------------

enum { BLOCK = 8, ACROSS = SMALL_W / BLOCK, DOWN = SMALL_H / BLOCK, LEVELS = 32 };

static float light_at(const float *rgb, int x, int y)
{
    const float *p = rgb + (size_t) within(y, SMALL_H) * SMALL_W + within(x, SMALL_W);
    return 0.25f * p[0] + 0.5f * p[SPOTS] + 0.25f * p[2 * SPOTS];
}

// How unlike the two pictures still are once both are moved to the middle (0 to 1), by the
// brightness of blocks; and how much of the picture sits at other levels than before.
static void tell_apart(const struct finder *m, float *unlike, float *relit)
{
    double sum = 0;
    int counts[LEVELS] = { 0 };
    for (int by = 0; by < DOWN; by++) {
        for (int bx = 0; bx < ACROSS; bx++) {
            const int x = bx * BLOCK + BLOCK / 2, y = by * BLOCK + BLOCK / 2;
            const float *f = m->found + (size_t) y * SMALL_W + x;
            const int ax = x + (int) lrintf(f[0]), ay = y + (int) lrintf(f[SPOTS]);
            const int nx = x + (int) lrintf(f[2 * SPOTS]), ny = y + (int) lrintf(f[3 * SPOTS]);
            float a = 0, b = 0, still_a = 0, still_b = 0;
            for (int j = -3; j <= 3; j += 2) {
                for (int i = -3; i <= 3; i += 2) {
                    a += light_at(m->before, ax + i, ay + j);
                    b += light_at(m->now, nx + i, ny + j);
                    still_a += light_at(m->before, x + i, y + j);
                    still_b += light_at(m->now, x + i, y + j);
                }
            }
            sum += fabsf(a - b) / 16;
            counts[within((int) (still_a / 16 * LEVELS), LEVELS)]++;
            counts[within((int) (still_b / 16 * LEVELS), LEVELS)]--;
        }
    }
    int changed = 0;
    for (int i = 0; i < LEVELS; i++)
        changed += abs(counts[i]);
    *unlike = (float) (sum / (ACROSS * DOWN));
    *relit = (float) changed / (2.0f * ACROSS * DOWN);
}

// ---- What is left with the picture ---------------------------------------------------------------

static void tag_free(void *opaque, uint8_t *data)
{
    (void) opaque;
    struct bsv_motion_tag *tag = (struct bsv_motion_tag *) data;
    av_free(tag->forward);
    av_free(tag->backward);
    av_buffer_unref(&tag->under);
    av_free(tag);
}

// A number as a 16-bit float. Good for what a movement can be (under 65504), and nothing
// smaller than a ten-thousandth of a point is told from none.
static inline uint16_t half(float v)
{
    union { float f; uint32_t u; } n = { .f = v > -1e-4f && v < 1e-4f ? 0.0f : v * 0x1p-112f };
    return (uint16_t) ((n.u >> 16 & 0x8000) | (n.u >> 13 & 0x7fff));
}

int bsv_motion_rife_note(void *opaque, AVFrame *frame, bool fresh, float *unlike, float *relit)
{
    struct finder *m = opaque;
    *unlike = *relit = 0;
    // Two fields of different moments in one picture: see motion_vt.m.
    if ((frame->flags & AV_FRAME_FLAG_INTERLACED) || !small_copy(m, frame, m->now)) {
        m->has_before = false;
        return BSV_MOTION_UNSUITED;
    }
    struct bsv_motion_tag *tag = av_mallocz(sizeof(*tag));
    AVBufferRef *ref = tag ? av_buffer_create((uint8_t *) tag, sizeof(*tag), tag_free, NULL, 0) : NULL;
    if (!ref) {
        av_free(tag);
        return BSV_MOTION_FAILED;
    }
    tag->magic = BSV_MOTION_MAGIC;
    tag->serial = ++m->serial;
    tag->pts = frame->pts;
    tag->under = frame->opaque_ref; // what the picture carried already
    frame->opaque_ref = ref;

    int result = BSV_MOTION_NONE;
    if (!fresh && m->has_before) {
        result = BSV_MOTION_FAILED;
        if (bsv_flow_rife_run(m->net, m->before, m->now, m->found) == 0) {
            tell_apart(m, unlike, relit);
            result = BSV_MOTION_NONE;
            if (!(*relit > BSV_MOTION_RELIT_MOST || *unlike > BSV_MOTION_UNLIKE_MOST)) {
                uint16_t *moves = av_malloc_array(4 * SPOTS, sizeof(uint16_t));
                uint8_t *which = av_malloc(SPOTS);
                if (moves && which) {
                    const float *f = m->found;
                    for (int i = 0; i < SPOTS; i++) {
                        moves[4 * i] = half(f[i]);
                        moves[4 * i + 1] = half(f[i + SPOTS]);
                        moves[4 * i + 2] = half(f[i + 2 * SPOTS]);
                        moves[4 * i + 3] = half(f[i + 3 * SPOTS]);
                        which[i] = (uint8_t) (255 * share(f[i + 4 * SPOTS]) + 0.5f);
                    }
                    tag->forward = moves;
                    tag->backward = which;
                    tag->halfway = true;
                    tag->width = SMALL_W;
                    tag->height = SMALL_H;
                    tag->from = tag->serial - 1;
                    result = BSV_MOTION_FOUND;
                } else {
                    av_free(moves);
                    av_free(which);
                }
            }
        }
    }
    float *spare = m->before;
    m->before = m->now;
    m->now = spare;
    m->has_before = true;
    return result;
}
#endif
