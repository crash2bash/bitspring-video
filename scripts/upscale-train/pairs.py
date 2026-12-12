"""How a picture becomes the smaller one a file holds: the part of making training pairs that
is arithmetic. Used by prep.py (pairs that go through a real encoder) and train.py (pairs made
on the GPU as training goes).

A file at half the size was made from its master by some program's scaler, and which one is
not known: ffmpeg's bicubic by default, Lanczos or Spline36 from those who care, a box or
bilinear filter from hardware, done on the gamma-encoded values mostly and in linear light
sometimes. So each pair draws its own.
"""
import math
import random

import torch
import torch.nn.functional as F

TAPS = 16  # every kernel is written out to this many taps, so that a batch can mix them


def cubic(t, b, c):
    t = abs(t)
    if t < 1:
        return ((12 - 9 * b - 6 * c) * t ** 3 + (-18 + 12 * b + 6 * c) * t ** 2 + (6 - 2 * b)) / 6
    if t < 2:
        return ((-b - 6 * c) * t ** 3 + (6 * b + 30 * c) * t ** 2 + (-12 * b - 48 * c) * t + (8 * b + 24 * c)) / 6
    return 0.0


def lanczos(t, a):
    t = abs(t)
    if t < 1e-9:
        return 1.0
    if t >= a:
        return 0.0
    return a * math.sin(math.pi * t) * math.sin(math.pi * t / a) / (math.pi * t) ** 2


def spline36(t):
    t = abs(t)
    if t < 1:
        return ((13 / 11 * t - 453 / 209) * t - 3 / 209) * t + 1
    if t < 2:
        t -= 1
        return ((-6 / 11 * t + 270 / 209) * t - 156 / 209) * t
    if t < 3:
        t -= 2
        return ((1 / 11 * t - 45 / 209) * t + 26 / 209) * t
    return 0.0


KERNELS = {
    "bicubic": lambda t: cubic(t, 0, 0.6),      # ffmpeg's default
    "catrom": lambda t: cubic(t, 0, 0.5),
    "mitchell": lambda t: cubic(t, 1 / 3, 1 / 3),
    "sharp": lambda t: cubic(t, 0, 0.75),
    "lanczos2": lambda t: lanczos(t, 2),
    "lanczos3": lambda t: lanczos(t, 3),
    "lanczos4": lambda t: lanczos(t, 4),
    "spline36": spline36,
    "box": lambda t: 1.0 if abs(t) < 0.5 else 0.0,
    "bilinear": lambda t: max(0.0, 1 - abs(t)),
    "gauss": lambda t: math.exp(-t * t / (2 * 0.5 ** 2)),
}
# How often each is drawn. `point` is a kernel not widened for the smaller size, which
# aliases: what a careless scaler does.
DRAW = [("bicubic", 22), ("catrom", 12), ("mitchell", 6), ("sharp", 3), ("lanczos2", 4), ("lanczos3", 14),
        ("lanczos4", 4), ("spline36", 8), ("box", 12), ("bilinear", 10), ("gauss", 2), ("catrom-point", 3)]


def taps(name):
    """The 16 weights with which a row twice as long becomes one pixel: the pixel sits between
    inputs 7 and 8 (counting from 0), as it does when a picture is halved about its centre."""
    kernel, widened = (KERNELS[name[:-6]], False) if name.endswith("-point") else (KERNELS[name], True)
    weights = [kernel((k - 7.5) / (2 if widened else 1)) for k in range(TAPS)]
    total = sum(weights)
    return [w / total for w in weights]


def draw_kernel(rng=random):
    return rng.choices([n for n, _ in DRAW], [w for _, w in DRAW])[0]


