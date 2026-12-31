// The C side of the engine: FFmpeg decodes, libplacebo renders.
//
// Every object has one owning thread. The source and the decoders touch only FFmpeg; a gpu
// belongs to the render thread and touches only libplacebo. Packets and frames cross between
// threads as opaque pointers, so nothing here needs a lock.

#ifndef BSV_H
#define BSV_H

#include <stdint.h>

typedef struct bsv_gpu bsv_gpu;

// ---- Logging --------------------------------------------------------------------------------

// level: 1 error, 2 warning, 3 info, 4 debug.
typedef void (*bsv_log_fn)(void *user, int level, const char *message);
void bsv_set_log(bsv_log_fn fn, void *user, int max_level);

// ---- Reading and decoding ------------------------------------------------------------------
//
// Three objects, each used by one thread at a time:
//   bsv_source  reads packets from the file          (reading thread)
//   bsv_audio   decodes sound and converts it        (reading thread)
//   bsv_video   decodes pictures                     (video thread)

typedef struct bsv_source bsv_source;
typedef struct bsv_video bsv_video;
typedef struct bsv_audio bsv_audio;

struct bsv_media_info {
    int width, height;
    int bit_depth;
    double fps;
    double duration;        // seconds, 0 when unknown
    char codec[32];
    char pixel_format[32];
    int hardware;           // decoding on the GPU's video decoder

    // Colour as tagged in the stream: values of FFmpeg's AVColor* enums.
    int primaries, transfer, matrix, range;

    // HDR10 static metadata, 0 when absent. cd/m².
    float mastering_min, mastering_max;
    float max_cll, max_fall;

    // Dolby Vision configuration record, profile 0 when absent.
    int dv_profile, dv_level;
    int dv_bl_compatibility;    // 1 = HDR10 base, 2 = SDR, 4 = HLG, 0 = none (profile 5)
    int dv_el_present;          // an enhancement layer exists (profile 7); it is not decoded

    // How wide one pixel is shown against its height: 1 for square pixels, 64/45 for a 16:9 DVD.
    double pixel_aspect;
    // How far the picture is to be turned, clockwise, to stand upright: 0, 90, 180 or 270.
    // A telephone held upright films lying on its side and says so in the file.
    int rotation;
};

struct bsv_audio_info {
    char codec[32];
    char profile[32];       // "DTS-HD MA", "Dolby TrueHD + Dolby Atmos"; empty when plain
    char layout[32];        // "stereo", "5.1(side)"
    char language[16];
    int sample_rate;
    int channels;
};

enum bsv_packet_kind { BSV_PACKET_VIDEO = 1, BSV_PACKET_AUDIO = 2, BSV_PACKET_SUBTITLE = 3, BSV_PACKET_SUBTITLE2 = 4 };

// A sound or subtitle stream the user can choose.
struct bsv_track {
    int index;              // the stream's number in the file: what the select functions take
    int kind;               // BSV_PACKET_AUDIO or BSV_PACKET_SUBTITLE
    char codec[32];
    char profile[32];
    char language[16];
    char title[96];
    char layout[32];        // sound only
    int channels;
    int sample_rate;
    int is_default;
    int forced;
    int hearing_impaired;
    int bitmap;             // subtitles made of pictures (Blu-ray, DVD), not text
};

struct bsv_packet {
    void *avpacket;     // owned by the receiver: pass to a decoder or to bsv_packet_free
    int kind;           // enum bsv_packet_kind
    double duration;    // seconds of content in the packet
    double pts;         // seconds from the start of the file; not a number when the file does not say
};

struct bsv_frame {
    void *avframe;      // owned by the receiver: pass to a gpu or to bsv_frame_free
    double pts;         // seconds from the start of the file
    double duration;
    // For an SDR picture shown as HDR (see expand.h): how far its white goes of the way from
    // where it is to the most the display is given, 0 (left as it is) to 1. A share and not
    // a peak: the picture is drawn by the setting there is when it is drawn, so one that is
    // already in the renderer's hands, standing still, follows a setting changed after it.
    float expand_share;
};

