// Pictures from the Mac's video decoder as the renderer's own textures: see vt_frames.h.
//
// The way there: Core Video makes a Metal texture over one plane of the picture's IOSurface,
// and MoltenVK takes a Metal texture as a Vulkan image (VK_EXT_metal_objects), which is what
// libplacebo draws from. Nothing is copied at any step.
#define VK_USE_PLATFORM_METAL_EXT

#import <CoreVideo/CoreVideo.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#import <VideoToolbox/VideoToolbox.h>

#include <stdlib.h>

#include "vt_frames.h"

// The swapchain carries encoded PQ/HLG or SDR. For HDR, MoltenVK puts the
// signal's HDR10 metadata on the layer (CAEDRMetadata), and it is left there:
// with it macOS puts HDR's reference white, 203 cd/m² of the signal, at its own
// white, as its own players do; without it, 100 cd/m², and the whole picture is
// at twice the light. Measured in a capture of the window, 1.0 = the system's
// white, PQ patches of 100, 203 and 1000 cd/m²: QuickTime Player 0.734, 1.008
// and 2.01; this player with the metadata 0.733, 1.005 and 1.99, without it
// 0.998, 1.361 and 2.70. HLG passed on as HLG is the same: levels of 50%, 75%
// and 100% read 0.539, 1.006 and 2.006 in QuickTime Player, 0.538, 1.003 and
// 2.000 here with the metadata, and 0.999, 1.651 and 2.912 without.
//
// The metadata survives a switch to SDR on the same layer, where it darkens
// the picture: for SDR it is taken off.
void bsv_metal_prepare_layer(void *layer, bool sdr)
{
    CAMetalLayer *metal = (__bridge CAMetalLayer *)layer;
    if (sdr && metal.EDRMetadata)
        metal.EDRMetadata = nil;
    // MoltenVK also enables EDR for wide-gamut Display P3, even when
    // the player has already mapped an HDR movie down to SDR.
    if (sdr && metal.wantsExtendedDynamicRangeContent)
        metal.wantsExtendedDynamicRangeContent = NO;
}

// A render thread has no AppKit run loop. Core Video can drive it directly
// for a specific CGDirectDisplayID without waiting on the main thread (which
// may itself be joining the renderer). The callback retains only the semaphore.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
struct bsv_refresh {
    uint32_t screen;
    CVDisplayLinkRef link;
    void *tick;
};

void bsv_refresh_close(struct bsv_refresh *clock)
{
    if (!clock)
        return;
    if (clock->link) {
        CVDisplayLinkStop(clock->link);
        CVDisplayLinkRelease(clock->link);
    }
    if (clock->tick)
        CFRelease(clock->tick);
    free(clock);
}

bool bsv_refresh_wait(struct bsv_refresh **slot, uint32_t screen, double hz)
{
    if (*slot && (*slot)->screen != screen) {
        bsv_refresh_close(*slot);
        *slot = NULL;
    }
    if (!screen)
        return false;
    if (!*slot) {
        struct bsv_refresh *clock = *slot = calloc(1, sizeof(*clock));
        if (!clock)
            return false;
        clock->screen = screen;
        // A failure leaves this screen on ordinary swapchain pacing.
        if (CVDisplayLinkCreateWithCGDisplay(screen, &clock->link) != kCVReturnSuccess)
            return false;
        dispatch_semaphore_t tick = dispatch_semaphore_create(0);
        CVReturn result = CVDisplayLinkSetOutputHandler(clock->link,
            ^CVReturn(CVDisplayLinkRef link, const CVTimeStamp *now, const CVTimeStamp *out,
                      CVOptionFlags flags, CVOptionFlags *flagsOut) {
                dispatch_semaphore_signal(tick);
                return kCVReturnSuccess;
            });
        if (result != kCVReturnSuccess || CVDisplayLinkStart(clock->link) != kCVReturnSuccess)
            return false;
        clock->tick = (__bridge_retained void *)tick;
    }
    if (!(*slot)->tick)
        return false;
    dispatch_semaphore_t tick = (__bridge dispatch_semaphore_t)(*slot)->tick;
    // Never replay missed ticks after a slow frame or display sleep.
    while (dispatch_semaphore_wait(tick, DISPATCH_TIME_NOW) == 0) {}
    if (dispatch_semaphore_wait(tick, dispatch_time(DISPATCH_TIME_NOW, 3e9 / hz))) {
        CVDisplayLinkStop((*slot)->link);
        CFRelease((*slot)->tick);
        (*slot)->tick = NULL;
        return false;
    }
    return true;
}
#pragma clang diagnostic pop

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
