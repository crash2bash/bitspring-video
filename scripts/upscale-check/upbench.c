// One picture through libplacebo's renderer the way the player draws it, with the scaling
// under test: the renderer's own filters, or shaders in mpv's format in front of them. Writes
// the result as 16-bit RGB and says what a picture took on the GPU. See ../upscale-check.sh.
//
//   upbench --in small.yuv W H BITS [420|444] --out out.rgb OW OH
//           [--shader file.glsl]... [--opts "k=v,k=v"] [--preset fast|default|high]
//           [--chroma left|center|topleft] [--pq] [--iters N] [--passes] [--debug]
//
// The picture is planar YUV as FFmpeg's rawvideo holds it (yuv420p, yuv420p10le, yuv444p16le),
// BT.709 in video range, or with --pq BT.2020 PQ. "burst" is the figure to go by: many
// pictures handed to the GPU one after another and waited for once. The renderer's own timing
// of its passes ("gpu") counts about a third of what compute shaders take through MoltenVK.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdbool.h>
#include <time.h>

#include <libplacebo/log.h>
#include <libplacebo/options.h>
#include <libplacebo/renderer.h>
#include <libplacebo/shaders/custom.h>
#include <libplacebo/utils/upload.h>
#include <libplacebo/vulkan.h>

static uint64_t pass_ns;
static bool show_passes;

static void on_pass(void *priv, const struct pl_render_info *info)
{
    pass_ns += info->pass->last;
    if (show_passes)
        fprintf(stderr, "  pass %-48.48s last %7.3f ms  avg %7.3f ms\n",
                info->pass->shader ? info->pass->shader->description : "?",
                info->pass->last / 1e6, info->pass->average / 1e6);
}

static double now_ms(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1e3 + ts.tv_nsec / 1e6;
}

static void *read_file(const char *path, size_t *len)
{
    FILE *f = fopen(path, "rb");
    if (!f) { perror(path); exit(1); }
    fseek(f, 0, SEEK_END);
    *len = ftell(f);
    fseek(f, 0, SEEK_SET);
    void *data = malloc(*len + 1);
    if (fread(data, 1, *len, f) != *len) { perror(path); exit(1); }
    ((char *) data)[*len] = 0;
    fclose(f);
    return data;
}

