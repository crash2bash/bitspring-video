// See d3d_frames.h.
#define COBJMACROS
#define INITGUID
#include <initguid.h>

#include <d3d10.h>
#include <d3d11_1.h>
#include <dxgi1_4.h>

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_d3d11va.h>
#include <libavutil/mem.h>
#include <libavutil/time.h>

#include <libplacebo/colorspace.h>

#include "d3d_frames.h"
#include "motion.h"

static AVD3D11VADeviceContext *d3d_of(const AVBufferRef *device)
{
    return ((AVHWDeviceContext *) device->data)->hwctx;
}

static int even(int v)
{
    return (v + 1) & ~1;
}

// Textures of one picture each, which the renderer can read and the video processor as well.
static AVBufferRef *new_frames(AVBufferRef *device, enum AVPixelFormat kind, int width, int height)
{
    AVBufferRef *ref = av_hwframe_ctx_alloc(device);
    if (!ref)
        return NULL;
    AVHWFramesContext *frames = (AVHWFramesContext *) ref->data;
    frames->format = AV_PIX_FMT_D3D11;
    frames->sw_format = kind;
    frames->width = width;
    frames->height = height;
    // No number of them given: each is a texture by itself, made when there is none to spare.
    ((AVD3D11VAFramesContext *) frames->hwctx)->BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    if (av_hwframe_ctx_init(ref) < 0)
        av_buffer_unref(&ref);
    return ref;
}

static bool frames_fit(const AVBufferRef *ref, const AVBufferRef *device, enum AVPixelFormat kind, int width, int height)
{
    if (!ref)
        return false;
    const AVHWFramesContext *frames = (const AVHWFramesContext *) ref->data;
    return frames->device_ref->data == device->data && frames->sw_format == kind && frames->width == width
           && frames->height == height;
}

// ---- A glimpse of a picture -----------------------------------------------------------------
//
// How far an SDR picture's highlights are raised depends on the picture (bsv_frame_light), so
// some of its points have to come to the processor. Only the rows that are looked at do, two
// by two since 4:2:0 cannot be cut finer: 108 rows of a picture's 1080 or 2160. They are
// asked for as the picture is decoded and read when the renderer takes it in, several
// pictures later, by when they have long arrived.

#define GLIMPSE_MAGIC 0x627376676c696d70ull

struct glimpse {
    uint64_t magic;
    ID3D11DeviceContext *context;
    ID3D11Texture2D *rows;
    bool taken;
};

struct glimpse_kind {
    ID3D11Device *device;
    ID3D11DeviceContext *context;
    D3D11_TEXTURE2D_DESC desc;
};

static void glimpse_free(void *opaque, uint8_t *data)
{
    struct glimpse *g = (struct glimpse *) data;
    if (g->rows)
        ID3D11Texture2D_Release(g->rows);
    ID3D11DeviceContext_Release(g->context);
    av_free(g);
}

static AVBufferRef *glimpse_new(void *opaque, size_t size)
{
    const struct glimpse_kind *kind = opaque;
    struct glimpse *g = av_mallocz(sizeof(*g));
    if (!g)
        return NULL;
    g->magic = GLIMPSE_MAGIC;
    g->context = kind->context;
    ID3D11DeviceContext_AddRef(g->context);
    AVBufferRef *ref = NULL;
    if (SUCCEEDED(ID3D11Device_CreateTexture2D(kind->device, &kind->desc, NULL, &g->rows)))
        ref = av_buffer_create((uint8_t *) g, sizeof(*g), glimpse_free, NULL, 0);
    if (!ref)
        glimpse_free(NULL, (uint8_t *) g);
    return ref;
}

static void glimpse_kind_free(void *opaque)
{
    struct glimpse_kind *kind = opaque;
    ID3D11DeviceContext_Release(kind->context);
    ID3D11Device_Release(kind->device);
    av_free(kind);
}

static AVBufferPool *new_glimpses(AVD3D11VADeviceContext *hw, DXGI_FORMAT format, int width)
{
    struct glimpse_kind *kind = av_mallocz(sizeof(*kind));
    if (!kind)
        return NULL;
    kind->device = hw->device;
    kind->context = hw->device_context;
    kind->desc = (D3D11_TEXTURE2D_DESC) {
        .Width = even(width),
        .Height = 2 * BSV_GLIMPSE_ROWS,
        .MipLevels = 1,
        .ArraySize = 1,
        .Format = format,
        .SampleDesc = { .Count = 1 },
        .Usage = D3D11_USAGE_STAGING,
        .CPUAccessFlags = D3D11_CPU_ACCESS_READ,
    };
    ID3D11Device_AddRef(kind->device);
    ID3D11DeviceContext_AddRef(kind->context);
    AVBufferPool *pool = av_buffer_pool_init2(sizeof(struct glimpse), kind, glimpse_new, glimpse_kind_free);
    if (!pool)
        glimpse_kind_free(kind);
    return pool;
}

static struct glimpse *glimpse_of(const AVFrame *frame)
{
    const AVBufferRef *ref = frame->opaque_ref;
    // The movement found for a picture takes this place, and keeps what was there.
    if (ref && ref->size == sizeof(struct bsv_motion_tag)
        && ((const struct bsv_motion_tag *) ref->data)->magic == BSV_MOTION_MAGIC)
        ref = ((const struct bsv_motion_tag *) ref->data)->under;
    if (!ref || ref->size != sizeof(struct glimpse))
        return NULL;
    struct glimpse *g = (struct glimpse *) ref->data;
    return g->magic == GLIMPSE_MAGIC && g->taken ? g : NULL;
}

bool bsv_d3d_glimpse(const AVFrame *frame, AVFrame *rows)
{
    struct glimpse *g = glimpse_of(frame);
    if (!g || !frame->hw_frames_ctx)
        return false;
    D3D11_MAPPED_SUBRESOURCE map;
    if (FAILED(ID3D11DeviceContext_Map(g->context, (ID3D11Resource *) g->rows, 0, D3D11_MAP_READ, 0, &map)))
        return false;
    rows->format = ((const AVHWFramesContext *) frame->hw_frames_ctx->data)->sw_format;
    rows->width = frame->width;
    rows->height = frame->height;
    rows->color_range = frame->color_range;
    rows->data[0] = map.pData;
    rows->linesize[0] = (int) map.RowPitch;
    return true;
}

