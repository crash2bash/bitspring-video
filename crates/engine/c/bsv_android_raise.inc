// Android: SDR shown as HDR with its highlights raised (expand.h). Part of bsv_android.inc.
//
// The one case in which a picture does not go straight from the decoder to the screen. The
// decoder of such a video draws into a reader of ours in place of the window; each picture
// is taken from there as a texture, its levels are looked at, and it is drawn into the window
// by a shader that lays SDR out in light as an SDR display does, raises what lies above the
// knee by the same curve as everywhere else, and writes the result as BT.2020 PQ. The window
// is marked as carrying that signal, which is what has the system switch the television to
// HDR. HDR and Dolby Vision videos never come this way.

#define EGL_EGLEXT_PROTOTYPES 1
#define GL_GLEXT_PROTOTYPES 1
#include <stdatomic.h>
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <GLES2/gl2ext.h>
#include <android/hardware_buffer.h>
#include <media/NdkImage.h>
#include <media/NdkImageReader.h>

#ifndef EGL_GL_COLORSPACE_BT2020_PQ_EXT
#define EGL_GL_COLORSPACE_BT2020_PQ_EXT 0x3340
#endif
#ifndef EGL_SMPTE2086_DISPLAY_PRIMARY_RX_EXT
#define EGL_SMPTE2086_DISPLAY_PRIMARY_RX_EXT 0x3341
#define EGL_SMPTE2086_DISPLAY_PRIMARY_RY_EXT 0x3342
#define EGL_SMPTE2086_DISPLAY_PRIMARY_GX_EXT 0x3343
#define EGL_SMPTE2086_DISPLAY_PRIMARY_GY_EXT 0x3344
#define EGL_SMPTE2086_DISPLAY_PRIMARY_BX_EXT 0x3345
#define EGL_SMPTE2086_DISPLAY_PRIMARY_BY_EXT 0x3346
#define EGL_SMPTE2086_WHITE_POINT_X_EXT 0x3347
#define EGL_SMPTE2086_WHITE_POINT_Y_EXT 0x3348
#define EGL_SMPTE2086_MAX_LUMINANCE_EXT 0x3349
#define EGL_SMPTE2086_MIN_LUMINANCE_EXT 0x334A
#endif
#ifndef EGL_COLOR_COMPONENT_TYPE_EXT
#define EGL_COLOR_COMPONENT_TYPE_EXT 0x3339
#define EGL_COLOR_COMPONENT_TYPE_FLOAT_EXT 0x333B
#endif
#ifndef EGL_CTA861_3_MAX_CONTENT_LIGHT_LEVEL_EXT
#define EGL_CTA861_3_MAX_CONTENT_LIGHT_LEVEL_EXT 0x3360
#define EGL_CTA861_3_MAX_FRAME_AVERAGE_LEVEL_EXT 0x3361
#endif
// What the metadata's numbers are multiplied by (EGL_METADATA_SCALING_EXT).
#define DROID_METADATA_SCALE 50000

#define DROID_TABLE 4096
#define DROID_LOOK_W 96
#define DROID_LOOK_H 54

struct droid_gl {
    EGLDisplay display;
    EGLConfig config;
    EGLContext context;
    EGLSurface surface;
    int width, height;        // of the surface: the picture's own
    int bits;                 // a colour's in the window: 10, or 16 as floating point
    int mastering, levels;    // the display takes these kinds of metadata
    float said_most;          // the peak the metadata last named
    GLuint show, look;        // programs: the picture raised; its levels, small
    GLint show_crop, show_room, show_knee, show_light, show_curve, show_signal, show_picture;
    GLint look_crop, look_picture;
    GLuint picture;           // the decoder's picture
    GLuint light, curve, signal; // the tables: level to light, light to gain, light to PQ
    float curve_white, curve_knee, curve_peak;
    float signal_white, signal_most;
    GLuint look_frame, look_into;
    float peak;               // the last picture's
    int failed;               // cannot be set up on this device: said once, not tried again
};