bsv_source *bsv_source_open(const char *url, char *error, int error_len);
// A video served at an http address on this machine's own loopback interface while another
// program is still downloading it. A read waits for as long as the data takes to arrive;
// `stop` is asked meanwhile, and once it answers non-zero whatever is waiting gives up with an
// error. The source can be used again after that: the next thing done with it is a seek.
typedef int (*bsv_stop_fn)(void *user);
bsv_source *bsv_source_open_stream(const char *url, bsv_stop_fn stop, void *user, char *error, int error_len);
// A subtitle file kept next to the video: only its subtitle stream is read.
// `text` is what the file says, in UTF-8, and is read in place of the file, during this call
// only; the file itself is read only when it is NULL.
bsv_source *bsv_source_open_sidecar(const char *url, const char *text, int text_len, char *error, int error_len);
// A sound file kept next to the video: only its sound is read, and no picture is looked for.
bsv_source *bsv_source_open_sound(const char *url, char *error, int error_len);
bsv_source *bsv_source_open_listening(const char *url, double *duration, char *error, int error_len);
void bsv_source_close(bsv_source *s);
int bsv_source_has_video(const bsv_source *s);
// 1 and fills `out` when the file has a sound track this build can decode, else 0.
int bsv_source_audio_info(const bsv_source *s, struct bsv_audio_info *out);
// 1: a packet was written to out. 0: end of file. Negative: an FFmpeg error code.
int bsv_source_read(bsv_source *s, struct bsv_packet *out);
// Jump to the keyframe at or before `seconds`.
int bsv_source_seek(bsv_source *s, double seconds);
void bsv_packet_free(void *avpacket);
// The packet's contents as they lie in the file, for sound that is handed on undecoded.
// Valid until the packet is freed or given to a decoder.
const uint8_t *bsv_packet_data(void *avpacket, int *size);

int bsv_source_track_count(const bsv_source *s);
// Fills `out` with the n-th track (0-based); returns 0 when there is none.
int bsv_source_track(const bsv_source *s, int n, struct bsv_track *out);
// The stream now being read for each kind, or -1.
int bsv_source_audio_index(const bsv_source *s);
int bsv_source_subtitle_index(const bsv_source *s);
// Read another stream from now on. The matching decoder must be opened again afterwards.
int bsv_source_select_audio(bsv_source *s, int index);   // -1 for none
int bsv_source_select_subtitle(bsv_source *s, int index); // -1 for none
int bsv_source_select_subtitle2(bsv_source *s, int index); // a second track at once; -1 for none
// A chapter of the file, on the same timeline as everything else: seconds from the start.
struct bsv_chapter {
    double start, end;      // end is 0 when the file does not say
    char title[128];        // empty when the chapter has none
};
// The chapters as the file lists them; returns 0 when there is no n-th (0-based).
int bsv_source_chapter_count(const bsv_source *s);
int bsv_source_chapter(const bsv_source *s, int n, struct bsv_chapter *out);

// The n-th font shipped inside the file; pointers are valid while the source is open.
int bsv_source_font(const bsv_source *s, int n, const char **name, const void **data, int *len);

// Subtitles: decoded on the reading thread into events, shown by a gpu on the render thread.
typedef struct bsv_subdec bsv_subdec;
typedef struct bsv_sub_event bsv_sub_event;

bsv_subdec *bsv_subdec_open(const bsv_source *s, char *error, int error_len);
bsv_subdec *bsv_subdec_open2(const bsv_source *s, char *error, int error_len);
void bsv_subdec_close(bsv_subdec *d);
int bsv_subdec_is_bitmap(const bsv_subdec *d);
// The stream's own ASS header, or NULL when the subtitles are plain text or pictures.
const char *bsv_subdec_header(const bsv_subdec *d, int *len);
// Consumes the packet. Returns an event owned by the caller, or NULL when the packet held none.
bsv_sub_event *bsv_subdec_decode(bsv_subdec *d, void *avpacket);
void bsv_sub_event_free(bsv_sub_event *e);
// The event's n-th line of text (0-based), as an ASS event; NULL when there is none.
const char *bsv_sub_event_text(const bsv_sub_event *e, int n);