void bsv_d3d_glimpse_done(const AVFrame *frame)
{
    struct glimpse *g = glimpse_of(frame);
    if (g)
        ID3D11DeviceContext_Unmap(g->context, (ID3D11Resource *) g->rows, 0);
}

// ---- The decoder's side ---------------------------------------------------------------------

void bsv_d3d_shelf_clear(struct bsv_d3d_shelf *shelf)
{
    // Pictures still under way keep what they lie in.
    av_buffer_unref(&shelf->frames);
    av_buffer_pool_uninit(&shelf->glimpses);
}

AVFrame *bsv_d3d_put_aside(struct bsv_d3d_shelf *shelf, const AVFrame *hw, bool glimpse)
{
    if (hw->format != AV_PIX_FMT_D3D11 || !hw->hw_frames_ctx || hw->width <= 0 || hw->height <= 0)
        return NULL;
    const AVHWFramesContext *from = (const AVHWFramesContext *) hw->hw_frames_ctx->data;
    if (from->sw_format != AV_PIX_FMT_NV12 && from->sw_format != AV_PIX_FMT_P010)
        return NULL;
    if (!frames_fit(shelf->frames, from->device_ref, from->sw_format, hw->width, hw->height)) {
        bsv_d3d_shelf_clear(shelf);
        shelf->frames = new_frames(from->device_ref, from->sw_format, hw->width, hw->height);
        if (!shelf->frames)
            return NULL;
    }
    AVD3D11VADeviceContext *d3d = d3d_of(from->device_ref);
    AVFrame *out = av_frame_alloc();
    if (!out || av_hwframe_get_buffer(shelf->frames, out, 0) < 0 || av_frame_copy_props(out, hw) < 0) {
        av_frame_free(&out);
        return NULL;
    }
    out->width = hw->width;
    out->height = hw->height;

    av_buffer_unref(&out->opaque_ref);
    struct glimpse *g = NULL;
    if (glimpse) {
        if (!shelf->glimpses)
            shelf->glimpses = new_glimpses(
                d3d, from->sw_format == AV_PIX_FMT_P010 ? DXGI_FORMAT_P010 : DXGI_FORMAT_NV12, hw->width);
        if (shelf->glimpses && (out->opaque_ref = av_buffer_pool_get(shelf->glimpses))) {
            g = (struct glimpse *) out->opaque_ref->data;
            g->taken = false;
        }
    }

    ID3D11Resource *src = (ID3D11Resource *) hw->data[0], *dst = (ID3D11Resource *) out->data[0];
    UINT slice = (UINT) (intptr_t) hw->data[1];
    // The part with a picture in it: the decoder's surfaces are taller (1088 rows for 1080).
    D3D11_BOX box = { 0, 0, 0, (UINT) even(hw->width), (UINT) even(hw->height), 1 };
    d3d->lock(d3d->lock_ctx);
    ID3D11DeviceContext_CopySubresourceRegion(d3d->device_context, dst, 0, 0, 0, 0, src, slice, &box);
    for (int n = 0; g && n < BSV_GLIMPSE_ROWS; n++) {
        box.top = (UINT) bsv_glimpse_row(n, hw->height) & ~1u;
        box.bottom = box.top + 2;
        ID3D11DeviceContext_CopySubresourceRegion(d3d->device_context, (ID3D11Resource *) g->rows, 0, 0, 2 * n, 0, src,
                                                  slice, &box);
    }
    d3d->unlock(d3d->lock_ctx);
    if (g)
        g->taken = true;
    return out;
}

// ---- RTX Video ------------------------------------------------------------------------------
//
// NVIDIA's driver puts its networks for video behind Direct3D's video processor, as private
// settings of a stream: Super Resolution, which enlarges a picture and takes away what its
// compression left, and HDR, which gives an SDR picture highlights. The settings are not in
// NVIDIA's papers; Chromium and mpv use the same ones, and they are taken from there.

DEFINE_GUID(NV_PPE, 0xd43ce1b3, 0x1f4b, 0x48ac, 0xba, 0xee, 0xc3, 0xc2, 0x53, 0x75, 0xe6, 0xf7);
DEFINE_GUID(NV_TRUE_HDR, 0xfdd62bb4, 0x620b, 0x4fd7, 0x9a, 0xb3, 0x1e, 0x59, 0xd0, 0xd5, 0x44, 0xb3);

#define NVIDIA 0x10DE

// The two of BSV_RTX_*, counted.
#define EXTRAS 2

// A texture the video processor writes to, and the renderer's view of it.
struct made_tex {
    ID3D11Texture2D *tex;
    DXGI_FORMAT format;
    int width, height;
    pl_tex planes[2];
    bool busy;
};
#define MADE_KEPT 12

struct processor {
    ID3D11VideoProcessorEnumerator *kinds;
    ID3D11VideoProcessor *vp;
    int in_w, in_h, out_w, out_h;
};

struct bsv_d3d {
    pl_gpu gpu;
    AVBufferRef *device;
    void (*say)(int level, const char *message);
    ID3D11VideoContext1 *colours; // the calls that take a colour space by name
    int has;

    AVBufferRef *uploads;
    struct made_tex kept[MADE_KEPT];

    // Each of the two is a pass of its own with a processor of its own, and has another that
    // is never asked for anything: see "Does the driver do it?".
    struct {
        struct processor at_work, plain;
        enum { NOT_KNOWN, DOES, DOES_NOT } found;
        int alike; // how many times running the two came out the same
        int64_t next;
    } extra[EXTRAS];
    struct made_tex without;
    ID3D11Texture2D *read_back;
    D3D11_TEXTURE2D_DESC read_kind;
    int checking; // which of BSV_RTX_* is being looked into, 0 for none
    unsigned turn; // goes up when what was found changes
};

static void processor_free(struct processor *p)
{
    if (p->vp)
        ID3D11VideoProcessor_Release(p->vp);
    if (p->kinds)
        ID3D11VideoProcessorEnumerator_Release(p->kinds);
    memset(p, 0, sizeof(*p));
}

