// The picture of a moment between two frames, drawn from the movement found between them.
// Part of bsv.c (the renderer's half of motion.h); included where libplacebo draws.
//
// Three small steps on the graphics card for every refresh of the display that falls between
// two pictures a and b, at the moment t of the way from a to b:
//
//   1. For every point of the field: where in a, and where in b, what is at this point at
//      moment t comes from. The forward field says where a's points are going, not where a
//      point of the new picture came from, so that is found by stepping: a point p of a
//      arrives here if p + t * forward(p) is here.
//   2. For every point of the field: how much of it to take from b rather than a. By time, to
//      begin with (t of it); but a part that cannot be followed from a to b and back is
//      something b does not show (it is covered there, or has left the picture), and is
//      taken from a alone, and the same the other way round.
//   3. For every point of every plane of the picture: a read where step 1 says and b read
//      where it says, mixed as step 2 says.
//
// The planes drawn are of the picture's own size, depth and layout, so everything the
// renderer does afterwards (colour, HDR, scaling, grain) is done as for any picture.
//
// Measured on 2026-12-11 on a film's frames (Tears of Steel at 1920x800, every second picture
// left out and drawn again, 166 of them, as scripts/motion-check.sh does it): 33.6 dB of
// brightness against the truth in the player, and 33.7 dB and VMAF 75.1 for the same sums
// done outside it, where the two neighbours mixed give 28.5 and 43.3, the system's own maker
// of whole pictures 34.0 and 74.7, and RIFE 4.6 34.3 and 79.9.

static const struct bsv_motion_tag *motion_tag(const AVBufferRef *ref)
{
    if (!ref || ref->size != sizeof(struct bsv_motion_tag))
        return NULL;
    const struct bsv_motion_tag *tag = (const struct bsv_motion_tag *) ref->data;
    return tag->magic == BSV_MOTION_MAGIC ? tag : NULL;
}

static const char MOTION_MOVED[] =
    "vec2 bsv_p = bsv_pos, bsv_q = bsv_pos;\n"
    "for (int bsv_i = 0; bsv_i < 3; bsv_i++) {\n"
    "    bsv_p = bsv_pos - bsv_t * textureLod(bsv_fwd, bsv_p, 0.0).xy / bsv_field;\n"
    "    bsv_q = bsv_pos - (1.0 - bsv_t) * textureLod(bsv_bwd, bsv_q, 0.0).xy / bsv_field;\n"
    "}\n"
    "color = vec4(bsv_p - bsv_pos, bsv_q - bsv_pos);\n";

static const char MOTION_SHARE[] =
    "vec4 bsv_m = textureLod(bsv_moved, bsv_pos, 0.0);\n"
    "vec2 bsv_p = bsv_pos + bsv_m.xy, bsv_q = bsv_pos + bsv_m.zw;\n"
    "vec2 bsv_fa = textureLod(bsv_fwd, bsv_p, 0.0).xy, bsv_fb = textureLod(bsv_bwd, bsv_q, 0.0).xy;\n"
    // There and back again: nothing left over for a part both pictures show.
    "vec2 bsv_ea = bsv_fa + textureLod(bsv_bwd, bsv_p + bsv_fa / bsv_field, 0.0).xy;\n"
    "vec2 bsv_eb = bsv_fb + textureLod(bsv_fwd, bsv_q + bsv_fb / bsv_field, 0.0).xy;\n"
    "float bsv_wa = (1.0 - bsv_t) * exp(-dot(bsv_ea, bsv_ea));\n"
    "float bsv_wb = bsv_t * exp(-dot(bsv_eb, bsv_eb));\n"
    // What comes from beyond the picture's edge is not in that picture at all.
    "vec2 bsv_ia = step(vec2(0.0), bsv_p) * step(bsv_p, vec2(1.0));\n"
    "vec2 bsv_ib = step(vec2(0.0), bsv_q) * step(bsv_q, vec2(1.0));\n"
    "bsv_wa = bsv_wa * bsv_ia.x * bsv_ia.y + 1e-4;\n"
    "bsv_wb = bsv_wb * bsv_ib.x * bsv_ib.y + 1e-4;\n"
    "color = vec4(bsv_wb / (bsv_wa + bsv_wb), 0.0, 0.0, 1.0);\n";

static const char MOTION_PLANE[] =
    "vec4 bsv_m = textureLod(bsv_moved, bsv_pos, 0.0);\n"
    "float bsv_s = textureLod(bsv_share, bsv_pos, 0.0).x;\n"
    "color = mix(textureLod(bsv_a, bsv_pos + bsv_m.xy, 0.0), textureLod(bsv_b, bsv_pos + bsv_m.zw, 0.0), bsv_s);\n";

