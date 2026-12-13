// How the picture moves from one frame of a video to the next, and what is drawn from it.
//
// Two halves, on two threads. Where the video is decoded, a maker looks at each picture as it
// arrives and finds, for every part of it, where that part was in the picture before and
// where the parts of the picture before have gone (a field of movement each way). It leaves
// the two fields with the picture. Where the video is drawn, the renderer finds them there
// and, for a refresh of the display that falls between the two pictures, draws the picture
// of that very moment: each part moved as far along its way as the time that has passed.
//
// The picture itself is never taken off the graphics card for this, and never made 8-bit or
// small: the fields are found on a small copy, and the drawing moves the picture's own
// points, of whatever size and depth they are. See bsv.c for the drawing.
#ifndef BSV_MOTION_H
#define BSV_MOTION_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct AVFrame;

// What the maker leaves with a picture (in AVFrame.opaque_ref).
#define BSV_MOTION_MAGIC 0x6273766d6f766564ull
struct bsv_motion_tag {
    uint64_t magic;  // BSV_MOTION_MAGIC: the buffer is one of these
    uint64_t serial; // this picture's number, from 1; 0 is no picture
    uint64_t from;   // the picture the fields start from: the one before, or 0 for no fields
    // The fields, as the system holds them (CVPixelBufferRef on Apple systems): two numbers a
    // point, 16-bit floats, in points of the field itself. `forward` says, at a point of the
    // picture before, how far what is there moves by this picture; `backward`, at a point of
    // this picture, how far what is there is from where it was.
    void *forward, *backward;
    int width, height; // of the fields
    int64_t pts;       // the picture's time as its frame has it, for whoever checks the drawing
};

enum {
    BSV_MOTION_FOUND = 1,
    BSV_MOTION_NONE = 0,      // a first picture, another shot, or movement that could not be followed
    BSV_MOTION_FAILED = -1,
    BSV_MOTION_UNSUITED = -2, // not a kind of picture the maker can read
};

// The system's finder of movement (VideoToolbox's optical flow, macOS 15.4 and later).
void *bsv_motion_vt_open(char *error, int error_len);
void bsv_motion_vt_close(void *maker);
// Take the next picture of the video: number it, and unless it is `fresh` (does not follow
// the picture before: the first, or the one after a seek) find the movement from the one
// before. `astray` is the share of the picture whose movement could not be followed there
// and back, and `apart` how unlike the two pictures still are once moved by it (0 to 1).
int bsv_motion_vt_note(void *maker, struct AVFrame *frame, bool fresh, float *astray, float *apart);

#endif