static bool processor_for(ID3D11VideoDevice *device, struct processor *p, int in_w, int in_h, int out_w, int out_h)
{
    if (p->vp && p->in_w == in_w && p->in_h == in_h && p->out_w == out_w && p->out_h == out_h)
        return true;
    processor_free(p);
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC desc = {
        .InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        .InputFrameRate = { 24, 1 },
        .InputWidth = in_w,
        .InputHeight = in_h,
        .OutputFrameRate = { 24, 1 },
        .OutputWidth = out_w,
        .OutputHeight = out_h,
        .Usage = D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    };
    if (FAILED(ID3D11VideoDevice_CreateVideoProcessorEnumerator(device, &desc, &p->kinds))
        || FAILED(ID3D11VideoDevice_CreateVideoProcessor(device, p->kinds, 0, &p->vp))) {
        processor_free(p);
        return false;
    }
    p->in_w = in_w, p->in_h = in_h, p->out_w = out_w, p->out_h = out_h;
    return true;
}

// ---- A small copy ---------------------------------------------------------------------------

struct bsv_d3d_small {
    AVBufferRef *device;
    struct processor p;
    ID3D11Texture2D *tex, *read;
    ID3D11VideoProcessorOutputView *view;
    int width, height;
    HANDLE timer;
};

void bsv_d3d_small_close(struct bsv_d3d_small *s)
{
    if (!s)
        return;
    if (s->view)
        ID3D11VideoProcessorOutputView_Release(s->view);
    if (s->tex)
        ID3D11Texture2D_Release(s->tex);
    if (s->read)
        ID3D11Texture2D_Release(s->read);
    processor_free(&s->p);
    if (s->timer)
        CloseHandle(s->timer);
    av_buffer_unref(&s->device);
    free(s);
}

static struct bsv_d3d_small *small_open(AVBufferRef *device, const AVFrame *frame, int width, int height)
{
    AVD3D11VADeviceContext *hw = d3d_of(device);
    struct bsv_d3d_small *s = calloc(1, sizeof(*s));
    if (!s)
        return NULL;
    s->device = av_buffer_ref(device);
    s->width = width;
    s->height = height;
    // A wait of half a millisecond, where the system has such a clock (Windows 10 1803).
    s->timer = CreateWaitableTimerExW(NULL, NULL, 0x00000002 /* high resolution */, TIMER_ALL_ACCESS);
    D3D11_TEXTURE2D_DESC desc = {
        .Width = (UINT) width,
        .Height = (UINT) height,
        .MipLevels = 1,
        .ArraySize = 1,
        .Format = DXGI_FORMAT_B8G8R8A8_UNORM,
        .SampleDesc = { .Count = 1 },
        .Usage = D3D11_USAGE_DEFAULT,
        .BindFlags = D3D11_BIND_RENDER_TARGET,
    };
    const D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC view = { .ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D };
    bool ok = s->device && processor_for(hw->video_device, &s->p, even(frame->width), even(frame->height), width, height)
              && SUCCEEDED(ID3D11Device_CreateTexture2D(hw->device, &desc, NULL, &s->tex))
              && SUCCEEDED(ID3D11VideoDevice_CreateVideoProcessorOutputView(hw->video_device, (ID3D11Resource *) s->tex,
                                                                            s->p.kinds, &view, &s->view));
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    ok = ok && SUCCEEDED(ID3D11Device_CreateTexture2D(hw->device, &desc, NULL, &s->read));
    if (!ok) {
        bsv_d3d_small_close(s);
        return NULL;
    }
    return s;
}

bool bsv_d3d_small_copy(struct bsv_d3d_small **small, const AVFrame *frame, int width, int height, float *rgb)
{
    if (frame->format != AV_PIX_FMT_D3D11 || !frame->hw_frames_ctx)
        return false;
    AVBufferRef *device = ((const AVHWFramesContext *) frame->hw_frames_ctx->data)->device_ref;
    AVD3D11VADeviceContext *hw = d3d_of(device);
    struct bsv_d3d_small *s = *small;
    if (s && (s->device->data != device->data || s->width != width || s->height != height
              || s->p.in_w != even(frame->width) || s->p.in_h != even(frame->height))) {
        bsv_d3d_small_close(s);
        s = *small = NULL;
    }
    if (!s && !(s = *small = small_open(device, frame, width, height)))
        return false;

    const D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC desc = {
        .ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D,
        .Texture2D = { .ArraySlice = (UINT) (intptr_t) frame->data[1] },
    };
    ID3D11VideoProcessorInputView *view = NULL;
    if (FAILED(ID3D11VideoDevice_CreateVideoProcessorInputView(hw->video_device, (ID3D11Resource *) frame->data[0],
                                                               s->p.kinds, &desc, &view)))
        return false;
    const D3D11_VIDEO_PROCESSOR_COLOR_SPACE from = {
        .YCbCr_Matrix = 1,
        .Nominal_Range = frame->color_range == AVCOL_RANGE_JPEG ? D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255
                                                                : D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235,
    };
    const D3D11_VIDEO_PROCESSOR_COLOR_SPACE to = { .Nominal_Range = D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255 };
    const RECT whole = { 0, 0, frame->width, frame->height };
    const D3D11_VIDEO_PROCESSOR_STREAM stream = { .Enable = TRUE, .pInputSurface = view };
    ID3D11DeviceContext *context = hw->device_context;
    ID3D11Resource *read = (ID3D11Resource *) s->read;
    hw->lock(hw->lock_ctx);
    ID3D11VideoContext_VideoProcessorSetStreamAutoProcessingMode(hw->video_context, s->p.vp, 0, FALSE);
    ID3D11VideoContext_VideoProcessorSetStreamColorSpace(hw->video_context, s->p.vp, 0, &from);
    ID3D11VideoContext_VideoProcessorSetOutputColorSpace(hw->video_context, s->p.vp, &to);
    ID3D11VideoContext_VideoProcessorSetStreamSourceRect(hw->video_context, s->p.vp, 0, TRUE, &whole);
    bool ok = SUCCEEDED(ID3D11VideoContext_VideoProcessorBlt(hw->video_context, s->p.vp, s->view, 0, 1, &stream));
    if (ok) {
        ID3D11DeviceContext_CopyResource(context, read, (ID3D11Resource *) s->tex);
        ID3D11DeviceContext_Flush(context);
    }
    hw->unlock(hw->lock_ctx);
    ID3D11VideoProcessorInputView_Release(view);
    if (!ok)
        return false;

    // Asked again and again rather than waited for: a call that waits keeps the renderer's
    // thread from the device for as long.
    D3D11_MAPPED_SUBRESOURCE map;
    const int64_t until = av_gettime_relative() + 500000;
    HRESULT hr;
    while ((hr = ID3D11DeviceContext_Map(context, read, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, &map))
               == DXGI_ERROR_WAS_STILL_DRAWING
           && av_gettime_relative() < until) {
        const LARGE_INTEGER soon = { .QuadPart = -5000 };
        if (s->timer && SetWaitableTimer(s->timer, &soon, 0, NULL, NULL, FALSE))
            WaitForSingleObject(s->timer, 20);
        else
            Sleep(1);
    }
    if (FAILED(hr))
        return false;
    const size_t points = (size_t) width * height;
    for (int y = 0; y < height; y++) {
        const uint8_t *row = (const uint8_t *) map.pData + (size_t) y * map.RowPitch;
        float *r = rgb + (size_t) y * width, *g = r + points, *b = g + points;
        for (int x = 0; x < width; x++) {
            b[x] = row[4 * x] * (1 / 255.f);
            g[x] = row[4 * x + 1] * (1 / 255.f);
            r[x] = row[4 * x + 2] * (1 / 255.f);
        }
    }
    ID3D11DeviceContext_Unmap(context, read, 0);
    return true;
}