// Whether this device can show a window as BT.2020 PQ at all. Asked before a decoder is sent
// this way, since afterwards there is no other.
// A window format of ten bits a colour, or where a device has none, sixteen as floating point:
// PQ in eight shows its steps. NULL when the device has neither.
static EGLConfig droid_gl_format(EGLDisplay display, const char *has, int *bits)
{
    const EGLint ten[] = { EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT, EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
                           EGL_RED_SIZE,        10,                 EGL_GREEN_SIZE,   10,
                           EGL_BLUE_SIZE,       10,                 EGL_ALPHA_SIZE,   2,
                           EGL_NONE };
    const EGLint sixteen[] = { EGL_RENDERABLE_TYPE,           EGL_OPENGL_ES3_BIT,
                               EGL_SURFACE_TYPE,              EGL_WINDOW_BIT,
                               EGL_COLOR_COMPONENT_TYPE_EXT,  EGL_COLOR_COMPONENT_TYPE_FLOAT_EXT,
                               EGL_RED_SIZE,                  16,
                               EGL_GREEN_SIZE,                16,
                               EGL_BLUE_SIZE,                 16,
                               EGL_ALPHA_SIZE,                16,
                               EGL_NONE };
    const EGLint *wants[2] = { ten, has && strstr(has, "EGL_EXT_pixel_format_float") ? sixteen : NULL };
    const EGLint reds[2] = { 10, 16 };
    for (int w = 0; w < 2; w++) {
        EGLConfig found[32];
        EGLint count = 0;
        if (!wants[w] || !eglChooseConfig(display, wants[w], found, 32, &count))
            continue;
        for (EGLint i = 0; i < count; i++) {
            EGLint red = 0;
            eglGetConfigAttrib(display, found[i], EGL_RED_SIZE, &red);
            if (red == reds[w]) {
                *bits = red;
                return found[i];
            }
        }
    }
    return NULL;
}

// Whether this device can be asked to: -1 until it is looked into. Set to 0 as well when
// drawing fails in the middle of a film: the application, which asks through
// bsv_android_can_raise, then opens the film again, straight to the screen. (Written where
// pictures are drawn, read where films are opened.)
static _Atomic int droid_raise_known = -1;

static int droid_can_raise(void)
{
    int known = droid_raise_known;
    if (known < 0) {
        EGLDisplay display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
        const char *has = display != EGL_NO_DISPLAY && eglInitialize(display, NULL, NULL)
                              ? eglQueryString(display, EGL_EXTENSIONS)
                              : NULL;
        int bits = 0;
        known = has && strstr(has, "EGL_EXT_gl_colorspace_bt2020_pq") && strstr(has, "EGL_KHR_image_base") &&
                strstr(has, "EGL_ANDROID_get_native_client_buffer") && droid_gl_format(display, has, &bits) != NULL;
        // Unless drawing has failed meanwhile, which is the last word.
        int unknown = -1;
        if (!atomic_compare_exchange_strong(&droid_raise_known, &unknown, known))
            known = unknown;
        else if (!known)
            emit(3, "this device cannot show a window as HDR: SDR stays SDR");
    }
    return known;
}

int bsv_android_can_raise(void)
{
    return droid_can_raise();
}

static const char droid_corner[] =
    "#version 300 es\n"
    "uniform vec4 crop;\n" // left, top, right, bottom of the picture within its buffer, 0 to 1
    "out vec2 at;\n"
    "void main() {\n"
    "    vec2 p = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 2.0;\n" // one triangle over everything
    "    at = mix(crop.xy, crop.zw, vec2(p.x, 1.0 - p.y));\n"
    "    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);\n"
    "}\n";

