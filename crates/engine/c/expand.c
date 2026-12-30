// SDR made HDR: see expand.h.

#include "expand.h"

#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

#include <libavutil/frame.h>
#include <libavutil/hwcontext.h>
#include <libavutil/pixdesc.h>

#if defined(_WIN32)
#include "d3d_frames.h"
#endif

// ---- The curve ------------------------------------------------------------------------------
//
// Worked in PQ (SMPTE ST 2084), where equal steps are about equally visible: a rise that is
// smooth there is smooth to the eye.

static float pq_from_nits(float nits)
{
    const float m1 = 0.1593017578125f, m2 = 78.84375f, c1 = 0.8359375f, c2 = 18.8515625f, c3 = 18.6875f;
    float y = powf(fmaxf(nits, 0.0f) / 10000.0f, m1);
    return powf((c1 + c2 * y) / (1.0f + c3 * y), m2);
}

static float nits_from_pq(float pq)
{
    const float m1 = 0.1593017578125f, m2 = 78.84375f, c1 = 0.8359375f, c2 = 18.8515625f, c3 = 18.6875f;
    float e = powf(fmaxf(pq, 0.0f), 1.0f / m2);
    return 10000.0f * powf(fmaxf(e - c1, 0.0f) / (c2 - c3 * e), 1.0f / m1);
}

// How late the rise comes in above the knee. At 2 the curve leaves the knee with the slope it
// arrived with (no corner to see in a gradient), and most of the rise is kept for the last
// tenth of the signal, where SDR holds its highlights.
#define RISE 2.0f

// All four in PQ. `x` at or below the knee comes back as it is, bit for bit.
static float expand_pq(float x, float knee, float white, float peak)
{
    if (x <= knee || peak <= white || white <= knee)
        return x;
    float t = fminf((x - knee) / (white - knee), 1.0f);
    return x + (peak - white) * powf(t, RISE);
}

// The knee as light: a signal level through the display curve SDR is graded for (BT.1886).
static float knee_nits(float white, float knee)
{
    return white * powf(knee, 2.4f);
}

float bsv_expand_nits(float nits, float white, float knee, float peak)
{
    if (!(white > 0) || !(knee > 0 && knee < 1))
        return nits;
    float x = pq_from_nits(nits), xk = pq_from_nits(knee_nits(white, knee));
    if (x <= xk || peak <= white)
        return nits;
    return nits_from_pq(expand_pq(x, xk, pq_from_nits(white), pq_from_nits(peak)));
}

void bsv_expand_gains(float *gains, int count, float white, float knee, float peak)
{
    for (int i = 0; i < count; i++) {
        float u = (float) i / (float) (count > 1 ? count - 1 : 1);
        float nits = white * u * u * u * u;
        gains[i] = nits > 0 ? bsv_expand_nits(nits, white, knee, peak) / nits : 1.0f;
    }
}

float bsv_pq_from_nits(float nits)
{
    return pq_from_nits(nits);
}

#if !defined(__ANDROID__)
#include <libplacebo/colorspace.h>
#include <libplacebo/tone_mapping.h>

// The curve as libplacebo asks for one: a table of PQ levels to be changed in place. The
// renderer applies it to the brightest of a pixel's three colours and scales the other two
// with it, so a colour keeps its hue.
//
// What it reads, and where each comes from:
//   input_max                the picture's white (its `hdr.max_luma`)
//   output_max               the most the display is to be given
//   constants.linear_knee    the knee, as a signal level
//   hdr.ootf.target_luma     how far this picture's own peak lies of the way from its white to
//                            output_max, 0 to 1: set on each frame as it is handed to the
//                            renderer. The field is HDR10+'s "luminance the curve was made
//                            for"; SDR has no use of its own for it, and because it is part
//                            of the frame's metadata the renderer makes the table anew
//                            whenever it changes, and draws each frame with its own. A share
//                            and not a peak, so that a frame handed over earlier is drawn
//                            by the display's most as that is now.
//
// Black is ours to place as well. SDR's own black is a little light (input_min), the display's
// is darker (output_min): the one is taken off and the other put in its place, in light and
// with white held where it is, which is what showing SDR as SDR does to it. Below the knee
// that is all that happens to the picture.
static void expand_table(float *lut, const struct pl_tone_map_params *p)
{
    float knee = p->constants.linear_knee;
    if (!(knee > 0 && knee < 1))
        knee = BSV_EXPAND_KNEE;
    float white = p->input_max;
    float white_nits = nits_from_pq(white);
    float most_nits = nits_from_pq(p->output_max);
    float share = fminf(fmaxf(p->hdr.ootf.target_luma, 0.0f), 1.0f);
    float peak = white; // a frame that was given no share is left as it is
    if (share > 0 && most_nits > white_nits)
        peak = pq_from_nits(white_nits * powf(most_nits / white_nits, share));
    peak = fminf(peak, p->output_max);
    float from = nits_from_pq(p->input_min), to = nits_from_pq(p->output_min);
    float gain = white_nits > from ? (white_nits - to) / (white_nits - from) : 1.0f;
    int settle = fabsf(from - to) > 1e-6f * white_nits;
    float xk = pq_from_nits(knee_nits(white_nits, knee));
    for (size_t i = 0; i < p->lut_size; i++) {
        float x = lut[i];
        if (settle)
            x = pq_from_nits(to + fmaxf(nits_from_pq(x) - from, 0.0f) * gain);
        lut[i] = expand_pq(x, xk, white, peak);
    }
}