int main(int argc, char **argv)
{
    const char *in = NULL, *out = NULL, *opts_str = NULL, *preset = "high";
    const char *shaders[16];
    int nshaders = 0, w = 0, h = 0, bits = 8, sub = 420, ow = 0, oh = 0, iters = 30;
    int log_level = PL_LOG_WARN;
    bool pq = false;
    enum pl_chroma_location chroma = PL_CHROMA_LEFT;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--in") && i + 4 < argc) {
            in = argv[++i]; w = atoi(argv[++i]); h = atoi(argv[++i]); bits = atoi(argv[++i]);
            if (i + 1 < argc && (!strcmp(argv[i + 1], "420") || !strcmp(argv[i + 1], "444")))
                sub = atoi(argv[++i]);
        } else if (!strcmp(argv[i], "--out") && i + 3 < argc) {
            out = argv[++i]; ow = atoi(argv[++i]); oh = atoi(argv[++i]);
        } else if (!strcmp(argv[i], "--shader") && i + 1 < argc && nshaders < 16) {
            shaders[nshaders++] = argv[++i];
        } else if (!strcmp(argv[i], "--opts") && i + 1 < argc) {
            opts_str = argv[++i];
        } else if (!strcmp(argv[i], "--preset") && i + 1 < argc) {
            preset = argv[++i];
        } else if (!strcmp(argv[i], "--iters") && i + 1 < argc) {
            iters = atoi(argv[++i]);
        } else if (!strcmp(argv[i], "--chroma") && i + 1 < argc) {
            chroma = !strcmp(argv[++i], "center") ? PL_CHROMA_CENTER : !strcmp(argv[i], "topleft") ? PL_CHROMA_TOP_LEFT : PL_CHROMA_LEFT;
        } else if (!strcmp(argv[i], "--pq")) {
            pq = true;
        } else if (!strcmp(argv[i], "--passes")) {
            show_passes = true;
        } else if (!strcmp(argv[i], "--debug")) {
            log_level = PL_LOG_DEBUG;
        } else {
            fprintf(stderr, "unknown argument %s\n", argv[i]);
            return 2;
        }
    }
    if (!in || !ow) { fprintf(stderr, "need --in and --out\n"); return 2; }

    pl_log log = pl_log_create(PL_API_VER, pl_log_params(
        .log_cb = pl_log_color, .log_level = log_level));
    pl_vulkan vk = pl_vulkan_create(log, pl_vulkan_params(.allow_software = false));
    if (!vk) { fprintf(stderr, "no Vulkan device\n"); return 1; }
    pl_gpu gpu = vk->gpu;
    pl_renderer rr = pl_renderer_create(log, gpu);
    pl_options opts = pl_options_alloc(log);
    pl_options_reset(opts, !strcmp(preset, "fast") ? &pl_render_fast_params
                           : !strcmp(preset, "default") ? &pl_render_default_params
                           : &pl_render_high_quality_params);
    if (opts_str && !pl_options_load(opts, opts_str)) {
        fprintf(stderr, "bad options: %s\n", opts_str);
        return 2;
    }
    // The result is compared number for number, and only the scaling is under test: no dither
    // noise, and no debanding with its grain, which the "high" preset has and the others
    // have not.
    opts->params.dither_params = NULL;
    opts->params.deband_params = NULL;
    opts->params.info_callback = on_pass;

    const struct pl_hook *hooks[16];
    for (int i = 0; i < nshaders; i++) {
        size_t len;
        char *text = read_file(shaders[i], &len);
        hooks[i] = pl_mpv_user_shader_parse(gpu, text, len);
        if (!hooks[i]) { fprintf(stderr, "cannot parse %s\n", shaders[i]); return 1; }
        free(text);
    }
    opts->params.hooks = hooks;
    opts->params.num_hooks = nshaders;

    // The picture: planar YUV, BT.709, limited range, chroma sited left as MPEG-2 has it.
    size_t len;
    uint8_t *data = read_file(in, &len);
    int bytes = bits > 8 ? 2 : 1;
    int cw = sub == 420 ? (w + 1) / 2 : w, ch = sub == 420 ? (h + 1) / 2 : h;
    size_t need = (size_t) bytes * ((size_t) w * h + 2 * (size_t) cw * ch);
    if (len < need) { fprintf(stderr, "%s is too small for %dx%d\n", in, w, h); return 1; }

    struct pl_frame image = {
        .num_planes = 3,
        .repr = {
            .sys = PL_COLOR_SYSTEM_BT_709,
            .levels = PL_COLOR_LEVELS_LIMITED,
            .alpha = PL_ALPHA_NONE,
            .bits = { .sample_depth = bytes * 8, .color_depth = bits, .bit_shift = 0 },
        },
        .color = pl_color_space_bt709,
        .crop = { 0, 0, w, h },
    };
    if (pq) {
        image.repr.sys = PL_COLOR_SYSTEM_BT_2020_NC;
        image.color = pl_color_space_hdr10;
    }
    pl_tex tex[3] = { 0 };
    uint8_t *p = data;
    for (int i = 0; i < 3; i++) {
        int pw = i ? cw : w, ph = i ? ch : h;
        struct pl_plane_data pd = {
            .type = PL_FMT_UNORM,
            .width = pw,
            .height = ph,
            .component_size = { bytes * 8 },
            .component_map = { i },
            .pixel_stride = bytes,
            .pixels = p,
        };
        if (!pl_upload_plane(gpu, &image.planes[i], &tex[i], &pd)) {
            fprintf(stderr, "cannot upload plane %d\n", i);
            return 1;
        }
        p += (size_t) bytes * pw * ph;
    }
    if (sub == 420)
        pl_frame_set_chroma_location(&image, chroma);

    pl_fmt fmt = pl_find_named_fmt(gpu, "rgba16");
    pl_tex target_tex = pl_tex_create(gpu, pl_tex_params(
        .w = ow, .h = oh, .format = fmt,
        .renderable = true, .host_readable = true, .blit_dst = true, .sampleable = true));
    if (!target_tex) { fprintf(stderr, "cannot create the target\n"); return 1; }
    struct pl_frame target = {
        .num_planes = 1,
        .planes = { { .texture = target_tex, .components = 4, .component_mapping = { 0, 1, 2, 3 } } },
        .repr = {
            .sys = PL_COLOR_SYSTEM_RGB,
            .levels = PL_COLOR_LEVELS_FULL,
            .alpha = PL_ALPHA_NONE,
            .bits = { .sample_depth = 16, .color_depth = 16 },
        },
        .color = pl_color_space_bt709,
        .crop = { 0, 0, ow, oh },
    };

    if (pq)
        target.color = pl_color_space_hdr10;
    // The first render compiles the shaders; it is timed apart from the rest.
    double t0 = now_ms();
    if (!pl_render_image(rr, &image, &target, &opts->params)) { fprintf(stderr, "render failed\n"); return 1; }
    pl_gpu_finish(gpu);
    double first = now_ms() - t0;

    double wall = 0, gpu_ms = 0;
    int counted = 0;
    for (int i = 0; i < iters; i++) {
        pass_ns = 0;
        bool last = i == iters - 1;
        bool keep = show_passes;
        show_passes = keep && last;
        double t = now_ms();
        if (!pl_render_image(rr, &image, &target, &opts->params)) { fprintf(stderr, "render failed\n"); return 1; }
        pl_gpu_finish(gpu);
        double took = now_ms() - t;
        show_passes = keep;
        if (i >= iters / 3) { // the timers lag a few frames behind
            wall += took;
            gpu_ms += pass_ns / 1e6;
            counted++;
        }
    }
    // Throughput: many pictures handed to the GPU one after another, waited for once.
    double tb = now_ms();
    int burst = iters * 3;
    for (int i = 0; i < burst; i++)
        if (!pl_render_image(rr, &image, &target, &opts->params)) { fprintf(stderr, "render failed\n"); return 1; }
    pl_gpu_finish(gpu);
    double per = (now_ms() - tb) / burst;
    printf("burst %.2f ms  ", per);
    struct pl_render_errors errs = pl_renderer_get_errors(rr);
    printf("first %.0f ms  wall %.2f ms  gpu %.2f ms  errors %#x\n",
           first, counted ? wall / counted : 0, counted ? gpu_ms / counted : 0, errs.errors);
    // The renderer goes on without what failed (a shader that did not compile gives way to
    // its own filter): that picture and its time are not what was asked for.
    if (errs.errors) {
        fprintf(stderr, "the renderer gave up a part of the work (errors %#x, %d shaders disabled)\n",
                errs.errors, errs.num_disabled_hooks);
        return 1;
    }

    if (out && strcmp(out, "-")) {
        uint16_t *rgba = malloc((size_t) ow * oh * 8);
        if (!pl_tex_download(gpu, pl_tex_transfer_params(.tex = target_tex, .ptr = rgba))) {
            fprintf(stderr, "cannot read the result back\n");
            return 1;
        }
        FILE *f = fopen(out, "wb");
        if (!f) { perror(out); return 1; }
        uint16_t *row = malloc((size_t) ow * 6);
        for (int y = 0; y < oh; y++) {
            const uint16_t *s = rgba + (size_t) y * ow * 4;
            for (int x = 0; x < ow; x++) {
                row[x * 3] = s[x * 4]; row[x * 3 + 1] = s[x * 4 + 1]; row[x * 3 + 2] = s[x * 4 + 2];
            }
            fwrite(row, 6, ow, f);
        }
        fclose(f);
    }
    return 0;
}
