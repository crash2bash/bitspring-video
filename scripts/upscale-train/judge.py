#!/usr/bin/env python3
"""A quick look at how weights do, on pictures made the way scripts/upscale-check.sh makes
them: the same commands, the network run by PyTorch and not by the renderer. For choosing
between trainings; what is said of a network in the end is what upscale-check.sh measures
through the shader, which agrees with this to a few hundredths of a decibel.

    judge.py make  <folder> <set> <picture>...   the pictures of a set, halved and coded once
    judge.py score <folder> <set> <weights.pt | shader.glsl>... [--vmaf]

For each picture: the truth is its middle 1920x1080, as BT.709 luma. `clean` is that halved by
ffmpeg's bicubic to 8 bits; `q30` is the same through x264 at crf 30, the fifth of six frames;
`third` is the truth made a quarter smaller (1440x810), which the network doubles and Lanczos
then brings down to 1920x1080 on those values, as the renderer does it since 2026-12-12 (this
stands within 0.2 dB of what the renderer itself gives; `run(..., linear=True)` brings down in
linear light, as the renderer did before).
PSNR is of luma, per picture, averaged, with the largest code value as the peak, which is
ffmpeg's PSNR of the Y plane; VMAF (it looks at luma only) is ffmpeg's libvmaf.
"""
import argparse
import functools
import glob
import math
import os
import subprocess
import sys
import tempfile

import numpy as np
import torch

import net as netlib
import pairs

W, H = 1920, 1080
FF = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y"]
RAW16 = ["-f", "rawvideo", "-pix_fmt", "yuv444p16le", "-s", f"{W}x{H}"]
HALVE = f"scale={W // 2}:{H // 2}:flags=bicubic+accurate_rnd+full_chroma_int,format=yuv420p"
THIRD = f"scale={W * 3 // 4}:{H * 3 // 4}:flags=bicubic+accurate_rnd+full_chroma_int,format=yuv420p"