def halve(x, kernels):
    """x: [N, C, H, W] with H and W even; kernels: [N, 16], one row of taps for each picture.
    Returns [N, C, H/2, W/2]. Edges are mirrored."""
    n, c, h, w = x.shape
    weight = kernels.repeat_interleave(c, 0)  # [N*C, 16]
    x = x.reshape(1, n * c, h, w)
    x = F.conv2d(F.pad(x, (0, 0, 7, 7), mode="reflect"), weight.reshape(n * c, 1, TAPS, 1), stride=(2, 1), groups=n * c)
    x = F.conv2d(F.pad(x, (7, 7, 0, 0), mode="reflect"), weight.reshape(n * c, 1, 1, TAPS), stride=(1, 2), groups=n * c)
    return x.reshape(n, c, h // 2, w // 2)


def to_linear(v, srgb):
    """Display light from gamma-encoded values: sRGB's curve where `srgb` (a [N,1,1,1] mask), else a 2.4 power."""
    v = v.clamp(min=0)
    return torch.where(srgb, torch.where(v <= 0.04045, v / 12.92, ((v + 0.055) / 1.055) ** 2.4), v ** 2.4)


def to_gamma(v, srgb):
    v = v.clamp(min=0)
    return torch.where(srgb, torch.where(v <= 0.0031308, v * 12.92, 1.055 * v ** (1 / 2.4) - 0.055), v ** (1 / 2.4))


LUMA = {"709": (0.2126, 0.7152, 0.0722), "601": (0.299, 0.587, 0.114), "2020": (0.2627, 0.678, 0.0593)}


def smaller(rgb, kernels, linear, srgb):
    """Halve gamma-encoded RGB [N,3,H,W] in [0,1]: each picture with its own kernel, and in
    linear light where `linear` ([N] bools) says so."""
    plain = halve(rgb, kernels)
    if not bool(linear.any()):
        return plain
    mask = srgb.reshape(-1, 1, 1, 1)
    lit = to_gamma(halve(to_linear(rgb, mask), kernels), mask)
    return torch.where(linear.reshape(-1, 1, 1, 1), lit, plain)


def luma(rgb, weights):
    """[N,3,H,W] and [N,3] luma weights to [N,1,H,W]."""
    return (rgb * weights.reshape(-1, 3, 1, 1)).sum(1, keepdim=True)


def as_file(y, bits, full):
    """Luma in [0,1] to what the shader is handed for a file of `bits` ([N] of 8 or 10) and
    range (`full`, [N] bools): the code value over the largest one. Not rounded; see `rounded`."""
    bits = bits.reshape(-1, 1, 1, 1).to(y.dtype)
    full = full.reshape(-1, 1, 1, 1)
    top = 2 ** bits - 1
    step = 2 ** (bits - 8)
    return torch.where(full, y, (16 * step + 219 * step * y) / top)


def rounded(x, bits):
    top = (2 ** bits.reshape(-1, 1, 1, 1) - 1).to(x.dtype)
    return (x.clamp(0, 1) * top).round() / top


def deband(x, grain=True, generator=None):
    """What the player's renderer does to a plane before the network sees it (libplacebo's
    debanding, which its high-quality preset turns on; one pass, threshold 3, radius 16,
    grain 4): a pixel that differs by less than 0.003 from the mean of four pixels around it,
    at a distance and a turn drawn for that pixel, becomes that mean; and noise of up to 0.002
    either way is added. x: [N, 1, H, W]. `generator`: where the draws come from, when they
    are to be the same every time and nobody else's are to be disturbed."""
    n, _, h, w = x.shape
    distance = torch.rand(n, 1, h, w, device=x.device, generator=generator) * 16
    turn = torch.rand(n, 1, h, w, device=x.device, generator=generator) * (2 * math.pi)
    dx, dy = (distance * turn.cos()).round().long(), (distance * turn.sin()).round().long()
    ys = torch.arange(h, device=x.device).reshape(1, 1, h, 1)
    xs = torch.arange(w, device=x.device).reshape(1, 1, 1, w)
    flat = x.flatten(2)
    tap = lambda ox, oy: flat.gather(2, ((ys + oy).clamp(0, h - 1) * w + (xs + ox).clamp(0, w - 1)).flatten(2)).reshape(x.shape)
    mean = (tap(dx, dy) + tap(-dy, dx) + tap(-dx, -dy) + tap(dy, -dx)) / 4
    x = torch.where((x - mean).abs() > 0.003, x, mean)
    if grain:
        x = x + 0.004 * (torch.rand(x.shape, device=x.device, generator=generator) - 0.5)
    return x


def blurred(x, sigma):
    """A Gaussian blur of [N, 1, H, W], edges repeated."""
    reach = int(3 * sigma + 1)
    k = torch.exp(-torch.arange(-reach, reach + 1, device=x.device, dtype=x.dtype) ** 2 / (2 * sigma ** 2))
    k = k / k.sum()
    x = F.conv2d(F.pad(x, (reach, reach, 0, 0), mode="replicate"), k.reshape(1, 1, 1, -1))
    return F.conv2d(F.pad(x, (0, 0, reach, reach), mode="replicate"), k.reshape(1, 1, -1, 1))


def enlarged(rgb, by_y, by_x, mode):
    """The middle of each picture made larger to fill it: by_y times down and by_x across
    (1 leaves a direction alone), by `mode` ("bicubic" or "bilinear"). A master is often
    that: a smaller picture brought up to the size it is sold at (a film finished at 2K, a
    broadcast camera's 1440 pixels across, a 720p programme at 1080p), with nothing finer
    in it than the smaller picture had. rgb: [N, 3, H, W]."""
    n, c, h, w = rgb.shape
    part_h, part_w = int(round(h / by_y / 2)) * 2, int(round(w / by_x / 2)) * 2
    y0, x0 = (h - part_h) // 2, (w - part_w) // 2
    return F.interpolate(rgb[:, :, y0:y0 + part_h, x0:x0 + part_w], size=(h, w), mode=mode, align_corners=False).clamp(0, 1)


def camera(rgb, sharpen, noise, generator=None):
    """A picture as a camera hands it over at its own size, where a master made smaller is
    smooth: with noise to the pixel (`noise`, [N]: its spread, the same in the three colours,
    0 for none) and then the camera's own sharpening, which raises the noise with the detail
    and leaves a halo at an edge (`sharpen`, [N]: how much of an unsharp mask 0.8 of a pixel
    wide, 0 for none). rgb: [N, 3, H, W] in [0, 1]."""
    n, c, h, w = rgb.shape
    rgb = rgb + noise.reshape(-1, 1, 1, 1) * torch.randn(n, 1, h, w, device=rgb.device, generator=generator)
    soft = blurred(rgb.reshape(n * c, 1, h, w), 0.8).reshape(n, c, h, w)
    return (rgb + sharpen.reshape(-1, 1, 1, 1) * (rgb - soft)).clamp(0, 1)


def crisper(y, amount, sigma=2.0):
    """The truth with its detail raised a little: an unsharp mask. See train.py's --crisp."""
    return y + amount * (y - blurred(y, sigma))

