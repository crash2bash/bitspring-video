// SDR made HDR: the picture as it was graded, with its highlights given the room an HDR
// display has above white.
//
// Everything up to a knee is left exactly where SDR puts it: faces, walls and skies keep their
// brightness. Only what lies above the knee rises, up to a peak chosen for each picture from
// what the picture is like, so that a lamp in a dark room shines and a page of white does not.
#ifndef BSV_EXPAND_H
#define BSV_EXPAND_H

#ifdef __cplusplus
extern "C" {
#endif

// What a picture's light is like, from a sparse look at it. Signal levels: 0 black, 1 white.
struct bsv_light {
    float mean;   // the average level
    float bright; // the part of the picture at or above BSV_EXPAND_KNEE
    float top;    // the part of it close to white, where SDR has cut highlights off
};

// The level above which SDR holds highlights rather than surfaces: just over where skin and
// most of a scene lie (ITU-R BT.2446 puts its own at 78 to 80 percent).
#define BSV_EXPAND_KNEE 0.75f

// Looks at a decoded picture. Returns 1 and fills `out`, or 0 when the picture is not one
// whose levels can be read here (it lives in a decoder's memory, or is not luma and chroma).
int bsv_frame_light(const void *avframe, struct bsv_light *out);

// The curve itself, in cd/m²: `nits` of a picture whose white is `white`, with highlights from
// the level `knee` up raised so that white becomes `peak`. Below the knee, `nits` unchanged.
float bsv_expand_nits(float nits, float white, float knee, float peak);

#ifdef __cplusplus
}
#endif

#endif