// The picture's levels as an SDR display's light, in the way SDR shown as SDR is taken here
// (BT.1886 for a display whose black is a thousandth of its white, that black then taken off);
// into BT.2020's colours; raised by the curve on the brightest of the three, the others with
// it, so a colour keeps its hue; written as PQ, with a little noise so that the signal's bits
// do not show their steps.
//
// Every curve in it is a table: a 4K picture sixty times a second leaves no time to raise
// eight million pixels to a power eleven times over. `light` is indexed by the level; `curve`
// and `signal` by the fourth root of light, as a share of white and of the most there is.
static const char droid_show_text[] =
    "#version 300 es\n"
    "#extension GL_OES_EGL_image_external_essl3 : require\n"
    "precision highp float;\n"
    "uniform samplerExternalOES picture;\n"
    "uniform highp sampler2D light;\n"  // level -> light, white at 1
    "uniform highp sampler2D curve;\n"  // root of light -> gain
    "uniform highp sampler2D signal;\n" // root of light, as a share of `room` -> PQ
    "uniform float room;\n"             // the most light there is, white at 1
    "uniform float knee;\n"             // the light the curve begins at, white at 1
    "in vec2 at;\n"
    "out vec4 colour;\n"
    "const float last = " AV_STRINGIFY(DROID_TABLE) ".0 - 1.0;\n"
    "int place(float x) { return int(clamp(x, 0.0, 1.0) * last + 0.5); }\n"
    "void main() {\n"
    "    vec3 v = texture(picture, at).rgb;\n"
    "    vec3 l = vec3(texelFetch(light, ivec2(place(v.r), 0), 0).r, texelFetch(light, ivec2(place(v.g), 0), 0).r,\n"
    "                  texelFetch(light, ivec2(place(v.b), 0), 0).r);\n"
    "    l = mat3(0.6274, 0.0691, 0.0164, 0.3293, 0.9195, 0.0880, 0.0433, 0.0114, 0.8956) * l;\n"
    "    float most = max(max(l.r, l.g), l.b);\n"
    "    if (most > knee)\n" // most of most pictures lies below it, and is spared the question
    "        l *= texelFetch(curve, ivec2(place(sqrt(sqrt(most))), 0), 0).r;\n"
    "    vec3 u = sqrt(sqrt(clamp(l / room, 0.0, 1.0)));\n"
    "    vec3 pq = vec3(texelFetch(signal, ivec2(place(u.r), 0), 0).r, texelFetch(signal, ivec2(place(u.g), 0), 0).r,\n"
    "                   texelFetch(signal, ivec2(place(u.b), 0), 0).r);\n"
    "    float noise = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));\n"
    "    colour = vec4(pq + (noise - 0.5) / 1023.0, 1.0);\n"
    "}\n";

static const char droid_look_text[] =
    "#version 300 es\n"
    "#extension GL_OES_EGL_image_external_essl3 : require\n"
    "precision mediump float;\n"
    "uniform samplerExternalOES picture;\n"
    "in vec2 at;\n"
    "out vec4 colour;\n"
    "void main() {\n"
    "    colour = vec4(dot(texture(picture, at).rgb, vec3(0.2126, 0.7152, 0.0722)));\n"
    "}\n";

// Why a step of setting this up failed, for the log: once, since nothing is tried again.
static int droid_gl_no(const char *step)
{
    emitf(2, "raising SDR: %s failed (EGL 0x%x)", step, (unsigned) eglGetError());
    return 0;
}

static GLuint droid_program(const char *fragment)
{
    GLuint program = glCreateProgram();
    const char *texts[2] = { droid_corner, fragment };
    GLenum kinds[2] = { GL_VERTEX_SHADER, GL_FRAGMENT_SHADER };
    for (int i = 0; i < 2; i++) {
        GLuint shader = glCreateShader(kinds[i]);
        glShaderSource(shader, 1, &texts[i], NULL);
        glCompileShader(shader);
        GLint ok = 0;
        glGetShaderiv(shader, GL_COMPILE_STATUS, &ok);
        if (!ok) {
            char why[256] = "";
            glGetShaderInfoLog(shader, sizeof(why), NULL, why);
            emitf(1, "a shader for raising SDR does not compile: %s", why);
        }
        glAttachShader(program, shader);
        glDeleteShader(shader);
    }
    glLinkProgram(program);
    GLint ok = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &ok);
    if (!ok) {
        glDeleteProgram(program);
        return 0;
    }
    return program;
}