const struct pl_tone_map_function bsv_expand_function = {
    .name = "bsv-expand",
    .description = "SDR with its highlights raised",
    .scaling = PL_HDR_PQ,
    .map = expand_table, // asked for when the display has no room above white: nothing moves
    .map_inverse = expand_table,
};

int bsv_expand_peak_is_heeded(void)
{
    float white = pl_hdr_rescale(PL_HDR_NITS, PL_HDR_PQ, PL_COLOR_SDR_WHITE);
    struct pl_tone_map_params dim = {
        .function = &bsv_expand_function,
        .constants = { PL_TONE_MAP_CONSTANTS },
        .input_scaling = PL_HDR_PQ,
        .output_scaling = PL_HDR_PQ,
        .lut_size = 256,
        .input_min = pl_hdr_rescale(PL_HDR_NITS, PL_HDR_PQ, PL_COLOR_SDR_WHITE / PL_COLOR_SDR_CONTRAST),
        .input_max = white,
        .output_min = pl_hdr_rescale(PL_HDR_NITS, PL_HDR_PQ, 0.005f),
        .output_max = pl_hdr_rescale(PL_HDR_NITS, PL_HDR_PQ, 1000.0f),
    };
    dim.constants.linear_knee = BSV_EXPAND_KNEE;
    struct pl_tone_map_params bright = dim;
    dim.hdr.ootf.target_luma = 0.5f;
    bright.hdr.ootf.target_luma = 1.0f;
    // Told apart: or the renderer would go on drawing with the table it has.
    if (pl_tone_map_params_equal(&dim, &bright))
        return 0;
    // And each handed to the curve, by the way the renderer makes its tables: half the way
    // from 203 to 1000 cd/m², counted in ratios, is their geometric mean.
    float one[256], other[256];
    pl_tone_map_generate(one, &dim);
    pl_tone_map_generate(other, &bright);
    if (fabsf(nits_from_pq(one[255]) - sqrtf(PL_COLOR_SDR_WHITE * 1000.0f)) > 2.0f ||
        fabsf(nits_from_pq(other[255]) - 1000.0f) > 2.0f)
        return 0;
    // The same share on a display given less is a lower peak.
    dim.output_max = pl_hdr_rescale(PL_HDR_NITS, PL_HDR_PQ, 600.0f);
    pl_tone_map_generate(one, &dim);
    return fabsf(nits_from_pq(one[255]) - sqrtf(PL_COLOR_SDR_WHITE * 600.0f)) < 2.0f;
}
#endif

// ---- What a picture is like -----------------------------------------------------------------

// A grid this fine sees anything large enough to matter to how bright a picture feels; a
// highlight smaller than a cell is too small to tire the eye whatever it is raised to.
#define LOOK_ACROSS 96
#define LOOK_DOWN 54
#if defined(_WIN32)
_Static_assert(LOOK_DOWN == BSV_GLIMPSE_ROWS, "the rows sent for are the rows looked at");
#endif

static int light_of(const AVFrame *f, bool glimpse, struct bsv_light *out);

int bsv_frame_light(const void *avframe, struct bsv_light *out)
{
    const AVFrame *f = avframe;
#if defined(_WIN32)
    if (f && f->format == AV_PIX_FMT_D3D11) {
        // One in the graphics card's memory: the rows looked at here were sent for as it was
        // decoded (see d3d_frames.h).
        AVFrame *rows = av_frame_alloc();
        int read = 0;
        if (rows && bsv_d3d_glimpse(f, rows)) {
            read = light_of(rows, true, out);
            bsv_d3d_glimpse_done(f);
        }
        av_frame_free(&rows);
        return read;
    }
#endif
    if (f && f->hw_frames_ctx) {
        // A picture handed on where the video decoder left it (the Mac's, drawn from there):
        // read through a view of that memory, nothing copied. Unread, it would never be
        // raised, as if it were bright all over.
        AVFrame *view = av_frame_alloc();
        int read = view && av_hwframe_map(view, f, AV_HWFRAME_MAP_READ) >= 0 && light_of(view, false, out);
        av_frame_free(&view);
        return read;
    }
    return light_of(f, false, out);
}

