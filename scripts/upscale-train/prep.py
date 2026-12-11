#!/usr/bin/env python3
"""Cut what fetch.py fetched into what train.py trains on.

    prep.py clean  <folder> [--only tos4k,...]    pieces of the pictures, for pairs made in training
    prep.py coded  <folder> [--only tos4k,...]    pairs that went through a real encoder

`clean` writes bank/clean_<source>.npy: pieces 256 pixels square, RGB, 16 bits, as the source
has them. train.py halves them itself, each time with another scaler (pairs.py).

`coded` writes bank/coded_<source>_{small,whole}.npy. For each piece, 416 pixels square: a few
frames running (a film's own, or a photograph moved along as a camera pans) are halved with a
scaler drawn for the piece, written as 4:2:0 at 8 or 10 bits, played forwards and backwards to
make twelve frames, encoded by x264, x265 or SVT-AV1 at a quality drawn for the piece, and
decoded again. What is kept is the decoded luma of up to three of the frames (the first, which
is coded whole, less often than the later ones, which are predicted, as most of a film's are)
and the luma of the same frames before any of it. Both as the shader would be handed them:
code value over the largest, here in 16 bits.

Pictures larger than a screen are made smaller first, since a file's picture has had that done
to it: the 4K films are taken whole and at half size, photographs at a half or a third.
"""
import argparse
import glob
import multiprocessing
import os
import random
import re
import subprocess
import sys
import tempfile

import numpy as np

PIECE = 256           # clean pieces
SMALL, WHOLE = 208, 416  # coded pairs: the encoder's picture, and the truth
MARGIN = 16           # cut around a piece before halving, and thrown away after
FRAMES = 12

# source: (pieces of each frame whole, pieces at half size) for `clean`; the same per run for `coded`
CLEAN = {"tos4k": (8, 3), "tos1080": (4, 0), "sintel4k": (3, 2), "clips": (3, 0), "photos": (12, 0)}
CODED = {"tos4k": (20, 6), "tos1080": (6, 0), "sintel4k": (5, 3), "clips": (5, 0), "photos": (5, 0)}


def decode(path, more=()):
    """Every frame of a file as [T, H, W, 3] uint16 RGB."""
    out = subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-i", path, *more,
                          "-f", "image2pipe", "-c:v", "pam", "-pix_fmt", "rgb48be", "-"],
                         capture_output=True, check=True).stdout
    frames, at = [], 0
    while at < len(out):
        end = out.index(b"ENDHDR\n", at) + 7
        head = out[at:end]
        w, h = (int(re.search(rb"%s (\d+)" % key, head).group(1)) for key in (b"WIDTH", b"HEIGHT"))
        frames.append(np.frombuffer(out, ">u2", w * h * 3, end).reshape(h, w, 3))
        at = end + w * h * 6
    return np.stack(frames).astype(np.uint16)


def runs(folder, source):
    """The files of a source, grouped into runs of frames that follow one another."""
    if source == "photos":
        return [[p] for p in sorted(glob.glob(f"{folder}/photos/*")) if not p.endswith((".tsv", ".part"))]
    if source == "clips":
        return [[p] for p in sorted(glob.glob(f"{folder}/clips/*.y4m"))]
    files = sorted(p for p in glob.glob(f"{folder}/{source}/*") if p.endswith((".png", ".tif")))
    number = lambda p: int(re.search(r"(\d+)\.\w+$", p).group(1))
    grouped = []
    for p in files:
        if grouped and number(p) == number(grouped[-1][-1]) + 1:
            grouped[-1].append(p)
        else:
            grouped.append([p])
    return grouped


def load(run, source, half):
    """A run as [T, H, W, 3] uint16. Photographs come as one frame, at a half or a third."""
    if source == "clips":
        return decode(run[0], ["-vf", "scale=in_color_matrix=bt709:in_range=tv:flags=bicubic+accurate_rnd+full_chroma_int"])
    more = ["-vf", "scale=iw/2:ih/2:flags=lanczos+accurate_rnd+full_chroma_int"] if half else []
    return np.concatenate([decode(p, more) for p in run])


