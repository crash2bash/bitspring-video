// Pictures from the video decoder of Windows, shown from the graphics card's memory, and what
// NVIDIA's driver can make of them on the way.
//
// Decoder and renderer work on one Direct3D 11 device. Each picture is copied once, on the
// card, out of the decoder's own surfaces into a texture of ours: the decoder has only so many
// surfaces and waits for each to be given back, and the renderer keeps a line of pictures. The
// processor never sees them: a 4K picture at ten bits is 25 MB, which went down to the
// processor's memory and up again before.
#ifndef BSV_D3D_FRAMES_H
#define BSV_D3D_FRAMES_H

#include <stdbool.h>

#include <libavutil/buffer.h>
#include <libavutil/frame.h>

// ---- The decoder's side ---------------------------------------------------------------------

// Where a decoder's pictures are put. Zeroed to begin with; one thread at a time.
struct bsv_d3d_shelf {
    AVBufferRef *frames;    // textures of ours, one a picture, used again and again
    AVBufferPool *glimpses; // the few rows of each that bsv_d3d_glimpse reads
};

// A picture of the decoder's as one of ours, with everything the frame says of itself. With
// `glimpse` a few rows are also sent on their way to the processor, for bsv_frame_light. NULL
// when that cannot be done with this kind of picture; `hw` stays the caller's either way.
AVFrame *bsv_d3d_put_aside(struct bsv_d3d_shelf *shelf, const AVFrame *hw, bool glimpse);
void bsv_d3d_shelf_clear(struct bsv_d3d_shelf *shelf);

// How many places down a picture bsv_frame_light looks at, and so how many are fetched.
#define BSV_GLIMPSE_ROWS 54
// The row of the picture that is looked at in place `n`.
static inline int bsv_glimpse_row(int n, int height)
{
    return (int) (((int64_t) (2 * n + 1) * height) / (2 * BSV_GLIMPSE_ROWS));
}

// The rows fetched with a picture, as a frame that says the picture's size but holds for place
// `n` only the line `2 * n + (bsv_glimpse_row(n) & 1)`. False when none came with it.
// To be given back with bsv_d3d_glimpse_done.
bool bsv_d3d_glimpse(const AVFrame *frame, AVFrame *rows);
void bsv_d3d_glimpse_done(const AVFrame *frame);

// A small copy of one of our pictures in the processor's memory, made by the video processor:
// red, green and blue between 0 and 1, one plane after another. The picture is stretched to
// `width` by `height`, and its numbers are read as BT.709's whatever they are: this is for
// finding what moves, not for being seen. `*small` is made when it is needed, NULL to begin
// with. One thread at a time.
struct bsv_d3d_small;
bool bsv_d3d_small_copy(struct bsv_d3d_small **small, const AVFrame *frame, int width, int height, float *rgb);
void bsv_d3d_small_close(struct bsv_d3d_small *small);

// Whether the graphics card and its driver have RTX Video, asked of a device made for the
// question: bits of BSV_RTX_*. Takes a tenth of a second or so.
enum {
    BSV_RTX_SUPER_RESOLUTION = 1,
    BSV_RTX_HDR = 2,
};
int bsv_rtx_offered(void);

// ---- The renderer's side --------------------------------------------------------------------

#include <libplacebo/d3d11.h>

typedef struct bsv_d3d bsv_d3d;

// NULL when the device decodes no video (the software one): pictures are then copied, by a
// decoder with a device of its own.
bsv_d3d *bsv_d3d_open(pl_gpu gpu, pl_d3d11 d3d, void (*say)(int level, const char *message));
void bsv_d3d_close(bsv_d3d *d);
// The device as FFmpeg is given it (borrowed): for a decoder to work on.
AVBufferRef *bsv_d3d_device(const bsv_d3d *d);

// The two planes of one of our pictures as the renderer's textures.
bool bsv_d3d_planes(bsv_d3d *d, const AVFrame *frame, pl_tex planes[2]);

// A picture from the processor's memory put into a texture of ours, for the kinds that have a
// like there (4:2:0 of 8 or 10 bits); NULL for others.
AVFrame *bsv_d3d_upload(bsv_d3d *d, const AVFrame *frame);
bool bsv_d3d_uploads(const AVFrame *frame);

// What the driver has made of a picture, zeroed to begin with.
struct bsv_rtx_made {
    int did; // which of BSV_RTX_* are in it; 0: nothing was made
    int made_width, made_height;
    // Two planes as the picture itself has or, with HDR in it, one: RGB, PQ, BT.2020.
    pl_tex planes[2];
    void *held;
    // What it was made for.
    int wanted, width, height;
    unsigned turn;
};

// How a picture's numbers are to be read.
struct bsv_rtx_kind {
    bool full;  // the whole range is used, not television's
    int matrix; // 601, 709 or 2020
    enum { BSV_RTX_FROM_SDR, BSV_RTX_FROM_PQ, BSV_RTX_FROM_HLG } light;
};

// Which of BSV_RTX_* this driver has at all.
int bsv_rtx_has(const bsv_d3d *d);
// Have `wanted` done to `frame` (one of ours), enlarged to `width` by `height` if that is part
// of it. `made` holds what came of it, and is kept as it is while the same is asked for. Which
// of it was done is in `made->did`: the driver takes every request and says nothing when it
// then leaves the picture as it was, so that is found out here, now and then, from a picture
// `on_screen`; what the driver does not do is left out. False when nothing was done.
bool bsv_rtx_make(bsv_d3d *d, const AVFrame *frame, const struct bsv_rtx_kind *kind, int wanted, int width,
                  int height, bool on_screen, struct bsv_rtx_made *made);
void bsv_rtx_unmake(bsv_d3d *d, struct bsv_rtx_made *made);

#endif