// Both decoders copy what they need from the source: create them before the threads start.
// hardware: 1 to use the platform's video decoder when the codec allows. If it later refuses part
// of the stream, decoding goes on in software from the same picture.
// shown_by: the gpu the pictures are for, or NULL. On Windows the decoder then works on the same
// graphics device and its pictures stay in that card's memory; elsewhere it makes no difference.
// It is only looked at during the call.
bsv_video *bsv_video_open(const bsv_source *s, int hardware, const bsv_gpu *shown_by, char *error, int error_len);
void bsv_video_close(bsv_video *v);
void bsv_video_info(const bsv_video *v, struct bsv_media_info *out);
// Whether the platform's video decoder is doing the decoding now: it can stop part-way through.
int bsv_video_is_hardware(const bsv_video *v);
// Feed one packet (consumed), or NULL at the end of the file. Then call receive until it returns 0.
int bsv_video_send(bsv_video *v, void *avpacket);
// 1: a frame was written to out. 0: wants another packet. 2: nothing left after the end. Negative: error.
int bsv_video_receive(bsv_video *v, struct bsv_frame *out);
// How many packets the decoder has been given and has not taken in yet, the end of the file
// counting as one. Above zero only where the decoder works in its own time (the device's own,
// on Android): give it no more for now, and call receive again although it answered 0.
int bsv_video_waiting(const bsv_video *v);
// After a seek: forget everything in flight.
void bsv_video_flush(bsv_video *v, double seconds);
void bsv_frame_free(void *avframe);
// Another reference to the same picture, to be freed like any frame.
void *bsv_frame_share(void *avframe);

// ---- Frames in between ----------------------------------------------------------------------

// Between two neighbouring pictures of a video, the one for the moment half-way: 25 pictures
// a second become 50. A maker is opened for one size of picture.
typedef struct bsv_between bsv_between;
enum bsv_between_method {
    BSV_BETWEEN_SYSTEM = 1, // the system's own: VideoToolbox, on Apple systems only
    BSV_BETWEEN_NEURAL = 2, // RIFE
    // No frames are made: the movement from each picture to the next is found and left with
    // the picture, and the renderer draws from it the picture of whatever moment a refresh of
    // the display falls on (bsv_gpu_set_motion). Pictures of any size and depth. Uses
    // bsv_between_note in place of bsv_between_make; the size given at opening is not used.
    BSV_BETWEEN_MOTION = 3,
};
enum bsv_between_result {
    BSV_BETWEEN_MADE = 1,
    BSV_BETWEEN_NONE = 0,      // the two pictures are of different shots: nothing belongs between
    BSV_BETWEEN_UNSUITED = -2, // not a kind of picture this maker takes (10-bit, full range, another size)
    BSV_BETWEEN_FAILED = -1,
};
// `param`, `model`: the neural network's model, for BSV_BETWEEN_NEURAL; NULL otherwise.
bsv_between *bsv_between_open(int method, int width, int height, const char *param, const void *model,
                              size_t model_len, char *error, int error_len);