// ---- What the driver has --------------------------------------------------------------------

// What the driver behind a device has.
static int extras_of(ID3D11Device *device, ID3D11DeviceContext *context)
{
    IDXGIDevice *dxgi = NULL;
    IDXGIAdapter *adapter = NULL;
    DXGI_ADAPTER_DESC desc = { 0 };
    if (SUCCEEDED(ID3D11Device_QueryInterface(device, &IID_IDXGIDevice, (void **) &dxgi))) {
        if (SUCCEEDED(IDXGIDevice_GetAdapter(dxgi, &adapter))) {
            IDXGIAdapter_GetDesc(adapter, &desc);
            IDXGIAdapter_Release(adapter);
        }
        IDXGIDevice_Release(dxgi);
    }
    if (desc.VendorId != NVIDIA)
        return 0;
    ID3D11VideoDevice *video = NULL;
    ID3D11VideoContext1 *calls = NULL;
    struct processor p = { 0 };
    int has = 0;
    if (SUCCEEDED(ID3D11Device_QueryInterface(device, &IID_ID3D11VideoDevice, (void **) &video))
        && SUCCEEDED(ID3D11DeviceContext_QueryInterface(context, &IID_ID3D11VideoContext1, (void **) &calls))
        && processor_for(video, &p, 640, 360, 1280, 720)) {
        UINT answer = 0;
        if (SUCCEEDED(ID3D11VideoContext1_VideoProcessorGetStreamExtension(calls, p.vp, 0, &NV_PPE, sizeof(answer), &answer))
            && answer)
            has |= BSV_RTX_SUPER_RESOLUTION;
        answer = 0;
        if (SUCCEEDED(ID3D11VideoContext1_VideoProcessorGetStreamExtension(calls, p.vp, 0, &NV_TRUE_HDR, sizeof(answer),
                                                                           &answer))
            && answer)
            has |= BSV_RTX_HDR;
    }
    processor_free(&p);
    if (calls)
        ID3D11VideoContext1_Release(calls);
    if (video)
        ID3D11VideoDevice_Release(video);
    return has;
}

int bsv_rtx_offered(void)
{
    HMODULE library = LoadLibraryW(L"d3d11.dll");
    PFN_D3D11_CREATE_DEVICE create =
        library ? (PFN_D3D11_CREATE_DEVICE) (void *) GetProcAddress(library, "D3D11CreateDevice") : NULL;
    ID3D11Device *device = NULL;
    ID3D11DeviceContext *context = NULL;
    int has = 0;
    if (create
        && SUCCEEDED(create(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL, 0, NULL, 0, D3D11_SDK_VERSION, &device, NULL, &context)))
        has = extras_of(device, context);
    if (context)
        ID3D11DeviceContext_Release(context);
    if (device)
        ID3D11Device_Release(device);
    // The library stays loaded: the renderer uses it as well.
    return has;
}

bsv_d3d *bsv_d3d_open(pl_gpu gpu, pl_d3d11 d3d, void (*say)(int level, const char *message))
{
    // BSV_COPY_PICTURES=1 goes back to a decoder with a device of its own and pictures copied
    // through the processor's memory, should a driver draw them wrong this way.
    const char *copy = getenv("BSV_COPY_PICTURES");
    if (d3d->software || (copy && *copy && *copy != '0'))
        return NULL;
    // The decoder's thread and the renderer's call the same device from now on.
    ID3D10Multithread *threads = NULL;
    if (FAILED(ID3D11Device_QueryInterface(d3d->device, &IID_ID3D10Multithread, (void **) &threads)))
        return NULL;
    ID3D10Multithread_SetMultithreadProtected(threads, TRUE);
    ID3D10Multithread_Release(threads);

    bsv_d3d *d = calloc(1, sizeof(*d));
    if (!d)
        return NULL;
    d->gpu = gpu;
    d->say = say;
    d->device = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA);
    if (!d->device) {
        free(d);
        return NULL;
    }
    d3d_of(d->device)->device = d3d->device;
    ID3D11Device_AddRef(d3d->device);
    // Fails where the device has no video decoder.
    if (av_hwdevice_ctx_init(d->device) < 0) {
        av_buffer_unref(&d->device);
        free(d);
        return NULL;
    }
    ID3D11DeviceContext *context = d3d_of(d->device)->device_context;
    if (SUCCEEDED(ID3D11DeviceContext_QueryInterface(context, &IID_ID3D11VideoContext1, (void **) &d->colours)))
        d->has = extras_of(d3d->device, context);
    return d;
}