def make(folder, name, pictures):
    out = os.path.join(folder, "judge", name)
    os.makedirs(out, exist_ok=True)
    stems = [os.path.splitext(os.path.basename(p))[0] for p in pictures]
    assert len(set(stems)) == len(stems), "two pictures of one name: a set holds each under its name"
    for old in glob.glob(os.path.join(out, "*.npz")):  # a set is the pictures named now, and no others
        os.remove(old)
    with tempfile.TemporaryDirectory(dir=work_folder(folder)) as work:
        truth, small, coded = (os.path.join(work, f) for f in ("truth.yuv", "small.yuv", "small.mp4"))
        for picture, stem in zip(pictures, stems):
            subprocess.run([*FF, "-i", picture, "-vf",
                            f"scale={W}:{H}:force_original_aspect_ratio=increase:flags=lanczos,crop={W}:{H},scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int,format=yuv444p16le",
                            "-frames:v", "1", "-f", "rawvideo", truth], check=True)
            subprocess.run([*FF, *RAW16, "-i", truth, "-vf", HALVE, "-sws_dither", "none", "-frames:v", "1", "-f", "rawvideo", small], check=True)
            clean = np.fromfile(small, np.uint8, W * H // 4).reshape(H // 2, W // 2)
            subprocess.run([*FF, *RAW16, "-r", "24", "-stream_loop", "5", "-i", truth, "-vf", HALVE,
                            "-c:v", "libx264", "-crf", "30", "-bf", "0", "-frames:v", "6", coded], check=True)
            subprocess.run([*FF, "-i", coded, "-vf", r"select=eq(n\,4)", "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "yuv420p", small], check=True)
            q30 = np.fromfile(small, np.uint8, W * H // 4).reshape(H // 2, W // 2)
            subprocess.run([*FF, *RAW16, "-i", truth, "-vf", THIRD, "-sws_dither", "none", "-frames:v", "1", "-f", "rawvideo", small], check=True)
            third = np.fromfile(small, np.uint8, W * H * 9 // 16).reshape(H * 3 // 4, W * 3 // 4)
            np.savez(os.path.join(out, stem + ".npz"), truth=np.fromfile(truth, "<u2", W * H).reshape(H, W), clean=clean, q30=q30, third=third)
            print(stem, flush=True)


def work_folder(folder):
    path = os.path.join(folder, "tmp")
    os.makedirs(path, exist_ok=True)
    return path


def load_set(folder, name):
    """{case: (small [N,1,h,w], truth [N,1,H,W])} as floats the shader's way, on the CPU."""
    files = sorted(glob.glob(os.path.join(folder, "judge", name, "*.npz")))
    assert files, f"no set {name}: make it first"
    data = [np.load(f) for f in files]
    # A 16-bit video value is the 8-bit one times 256, and the shader is handed the 8-bit one over 255.
    truth = torch.from_numpy(np.stack([d["truth"] for d in data]).astype(np.float32) / (256 * 255))[:, None]
    # A set made before a case was added lacks it: what it has is given, and `score` says so.
    return {case: (torch.from_numpy(np.stack([d[case] for d in data]).astype(np.float32) / 255)[:, None], truth)
            for case in CASES if all(case in d.files for d in data)}


CASES = ("clean", "q30", "third")


@functools.lru_cache(maxsize=None)
def lanczos_down(size, to, device):
    """[to, size]: the weights with which a row of `size` becomes one of `to` (fewer), by
    Lanczos of three lobes widened for the smaller size, as the renderer brings down what the
    network doubled."""
    by = size / to
    at = (torch.arange(to, dtype=torch.float64)[:, None] + 0.5) * by - 0.5 - torch.arange(size, dtype=torch.float64)[None]
    t = (at / by).abs().clamp(min=1e-9)
    w = torch.where(t < 3, 3 * torch.sin(math.pi * t) * torch.sin(math.pi * t / 3) / (math.pi * t) ** 2, torch.zeros_like(t))
    return (w / w.sum(1, keepdim=True)).float().to(device)


def load_weights(path):
    if path.endswith(".glsl"):
        return netlib.read_glsl(open(path, encoding="utf-8").read())
    state = torch.load(path, map_location="cpu", weights_only=True)
    return state.get("ema", state.get("net", state))


@torch.no_grad()
def run(model, small, device, deband=True, linear=False):
    """The network's pictures for [N,1,h,w]. With `deband` each is debanded first, as the
    player's renderer does at high quality: the same noise every time, so that two networks
    are told apart by nothing else, and from draws of its own, so that a training that stops
    to be judged goes on as if it had not. Without, as scripts/upscale-check.sh has it."""
    draws = torch.Generator(device).manual_seed(7)
    seen = lambda x: pairs.deband(x, generator=draws) if deband else x
    out = []
    for x in small:
        y = model(seen(x[None].to(device)))
        if y.shape[2] > H:  # a picture made a third larger: doubled, then brought down
            y = y.clamp(0, 1)  # as the shader's last pass leaves it
            if linear:  # in linear light, as the renderer brought a picture down until 2026-12-12
                y = ((y * 255 - 16) / 219).clamp(min=0) ** 2.4
            y = lanczos_down(y.shape[2], H, device) @ y @ lanczos_down(y.shape[3], W, device).T
            if linear:
                y = (16 + 219 * y.clamp(min=0) ** (1 / 2.4)) / 255
        out.append(y.clamp(0, 1).cpu())
    return torch.cat(out)


def scores(model, cases, device):
    """{case: mean PSNR} for a model on a loaded set."""
    return {case: psnr(run(model, small, device), truth).mean().item() for case, (small, truth) in cases.items()}


def psnr(a, b):
    """Each picture's PSNR, [N]."""
    return -10 * torch.log10(((a - b) ** 2).flatten(1).mean(1))


def vmaf(got, truth, work):
    """Mean VMAF of [N,1,H,W] against the truth, each picture on its own."""
    scores = []
    for g, t in zip(got, truth):
        paths = []
        for i, plane in enumerate((g, t)):
            y = (plane[0] * 1020).round().clamp(0, 1023).numpy().astype("<u2")
            grey = np.full((H // 2, W), 512, "<u2")  # the two colour planes, with no colour
            paths.append(os.path.join(work, f"{i}.yuv"))
            with open(paths[-1], "wb") as f:
                f.write(y.tobytes() + grey.tobytes())
        raw = ["-f", "rawvideo", "-pix_fmt", "yuv420p10le", "-s", f"{W}x{H}"]
        log = subprocess.run(["ffmpeg", "-hide_banner", "-nostats", "-nostdin", *raw, "-i", paths[0], *raw, "-i", paths[1],
                              "-lavfi", "libvmaf", "-f", "null", "-"], capture_output=True, text=True).stderr
        scores.append(float(log.split("VMAF score:")[1].split()[0]))
    return sum(scores) / len(scores)


def score(folder, name, weights, with_vmaf, device, deband=True):
    cases = load_set(folder, name)
    model = netlib.Net().to(device)
    print(f"{'':30s} {'x2 PSNR':>8s} {'VMAF':>6s} {'q30 PSNR':>8s} {'VMAF':>6s} {'x1.33 PSNR':>10s} {'VMAF':>6s}")
    with tempfile.TemporaryDirectory(dir=work_folder(folder)) as work:
        for path in weights:
            model.load_state_dict(load_weights(path))
            row = f"{os.path.basename(path)[:30]:30s}"
            for case in CASES:
                if case not in cases:  # a set made before this case was: make it again to have it
                    row += f" {'-':>{10 if case == 'third' else 8}s} {'-':>6s}"
                    continue
                small, truth = cases[case]
                got = run(model, small, device, deband)
                row += f" {psnr(got, truth).mean().item():{10 if case == 'third' else 8}.3f} {vmaf(got, truth, work) if with_vmaf else float('nan'):6.2f}"
            print(row, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["make", "score"])
    parser.add_argument("folder")
    parser.add_argument("set")
    parser.add_argument("files", nargs="+")
    parser.add_argument("--vmaf", action="store_true")
    parser.add_argument("--plain", action="store_true", help="no debanding first: as scripts/upscale-check.sh measures")
    args = parser.parse_args()
    if args.what == "make":
        make(args.folder, args.set, args.files)
    else:
        score(args.folder, args.set, args.files, args.vmaf, "mps" if torch.backends.mps.is_available() else "cpu", not args.plain)


if __name__ == "__main__":
    main()