// Whether this build has the method at all.
int bsv_between_built(int method);
void bsv_between_close(bsv_between *m);
// `*out` receives the new frame (for bsv_frame_free or a gpu) when the result is MADE. `*moved`
// and `*relit` say how unlike the two pictures were found to be, which decides NONE.
int bsv_between_make(bsv_between *m, void *avframe_a, void *avframe_b, void **out, float *moved, float *relit);
// For BSV_BETWEEN_MOTION: take the next picture of the video, in order, before it is handed
// to a gpu. `fresh` says it does not follow the picture given before (the first; the one
// after a seek or a gap). MADE when the movement from the picture before was found and left
// with this one; NONE when there is none to find (a fresh picture, another shot, movement
// that cannot be followed), and the two are then shown as they are. `*astray` is the share
// of the picture whose movement could not be followed there and back.
int bsv_between_note(bsv_between *m, void *avframe, int fresh, float *astray);

// Sound comes out as interleaved 32-bit float at the rate and channel count asked for here.
bsv_audio *bsv_audio_open(const bsv_source *s, int out_rate, int out_channels, char *error, int error_len);
void bsv_audio_close(bsv_audio *a);
int bsv_audio_send(bsv_audio *a, void *avpacket);
// 1: `*samples` holds `*frames` frames starting at media time `*pts`, valid until the next call.
// 0: wants another packet. 2: nothing left after the end. Negative: error.
int bsv_audio_receive(bsv_audio *a, const float **samples, int *frames, double *pts);
void bsv_audio_flush(bsv_audio *a);
// Fold channels down with the centre louder and the rest quieter, or as usual.
void bsv_audio_set_clear_speech(bsv_audio *a, int on);

// ---- Still pictures -------------------------------------------------------------------------

// Pictures of a video taken apart from playback, with a reader of their own: one thread at a
// time. HDR is brought down to SDR for them.
typedef struct bsv_still bsv_still;
bsv_still *bsv_still_open(const char *path, char *error, int error_len);
void bsv_still_close(bsv_still *s);
// What the file says of its picture: size, length, colour, Dolby Vision. Nothing is decoded.
void bsv_still_info(const bsv_still *s, struct bsv_media_info *out);
// Write the picture at `seconds` as a PNG at `path`, `width` pixels wide (0: as large as it is
// shown). exact: the very picture on screen at that time; otherwise the nearest keyframe before
// it, which is quick. Returns 0, or -1 with `error` filled.
int bsv_still_save(bsv_still *s, double seconds, int width, int exact, const char *path, char *error,
                   int error_len);

// ---- Sound at another speed --------------------------------------------------------------

// Interleaved 32-bit float in and out, at one rate and channel count, made `speed` times as
// fast (0.5 to 4) without changing its pitch, and with `night` its loud passages brought down
// towards the speech. Sound sped up comes out a few tens of milliseconds behind what goes in;
// send 0 frames at the end to have the rest.
typedef struct bsv_tempo bsv_tempo;
bsv_tempo *bsv_tempo_open(int rate, int channels, double speed, int night, char *error, int error_len);
void bsv_tempo_close(bsv_tempo *t);
int bsv_tempo_send(bsv_tempo *t, const float *samples, int frames);
// 1: `*samples` holds `*frames` frames, valid until the next call. 0: wants more. 2: all out.
int bsv_tempo_receive(bsv_tempo *t, const float **samples, int *frames);

// ---- Rendering ------------------------------------------------------------------------------

enum bsv_primaries { BSV_PRIM_BT709 = 1, BSV_PRIM_DISPLAY_P3 = 2, BSV_PRIM_BT2020 = 3 };
enum bsv_transfer { BSV_TRC_SRGB = 1, BSV_TRC_PQ = 2, BSV_TRC_HLG = 3, BSV_TRC_SDR_OTHER = 4 };

// What to send to the display.
struct bsv_light; // expand.h

