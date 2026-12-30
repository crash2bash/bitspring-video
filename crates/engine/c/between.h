// The makers of frames in between, one to a file, behind bsv_between in bsv.c.
#ifndef BSV_BETWEEN_H
#define BSV_BETWEEN_H

#include <stddef.h>

struct AVFrame;

// The system's own (VideoToolbox, Apple systems). `a` and `b` are 8-bit 4:2:0 in video range,
// NV12 or planar, of the size the maker was opened for; `out` is an NV12 frame of that size
// with its buffers allocated. make returns 0 when `out` holds the picture half-way.
void *bsv_between_vt_open(int width, int height, char *error, int error_len);
void bsv_between_vt_close(void *maker);
int bsv_between_vt_make(void *maker, const struct AVFrame *a, const struct AVFrame *b, struct AVFrame *out);

// A neural network (RIFE through ncnn), where the build has it. `param` is the model's
// description as text and `model` its numbers, both as that project's files hold them; the
// maker copies what it needs. The pictures are as above.
void *bsv_between_rife_open(int width, int height, const char *param, const void *model, size_t model_len,
                            char *error, int error_len);
void bsv_between_rife_close(void *maker);
int bsv_between_rife_make(void *maker, const struct AVFrame *a, const struct AVFrame *b, struct AVFrame *out);

// The same network asked only for the movement. `a` and `b` are RGB between 0 and 1, one plane
// after another, of the size it was opened for (sides that divide by 32). `out` gets five
// planes: for each point of the picture half-way, how far from it what is there lies in `a`
// (x, y) and in `b` (x, y), and how much of it to take from `a`. 0 when done. Closed as above.
void *bsv_flow_rife_open(int width, int height, const char *param, const void *model, size_t model_len, char *error,
                         int error_len);
int bsv_flow_rife_run(void *maker, const float *a, const float *b, float *out);

#endif
