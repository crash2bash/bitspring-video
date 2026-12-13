// The movement between neighbouring pictures, found by the system: VideoToolbox's optical
// flow (macOS 15.4 and later). See motion.h.
//
// What it takes and gives was found by trying on 2026-12-11 (an M4 Max, macOS 27.2): RGB in
// 16-bit floats only, and for a picture 960 points wide or wider a field 240 points wide,
// whatever the picture's size; a 3840x2160 picture gets a 480x270 field and takes three times
// as long, for no better a result once the field is used. So every picture is handed over as
// a copy of 960x540, stretched to that shape if it has another: the field then always covers
// the picture exactly, at 240x135, and takes about 12 ms. On a film's frames (Tears of
// Steel, every second one left out and made again) a picture drawn from this field came as
// near the truth as the system's own maker of whole pictures and as RIFE 4.6 did: 33.7 dB
// against 34.0 and 34.3, and by VMAF 75 against 75 and 80.
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <VideoToolbox/VideoToolbox.h>

#include <libavutil/buffer.h>
#include <libavutil/frame.h>
#include <libavutil/hwcontext.h>
#include <libavutil/pixdesc.h>

#include "motion.h"

enum { SMALL_W = 960, SMALL_H = 540 };

// Past this share of the picture not found again when followed there and back, the two
// pictures are not one scene moving: a cut, a flash, or movement beyond following. Measured
// on the film above: 0.17 at most where the picture drawn from the field was nearer the
// truth than the two pictures mixed, and 0.41 at least where it was not.
static const float ASTRAY_MOST = 0.30f;
// Past this mean difference of brightness once moved (see `unlike`), another shot: on
// Tears of Steel with every second picture left out (2026-12-13), 0.038 at most between
// two pictures of one shot (the credits rolling by 0.022), and 0.050 and 0.070 for two of
// the three cuts that the fields alone took for one shot (the third, 0.032, still is). A
// shot that grows lighter or darker as a whole (a flash, a fade) is shown as it is too,
// which is what it would be without any of this.
static const float UNLIKE_MOST = 0.045f;

API_AVAILABLE(macos(15.4))
@interface BSVMotion : NSObject
@property(nonatomic, strong) VTFrameProcessor *processor;
@property(nonatomic, strong) NSDictionary *sourceAttributes;
@property(nonatomic, strong) NSDictionary *fieldAttributes;
@end

@implementation BSVMotion {
  @public
    VTPixelTransferSessionRef _transfer;
    CVPixelBufferRef _previous; // the small copy of the picture before
    uint64_t _serial;
    OSType _fieldFormat;
    int _fieldW, _fieldH;
    bool _followed; // the last picture's movement was asked of the system, so this one follows on
    bool _transferFailed;
}

- (void)dealloc
{
    [_processor endSession];
    CVPixelBufferRelease(_previous);
    if (_transfer) {
        VTPixelTransferSessionInvalidate(_transfer);
        CFRelease(_transfer);
    }
}
@end

static void say(char *error, int error_len, NSString *text)
{
    if (error && error_len > 0)
        snprintf(error, error_len, "%s", text.UTF8String);
}

static CVPixelBufferRef new_buffer(NSDictionary *wanted, OSType format, int w, int h)
{
    NSMutableDictionary *attributes = [wanted mutableCopy] ?: [NSMutableDictionary dictionary];
    attributes[(id) kCVPixelBufferIOSurfacePropertiesKey] = @{};
    attributes[(id) kCVPixelBufferMetalCompatibilityKey] = @YES;
    // The processor's own wishes name a size and a kind too; ours are the ones asked for here.
    [attributes removeObjectForKey:(id) kCVPixelBufferWidthKey];
    [attributes removeObjectForKey:(id) kCVPixelBufferHeightKey];
    [attributes removeObjectForKey:(id) kCVPixelBufferPixelFormatTypeKey];
    CVPixelBufferRef buffer = NULL;
    CVPixelBufferCreate(kCFAllocatorDefault, w, h, format, (__bridge CFDictionaryRef) attributes, &buffer);
    return buffer;
}

