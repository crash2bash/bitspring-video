// Pictures from the Mac's video decoder as the renderer's own textures: see vt_frames.h.
//
// The way there: Core Video makes a Metal texture over one plane of the picture's IOSurface,
// and MoltenVK takes a Metal texture as a Vulkan image (VK_EXT_metal_objects), which is what
// libplacebo draws from. Nothing is copied at any step.
#define VK_USE_PLATFORM_METAL_EXT

#import <CoreVideo/CoreVideo.h>
#import <Metal/Metal.h>
#import <VideoToolbox/VideoToolbox.h>

#include <stdlib.h>

#include "vt_frames.h"

struct bsv_vt {
    CVMetalTextureCacheRef cache;
};

// The Metal device underneath the Vulkan one: textures must be made on the same device that
// draws from them.
static id<MTLDevice> device_under(pl_vulkan vk)
{
    PFN_vkExportMetalObjectsEXT export =
        (PFN_vkExportMetalObjectsEXT) vk->get_proc_addr(vk->instance, "vkExportMetalObjectsEXT");
    if (!export)
        return nil;
    VkExportMetalDeviceInfoEXT device = { .sType = VK_STRUCTURE_TYPE_EXPORT_METAL_DEVICE_INFO_EXT };
    VkExportMetalObjectsInfoEXT objects = {
        .sType = VK_STRUCTURE_TYPE_EXPORT_METAL_OBJECTS_INFO_EXT,
        .pNext = &device,
    };
    export(vk->device, &objects);
    return device.mtlDevice;
}

bsv_vt *bsv_vt_open(pl_vulkan vk)
{
    if (!vk || !(vk->gpu->import_caps.tex & PL_HANDLE_MTL_TEX))
        return NULL;
    @autoreleasepool {
        id<MTLDevice> device = device_under(vk);
        if (!device)
            return NULL;
        bsv_vt *vt = calloc(1, sizeof(*vt));
        if (!vt)
            return NULL;
        if (CVMetalTextureCacheCreate(kCFAllocatorDefault, NULL, device, NULL, &vt->cache) != kCVReturnSuccess) {
            free(vt);
            return NULL;
        }
        return vt;
    }
}

void bsv_vt_close(bsv_vt *vt)
{
    if (!vt)
        return;
    if (vt->cache)
        CFRelease(vt->cache);
    free(vt);
}

void bsv_vt_tidy(bsv_vt *vt)
{
    if (vt)
        CVMetalTextureCacheFlush(vt->cache, 0);
}

// Planes are one or two numbers a point (brightness; the two of colour), of 8 or 16 bits.
static MTLPixelFormat metal_format(pl_fmt format)
{
    if (!format || format->type != PL_FMT_UNORM)
        return MTLPixelFormatInvalid;
    int depth = format->component_depth[0];
    if (format->num_components == 1)
        return depth == 8 ? MTLPixelFormatR8Unorm : depth == 16 ? MTLPixelFormatR16Unorm : MTLPixelFormatInvalid;
    if (format->num_components == 2)
        return depth == 8 ? MTLPixelFormatRG8Unorm : depth == 16 ? MTLPixelFormatRG16Unorm : MTLPixelFormatInvalid;
    return MTLPixelFormatInvalid;
}

bool bsv_vt_plane_map(bsv_vt *vt, pl_gpu gpu, void *pixel_buffer, int plane, pl_fmt format,
                      struct bsv_vt_plane *out)
{
    CVPixelBufferRef buffer = pixel_buffer;
    MTLPixelFormat wanted = metal_format(format);
    *out = (struct bsv_vt_plane) { 0 };
    if (!vt || !buffer || wanted == MTLPixelFormatInvalid || !CVPixelBufferGetIOSurface(buffer))
        return false;
    if (!CVPixelBufferIsPlanar(buffer) || (size_t) plane >= CVPixelBufferGetPlaneCount(buffer))
        return false;
    // The plane must be made of as many bytes a point as the texture reads, or it is some
    // other layout than the one the frame's description promised.
    size_t width = CVPixelBufferGetWidthOfPlane(buffer, plane);
    size_t height = CVPixelBufferGetHeightOfPlane(buffer, plane);
    size_t point = (size_t) format->num_components * format->component_depth[0] / 8;
    if (!width || !height || CVPixelBufferGetBytesPerRowOfPlane(buffer, plane) < width * point)
        return false;