struct bsv_target {
    int primaries;      // enum bsv_primaries
    int transfer;       // BSV_TRC_SRGB or BSV_TRC_PQ
    float max_nits;     // luminance range to map into; 0 lets libplacebo infer it
    float min_nits;
    int passthrough;    // HDR only: forward the source's metadata, do not tone-map
    // An SDR picture on a PQ target, with its highlights raised (see expand.h). `expand_knee`
    // is the signal level they begin at, 0 for a picture left as it is; `expand_white` is how
    // bright SDR white is on this display, cd/m², 0 for the usual 203. Each frame says how far
    // its own highlights go of the way from there to `max_nits` (bsv_frame.expand_share).
    float expand_knee;
    float expand_white;
    // Android, where a picture's levels can be read only as it is drawn: asked for each
    // picture raised, with what it is like, how long it is shown, and whether it is the first
    // since a start or a seek; answers the peak its white is raised to, cd/m². NULL: not raised.
    float (*expand_judge)(void *user, const struct bsv_light *light, double seconds, int fresh);
    void *expand_judge_user;
    // Windows, with an SDR picture on a PQ target: RTX Video HDR is to make it HDR, for a
    // display of this many cd/m²; 0: it is not. While the driver does not do it (see
    // bsv_render_stats.rtx_hdr) the picture is drawn as the fields above say.
    float rtx_nits;
};

enum bsv_pull { BSV_PULL_FRAME = 1, BSV_PULL_EOF = 0, BSV_PULL_NONE = 2 };
// Called on the render thread whenever the frame queue wants another frame.
typedef int (*bsv_pull_fn)(void *user, struct bsv_frame *out);

enum bsv_render_status {
    BSV_RENDER_OK = 0,
    BSV_RENDER_WAIT = 1,    // nothing to show yet (or the window is hidden)
    BSV_RENDER_EOF = 2,
    BSV_RENDER_ERROR = -1,
};

struct bsv_render_stats {
    // The frame on screen, as libplacebo understood it.
    int src_primaries, src_transfer;        // enum bsv_primaries / bsv_transfer, 0 unknown
    float src_max_nits, src_min_nits;       // mastering range
    float src_max_cll;
    float src_scene_max_nits;               // dynamic metadata for this scene, 0 when absent
    int src_dolby_vision;                   // the frame carries a Dolby Vision RPU that is applied
    int src_hdr10_plus;
    int subtitle_shown;                     // a subtitle was drawn over this frame

    // The surface actually obtained from the system.
    int out_primaries, out_transfer;
    float out_max_nits, out_min_nits;
    int out_bits;

    // The frame on screen is SDR with its highlights raised, its white to this many cd/m²
    // (0 when it is not, or when this frame was left as it is).
    int expanded;
    float expand_nits;

    int upscaled;           // the picture on screen was doubled by the upscaling shader
    int interlaced;         // the picture is made of two fields, made whole before it is shown
    int new_picture;        // this call drew a picture, not only showed one drawn before
    int between;            // the picture drawn is of a moment between two of the video's
    float gpu_ms;           // what this call's work took on the GPU, as last measured

    // Windows, RTX Video on the picture on screen: 0 not asked for or nothing for it to do,
    // 1 done, 2 asked for and not done by the driver.
    int rtx_upscaled, rtx_hdr;

    double fps;             // estimated from the frames' timestamps

    // Nothing was shown because the first picture there is belongs to a later moment than
    // the one asked for: that picture's time, in seconds. 0 otherwise.
    double first_ahead;
};