static void made_tex_free(bsv_d3d *d, struct made_tex *t)
{
    for (int p = 0; p < 2; p++)
        pl_tex_destroy(d->gpu, &t->planes[p]);
    if (t->tex)
        ID3D11Texture2D_Release(t->tex);
    memset(t, 0, sizeof(*t));
}

void bsv_d3d_close(bsv_d3d *d)
{
    if (!d)
        return;
    for (int i = 0; i < MADE_KEPT; i++)
        made_tex_free(d, &d->kept[i]);
    made_tex_free(d, &d->without);
    if (d->read_back)
        ID3D11Texture2D_Release(d->read_back);
    for (int n = 0; n < EXTRAS; n++) {
        processor_free(&d->extra[n].at_work);
        processor_free(&d->extra[n].plain);
    }
    av_buffer_unref(&d->uploads);
    if (d->colours)
        ID3D11VideoContext1_Release(d->colours);
    av_buffer_unref(&d->device);
    free(d);
}

AVBufferRef *bsv_d3d_device(const bsv_d3d *d)
{
    return d ? d->device : NULL;
}

// The two planes of an NV12 or P010 texture for the renderer to read.
static bool wrap_planes(bsv_d3d *d, ID3D11Texture2D *tex, bool ten, int width, int height, pl_tex planes[2])
{
    for (int p = 0; p < 2; p++) {
        planes[p] = pl_d3d11_wrap(d->gpu, pl_d3d11_wrap_params(
            .tex = (ID3D11Resource *) tex,
            .fmt = p == 0 ? (ten ? DXGI_FORMAT_R16_UNORM : DXGI_FORMAT_R8_UNORM)
                          : (ten ? DXGI_FORMAT_R16G16_UNORM : DXGI_FORMAT_R8G8_UNORM),
            .w = p == 0 ? even(width) : even(width) / 2,
            .h = p == 0 ? even(height) : even(height) / 2,
        ));
        if (!planes[p]) {
            pl_tex_destroy(d->gpu, &planes[0]);
            return false;
        }
    }
    return true;
}

bool bsv_d3d_planes(bsv_d3d *d, const AVFrame *frame, pl_tex planes[2])
{
    if (!d || frame->format != AV_PIX_FMT_D3D11 || !frame->hw_frames_ctx || frame->data[1])
        return false;
    const AVHWFramesContext *frames = (const AVHWFramesContext *) frame->hw_frames_ctx->data;
    // Another device's picture (a decoder opened for itself) is not one this renderer can read.
    if (frames->device_ref->data != d->device->data)
        return false;
    return wrap_planes(d, (ID3D11Texture2D *) frame->data[0], frames->sw_format == AV_PIX_FMT_P010, frames->width,
                       frames->height, planes);
}

bool bsv_d3d_uploads(const AVFrame *frame)
{
    return frame->format == AV_PIX_FMT_NV12 || frame->format == AV_PIX_FMT_P010
           || ((frame->format == AV_PIX_FMT_YUV420P || frame->format == AV_PIX_FMT_YUV420P10)
               && frame->color_range != AVCOL_RANGE_JPEG);
}

// 4:2:0 with its two colours in planes of their own, as software decoders give it, put the way
// Direct3D has it: the two side by side, and ten bits at the upper end of sixteen.
static AVFrame *interleaved(const AVFrame *f)
{
    bool ten = f->format == AV_PIX_FMT_YUV420P10;
    AVFrame *out = av_frame_alloc();
    if (!out)
        return NULL;
    out->format = ten ? AV_PIX_FMT_P010 : AV_PIX_FMT_NV12;
    out->width = f->width;
    out->height = f->height;
    if (av_frame_get_buffer(out, 0) < 0 || av_frame_copy_props(out, f) < 0) {
        av_frame_free(&out);
        return NULL;
    }
    for (int y = 0; y < f->height; y++) {
        const uint8_t *from = f->data[0] + (ptrdiff_t) y * f->linesize[0];
        uint8_t *to = out->data[0] + (ptrdiff_t) y * out->linesize[0];
        if (!ten) {
            memcpy(to, from, f->width);
            continue;
        }
        for (int x = 0; x < f->width; x++)
            ((uint16_t *) to)[x] = (uint16_t) (((const uint16_t *) from)[x] << 6);
    }
    int cw = (f->width + 1) / 2, ch = (f->height + 1) / 2;
    for (int y = 0; y < ch; y++) {
        const uint8_t *u = f->data[1] + (ptrdiff_t) y * f->linesize[1];
        const uint8_t *v = f->data[2] + (ptrdiff_t) y * f->linesize[2];
        uint8_t *to = out->data[1] + (ptrdiff_t) y * out->linesize[1];
        for (int x = 0; x < cw; x++) {
            if (ten) {
                ((uint16_t *) to)[2 * x] = (uint16_t) (((const uint16_t *) u)[x] << 6);
                ((uint16_t *) to)[2 * x + 1] = (uint16_t) (((const uint16_t *) v)[x] << 6);
            } else {
                to[2 * x] = u[x];
                to[2 * x + 1] = v[x];
            }
        }
    }
    return out;
}

AVFrame *bsv_d3d_upload(bsv_d3d *d, const AVFrame *frame)
{
    if (!d || !bsv_d3d_uploads(frame))
        return NULL;
    AVFrame *made = NULL;
    if (frame->format == AV_PIX_FMT_YUV420P || frame->format == AV_PIX_FMT_YUV420P10) {
        if (!(made = interleaved(frame)))
            return NULL;
        frame = made;
    }
    if (!frames_fit(d->uploads, d->device, frame->format, frame->width, frame->height)) {
        av_buffer_unref(&d->uploads);
        d->uploads = new_frames(d->device, frame->format, frame->width, frame->height);
    }
    AVFrame *out = d->uploads ? av_frame_alloc() : NULL;
    if (out && (av_hwframe_get_buffer(d->uploads, out, 0) < 0 || av_hwframe_transfer_data(out, frame, 0) < 0
                || av_frame_copy_props(out, frame) < 0))
        av_frame_free(&out);
    av_frame_free(&made);
    return out;
}