    @autoreleasepool {
        CVMetalTextureRef held = NULL;
        if (CVMetalTextureCacheCreateTextureFromImage(kCFAllocatorDefault, vt->cache, buffer, NULL, wanted, width,
                                                      height, plane, &held) != kCVReturnSuccess || !held)
            return false;
        id<MTLTexture> texture = CVMetalTextureGetTexture(held);
        pl_tex tex = texture ? pl_tex_create(gpu, pl_tex_params(
            .w = (int) width,
            .h = (int) height,
            .format = format,
            .sampleable = true,
            .import_handle = PL_HANDLE_MTL_TEX,
            .shared_mem = { .handle = { .handle = (__bridge void *) texture } },
        )) : NULL;
        if (!tex) {
            CFRelease(held);
            return false;
        }
        out->tex = tex;
        out->held = held;
        return true;
    }
}

bool bsv_vt_field_map(bsv_vt *vt, pl_gpu gpu, void *pixel_buffer, struct bsv_vt_plane *out)
{
    CVPixelBufferRef buffer = pixel_buffer;
    *out = (struct bsv_vt_plane) { 0 };
    if (!vt || !buffer || !CVPixelBufferGetIOSurface(buffer) || CVPixelBufferIsPlanar(buffer)
        || CVPixelBufferGetPixelFormatType(buffer) != kCVPixelFormatType_TwoComponent16Half)
        return false;
    // Read between its points, as the drawing does.
    pl_fmt format = pl_find_fmt(gpu, PL_FMT_FLOAT, 2, 16, 16, PL_FMT_CAP_SAMPLEABLE | PL_FMT_CAP_LINEAR);
    size_t width = CVPixelBufferGetWidth(buffer), height = CVPixelBufferGetHeight(buffer);
    if (!format || !width || !height || CVPixelBufferGetBytesPerRow(buffer) < width * 4)
        return false;
    @autoreleasepool {
        CVMetalTextureRef held = NULL;
        if (CVMetalTextureCacheCreateTextureFromImage(kCFAllocatorDefault, vt->cache, buffer, NULL,
                                                      MTLPixelFormatRG16Float, width, height, 0, &held)
                != kCVReturnSuccess || !held)
            return false;
        id<MTLTexture> texture = CVMetalTextureGetTexture(held);
        pl_tex tex = texture ? pl_tex_create(gpu, pl_tex_params(
            .w = (int) width,
            .h = (int) height,
            .format = format,
            .sampleable = true,
            .import_handle = PL_HANDLE_MTL_TEX,
            .shared_mem = { .handle = { .handle = (__bridge void *) texture } },
        )) : NULL;
        if (!tex) {
            CFRelease(held);
            return false;
        }
        out->tex = tex;
        out->held = held;
        return true;
    }
}

void bsv_vt_plane_unmap(pl_gpu gpu, struct bsv_vt_plane *plane)
{
    // Only once the GPU has read the texture for the last time (see vt_release_retired in
    // bsv.c): kept memory is not memory the decoder leaves alone. A Metal texture does not
    // mark its buffer as in use, and the decoder's pool hands a buffer out again once
    // nothing but textures holds it; what is let go of below is what holds it.
    pl_tex_destroy(gpu, &plane->tex);
    if (plane->held)
        CFRelease((CVMetalTextureRef) plane->held);
    plane->held = NULL;
}

bool bsv_vt_decodes_av1(void)
{
    return VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1);
}