def shrink(frame, by):
    """A picture made `by` times smaller by averaging."""
    h, w = frame.shape[0] // by * by, frame.shape[1] // by * by
    return frame[:h, :w].reshape(h // by, by, w // by, by, 3).mean((1, 3)).round().astype(np.uint16)


def dull(piece):
    """Flat or black pieces teach nothing: most are passed over."""
    return piece[..., 1].astype(np.float32).std() < 0.012 * 65535


def place(rng, shape, size):
    """Where to cut a piece."""
    return rng.randrange(shape[0] - size + 1), rng.randrange(shape[1] - size + 1)


def clean_job(job):
    folder, source, run, seed = job
    rng = random.Random(seed)
    pieces = []
    whole, halved = CLEAN[source]
    try:
        for half, count in ((False, whole), (True, halved)):
            if not count:
                continue
            frames = load(run, source, half)
            if source == "photos":
                frames = shrink(frames[0], 3 if frames.shape[2] >= 6000 else 2)[None]
            if source in ("tos1080", "clips"):  # a run's frames are nearly one picture: two are enough
                frames = frames[[0, -1]]
            if frames.shape[1] < PIECE or frames.shape[2] < PIECE:
                continue
            for frame in frames:
                for _ in range(count):
                    for attempt in range(8):
                        y, x = place(rng, frame.shape, PIECE)
                        piece = frame[y:y + PIECE, x:x + PIECE]
                        if not dull(piece) or (attempt == 7 and rng.random() < 0.3):
                            pieces.append(piece)
                            break
    except Exception as error:
        print(f"  skipped {run[0]}: {error}", file=sys.stderr)
    return np.stack(pieces) if pieces else np.zeros((0, PIECE, PIECE, 3), np.uint16)


def draw_encoder(rng, drawn):
    """A codec and its settings, as files in the wild have them. Returns (name, bits, ffmpeg arguments)."""
    pick = rng.random()
    if pick < 0.55:
        bits = 8 if rng.random() < 0.75 else 10
        args = ["-c:v", "libx264", "-preset", rng.choice(["veryfast", "faster", "fast", "medium", "medium", "slow"]),
                "-crf", f"{rng.uniform(14, 36):.1f}"]
        tune = rng.random()
        if tune < 0.15:
            args += ["-tune", "animation" if drawn else "film"]
        elif tune < 0.2:
            args += ["-tune", "grain"]
        if rng.random() < 0.3:
            args += ["-bf", "0"]
        return "x264", bits, args
    if pick < 0.85:
        bits = 8 if rng.random() < 0.4 else 10
        return "x265", bits, ["-c:v", "libx265", "-preset", rng.choice(["ultrafast", "superfast", "veryfast", "faster", "fast", "medium"]),
                              "-crf", f"{rng.uniform(16, 36):.1f}", "-x265-params", "log-level=error"]
    bits = 8 if rng.random() < 0.3 else 10
    return "svtav1", bits, ["-c:v", "libsvtav1", "-preset", str(rng.randint(6, 10)), "-crf", str(rng.randint(20, 52)),
                            "-svtav1-params", "lp=1"]


def encode(yuv, bits, args, work):
    """[T, H*3/2, W] planar 4:2:0 through an encoder and back. Returns the decoded luma [T, H, W]."""
    t, h, w = yuv.shape[0], yuv.shape[1] * 2 // 3, yuv.shape[2]
    fmt = "yuv420p" if bits == 8 else "yuv420p10le"
    quiet = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y"]
    coded = os.path.join(work, "coded.mkv")
    subprocess.run([*quiet, "-f", "rawvideo", "-pix_fmt", fmt, "-s", f"{w}x{h}", "-r", "24", "-i", "-",
                    *args, "-pix_fmt", fmt, "-threads", "1", coded],
                   input=yuv.astype(np.uint8 if bits == 8 else "<u2").tobytes(), check=True, capture_output=True)
    out = subprocess.run([*quiet, "-i", coded, "-f", "rawvideo", "-pix_fmt", fmt, "-"], check=True, capture_output=True).stdout
    planes = np.frombuffer(out, np.uint8 if bits == 8 else "<u2").reshape(t, h * 3 // 2, w)
    return planes[:, :h]


def coded_job(job):
    import torch
    import pairs
    torch.set_num_threads(1)
    folder, source, run, seed = job
    rng = random.Random(seed)
    small, whole_out, notes = [], [], []
    size = WHOLE + 2 * MARGIN
    try:
        with tempfile.TemporaryDirectory(dir=os.path.join(folder, "tmp")) as work:
            for half, count in zip((False, True), CODED[source]):
                if not count:
                    continue
                frames = load(run, source, half)
                by = (3 if frames.shape[2] >= 6000 else 2) if source == "photos" else 1
                if frames.shape[1] < (size + 40) * by or frames.shape[2] < (size + 40) * by:
                    continue
                for _ in range(count):
                    if source == "photos":
                        # A camera's pan: the window moves a few of the photograph's pixels a frame.
                        vy, vx = rng.randint(-4, 4), rng.randint(-6, 6)
                        y0 = rng.randrange(16, frames.shape[1] - size * by - 16)
                        x0 = rng.randrange(24, frames.shape[2] - size * by - 24)
                        cut = np.stack([shrink(frames[0, y0 + vy * t:y0 + vy * t + size * by, x0 + vx * t:x0 + vx * t + size * by], by)
                                        for t in range(5)])
                    else:
                        for attempt in range(8):
                            y0, x0 = place(rng, frames.shape[1:], size)
                            cut = frames[:, y0:y0 + size, x0:x0 + size]
                            if not dull(cut[0]):
                                break
                    rgb = torch.from_numpy(cut.astype(np.float32) / 65535).permute(0, 3, 1, 2)
                    t = rgb.shape[0]
                    kernel = pairs.draw_kernel(rng)
                    linear = rng.random() < 0.25
                    low = pairs.smaller(rgb, torch.tensor([pairs.taps(kernel)] * t), torch.tensor([linear] * t),
                                        torch.tensor([rng.random() < 0.5] * t))
                    low = low[:, :, MARGIN // 2:-(MARGIN // 2), MARGIN // 2:-(MARGIN // 2)].clamp(0, 1)
                    rgb = rgb[:, :, MARGIN:-MARGIN, MARGIN:-MARGIN]
                    codec, bits, args = draw_encoder(rng, source == "sintel4k")
                    matrix = "709" if rng.random() < 0.85 else "601"
                    kr, kg, kb = pairs.LUMA[matrix]
                    weights = torch.tensor([[kr, kg, kb]] * t)
                    bits_t, full = torch.tensor([bits] * t), torch.tensor([False] * t)
                    y = pairs.luma(low, weights)
                    cb = (low[:, 2:3] - y) / (2 * (1 - kb))
                    cr = (low[:, 0:1] - y) / (2 * (1 - kr))
                    top, step = 2 ** bits - 1, 2 ** (bits - 8)
                    planes = np.zeros((t, SMALL * 3 // 2, SMALL), np.uint16)
                    planes[:, :SMALL] = (pairs.as_file(y, bits_t, full)[:, 0] * top).round().numpy()
                    for i, c in enumerate((cb, cr)):  # the two colour planes follow luma, each a quarter of its size
                        c = torch.nn.functional.avg_pool2d(c, 2)[:, 0]
                        c = ((128 + 224 * c) * step).round().clamp(0, top).numpy()
                        planes[:, SMALL + i * SMALL // 4:SMALL + (i + 1) * SMALL // 4] = c.reshape(t, SMALL // 4, SMALL)
                    # There and back again until there are twelve frames, so that most are far from the first.
                    order = [min(i % (2 * t - 2), 2 * t - 2 - i % (2 * t - 2)) for i in range(FRAMES)]
                    decoded = encode(planes[order], bits, args, work)
                    truth = pairs.as_file(pairs.luma(rgb, weights), bits_t, full)[:, 0]
                    keep = ([0] if rng.random() < 0.3 else []) + rng.sample(range(4, FRAMES), 2)
                    for f in keep:
                        small.append(np.round(decoded[f].astype(np.float64) * 65535 / top).astype(np.uint16))
                        whole_out.append((truth[order[f]].clamp(0, 1) * 65535).round().numpy().astype(np.uint16))
                        notes.append(f"{os.path.basename(run[0])}\t{kernel}{'-linear' if linear else ''}\t{codec}\t{bits}\t{' '.join(args[2:])}\t{f}")
    except Exception as error:
        print(f"  skipped {run[0]}: {error}", file=sys.stderr)
    if not small:
        return np.zeros((0, SMALL, SMALL), np.uint16), np.zeros((0, WHOLE, WHOLE), np.uint16), []
    return np.stack(small), np.stack(whole_out), notes


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["clean", "coded"])
    parser.add_argument("folder")
    parser.add_argument("--only", default="tos4k,tos1080,sintel4k,clips")
    parser.add_argument("--workers", type=int, default=10)
    args = parser.parse_args()
    if args.what == "coded":  # a bank short of one encoder's pairs would train as if it were whole
        have = subprocess.run(["ffmpeg", "-hide_banner", "-encoders"], capture_output=True, text=True).stdout
        missing = [e for e in ("libx264", "libx265", "libsvtav1") if f" {e} " not in have]
        if missing:
            sys.exit(f"ffmpeg has no {', '.join(missing)}")
    os.makedirs(f"{args.folder}/bank", exist_ok=True)
    os.makedirs(f"{args.folder}/tmp", exist_ok=True)
    for source in args.only.split(","):
        jobs = [(args.folder, source, run, 1000003 * list(CLEAN).index(source) + i)
                for i, run in enumerate(runs(args.folder, source))]
        print(f"{args.what} {source}: {len(jobs)} runs", flush=True)
        if not jobs:  # a source that was not fetched
            continue
        with multiprocessing.Pool(args.workers) as pool:
            results = pool.map(clean_job if args.what == "clean" else coded_job, jobs, chunksize=1)
        if args.what == "clean":
            pieces = np.concatenate(results)
            np.save(f"{args.folder}/bank/clean_{source}.npy", pieces)
            print(f"  {len(pieces)} pieces", flush=True)
        else:
            small = np.concatenate([r[0] for r in results])
            np.save(f"{args.folder}/bank/coded_{source}_small.npy", small)
            np.save(f"{args.folder}/bank/coded_{source}_whole.npy", np.concatenate([r[1] for r in results]))
            with open(f"{args.folder}/bank/coded_{source}.tsv", "w") as f:
                f.write("".join(n + "\n" for r in results for n in r[2]))
            print(f"  {len(small)} pairs", flush=True)


if __name__ == "__main__":
    multiprocessing.set_start_method("spawn")
    main()