void *bsv_motion_vt_open(char *error, int error_len)
{
    @autoreleasepool {
        if (@available(macOS 15.4, *)) {
            VTOpticalFlowConfiguration *configuration = [[VTOpticalFlowConfiguration alloc]
                   initWithFrameWidth:SMALL_W
                          frameHeight:SMALL_H
                qualityPrioritization:VTOpticalFlowConfigurationQualityPrioritizationNormal
                             revision:VTOpticalFlowConfiguration.defaultRevision];
            if (!configuration
                || ![configuration.frameSupportedPixelFormats containsObject:@(kCVPixelFormatType_64RGBAHalf)]) {
                say(error, error_len, @"this Mac does not find the movement between pictures");
                return NULL;
            }
            BSVMotion *m = [[BSVMotion alloc] init];
            m.sourceAttributes = configuration.sourcePixelBufferAttributes;
            m.fieldAttributes = configuration.destinationPixelBufferAttributes;
            id format = m.fieldAttributes[(id) kCVPixelBufferPixelFormatTypeKey];
            if ([format isKindOfClass:NSArray.class])
                format = ((NSArray *) format).firstObject;
            m->_fieldFormat = [format unsignedIntValue];
            m->_fieldW = [m.fieldAttributes[(id) kCVPixelBufferWidthKey] intValue];
            m->_fieldH = [m.fieldAttributes[(id) kCVPixelBufferHeightKey] intValue];
            if (m->_fieldFormat != kCVPixelFormatType_TwoComponent16Half || m->_fieldW < 16 || m->_fieldH < 16) {
                say(error, error_len, @"the system gives the movement between pictures in a form not known here");
                return NULL;
            }
            m.processor = [[VTFrameProcessor alloc] init];
            NSError *failure = nil;
            // This loads the system's model: a quarter of a second or so.
            if (![m.processor startSessionWithConfiguration:configuration error:&failure]) {
                say(error, error_len, [NSString stringWithFormat:@"the system's finding of movement did not start: %@",
                                                                 failure.localizedDescription]);
                return NULL;
            }
            if (VTPixelTransferSessionCreate(kCFAllocatorDefault, &m->_transfer) != noErr)
                m->_transfer = NULL;
            return (__bridge_retained void *) m;
        }
        say(error, error_len, @"finding the movement between pictures needs macOS 15.4 or later");
        return NULL;
    }
}

void bsv_motion_vt_close(void *opaque)
{
    if (opaque)
        CFBridgingRelease(opaque);
}

// ---- The small copy -------------------------------------------------------------------------

// One sample of a picture in the processor's memory, as a number from 0 to 1 of its depth.
static inline float sample_at(const AVFrame *f, const AVComponentDescriptor *c, int x, int y)
{
    const uint8_t *p = f->data[c->plane] + (ptrdiff_t) y * f->linesize[c->plane] + (ptrdiff_t) x * c->step + c->offset;
    // Where several samples share a word, the others' bits are beside this one's.
    const unsigned most = (1u << c->depth) - 1;
    unsigned v = c->depth > 8 || c->shift ? (unsigned) (p[0] | p[1] << 8) >> c->shift : p[0];
    return (float) (v & most) / (float) most;
}