// One of these exists, according to the system the bridge was built for. The caller keeps
// the layer or window alive for the gpu's lifetime.
//   layer: a CAMetalLayer*         (Apple systems)
//   hwnd:  a window handle, HWND   (Windows)
//   two ANativeWindow*             (Android)
bsv_gpu *bsv_gpu_create_metal(void *layer, char *error, int error_len);
bsv_gpu *bsv_gpu_create_win32(void *hwnd, char *error, int error_len);
// Android. There is no renderer of ours here: the device's own decoder draws each picture
// straight into `video_window`, which is how a television is put into its Dolby Vision mode.
// Subtitles are drawn into `overlay_window`, a see-through window the application keeps above
// the first (NULL: no subtitles). The windows must exist before a video decoder is opened,
// and bsv_gpu_resize is given the overlay's size.
bsv_gpu *bsv_gpu_create_android(void *video_window, void *overlay_window, char *error, int error_len);
// Android: how fast the film runs against the clock (1: as made), which the renderer needs
// to say when each picture is due.
void bsv_gpu_set_speed(bsv_gpu *g, double speed);
// Android: whether the display takes Dolby Vision, as the system reports. Without it a Dolby
// Vision file is decoded as the plain layer underneath. Holds for decoders opened afterwards.
void bsv_android_set_display(int dolby_vision);
// Android: SDR is to be shown as HDR with its highlights raised (the display takes HDR10 and
// the user asked for it). Such a video's pictures then go from the decoder to a drawing step
// of ours and from there to the screen, in place of straight to the screen. Holds for decoders
// opened afterwards.
void bsv_android_set_raise(int raise);
// Android: whether this device can do that at all. 0 as well once drawing has failed in the
// middle of a film: a film opened for it is then to be opened again, without.
int bsv_android_can_raise(void);
// Android: whether the player has to go by the system's list of its fonts, the system being
// one that cannot be asked for the font of a letter (before Android 10). When it does, each
// font of the list is given here, in the list's order: its file, its place in the file, and
// the languages it is for (",zh-Hant,zh-Bopo,"). Once, before the first gpu is made.
int bsv_android_wants_fonts(void);
void bsv_android_add_font(const char *path, int index, const char *languages);
// Windows, for an application that composes its own window: `*swapchain` receives an
// IDXGISwapChain1* to put into one of its panels. bsv_gpu_set_scale says how many pixels one
// of the panel's units is.
bsv_gpu *bsv_gpu_create_composition(int width, int height, void **swapchain, char *error, int error_len);
void bsv_gpu_set_scale(bsv_gpu *g, float scale);
void bsv_gpu_destroy(bsv_gpu *g);
void bsv_gpu_resize(bsv_gpu *g, int width, int height);

// preset: 0 fast, 1 balanced, 2 high quality. options: libplacebo "key=value,key=value", or NULL.
int bsv_gpu_set_options(bsv_gpu *g, int preset, const char *options);

// Upscaling by a neural network: `shader` is a shader in mpv's format (the text of a .glsl
// file, `len` bytes) that enlarges the picture before it is fitted to the window; such a shader
// says itself when it has anything to do. NULL: none. Returns -1 when the text is not a shader.
int bsv_gpu_set_upscaler(bsv_gpu *g, const char *shader, size_t len);

// Windows, on NVIDIA's cards: upscaling by the driver's own network (RTX Video Super Resolution)
// in place of a shader. -1 when this card or its driver has none.
int bsv_gpu_set_rtx_upscaling(bsv_gpu *g, int on);

// Shaders compiled in an earlier run, as bsv_gpu_cache_save gave them: with these the renderer
// does not compile them again. Give them before the first picture. Returns how many were
// taken, negative when the data is not a cache.
int bsv_gpu_cache_load(bsv_gpu *g, const void *data, size_t len);
// Writes what has been compiled so far into `data`, as far as `size` allows, and returns the
// size needed (call with size 0 to learn it). The signature changes when the contents do.
size_t bsv_gpu_cache_save(bsv_gpu *g, void *data, size_t size);
uint64_t bsv_gpu_cache_signature(bsv_gpu *g);

// Drop every queued frame (after a seek or when the file changes).
void bsv_gpu_reset(bsv_gpu *g);

// How the picture is placed in the window: `shape` is the width over the height to show it at
// (0: its own, with pixels that are not square made so), `cut` a shape to cut it down to (0:
// none; 2.39 takes away the bars above and below a 16:9 picture of a scope film), and `fill`
// fills the window, cutting what does not fit.
void bsv_gpu_set_picture(bsv_gpu *g, double shape, double cut, int fill);