// The same two where the movement was found as seen from the moment half-way (`halfway` in
// motion.h). What is at this point at moment t is found where it is in the middle, by stepping
// back along its way; from there the field says where it comes from in a and in b. At the
// middle itself that is the picture the network would have made. Towards either picture the
// two ways are bent to meet it: they need not be of one length (what moves may be slowing
// down), and a point would otherwise not quite be in its place as the picture itself comes.
#define MOTION_FROM_THE_MIDDLE \
    "vec2 bsv_q = bsv_pos;\n" \
    "for (int bsv_i = 0; bsv_i < 4; bsv_i++) {\n" \
    "    vec4 bsv_w = textureLod(bsv_fwd, bsv_q, 0.0);\n" \
    "    bsv_q = bsv_pos - (bsv_t - 0.5) * (bsv_w.zw - bsv_w.xy) / bsv_field;\n" \
    "}\n"

static const char MOTION_MOVED_HALFWAY[] =
    MOTION_FROM_THE_MIDDLE
    "vec4 bsv_m = textureLod(bsv_fwd, bsv_q, 0.0);\n"
    "vec2 bsv_bend = 0.5 * (bsv_m.xy + bsv_m.zw) * abs(2.0 * bsv_t - 1.0);\n"
    "color = vec4(bsv_q - bsv_pos, bsv_q - bsv_pos) + (bsv_m - bsv_bend.xyxy) / bsv_field.xyxy;\n";

static const char MOTION_SHARE_HALFWAY[] =
    MOTION_FROM_THE_MIDDLE
    "vec4 bsv_m = textureLod(bsv_moved, bsv_pos, 0.0);\n"
    "vec2 bsv_p = bsv_pos + bsv_m.xy, bsv_o = bsv_pos + bsv_m.zw;\n"
    "float bsv_first = textureLod(bsv_bwd, bsv_q, 0.0).x;\n"
    "vec2 bsv_ia = step(vec2(0.0), bsv_p) * step(bsv_p, vec2(1.0));\n"
    "vec2 bsv_ib = step(vec2(0.0), bsv_o) * step(bsv_o, vec2(1.0));\n"
    "float bsv_wa = (1.0 - bsv_t) * bsv_first * bsv_ia.x * bsv_ia.y + 1e-4;\n"
    "float bsv_wb = bsv_t * (1.0 - bsv_first) * bsv_ib.x * bsv_ib.y + 1e-4;\n"
    "color = vec4(bsv_wb / (bsv_wa + bsv_wb), 0.0, 0.0, 1.0);\n";

static void motion_timed(void *priv, const struct pl_dispatch_info *info)
{
    bsv_gpu *g = priv;
    g->motion.ns += info->last;
}

static struct pl_shader_desc motion_reads(const char *name, pl_tex tex)
{
    return (struct pl_shader_desc) {
        .desc = { .name = name, .type = PL_DESC_SAMPLED_TEX },
        .binding = {
            .object = tex,
            .address_mode = PL_TEX_ADDRESS_CLAMP,
            .sample_mode = PL_TEX_SAMPLE_LINEAR,
        },
    };
}

// Run one step into `target`. `field` is the size of the fields, in their points.
static bool motion_step(bsv_gpu *g, pl_tex target, const char *what, const char *body,
                        const struct pl_shader_desc *reads, int count, float t, const float field[2])
{
    static const float corners[4][2] = { { 0, 0 }, { 1, 0 }, { 0, 1 }, { 1, 1 } };
    pl_fmt two = pl_find_vertex_fmt(g->gpu, PL_FMT_FLOAT, 2);
    if (!two)
        return false;
    pl_shader sh = pl_dispatch_begin(g->motion.dp);
    bool ok = pl_shader_custom(sh, &(struct pl_custom_shader) {
        .description = what,
        .body = body,
        .input = PL_SHADER_SIG_NONE,
        .output = PL_SHADER_SIG_COLOR,
        .descriptors = reads,
        .num_descriptors = count,
        .variables = (struct pl_shader_var[]) {
            { .var = pl_var_float("bsv_t"), .data = &t, .dynamic = true },
            { .var = pl_var_vec2("bsv_field"), .data = field },
        },
        .num_variables = 2,
        .vertex_attribs = &(struct pl_shader_va) {
            .attr = { .name = "bsv_pos", .fmt = two },
            .data = { corners[0], corners[1], corners[2], corners[3] },
        },
        .num_vertex_attribs = 1,
    });
    if (!ok) {
        pl_dispatch_abort(g->motion.dp, &sh);
        return false;
    }
    return pl_dispatch_finish(g->motion.dp, pl_dispatch_params(.shader = &sh, .target = target));
}