// `glimpse`: the frame holds only the rows looked at, two for each place (bsv_d3d_glimpse).
static int light_of(const AVFrame *f, bool glimpse, struct bsv_light *out)
{
    if (!f || f->width <= 0 || f->height <= 0 || !f->data[0])
        return 0;
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(f->format);
    const int unreadable = AV_PIX_FMT_FLAG_HWACCEL | AV_PIX_FMT_FLAG_PAL | AV_PIX_FMT_FLAG_BITSTREAM |
                           AV_PIX_FMT_FLAG_FLOAT | AV_PIX_FMT_FLAG_BAYER | AV_PIX_FMT_FLAG_BE;
    if (!d || (d->flags & unreadable))
        return 0;
    // YUV is read by its luma, the first component. RGB (a lossless screen recording, say)
    // by the brightest of its three colours, which is what the curve raises.
    int rgb = (d->flags & AV_PIX_FMT_FLAG_RGB) != 0;
    int comps = rgb ? 3 : 1;
    if (d->nb_components < comps)
        return 0;
    const AVComponentDescriptor *c = d->comp;
    for (int k = 0; k < comps; k++) {
        if (c[k].depth != c[0].depth || c[k].depth < 8 || c[k].depth > 16 || !f->data[c[k].plane])
            return 0;
        // Read only where every level asked for lies within its row. A few packed layouts
        // (4:1:1 with its luma in uneven groups) are described by a step that does not hold
        // across a row, and following it would read past the picture.
        int last = (f->width - 1) * c[k].step + c[k].offset + (c[k].depth > 8 ? 2 : 1);
        if (c[k].step <= 0 || last > abs(f->linesize[c[k].plane]))
            return 0;
    }

    // Television levels unless the picture says it uses the whole range; RGB uses the whole
    // range unless it says otherwise.
    int depth = c[0].depth;
    int full = rgb ? f->color_range != AVCOL_RANGE_MPEG : f->color_range == AVCOL_RANGE_JPEG;
    float black = full ? 0.0f : (float) (16 << (depth - 8));
    float range = full ? (float) ((1 << depth) - 1) : (float) (219 << (depth - 8));
    unsigned mask = (1u << depth) - 1;

    double sum = 0;
    int bright = 0, top = 0;
    for (int j = 0; j < LOOK_DOWN; j++) {
        int y = (int) (((int64_t) (2 * j + 1) * f->height) / (2 * LOOK_DOWN));
        if (glimpse)
            y = 2 * j + (y & 1);
        for (int i = 0; i < LOOK_ACROSS; i++) {
            int x = (int) (((int64_t) (2 * i + 1) * f->width) / (2 * LOOK_ACROSS));
            unsigned most = 0;
            for (int k = 0; k < comps; k++) {
                const uint8_t *p = f->data[c[k].plane] + (ptrdiff_t) y * f->linesize[c[k].plane] + c[k].offset +
                                   (ptrdiff_t) x * c[k].step;
                unsigned v = depth <= 8 ? p[0] : (unsigned) (p[0] | (p[1] << 8));
                v = (v >> c[k].shift) & mask;
                most = v > most ? v : most;
            }
            float level = ((float) most - black) / range;
            level = level < 0 ? 0 : level > 1 ? 1 : level;
            sum += level;
            bright += level >= BSV_EXPAND_KNEE;
            top += level >= 0.95f;
        }
    }
    const float all = LOOK_ACROSS * LOOK_DOWN;
    out->mean = (float) (sum / all);
    out->bright = bright / all;
    out->top = top / all;
    return 1;
}

void bsv_light_of_levels(const unsigned char *levels, int count, int step, struct bsv_light *out)
{
    double sum = 0;
    int bright = 0, top = 0;
    for (int i = 0; i < count; i++) {
        float level = levels[(ptrdiff_t) i * step] / 255.0f;
        sum += level;
        bright += level >= BSV_EXPAND_KNEE;
        top += level >= 0.95f;
    }
    float all = count > 0 ? (float) count : 1.0f;
    out->mean = (float) (sum / all);
    out->bright = bright / all;
    out->top = top / all;
}