// Whether a Dolby Vision RPU on a frame is applied (the default) or left aside, which shows
// the base layer as the plain signal it also is (HDR10 for profile 8.1). It holds for frames
// taken from now on: drop the queued ones and decode again from the current position.
void bsv_gpu_set_dolby_vision(bsv_gpu *g, int use);

// How many refreshes of the display a picture waits in line between being drawn and being
// shown: the pictures the surface holds ahead of the one on screen.
int bsv_gpu_frames_in_line(const bsv_gpu *g);
#if defined(__APPLE__)
int bsv_gpu_wait_refresh(bsv_gpu *g, uint32_t screen, double hz, int redraw);
#endif

// Subtitles. kind: 0 off, 1 text (header: the stream's ASS header, or NULL for the built-in
// style), 2 pictures. Fonts must be added before the first text track begins. `letters`: the
// language in whose shapes to draw the letters that Chinese, Japanese and Korean share ("ja",
// "ko", "zh-Hans", "zh-Hant"), "" when the track does not say. Used on Android; elsewhere
// libass goes by the system's own order.
void bsv_gpu_subs_add_font(bsv_gpu *g, const char *name, const void *data, int len);
void bsv_gpu_subs_begin(bsv_gpu *g, int kind, const char *header, int header_len, const char *letters, int video_w,
                        int video_h);
// After a seek: forget the events received so far.
void bsv_gpu_subs_clear(bsv_gpu *g);
// A second track of text, at the top; `on` 0 puts it away.
void bsv_gpu_subs2_begin(bsv_gpu *g, int on, const char *header, int header_len, const char *letters, int video_w,
                         int video_h);
void bsv_gpu_subs2_clear(bsv_gpu *g);
void bsv_gpu_subs2_push(bsv_gpu *g, bsv_sub_event *e);
// Show each subtitle this many seconds after the moment it is timed for (negative: before).
void bsv_gpu_subs_set_delay(bsv_gpu *g, double seconds);
// scale: text size, 1 as styled. nits: how bright subtitle white is, 0 for the usual SDR white.
void bsv_gpu_subs_set_look(bsv_gpu *g, float scale, float nits);
// Keep subtitles above this many pixels at the bottom of the window (where the controls are).
void bsv_gpu_subs_set_lift(bsv_gpu *g, float pixels);
// Brightness (0 neutral, -1 black, 1 white), contrast and saturation (1 neutral).
void bsv_gpu_set_adjustment(bsv_gpu *g, float brightness, float contrast, float saturation);
void bsv_gpu_subs_set_style(bsv_gpu *g, int yellow, int boxed, float height, int in_bars);
// Takes ownership of the event.
void bsv_gpu_subs_push(bsv_gpu *g, bsv_sub_event *e);

// For a refresh of the display that falls between two pictures, draw the picture of that
// moment, where the pictures carry the movement between them (bsv_between_note); otherwise,
// and when `on` is 0, pictures are shown as they are. `curve` gives, at `count` even steps of
// the way from one picture to the next (the first step 0, the last 1), how far along that way
// the picture drawn is: NULL for exactly as far as time has passed, which is the smoothest;
// a curve that stays nearer the two ends keeps more of a film's own step.
void bsv_gpu_set_motion(bsv_gpu *g, int on, const float *curve, int count);
// A picture between two is drawn anew at every `every`-th refresh of the display only, and
// stands for the ones between: for a graphics card that has no time for one at each. 1, as
// it begins: at every refresh.
void bsv_gpu_set_motion_every(bsv_gpu *g, int every);
// Whether this renderer can draw them at all: not where it copies its pictures instead of
// drawing them where the decoder left them, nor once a graphics card has refused the drawing.
int bsv_gpu_motion_draws(const bsv_gpu *g);

// Show the frame for time `pts` and wait for the display. vsync: the display's frame time in seconds.
int bsv_gpu_render(bsv_gpu *g, double pts, double vsync, const struct bsv_target *target,
                   bsv_pull_fn pull, void *user, struct bsv_render_stats *stats);

#endif