// The picture a frame was mapped from, by the frame as the renderer has it.
static struct queued *motion_mapped(bsv_gpu *g, const struct pl_frame *frame)
{
    if (frame->num_planes < 1 || !frame->planes[0].texture)
        return NULL;
    for (int i = 0; i < BSV_MAPPED; i++) {
        if (g->mapped[i] && g->mapped[i]->key == frame->planes[0].texture)
            return g->mapped[i];
#if defined(_WIN32)
        // Or as NVIDIA's driver has made it over.
        if (g->mapped[i] && g->mapped[i]->made.did && g->mapped[i]->made.planes[0] == frame->planes[0].texture)
            return g->mapped[i];
#endif
    }
    return NULL;
}

// Whether the planes last drawn here are of the kind `frame` has: they can stand for it.
static bool motion_fits(const bsv_gpu *g, const struct pl_frame *frame)
{
    if (frame->num_planes < 1 || frame->num_planes > 4)
        return false;
    for (int p = 0; p < frame->num_planes; p++) {
        pl_tex ours = g->motion.planes[p], theirs = frame->planes[p].texture;
        if (!ours || !theirs || ours->params.w != theirs->params.w || ours->params.h != theirs->params.h
            || ours->params.format != theirs->params.format)
            return false;
    }
    return true;
}

// The moment drawn for the true moment `t` of the way from one picture to the next.
static float motion_moment(const bsv_gpu *g, double t)
{
    double at = t * MOTION_STEPS;
    int i = (int) at;
    i = i < 0 ? 0 : i >= MOTION_STEPS ? MOTION_STEPS - 1 : i;
    double part = at - i;
    float shown = (float) (g->motion.curve[i] * (1 - part) + g->motion.curve[i + 1] * part);
    return shown < 0 ? 0 : shown > 1 ? 1 : shown;
}

// Draw the picture for moment t between a and b into planes of our own, and describe it in
// `out` as the renderer describes a. False when there is nothing to draw it from, or it
// cannot be drawn here: the caller then shows the pictures as they are.
static bool motion_draw(bsv_gpu *g, const struct pl_frame *a, const struct pl_frame *b, float t, struct pl_frame *out)
{
    if (g->motion.failed)
        return false;
    struct queued *qa = motion_mapped(g, a), *qb = motion_mapped(g, b);
    if (!qa || !qb)
        return false;
    const struct bsv_motion_tag *ta = motion_tag(qa->tag), *tb = motion_tag(qb->tag);
    // The fields b carries must be those from a, and a the picture just before it.
    if (!ta || !tb || !tb->from || tb->from != ta->serial || !qb->fields[0] || !qb->fields[1])
        return false;
    bool fit = a->num_planes == b->num_planes && a->num_planes >= 1 && a->num_planes <= 4;
    const enum pl_fmt_caps needed = PL_FMT_CAP_RENDERABLE | PL_FMT_CAP_SAMPLEABLE | PL_FMT_CAP_LINEAR;
    for (int p = 0; fit && p < a->num_planes; p++) {
        // A plane kept bottom row first is read here as if it were not: left alone.
        pl_tex ta_ = a->planes[p].texture, tb_ = b->planes[p].texture;
        fit = !a->planes[p].flipped && !b->planes[p].flipped && ta_ && tb_ && ta_->params.w == tb_->params.w
              && ta_->params.h == tb_->params.h && ta_->params.format == tb_->params.format
              && (ta_->params.format->caps & needed) == needed;
    }
    if (!fit) {
        // One pair at a change of size is passed over. Pair after pair is this video's
        // pictures: the movement is not looked for any more either (bsv_gpu_motion_draws).
        if (++g->motion.unfit >= 8 && !g->motion.failed) {
            g->motion.failed = true;
            emit(2, "the pictures of this video are not of a kind the picture between two is drawn on: they are shown as they are");
        }
        return false;
    }
    g->motion.unfit = 0;

    pl_fmt wide = pl_find_fmt(g->gpu, PL_FMT_FLOAT, 4, 16, 16, needed);
    if (!g->motion.dp) {
        g->motion.dp = pl_dispatch_create(g->log, g->gpu);
        if (g->motion.dp)
            pl_dispatch_callback(g->motion.dp, g, motion_timed);
    }
    bool ok = wide && g->motion.dp;
    const float field[2] = { (float) tb->width, (float) tb->height };
    if (ok) {
        const struct pl_tex_params small = {
            .w = tb->width,
            .h = tb->height,
            .format = wide,
            .renderable = true,
            .sampleable = true,
        };
        ok = pl_tex_recreate(g->gpu, &g->motion.moved, &small) && pl_tex_recreate(g->gpu, &g->motion.share, &small);
    }
    if (ok) {
        const struct pl_shader_desc reads[] = {
            motion_reads("bsv_fwd", qb->fields[0]),
            motion_reads("bsv_bwd", qb->fields[1]),
        };
        ok = motion_step(g, g->motion.moved, "movement: where each part comes from",
                         tb->halfway ? MOTION_MOVED_HALFWAY : MOTION_MOVED, reads, 2, t, field);
    }
    if (ok) {
        const struct pl_shader_desc reads[] = {
            motion_reads("bsv_fwd", qb->fields[0]),
            motion_reads("bsv_bwd", qb->fields[1]),
            motion_reads("bsv_moved", g->motion.moved),
        };
        ok = motion_step(g, g->motion.share, "movement: which picture each part is taken from",
                         tb->halfway ? MOTION_SHARE_HALFWAY : MOTION_SHARE, reads, 3, t, field);
    }
    for (int p = 0; ok && p < a->num_planes; p++) {
        pl_tex from = a->planes[p].texture;
        ok = pl_tex_recreate(g->gpu, &g->motion.planes[p], pl_tex_params(
            .w = from->params.w,
            .h = from->params.h,
            .format = from->params.format,
            .renderable = true,
            .sampleable = true,
            .host_readable = g->motion.check && (from->params.format->caps & PL_FMT_CAP_HOST_READABLE),
        ));
        if (!ok)
            break;
        const struct pl_shader_desc reads[] = {
            motion_reads("bsv_moved", g->motion.moved),
            motion_reads("bsv_share", g->motion.share),
            motion_reads("bsv_a", from),
            motion_reads("bsv_b", b->planes[p].texture),
        };
        ok = motion_step(g, g->motion.planes[p], "movement: the picture between two", MOTION_PLANE, reads, 4, t, field);
    }
    if (!ok) {
        g->motion.failed = true;
        emit(2, "the picture between two cannot be drawn on this graphics card: pictures are shown as they are");
        return false;
    }
    if (!g->motion.said) {
        g->motion.said = true;
        emitf(3, "pictures between two are drawn from the movement between them, a field of %dx%d", tb->width,
              tb->height);
    }
    *out = *a;
    for (int p = 0; p < a->num_planes; p++)
        out->planes[p].texture = g->motion.planes[p];
    return true;
}