// A picture in the processor's memory (brightness and two colours, 8 to 16 bits, whole or
// halved colour planes) made small and RGB. False for any other kind of picture.
static bool small_from_planes(const AVFrame *f, CVPixelBufferRef to)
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
    // Codes as shares of the depth's largest: 16/255 to 235/255 for brightness in video range.
    const float y_low = full ? 0 : 16 / 255.f, y_span = full ? 1 : 219 / 255.f, c_span = full ? 1 : 224 / 255.f;
    const int cw = AV_CEIL_RSHIFT(f->width, d->log2_chroma_w), ch = AV_CEIL_RSHIFT(f->height, d->log2_chroma_h);

    if (CVPixelBufferLockBaseAddress(to, 0) != kCVReturnSuccess)
        return false;
    uint8_t *base = CVPixelBufferGetBaseAddress(to);
    const size_t stride = CVPixelBufferGetBytesPerRow(to);
    const float step_x = (float) f->width / SMALL_W, step_y = (float) f->height / SMALL_H;
    for (int py = 0; py < SMALL_H; py++) {
        _Float16 *row = (_Float16 *) (base + py * stride);
        // Brightness is the mean of four samples of the square a point stands for; colour is
        // one sample from its middle.
        int ys[2], yc = (int) ((py + 0.5f) * step_y);
        ys[0] = (int) ((py + 0.25f) * step_y);
        ys[1] = (int) ((py + 0.75f) * step_y);
        ys[1] = ys[1] < f->height ? ys[1] : f->height - 1;
        yc = (yc < f->height ? yc : f->height - 1) >> d->log2_chroma_h;
        yc = yc < ch ? yc : ch - 1;
        for (int px = 0; px < SMALL_W; px++) {
            int x0 = (int) ((px + 0.25f) * step_x), x1 = (int) ((px + 0.75f) * step_x);
            x1 = x1 < f->width ? x1 : f->width - 1;
            int xc = (int) ((px + 0.5f) * step_x);
            xc = (xc < f->width ? xc : f->width - 1) >> d->log2_chroma_w;
            xc = xc < cw ? xc : cw - 1;
            float yy = 0.25f * (sample_at(f, &d->comp[0], x0, ys[0]) + sample_at(f, &d->comp[0], x1, ys[0])
                                + sample_at(f, &d->comp[0], x0, ys[1]) + sample_at(f, &d->comp[0], x1, ys[1]));
            yy = (yy - y_low) / y_span;
            float cb = (sample_at(f, &d->comp[1], xc, yc) - 128 / 255.f) / c_span;
            float cr = (sample_at(f, &d->comp[2], xc, yc) - 128 / 255.f) / c_span;
            float r = yy + 2 * (1 - kr) * cr, b = yy + 2 * (1 - kb) * cb;
            row[4 * px] = (_Float16) r;
            row[4 * px + 1] = (_Float16) ((yy - kr * r - kb * b) / kg);
            row[4 * px + 2] = (_Float16) b;
            row[4 * px + 3] = 1;
        }
    }
    CVPixelBufferUnlockBaseAddress(to, 0);
    return true;
}

// The small copy of a picture, wherever it lies. NULL for a kind of picture not read here.
static CVPixelBufferRef small_copy(BSVMotion *m, const AVFrame *frame) API_AVAILABLE(macos(15.4))
{
    CVPixelBufferRef small = new_buffer(m.sourceAttributes, kCVPixelFormatType_64RGBAHalf, SMALL_W, SMALL_H);
    if (!small)
        return NULL;
    if (frame->format == AV_PIX_FMT_VIDEOTOOLBOX && frame->data[3]) {
        // From the video decoder's memory the system scales and converts on the graphics card.
        if (m->_transfer && !m->_transferFailed
            && VTPixelTransferSessionTransferImage(m->_transfer, (CVPixelBufferRef) frame->data[3], small) == noErr)
            return small;
        m->_transferFailed = true;
        AVFrame *view = av_frame_alloc();
        bool ok = view && av_hwframe_map(view, frame, AV_HWFRAME_MAP_READ) >= 0;
        if (ok) {
            view->colorspace = frame->colorspace;
            view->color_range = frame->color_range;
            ok = small_from_planes(view, small);
        }
        av_frame_free(&view);
        if (ok)
            return small;
    } else if (!frame->hw_frames_ctx && small_from_planes(frame, small)) {
        return small;
    }
    CVPixelBufferRelease(small);
    return NULL;
}

// ---- What is told from the small copies and the fields ----------------------------------------