// The context and everything drawn with it. Left current on return when it succeeds.
static int droid_gl_begin(struct droid_gl *gl)
{
    if (gl->context != EGL_NO_CONTEXT)
        return eglMakeCurrent(gl->display, gl->surface, gl->surface, gl->context) ? 1 : droid_gl_no("taking up the context");

    gl->display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    if (gl->display == EGL_NO_DISPLAY || !eglInitialize(gl->display, NULL, NULL))
        return droid_gl_no("opening the display");
    const char *has = eglQueryString(gl->display, EGL_EXTENSIONS);
    gl->mastering = has && strstr(has, "EGL_EXT_surface_SMPTE2086_metadata");
    gl->levels = has && strstr(has, "EGL_EXT_surface_CTA861_3_metadata");
    gl->config = droid_gl_format(gl->display, has, &gl->bits);
    if (!gl->config)
        return droid_gl_no("finding a format of ten bits or more");
    const EGLint version[] = { EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE };
    gl->context = eglCreateContext(gl->display, gl->config, EGL_NO_CONTEXT, version);
    if (gl->context == EGL_NO_CONTEXT)
        return droid_gl_no("making a context");
    if (!eglMakeCurrent(gl->display, EGL_NO_SURFACE, EGL_NO_SURFACE, gl->context))
        return droid_gl_no("using the context without a surface");

    gl->show = droid_program(droid_show_text);
    gl->look = droid_program(droid_look_text);
    if (!gl->show || !gl->look)
        return droid_gl_no("building the shaders");
    gl->show_crop = glGetUniformLocation(gl->show, "crop");
    gl->show_room = glGetUniformLocation(gl->show, "room");
    gl->show_knee = glGetUniformLocation(gl->show, "knee");
    gl->show_light = glGetUniformLocation(gl->show, "light");
    gl->show_curve = glGetUniformLocation(gl->show, "curve");
    gl->show_signal = glGetUniformLocation(gl->show, "signal");
    gl->show_picture = glGetUniformLocation(gl->show, "picture");
    gl->look_crop = glGetUniformLocation(gl->look, "crop");
    gl->look_picture = glGetUniformLocation(gl->look, "picture");

    glGenTextures(1, &gl->picture);
    glBindTexture(GL_TEXTURE_EXTERNAL_OES, gl->picture);
    glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);

    // Half floats, finer than the signal that leaves for the television, and entries enough
    // that the nearest one will do: blending between entries of this kind is what a
    // television box's graphics chip is slowest at.
    GLuint *tables[3] = { &gl->light, &gl->curve, &gl->signal };
    for (int i = 0; i < 3; i++) {
        glGenTextures(1, tables[i]);
        glBindTexture(GL_TEXTURE_2D, *tables[i]);
        glTexStorage2D(GL_TEXTURE_2D, 1, GL_R16F, DROID_TABLE, 1);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }
    // BT.1886 for a display whose black is a thousandth of its white, that black taken off.
    float levels[DROID_TABLE];
    const float black = 0.001f, root = powf(black, 1 / 2.4f);
    for (int i = 0; i < DROID_TABLE; i++) {
        float v = (float) i / (DROID_TABLE - 1);
        levels[i] = fmaxf((powf(v * (1 - root) + root, 2.4f) - black) / (1 - black), 0);
    }
    glBindTexture(GL_TEXTURE_2D, gl->light);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, DROID_TABLE, 1, GL_RED, GL_FLOAT, levels);
    gl->curve_peak = gl->signal_most = -1;

    glGenTextures(1, &gl->look_into);
    glBindTexture(GL_TEXTURE_2D, gl->look_into);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, DROID_LOOK_W, DROID_LOOK_H);
    glGenFramebuffers(1, &gl->look_frame);
    glBindFramebuffer(GL_FRAMEBUFFER, gl->look_frame);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, gl->look_into, 0);
    int whole = glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
    glBindFramebuffer(GL_FRAMEBUFFER, 0);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    glPixelStorei(GL_PACK_ALIGNMENT, 1);
    return whole ? 1 : droid_gl_no("making a place to read levels from");
}

