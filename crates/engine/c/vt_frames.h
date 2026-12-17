// Pictures from the Mac's video decoder, shown from where they lie.
//
// VideoToolbox decodes into memory the GPU already has (an IOSurface). Each plane of such a
// picture is handed to the renderer as a texture over that same memory, so a picture is never
// copied out to the processor and back: for 4K at ten bits that is 25 MB a picture, twice.
#ifndef BSV_VT_FRAMES_H
#define BSV_VT_FRAMES_H

#include <stdbool.h>

#include <libplacebo/gpu.h>
#include <libplacebo/vulkan.h>

typedef struct bsv_vt bsv_vt;

void bsv_metal_prepare_layer(void *layer, bool sdr);

struct bsv_refresh;
bool bsv_refresh_wait(struct bsv_refresh **clock, uint32_t screen, double hz);
void bsv_refresh_close(struct bsv_refresh *clock);

// One plane of a picture as the renderer's texture, and what keeps it alive.
struct bsv_vt_plane {
    pl_tex tex;
    void *held; // a CVMetalTextureRef
};

// NULL when this graphics device cannot take a Metal texture as its own: pictures are then
// copied, as they are on the other systems.
bsv_vt *bsv_vt_open(pl_vulkan vk);
void bsv_vt_close(bsv_vt *vt);
// `pixel_buffer` is a CVPixelBufferRef (data[3] of a VideoToolbox frame); `format` is what
// the plane is to be read as. On success `out` holds a texture to be given back with
// bsv_vt_plane_unmap.
bool bsv_vt_plane_map(bsv_vt *vt, pl_gpu gpu, void *pixel_buffer, int plane, pl_fmt format,
                      struct bsv_vt_plane *out);
void bsv_vt_plane_unmap(pl_gpu gpu, struct bsv_vt_plane *plane);
// A field of movement (see motion.h: a CVPixelBufferRef of two 16-bit floats a point) as a
// texture, to be given back with bsv_vt_plane_unmap.
bool bsv_vt_field_map(bsv_vt *vt, pl_gpu gpu, void *pixel_buffer, struct bsv_vt_plane *out);
// Between pictures: let go of textures the cache keeps for buffers that are gone.
void bsv_vt_tidy(bsv_vt *vt);
// Whether this Mac's video decoder takes AV1 (those with an M3 or later do).
bool bsv_vt_decodes_av1(void);

#endif