// The share of the picture that, followed to where the forward field says it goes and back
// by the backward field, does not come home to within a point of the field.
static float astray(CVPixelBufferRef forward, CVPixelBufferRef backward, int w, int h)
{
    if (CVPixelBufferLockBaseAddress(forward, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess)
        return 1;
    if (CVPixelBufferLockBaseAddress(backward, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        CVPixelBufferUnlockBaseAddress(forward, kCVPixelBufferLock_ReadOnly);
        return 1;
    }
    const uint8_t *base_f = CVPixelBufferGetBaseAddress(forward), *base_b = CVPixelBufferGetBaseAddress(backward);
    const size_t stride_f = CVPixelBufferGetBytesPerRow(forward), stride_b = CVPixelBufferGetBytesPerRow(backward);
    long lost = 0;
    for (int y = 0; y < h; y++) {
        const _Float16 *row = (const _Float16 *) (base_f + y * stride_f);
        for (int x = 0; x < w; x++) {
            float fx = row[2 * x], fy = row[2 * x + 1];
            // Not a number, from a field gone wrong, counts as lost.
            if (!(fx == fx && fy == fy)) {
                lost++;
                continue;
            }
            float gx = x + fx + 0.5f, gy = y + fy + 0.5f;
            int tx = gx < 0 ? 0 : gx > w - 1 ? w - 1 : (int) gx;
            int ty = gy < 0 ? 0 : gy > h - 1 ? h - 1 : (int) gy;
            const _Float16 *back = (const _Float16 *) (base_b + ty * stride_b) + 2 * tx;
            float ex = fx + back[0], ey = fy + back[1];
            if (!(ex * ex + ey * ey <= 1.0f))
                lost++;
        }
    }
    CVPixelBufferUnlockBaseAddress(backward, kCVPixelBufferLock_ReadOnly);
    CVPixelBufferUnlockBaseAddress(forward, kCVPixelBufferLock_ReadOnly);
    return (float) lost / ((float) w * h);
}

// How unlike the two pictures still are once the one before is moved as the forward field
// says: the mean difference of brightness (0 to 1) between each point of the field in the
// picture before and where it went in this one. Two pictures of one shot moving agree; two
// shots do not, even where the movement found between them comes there and back (two flat
// pictures, between which nothing seems to move). 1 where the pictures cannot be read.
static float unlike(CVPixelBufferRef before, CVPixelBufferRef now, CVPixelBufferRef forward, int w, int h)
{
    CVPixelBufferRef locked[3] = { before, now, forward };
    int n = 0;
    while (n < 3 && CVPixelBufferLockBaseAddress(locked[n], kCVPixelBufferLock_ReadOnly) == kCVReturnSuccess)
        n++;
    float result = 1;
    if (n == 3) {
        const uint8_t *base_a = CVPixelBufferGetBaseAddress(before), *base_b = CVPixelBufferGetBaseAddress(now);
        const uint8_t *base_f = CVPixelBufferGetBaseAddress(forward);
        const size_t stride_a = CVPixelBufferGetBytesPerRow(before), stride_b = CVPixelBufferGetBytesPerRow(now);
        const size_t stride_f = CVPixelBufferGetBytesPerRow(forward);
        const float sx = (float) SMALL_W / w, sy = (float) SMALL_H / h;
        double sum = 0;
        for (int y = 0; y < h; y++) {
            const _Float16 *row = (const _Float16 *) (base_f + y * stride_f);
            for (int x = 0; x < w; x++) {
                float fx = row[2 * x], fy = row[2 * x + 1];
                if (!(fx == fx && fy == fy))
                    fx = fy = 0;
                // The brightness of the field point's block of the small copy, and of the
                // block it went to: fine detail (the letters of credits rolling by) is not
                // found again to the pixel, and is not what tells two shots apart.
                int ax = (int) (x * sx), ay = (int) (y * sy);
                int bx = (int) lrintf((x + fx) * sx), by = (int) lrintf((y + fy) * sy);
                int bw = (int) sx, bh = (int) sy;
                bx = bx < 0 ? 0 : bx > SMALL_W - bw ? SMALL_W - bw : bx;
                by = by < 0 ? 0 : by > SMALL_H - bh ? SMALL_H - bh : by;
                float la = 0, lb = 0;
                for (int j = 0; j < bh; j++) {
                    const _Float16 *pa = (const _Float16 *) (base_a + (ay + j) * stride_a) + 4 * ax;
                    const _Float16 *pb = (const _Float16 *) (base_b + (by + j) * stride_b) + 4 * bx;
                    for (int i = 0; i < bw; i++) {
                        la += 0.25f * pa[4 * i] + 0.5f * pa[4 * i + 1] + 0.25f * pa[4 * i + 2];
                        lb += 0.25f * pb[4 * i] + 0.5f * pb[4 * i + 1] + 0.25f * pb[4 * i + 2];
                    }
                }
                sum += fabsf(la - lb) / (float) (bw * bh);
            }
        }
        result = (float) (sum / ((double) w * h));
    }
    while (n > 0)
        CVPixelBufferUnlockBaseAddress(locked[--n], kCVPixelBufferLock_ReadOnly);
    return result;
}

// ---- The tag ----------------------------------------------------------------------------------

static void tag_free(void *opaque, uint8_t *data)
{
    struct bsv_motion_tag *tag = (struct bsv_motion_tag *) data;
    if (tag->forward)
        CFRelease(tag->forward);
    if (tag->backward)
        CFRelease(tag->backward);
    av_free(tag);
}

int bsv_motion_vt_note(void *opaque, AVFrame *frame, bool fresh, float *lost, float *apart)
{
    *lost = *apart = 0;
    if (@available(macOS 15.4, *)) {
        @autoreleasepool {
            BSVMotion *m = (__bridge BSVMotion *) opaque;
            // Two fields of different moments in one picture: the renderer shows each at its
            // own time, and a movement found between whole pictures is not theirs.
            if (frame->flags & AV_FRAME_FLAG_INTERLACED) {
                CVPixelBufferRelease(m->_previous);
                m->_previous = NULL;
                m->_followed = false;
                return BSV_MOTION_UNSUITED;
            }
            CVPixelBufferRef small = small_copy(m, frame);
            if (!small) {
                CVPixelBufferRelease(m->_previous);
                m->_previous = NULL;
                m->_followed = false;
                return BSV_MOTION_UNSUITED;
            }
            struct bsv_motion_tag *tag = av_mallocz(sizeof(*tag));
            AVBufferRef *ref = tag ? av_buffer_create((uint8_t *) tag, sizeof(*tag), tag_free, NULL, 0) : NULL;
            if (!ref) {
                av_free(tag);
                CVPixelBufferRelease(small);
                return BSV_MOTION_FAILED;
            }
            tag->magic = BSV_MOTION_MAGIC;
            tag->serial = ++m->_serial;
            tag->pts = frame->pts;
            av_buffer_unref(&frame->opaque_ref);
            frame->opaque_ref = ref;

            int result = BSV_MOTION_NONE;
            bool asked = false;
            if (!fresh && m->_previous) {
                // Another shot is known by the movement found, below, and not by how unlike
                // the two pictures are. Where whole pictures are made (bsv.c) a pair whose
                // brightness changed by more than 28 on average is called a cut, and that
                // rule left out just the pictures this is for: a fast pan, and the credits
                // rolling by.
                CVPixelBufferRef forward = new_buffer(m.fieldAttributes, m->_fieldFormat, m->_fieldW, m->_fieldH);
                CVPixelBufferRef backward = new_buffer(m.fieldAttributes, m->_fieldFormat, m->_fieldW, m->_fieldH);
                if (forward && backward) {
                    VTFrameProcessorFrame *before =
                        [[VTFrameProcessorFrame alloc] initWithBuffer:m->_previous
                                                presentationTimeStamp:CMTimeMake((int64_t) tag->serial - 1, 1000)];
                    VTFrameProcessorFrame *now =
                        [[VTFrameProcessorFrame alloc] initWithBuffer:small
                                                presentationTimeStamp:CMTimeMake((int64_t) tag->serial, 1000)];
                    VTFrameProcessorOpticalFlow *fields =
                        [[VTFrameProcessorOpticalFlow alloc] initWithForwardFlow:forward backwardFlow:backward];
                    VTOpticalFlowParameters *parameters = nil;
                    if (before && now && fields) {
                        parameters = [[VTOpticalFlowParameters alloc]
                               initWithSourceFrame:before
                                         nextFrame:now
                                    submissionMode:m->_followed ? VTOpticalFlowParametersSubmissionModeSequential
                                                                : VTOpticalFlowParametersSubmissionModeRandom
                            destinationOpticalFlow:fields];
                    }
                    NSError *failure = nil;
                    if (parameters && [m.processor processWithParameters:parameters error:&failure]) {
                        asked = true;
                        *lost = astray(forward, backward, m->_fieldW, m->_fieldH);
                        *apart = *lost <= ASTRAY_MOST ? unlike(m->_previous, small, forward, m->_fieldW, m->_fieldH) : 0;
                        if (*lost <= ASTRAY_MOST && *apart <= UNLIKE_MOST) {
                            tag->from = tag->serial - 1;
                            tag->forward = (void *) CVPixelBufferRetain(forward);
                            tag->backward = (void *) CVPixelBufferRetain(backward);
                            tag->width = m->_fieldW;
                            tag->height = m->_fieldH;
                            result = BSV_MOTION_FOUND;
                        }
                    } else {
                        result = BSV_MOTION_FAILED;
                    }
                } else {
                    result = BSV_MOTION_FAILED;
                }
                CVPixelBufferRelease(forward);
                CVPixelBufferRelease(backward);
            }
            m->_followed = asked;
            CVPixelBufferRelease(m->_previous);
            m->_previous = small;
            return result;
        }
    }
    return BSV_MOTION_FAILED;
}