// The window as a surface of the picture's own size (the system fits it to the screen, as it
// does a decoder's), marked as BT.2020 PQ. Current on return when it succeeds.
static int droid_gl_surface(struct droid_gl *gl, ANativeWindow *window, int width, int height)
{
    if (gl->surface != EGL_NO_SURFACE && gl->width == width && gl->height == height)
        return 1;
    eglMakeCurrent(gl->display, EGL_NO_SURFACE, EGL_NO_SURFACE, gl->context);
    if (gl->surface != EGL_NO_SURFACE)
        eglDestroySurface(gl->display, gl->surface);
    gl->surface = EGL_NO_SURFACE;
    EGLint format = 0;
    eglGetConfigAttrib(gl->display, gl->config, EGL_NATIVE_VISUAL_ID, &format);
    ANativeWindow_setBuffersGeometry(window, width, height, format);
    const EGLint as[] = { EGL_GL_COLORSPACE_KHR, EGL_GL_COLORSPACE_BT2020_PQ_EXT, EGL_NONE };
    gl->surface = eglCreateWindowSurface(gl->display, gl->config, window, as);
    if (gl->surface == EGL_NO_SURFACE)
        return droid_gl_no("making the window a BT.2020 PQ surface");
    gl->width = width;
    gl->height = height;
    gl->said_most = -1;
    if (!eglMakeCurrent(gl->display, gl->surface, gl->surface, gl->context))
        return droid_gl_no("drawing into the window");
    emitf(3, "raising SDR: %dx%d, %d bits a colour, BT.2020 PQ%s%s", width, height, gl->bits,
          gl->mastering ? ", with mastering metadata" : "", gl->levels ? " and light levels" : "");
    return 1;
}

// What the television is told of the picture: graded within BT.709's colours, nothing in it
// brighter than `most`. With that it has no reason to press the highlights down again.
static void droid_gl_say(struct droid_gl *gl, float most, float white)
{
    if (most == gl->said_most)
        return;
    gl->said_most = most;
    if (gl->mastering) {
        const struct { EGLint name; float value; } all[] = {
            { EGL_SMPTE2086_DISPLAY_PRIMARY_RX_EXT, 0.640f }, { EGL_SMPTE2086_DISPLAY_PRIMARY_RY_EXT, 0.330f },
            { EGL_SMPTE2086_DISPLAY_PRIMARY_GX_EXT, 0.300f }, { EGL_SMPTE2086_DISPLAY_PRIMARY_GY_EXT, 0.600f },
            { EGL_SMPTE2086_DISPLAY_PRIMARY_BX_EXT, 0.150f }, { EGL_SMPTE2086_DISPLAY_PRIMARY_BY_EXT, 0.060f },
            { EGL_SMPTE2086_WHITE_POINT_X_EXT, 0.3127f },     { EGL_SMPTE2086_WHITE_POINT_Y_EXT, 0.3290f },
            { EGL_SMPTE2086_MAX_LUMINANCE_EXT, most },        { EGL_SMPTE2086_MIN_LUMINANCE_EXT, 0.005f },
        };
        for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++)
            eglSurfaceAttrib(gl->display, gl->surface, all[i].name, (EGLint) lrintf(all[i].value * DROID_METADATA_SCALE));
    }
    if (gl->levels) {
        eglSurfaceAttrib(gl->display, gl->surface, EGL_CTA861_3_MAX_CONTENT_LIGHT_LEVEL_EXT,
                         (EGLint) lrintf(most * DROID_METADATA_SCALE));
        eglSurfaceAttrib(gl->display, gl->surface, EGL_CTA861_3_MAX_FRAME_AVERAGE_LEVEL_EXT,
                         (EGLint) lrintf(white * DROID_METADATA_SCALE));
    }
}