static DXGI_COLOR_SPACE_TYPE space_of(const struct bsv_rtx_kind *kind)
{
    if (kind->light == BSV_RTX_FROM_PQ)
        return DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020;
    if (kind->light == BSV_RTX_FROM_HLG)
        return kind->full ? DXGI_COLOR_SPACE_YCBCR_FULL_GHLG_TOPLEFT_P2020
                          : DXGI_COLOR_SPACE_YCBCR_STUDIO_GHLG_TOPLEFT_P2020;
    switch (kind->matrix) {
    case 601: return kind->full ? DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601 : DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601;
    case 2020: return kind->full ? DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020 : DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020;
    default: return kind->full ? DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709 : DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;
    }
}

// One pass of the video processor: a picture of `in_w` by `in_h` into `out`, with `extra` (one
// of BSV_RTX_*, or 0) done to it.
static bool process(bsv_d3d *d, struct processor *p, ID3D11Texture2D *from, int in_w, int in_h,
                    DXGI_COLOR_SPACE_TYPE space, int extra, const struct made_tex *out)
{
    AVD3D11VADeviceContext *d3d = d3d_of(d->device);
    ID3D11VideoContext1 *c = d->colours;
    if (!processor_for(d3d->video_device, p, in_w, in_h, out->width, out->height))
        return false;
    ID3D11VideoProcessorInputView *in = NULL;
    ID3D11VideoProcessorOutputView *into = NULL;
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC in_desc = { .ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D };
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC into_desc = { .ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D };
    bool ok = SUCCEEDED(ID3D11VideoDevice_CreateVideoProcessorInputView(d3d->video_device, (ID3D11Resource *) from,
                                                                        p->kinds, &in_desc, &in))
              && SUCCEEDED(ID3D11VideoDevice_CreateVideoProcessorOutputView(d3d->video_device, (ID3D11Resource *) out->tex,
                                                                            p->kinds, &into_desc, &into));
    if (ok) {
        RECT all = { 0, 0, in_w, in_h }, to = { 0, 0, out->width, out->height };
        struct { UINT version, method, on; } sharper = { 1, 2, 1 }, brighter = { 4, 3, 1 };
        // Super Resolution is told BT.709 of every picture, and gives back what it was given. Told
        // the truth, the driver turns the picture into BT.709, does its work and turns it back
        // wrong: BT.601's pure red came out as 231, BT.2020's as 238, where 255 went in and 250
        // came back under the false name (RTX 5080, 2026-12-29).
        bool same = out->format != DXGI_FORMAT_R10G10B10A2_UNORM;
        if (same) {
            bool full = space == DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601
                        || space == DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709
                        || space == DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020
                        || space == DXGI_COLOR_SPACE_YCBCR_FULL_GHLG_TOPLEFT_P2020;
            space = full ? DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709 : DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;
        }
        d3d->lock(d3d->lock_ctx);
        ID3D11VideoContext1_VideoProcessorSetStreamFrameFormat(c, p->vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
        // The driver's other improvements (edges, noise, contrast) are nobody's choice here.
        ID3D11VideoContext1_VideoProcessorSetStreamAutoProcessingMode(c, p->vp, 0, FALSE);
        ID3D11VideoContext1_VideoProcessorSetStreamSourceRect(c, p->vp, 0, TRUE, &all);
        ID3D11VideoContext1_VideoProcessorSetStreamDestRect(c, p->vp, 0, TRUE, &to);
        ID3D11VideoContext1_VideoProcessorSetOutputTargetRect(c, p->vp, TRUE, &to);
        ID3D11VideoContext1_VideoProcessorSetStreamColorSpace1(c, p->vp, 0, space);
        ID3D11VideoContext1_VideoProcessorSetOutputColorSpace1(
            c, p->vp, same ? space : DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
        if (extra == BSV_RTX_SUPER_RESOLUTION)
            ID3D11VideoContext1_VideoProcessorSetStreamExtension(c, p->vp, 0, &NV_PPE, sizeof(sharper), &sharper);
        if (extra == BSV_RTX_HDR)
            ID3D11VideoContext1_VideoProcessorSetStreamExtension(c, p->vp, 0, &NV_TRUE_HDR, sizeof(brighter), &brighter);
        D3D11_VIDEO_PROCESSOR_STREAM stream = { .Enable = TRUE, .pInputSurface = in };
        ok = SUCCEEDED(ID3D11VideoContext1_VideoProcessorBlt(c, p->vp, into, 0, 1, &stream));
        d3d->unlock(d3d->lock_ctx);
    }
    if (into)
        ID3D11VideoProcessorOutputView_Release(into);
    if (in)
        ID3D11VideoProcessorInputView_Release(in);
    return ok;
}

// Have `t` be a texture of this kind and size, for the video processor to write to.
static bool made_tex_for(bsv_d3d *d, struct made_tex *t, DXGI_FORMAT format, int width, int height)
{
    if (t->tex && t->format == format && t->width == width && t->height == height)
        return true;
    made_tex_free(d, t);
    D3D11_TEXTURE2D_DESC desc = {
        .Width = width,
        .Height = height,
        .MipLevels = 1,
        .ArraySize = 1,
        .Format = format,
        .SampleDesc = { .Count = 1 },
        .Usage = D3D11_USAGE_DEFAULT,
        .BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
    };
    if (FAILED(ID3D11Device_CreateTexture2D(d3d_of(d->device)->device, &desc, NULL, &t->tex)))
        return false;
    t->format = format, t->width = width, t->height = height;
    return true;
}

int bsv_rtx_has(const bsv_d3d *d)
{
    return d ? d->has : 0;
}

// A texture of this kind that nothing is drawn from: one there is, or a new one.
static struct made_tex *spare_tex(bsv_d3d *d, DXGI_FORMAT format, int width, int height)
{
    struct made_tex *t = NULL;
    for (int i = 0; i < MADE_KEPT; i++) {
        struct made_tex *k = &d->kept[i];
        if (k->busy)
            continue;
        if (!t)
            t = k;
        if (k->tex && k->format == format && k->width == width && k->height == height) {
            t = k;
            break;
        }
    }
    if (!t || !made_tex_for(d, t, format, width, height))
        return NULL;
    t->busy = true;
    return t;
}

static bool view_tex(bsv_d3d *d, struct made_tex *t)
{
    if (t->planes[0])
        return true;
    if (t->format != DXGI_FORMAT_R10G10B10A2_UNORM)
        return wrap_planes(d, t->tex, t->format == DXGI_FORMAT_P010, t->width, t->height, t->planes);
    t->planes[0] = pl_d3d11_wrap(d->gpu, pl_d3d11_wrap_params(.tex = (ID3D11Resource *) t->tex));
    return t->planes[0] != NULL;
}

void bsv_rtx_unmake(bsv_d3d *d, struct bsv_rtx_made *made)
{
    // What is drawn from it was asked of the card before anything can be written over it: the
    // card does what it is asked in order.
    struct made_tex *t = made->held;
    if (t)
        t->busy = false;
    memset(made, 0, sizeof(*made));
}

// ---- Does the driver do it? -----------------------------------------------------------------
//
// The driver answers every request with success. Whether the picture is any different depends
// on more: RTX Video can be switched off in NVIDIA's own settings, and Super Resolution is given
// to one video processor at a time, of all the programs there are. Measured on an RTX 5080 on
// 2026-12-29: with a video playing in Chrome the very calls that had worked gave the picture a
// plain enlargement, to the last bit, and worked again when that video was over; and of two
// processors in this one program, asked by turns, each took it from the other. Shown as if it
// had worked, such a picture would be worse than the renderer's own. So a picture is now and
// then made a second time by a processor that is asked for nothing, and the two are compared.
//
// Super Resolution not done is the plain enlargement itself. HDR not done is not the plain
// picture (that one keeps its SDR numbers under an HDR name) but a plain translation of it:
// gamma 2.2, with white at some brightness (240 cd/m² there). That is one curve times one
// number, and what the network makes is not: of near-black it made 128 of 1023 where the curve
// goes to 103, of white 769 where it goes to 612, though the two are within 5 of each other
// from a third to two thirds of the way.

#define STRIPS 16           // places down the picture that are compared, two rows each
#define SURE_AFTER 3        // comparisons alike before the driver is said not to do it
#define LOOK_SOON 250000    // µs until the next one, before it is known
#define LOOK_AGAIN 2000000  // and after

static void copy_strips(bsv_d3d *d, const struct made_tex *t, int place)
{
    AVD3D11VADeviceContext *d3d = d3d_of(d->device);
    for (int n = 0; n < STRIPS; n++) {
        UINT y = (UINT) ((int64_t) (2 * n + 1) * t->height / (2 * STRIPS)) & ~1u;
        D3D11_BOX box = { 0, y, 0, (UINT) t->width, y + 2, 1 };
        ID3D11DeviceContext_CopySubresourceRegion(d3d->device_context, (ID3D11Resource *) d->read_back, 0, 0,
                                                  2 * (place * STRIPS + n), 0, (ID3D11Resource *) t->tex, 0, &box);
    }
}

// Send for both versions of a picture: `with` as it was made, and one made plainly now.
static bool check_begin(bsv_d3d *d, int n, ID3D11Texture2D *from, int in_w, int in_h, DXGI_COLOR_SPACE_TYPE space,
                        const struct made_tex *with)
{
    if (!made_tex_for(d, &d->without, with->format, with->width, with->height))
        return false;
    D3D11_TEXTURE2D_DESC desc = {
        .Width = with->width,
        .Height = 4 * STRIPS,
        .MipLevels = 1,
        .ArraySize = 1,
        .Format = with->format,
        .SampleDesc = { .Count = 1 },
        .Usage = D3D11_USAGE_STAGING,
        .CPUAccessFlags = D3D11_CPU_ACCESS_READ,
    };
    if (!d->read_back || memcmp(&desc, &d->read_kind, sizeof(desc))) {
        if (d->read_back)
            ID3D11Texture2D_Release(d->read_back);
        d->read_back = NULL;
        if (FAILED(ID3D11Device_CreateTexture2D(d3d_of(d->device)->device, &desc, NULL, &d->read_back)))
            return false;
        d->read_kind = desc;
    }
    if (!process(d, &d->extra[n].plain, from, in_w, in_h, space, 0, &d->without))
        return false;
    copy_strips(d, with, 0);
    copy_strips(d, &d->without, 1);
    d->checking = 1 << n;
    return true;
}

// What one look at a picture says: whether the driver had a hand in it, and if not, whether
// it would have shown on this picture. A black or an even one comes out the same regardless.
struct seen {
    bool done, telling;
};

static int luma_at(const uint8_t *row, int x, DXGI_FORMAT format)
{
    return format == DXGI_FORMAT_P010 ? ((const uint16_t *) row)[x] >> 6 : row[x] << 2;
}

static struct seen look_for_detail(const D3D11_MAPPED_SUBRESOURCE *map, const D3D11_TEXTURE2D_DESC *kind)
{
    long points = 0, changed = 0, rough = 0;
    for (int y = 0; y < 2 * STRIPS; y++) {
        const uint8_t *with = (const uint8_t *) map->pData + (size_t) y * map->RowPitch;
        const uint8_t *without = with + (size_t) 2 * STRIPS * map->RowPitch;
        for (int x = 1; x < (int) kind->Width; x++) {
            int a = luma_at(with, x, kind->Format), b = luma_at(without, x, kind->Format);
            points++;
            changed += abs(a - b) > 2;
            rough += abs(b - luma_at(without, x - 1, kind->Format)) > 8;
        }
    }
    return (struct seen) { .done = changed > points / 200, .telling = rough > points / 200 };
}

static int by_size(const void *a, const void *b)
{
    float x = *(const float *) a, y = *(const float *) b;
    return (x > y) - (x < y);
}

static struct seen look_for_light(const D3D11_MAPPED_SUBRESOURCE *map, const D3D11_TEXTURE2D_DESC *kind)
{
    enum { ACROSS = 256 };
    static const float to_green[3] = { 0.0691f, 0.9195f, 0.0114f }; // BT.709 to BT.2020
    float plain[2 * STRIPS * ACROSS], made[2 * STRIPS * ACROSS], times[2 * STRIPS * ACROSS];
    int points = 0, dark = 0, middle = 0, bright = 0, off = 0;
    for (int y = 0; y < 2 * STRIPS; y++) {
        const uint8_t *with = (const uint8_t *) map->pData + (size_t) y * map->RowPitch;
        const uint8_t *without = with + (size_t) 2 * STRIPS * map->RowPitch;
        for (int i = 0; i < ACROSS; i++) {
            int x = (int) ((int64_t) i * kind->Width / ACROSS);
            uint32_t a = ((const uint32_t *) with)[x], b = ((const uint32_t *) without)[x];
            float light = 0;
            for (int n = 0; n < 3; n++)
                light += to_green[n] * powf((float) (b >> (10 * n) & 1023) / 1023, 2.2f);
            float level = powf(light, 1 / 2.2f);
            if (level < 0.03f)
                continue;
            dark += level < 0.12f;
            middle += level > 0.2f && level < 0.6f;
            bright += level > 0.75f;
            made[points] = (float) (a >> 10 & 1023) / 1023;
            plain[points] = light;
            times[points] = pl_hdr_rescale(PL_HDR_PQ, PL_HDR_NITS, made[points]) / light;
            points++;
        }
    }
    if (points < STRIPS * ACROSS / 8)
        return (struct seen) { 0 };
    qsort(times, points, sizeof(times[0]), by_size);
    float usual = times[points / 2];
    for (int i = 0; i < points; i++)
        off += fabsf(pl_hdr_rescale(PL_HDR_NITS, PL_HDR_PQ, plain[i] * usual) - made[i]) > 8.0f / 1023;
    int some = points / 20;
    return (struct seen) { .done = off > points / 30, .telling = middle > some && (dark > some || bright > some) };
}

static void check_end(bsv_d3d *d)
{
    ID3D11DeviceContext *context = d3d_of(d->device)->device_context;
    D3D11_MAPPED_SUBRESOURCE map;
    HRESULT hr = ID3D11DeviceContext_Map(context, (ID3D11Resource *) d->read_back, 0, D3D11_MAP_READ,
                                         D3D11_MAP_FLAG_DO_NOT_WAIT, &map);
    if (hr == DXGI_ERROR_WAS_STILL_DRAWING)
        return;
    int n = d->checking == BSV_RTX_HDR;
    d->checking = 0;
    d->extra[n].next = av_gettime_relative() + LOOK_AGAIN;
    if (FAILED(hr))
        return;
    struct seen seen = n ? look_for_light(&map, &d->read_kind) : look_for_detail(&map, &d->read_kind);
    ID3D11DeviceContext_Unmap(context, (ID3D11Resource *) d->read_back, 0);

    const char *name = n ? "RTX Video HDR" : "RTX Video Super Resolution";
    char text[256];
    int found = d->extra[n].found;
    if (seen.done) {
        d->extra[n].alike = 0;
        d->extra[n].found = DOES;
    } else if (seen.telling) {
        if (++d->extra[n].alike >= SURE_AFTER)
            d->extra[n].found = DOES_NOT;
        else
            d->extra[n].next = av_gettime_relative() + LOOK_SOON;
    } else if (found == NOT_KNOWN) {
        d->extra[n].next = av_gettime_relative() + LOOK_SOON;
    }
    if ((int) d->extra[n].found == found)
        return;
    d->turn++;
    if (d->extra[n].found == DOES)
        snprintf(text, sizeof(text), "%s is at work", name);
    else
        snprintf(text, sizeof(text),
                 "%s was asked for and the driver leaves pictures as they are: another program is playing video, or it "
                 "is off in the NVIDIA app. The player's own way is used until it works",
                 name);
    d->say(d->extra[n].found == DOES ? 3 : 2, text);
}

bool bsv_rtx_make(bsv_d3d *d, const AVFrame *frame, const struct bsv_rtx_kind *kind, int wanted, int width, int height,
                  bool on_screen, struct bsv_rtx_made *out)
{
    width = even(width), height = even(height);
    wanted &= bsv_rtx_has(d);
    if (out->wanted == wanted && out->width == width && out->height == height && d && out->turn == d->turn)
        return out->did != 0;
    bsv_rtx_unmake(d, out);
    if (!wanted || frame->format != AV_PIX_FMT_D3D11 || !frame->hw_frames_ctx)
        return false;
    if (d->checking)
        check_end(d);
    out->wanted = wanted, out->width = width, out->height = height;

    const AVHWFramesContext *frames = (const AVHWFramesContext *) frame->hw_frames_ctx->data;
    DXGI_COLOR_SPACE_TYPE space = space_of(kind);
    ID3D11Texture2D *from = (ID3D11Texture2D *) frame->data[0];
    int in_w = even(frame->width), in_h = even(frame->height);
    struct made_tex *last = NULL;
    for (int n = 0; n < EXTRAS; n++) {
        int extra = 1 << n;
        if (!(wanted & extra))
            continue;
        bool look = on_screen && !d->checking && av_gettime_relative() >= d->extra[n].next;
        if (d->extra[n].found == DOES_NOT && !look)
            continue;
        struct made_tex *t = extra == BSV_RTX_HDR
            ? spare_tex(d, DXGI_FORMAT_R10G10B10A2_UNORM, in_w, in_h) // the only kind the driver makes HDR in
            : spare_tex(d, frames->sw_format == AV_PIX_FMT_P010 ? DXGI_FORMAT_P010 : DXGI_FORMAT_NV12, width, height);
        if (!t)
            continue;
        if (!view_tex(d, t) || !process(d, &d->extra[n].at_work, from, in_w, in_h, space, extra, t)) {
            // Not a picture the video processor takes.
            t->busy = false;
            continue;
        }
        if (look && !check_begin(d, n, from, in_w, in_h, space, t))
            d->extra[n].next = av_gettime_relative() + LOOK_AGAIN;
        if (d->extra[n].found == DOES_NOT) {
            t->busy = false; // made to be looked at only
            continue;
        }
        if (last)
            last->busy = false; // read by the pass just asked for, before anything is put there
        last = t;
        from = t->tex, in_w = t->width, in_h = t->height;
        out->did |= extra;
    }
    out->turn = d->turn;
    if (last) {
        out->held = last;
        out->planes[0] = last->planes[0];
        out->planes[1] = last->planes[1];
        out->made_width = last->width;
        out->made_height = last->height;
    }
    return out->did != 0;
}