// For scripts/motion-check: write the first plane of the picture just drawn to a file.
static void motion_check(bsv_gpu *g, int64_t pts)
{
    pl_tex tex = g->motion.planes[0];
    if (!tex || !tex->params.host_readable)
        return;
    size_t pitch = (size_t) tex->params.w * tex->params.format->texel_size;
    uint8_t *data = av_malloc(pitch * tex->params.h);
    char path[1024];
    snprintf(path, sizeof(path), "%s/%010lld_%dx%d_%d.plane", g->motion.check, (long long) pts,
             tex->params.w, tex->params.h, (int) tex->params.format->texel_size);
    FILE *file = data ? fopen(path, "wb") : NULL;
    if (file && pl_tex_download(g->gpu, pl_tex_transfer_params(.tex = tex, .ptr = data, .row_pitch = pitch)))
        fwrite(data, 1, pitch * tex->params.h, file);
    if (file)
        fclose(file);
    av_free(data);
}

static void motion_close(bsv_gpu *g)
{
    if (!g->gpu)
        return;
    pl_tex_destroy(g->gpu, &g->motion.moved);
    pl_tex_destroy(g->gpu, &g->motion.share);
    for (int p = 0; p < 4; p++)
        pl_tex_destroy(g->gpu, &g->motion.planes[p]);
    pl_dispatch_destroy(&g->motion.dp);
}

int bsv_gpu_motion_draws(const bsv_gpu *g)
{
#if defined(__APPLE__)
    // The fields come as the system's buffers, which only `vt` puts before the renderer.
    return g->vt && !g->motion.failed;
#elif defined(_WIN32)
    return !g->motion.failed;
#else
    (void) g;
    return 0;
#endif
}

void bsv_gpu_set_motion_every(bsv_gpu *g, int every)
{
    g->motion.every = every < 1 ? 1 : every;
    g->motion.held = MOTION_HELD_NONE;
}

void bsv_gpu_set_motion(bsv_gpu *g, int on, const float *curve, int count)
{
    g->motion.on = on != 0;
    g->motion.check = getenv("BSV_MOTION_CHECK");
    for (int i = 0; i <= MOTION_STEPS; i++) {
        double t = (double) i / MOTION_STEPS;
        if (curve && count >= 2) {
            // The caller's steps, read at ours.
            double at = t * (count - 1);
            int k = (int) at;
            k = k >= count - 1 ? count - 2 : k;
            t = curve[k] * (1 - (at - k)) + curve[k + 1] * (at - k);
        }
        g->motion.curve[i] = (float) (t < 0 ? 0 : t > 1 ? 1 : t);
    }
}