static void droid_gl_end(struct droid_gl *gl)
{
    if (gl->display != EGL_NO_DISPLAY)
        eglMakeCurrent(gl->display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
}

// Everything given back, and the window left free for a decoder.
static void droid_gl_free(struct droid_gl *gl, ANativeWindow *window)
{
    if (gl->context != EGL_NO_CONTEXT) {
        if (eglMakeCurrent(gl->display, EGL_NO_SURFACE, EGL_NO_SURFACE, gl->context)) {
            glDeleteProgram(gl->show);
            glDeleteProgram(gl->look);
            glDeleteTextures(1, &gl->picture);
            glDeleteTextures(1, &gl->light);
            glDeleteTextures(1, &gl->curve);
            glDeleteTextures(1, &gl->signal);
            glDeleteTextures(1, &gl->look_into);
            glDeleteFramebuffers(1, &gl->look_frame);
        }
        eglMakeCurrent(gl->display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
        if (gl->surface != EGL_NO_SURFACE) {
            eglDestroySurface(gl->display, gl->surface);
            ANativeWindow_setBuffersGeometry(window, 0, 0, 0);
        }
        eglDestroyContext(gl->display, gl->context);
    }
    // The display is the whole program's (its interface draws through it too): never closed.
    int failed = gl->failed;
    memset(gl, 0, sizeof(*gl));
    gl->failed = failed;
}

// Draw the picture in `buffer` into the window, to be shown at `at_ns`. Returns 0 when this
// device cannot.
static int droid_gl_draw(struct droid_gl *gl, ANativeWindow *window, AHardwareBuffer *buffer,
                         const AImageCropRect *part, int64_t at_ns, const struct bsv_target *target, double seconds,
                         int fresh)
{
    AHardwareBuffer_Desc all;
    AHardwareBuffer_describe(buffer, &all);
    if (!all.width || !all.height)
        return droid_gl_no("reading the picture's size");
    int left = 0, top = 0, right = (int) all.width, bottom = (int) all.height;
    if (part && part->right > part->left && part->bottom > part->top && part->right <= right && part->bottom <= bottom) {
        left = part->left;
        top = part->top;
        right = part->right;
        bottom = part->bottom;
    }
    if (!droid_gl_begin(gl) || !droid_gl_surface(gl, window, right - left, bottom - top))
        return 0;

    const EGLint keep[] = { EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE };
    EGLImageKHR image = eglCreateImageKHR(gl->display, EGL_NO_CONTEXT, EGL_NATIVE_BUFFER_ANDROID,
                                          eglGetNativeClientBufferANDROID(buffer), keep);
    if (image == EGL_NO_IMAGE_KHR)
        return droid_gl_no("taking the decoder's picture as a texture");
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_EXTERNAL_OES, gl->picture);
    while (glGetError() != GL_NO_ERROR) {
    }
    glEGLImageTargetTexture2DOES(GL_TEXTURE_EXTERNAL_OES, (GLeglImageOES) image);
    // A picture that would not become the texture says so here, not when it is handed over:
    // drawn anyway it would be black, or the one before, and taken for shown.
    GLenum taken = glGetError();
    if (taken != GL_NO_ERROR) {
        glBindTexture(GL_TEXTURE_EXTERNAL_OES, 0);
        eglDestroyImageKHR(gl->display, image);
        emitf(2, "raising SDR: binding the decoder's picture as a texture failed (GL 0x%x)", (unsigned) taken);
        return 0;
    }
    // The picture's own edges: the window is as large as the picture, so each of its pixels
    // then lies on the middle of one of the picture's, and nothing is blended.
    float crop[4] = { (float) left / all.width, (float) top / all.height, (float) right / all.width,
                      (float) bottom / all.height };

    // What the picture is like, and from that how far its white goes.
    float white = target->expand_white > 0 ? target->expand_white : 203.0f;
    float knee = target->expand_knee > 0 ? target->expand_knee : BSV_EXPAND_KNEE;
    float most = FFMAX(target->max_nits, white);
    float peak = white;
    if (target->expand_knee > 0 && target->expand_judge) {
        uint8_t levels[DROID_LOOK_W * DROID_LOOK_H * 4];
        glBindFramebuffer(GL_FRAMEBUFFER, gl->look_frame);
        glViewport(0, 0, DROID_LOOK_W, DROID_LOOK_H);
        glUseProgram(gl->look);
        glUniform4fv(gl->look_crop, 1, crop);
        glUniform1i(gl->look_picture, 0);
        glDrawArrays(GL_TRIANGLES, 0, 3);
        glReadPixels(0, 0, DROID_LOOK_W, DROID_LOOK_H, GL_RGBA, GL_UNSIGNED_BYTE, levels);
        glBindFramebuffer(GL_FRAMEBUFFER, 0);
        struct bsv_light light;
        bsv_light_of_levels(levels, DROID_LOOK_W * DROID_LOOK_H, 4, &light);
        peak = target->expand_judge(target->expand_judge_user, &light, seconds, fresh);
        peak = av_clipf(peak, white, most);
    }
    gl->peak = peak;

    // A step of a cd/m² is far below what the eye tells apart, and saves making the table
    // anew for every picture of a slow change.
    peak = roundf(peak);
    float table[DROID_TABLE];
    if (peak != gl->curve_peak || white != gl->curve_white || knee != gl->curve_knee) {
        bsv_expand_gains(table, DROID_TABLE, white, knee, peak);
        glActiveTexture(GL_TEXTURE1);
        glBindTexture(GL_TEXTURE_2D, gl->curve);
        glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, DROID_TABLE, 1, GL_RED, GL_FLOAT, table);
        gl->curve_peak = peak;
        gl->curve_white = white;
        gl->curve_knee = knee;
    }
    if (white != gl->signal_white || most != gl->signal_most) {
        for (int i = 0; i < DROID_TABLE; i++) {
            float u = (float) i / (DROID_TABLE - 1);
            table[i] = bsv_pq_from_nits(most * u * u * u * u);
        }
        glActiveTexture(GL_TEXTURE1);
        glBindTexture(GL_TEXTURE_2D, gl->signal);
        glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, DROID_TABLE, 1, GL_RED, GL_FLOAT, table);
        gl->signal_white = white;
        gl->signal_most = most;
    }

    glViewport(0, 0, gl->width, gl->height);
    glUseProgram(gl->show);
    glUniform4fv(gl->show_crop, 1, crop);
    glUniform1f(gl->show_room, most / white);
    // A shade under the curve's own beginning, so that no pixel it would move is passed by.
    glUniform1f(gl->show_knee, powf(knee, 2.4f) * 0.98f);
    glUniform1i(gl->show_picture, 0);
    const GLuint tables[3] = { gl->light, gl->curve, gl->signal };
    const GLint names[3] = { gl->show_light, gl->show_curve, gl->show_signal };
    for (int i = 0; i < 3; i++) {
        glActiveTexture(GL_TEXTURE1 + i);
        glBindTexture(GL_TEXTURE_2D, tables[i]);
        glUniform1i(names[i], 1 + i);
    }
    glDrawArrays(GL_TRIANGLES, 0, 3);
    // The picture is finished before it is handed over. Left to finish in its own time, it
    // holds up the next picture's reading of its levels for most of a refresh of the screen
    // (36 ms of 42 at 24 pictures a second on an Nvidia Shield), and the player with it.
    glFinish();

    droid_gl_say(gl, most, white);
    eglPresentationTimeANDROID(gl->display, gl->surface, at_ns);
    int shown = eglSwapBuffers(gl->display, gl->surface);
    if (!shown)
        droid_gl_no("handing the picture to the screen");
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_EXTERNAL_OES, 0);
    eglDestroyImageKHR(gl->display, image);
    return shown;
}
