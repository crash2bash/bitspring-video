#!/usr/bin/env python3
"""Train the upscaling network (net.py) on what prep.py cut.

    train.py clean <folder> --out faithful.pt     for pictures that are only smaller
    train.py coded <folder> --out restoring.pt    for pictures that an encoder went over too

`clean` makes its pairs as it goes, on the GPU: a piece of a picture is halved by a scaler
drawn for it (pairs.py), in linear light a quarter of the time, turned to the luma of an 8- or
10-bit file in video range (full range now and then), and the network is to give back the
luma of the piece. Most pieces (--enlarged, four in five) are first made softer than their
size allows, their middle made larger by up to twice, as a film's picture is that was shot or
finished smaller than its file: taught on sharp pieces alone the network drew detail into
such pictures that was never there, and lost 1 to 4 dB to ArtCNN on them (measured
2026-12-11 on frames it had not seen; with these pieces it is ahead on the same frames).
--camera gives that share of the pieces a camera's noise and sharpening (pairs.camera); it
made nothing better when tried and is off. `coded` takes the pairs prep.py put through x264, x265 and SVT-AV1. Either
way the network is handed its picture as the player hands it over, after the renderer's
debanding (pairs.deband). The loss is the mean absolute difference: mostly of a piece's
inside, and a fifth as much of the whole piece, edges and all, where the network sees zeros
beyond them as it does at the edge of a picture. (Left out altogether, the edges of whole
pictures came out wrong by enough to cost several decibels.)

A network trained so is the closest to the truth by PSNR, and a little soft: VMAF, which
follows what is seen, puts it under ArtCNN's, which was trained on drawings and draws edges
harder than a film has them. --crisp has it aim at the truth with its detail raised by that
much (an unsharp mask two pixels wide), which gives up some PSNR for VMAF.

Every so often the weights (their running mean, which is what is kept) are scored on the
judging set `dev` (judge.py) and written to --out.
"""
import argparse
import glob
import math
import os
import random
import time

import numpy as np
import torch

import judge
import net as netlib
import pairs

EDGE = 8  # the network sees seven pixels to each side


def turned(rng, *tensors):
    """The same flip or quarter turn, drawn here, for each of [N, C, H, W]."""
    flip, mirror, swap = (rng.random() < 0.5 for _ in range(3))
    out = []
    for t in tensors:
        if flip:
            t = t.flip(2)
        if mirror:
            t = t.flip(3)
        if swap:
            t = t.transpose(2, 3)
        out.append(t)
    return out


def held(arrays, device):
    """16-bit pieces kept on the GPU as they are (PyTorch has no unsigned 16 bits there, so
    they are held as signed and `floats` puts them right)."""
    return torch.cat([torch.from_numpy(a.view(np.int16)).to(device) for a in arrays])


def floats(pieces):
    return (pieces.float() + (pieces < 0) * 65536.0) / 65535


def bank(folder, pattern, films):
    """The files of the bank to train on. What prep.py cut from somebody's own films
    (`--only films`) is left out unless asked for: weights that saw it are that person's, and
    a training meant for the repository must not take it in because it happens to lie there."""
    files = sorted(glob.glob(f"{folder}/bank/{pattern}"))
    own = [f for f in files if os.path.basename(f).split("_")[1].split(".")[0] == "films"]
    if own and not films:
        print(f"left out, for want of --films: {', '.join(os.path.basename(f) for f in own)}", flush=True)
        files = [f for f in files if f not in own]
    assert files, f"nothing in {folder}/bank to train on: run prep.py first"
    return files


class Clean:
    def __init__(self, folder, device, enlarged, camera, films):
        self.enlarged, self.camera = enlarged, camera
        files = bank(folder, "clean_*.npy", films)
        self.bank = held([np.load(f) for f in files], device)
        print(f"clean: {len(self.bank)} pieces from {len(files)} sources", flush=True)
        self.device = device
        self.names = [n for n, _ in pairs.DRAW]
        self.taps = torch.tensor([pairs.taps(n) for n in self.names], device=device)
        self.odds = torch.tensor([float(w) for _, w in pairs.DRAW])
        self.matrices = torch.tensor([pairs.LUMA[m] for m in ("709", "601", "2020")], device=device)

    def batch(self, n, rng):
        dev = self.device
        size = 224
        y0, x0 = (rng.randrange(0, self.bank.shape[1] - size + 1, 2) for _ in range(2))
        index = torch.randint(0, len(self.bank), (n,), device=dev)
        (rgb,) = turned(rng, floats(self.bank[index, y0:y0 + size, x0:x0 + size]).permute(0, 3, 1, 2))
        chance = lambda p: torch.rand(n, device=dev) < p
        # A dark film, or the low end of an HDR one: the same picture with less light in it.
        gain = torch.where(chance(0.3), torch.rand(n, device=dev) * 0.6 + 0.4, torch.ones(n, device=dev))
        rgb = rgb * gain.reshape(-1, 1, 1, 1)
        # A master that was a smaller picture made larger: `enlarged` of all pieces (one
        # enlargement for those of a batch, another for the next batch's).
        by_y, by_x = (rng.uniform(1.15, 2.0) if rng.random() < 0.8 else 1.0 for _ in range(2))
        if self.enlarged and (by_y > 1 or by_x > 1):
            larger = pairs.enlarged(rgb, by_y, by_x, rng.choice(["bicubic", "bicubic", "bilinear"]))
            rgb = torch.where(chance(self.enlarged).reshape(-1, 1, 1, 1), larger, rgb)
        # A camera's own picture: noisy, or sharpened, or both, `camera` of the time each.
        if self.camera:
            none = torch.zeros(n, device=dev)
            noise = torch.where(chance(self.camera), 0.002 + 0.02 * torch.rand(n, device=dev) ** 2, none)
            sharpen = torch.where(chance(self.camera), 0.2 + 0.8 * torch.rand(n, device=dev), none)
            rgb = pairs.camera(rgb, sharpen, noise)
        kernels = self.taps[torch.multinomial(self.odds, n, replacement=True).to(dev)]
        low = pairs.smaller(rgb, kernels, chance(0.25), chance(0.5))
        weights = self.matrices[torch.multinomial(torch.tensor([0.85, 0.12, 0.03]), n, replacement=True).to(dev)]
        bits = torch.where(chance(0.65), 8, 10)
        full = chance(0.1)
        x = pairs.rounded(pairs.as_file(pairs.luma(low, weights), bits, full), bits)[:, :, 8:-8, 8:-8]
        y = pairs.as_file(pairs.luma(rgb, weights), bits, full)[:, :, 16:-16, 16:-16]
        return x, y


class Coded:
    def __init__(self, folder, device, films):
        files = bank(folder, "coded_*_small.npy", films)
        self.small = held([np.load(f) for f in files], device)
        self.whole = held([np.load(f[:-len("_small.npy")] + "_whole.npy") for f in files], device)
        print(f"coded: {len(self.small)} pairs from {len(files)} sources", flush=True)
        self.device = device

    def batch(self, n, rng):
        size = 128
        y0, x0 = (rng.randrange(self.small.shape[1] - size + 1) for _ in range(2))
        index = torch.randint(0, len(self.small), (n,), device=self.device)
        x = floats(self.small[index, y0:y0 + size, x0:x0 + size])[:, None]
        y = floats(self.whole[index, 2 * y0:2 * (y0 + size), 2 * x0:2 * (x0 + size)])[:, None]
        return turned(rng, x, y)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["clean", "coded"])
    parser.add_argument("folder")
    parser.add_argument("--out", required=True)
    parser.add_argument("--init", help="weights to start from: a .pt of ours or a shader of this layout")
    parser.add_argument("--steps", type=int, default=150000)
    parser.add_argument("--batch", type=int, default=48)
    parser.add_argument("--lr", type=float, default=1e-3)
    parser.add_argument("--every", type=int, default=5000)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--crisp", type=float, default=0.0,
                        help="aim at the truth with its detail raised by this much (pairs.crisper)")
    parser.add_argument("--enlarged", type=float, default=0.8,
                        help="for clean: the share of pieces whose truth is a smaller picture made larger")
    parser.add_argument("--camera", type=float, default=0.0,
                        help="for clean: how often a piece is given a camera's noise, and how often its sharpening")
    parser.add_argument("--films", action="store_true",
                        help="also train on what prep.py cut from one's own films: weights for one's own use, not for the repository")
    parser.add_argument("--crisp-width", type=float, default=2.0, help="the unsharp mask's width, in pixels")
    args = parser.parse_args()

    device = "mps" if torch.backends.mps.is_available() else "cpu"
    torch.manual_seed(args.seed)
    np.random.seed(args.seed)
    rng = random.Random(args.seed)
    data = (Clean(args.folder, device, args.enlarged, args.camera, args.films) if args.what == "clean"
            else Coded(args.folder, device, args.films))
    model = netlib.Net().to(device).to(memory_format=torch.channels_last)
    if args.init:
        model.load_state_dict(judge.load_weights(args.init))
    mean = netlib.Net().to(device)
    mean.load_state_dict(model.state_dict())
    optimizer = torch.optim.Adam(model.parameters(), lr=args.lr, betas=(0.9, 0.99))
    dev_set = {case: pictures for case, pictures in judge.load_set(args.folder, "dev").items() if case in ("clean", "q30")}
    assert len(dev_set) == 2, "the set `dev` lacks pictures: make it again (judge.py make)"

    started, running, sampled = time.time(), 0.0, 0
    for step in range(1, args.steps + 1):
        rate = args.lr * min(1, step / 500) * (0.01 + 0.99 * 0.5 * (1 + math.cos(math.pi * step / args.steps)))
        for group in optimizer.param_groups:
            group["lr"] = rate
        x, y = data.batch(args.batch, rng)
        x = pairs.deband(x)
        if args.crisp:
            y = pairs.crisper(y, args.crisp, args.crisp_width)
        off = (model(x) - y).abs()
        loss = off[:, :, 2 * EDGE:-2 * EDGE, 2 * EDGE:-2 * EDGE].mean() + 0.2 * off.mean()
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        optimizer.step()
        with torch.no_grad():
            keep = min(0.999, step / (step + 10))
            for kept, now in zip(mean.parameters(), model.parameters()):
                kept.lerp_(now, 1 - keep)
        if step % 20 == 0 or step % args.every == 0 or step == args.steps:
            running, sampled = running + loss.item(), sampled + 1
        if step % args.every == 0 or step == args.steps:
            scores = judge.scores(mean, dev_set, device)
            print(f"{step:7d}  loss {running / max(sampled, 1):.5f}  dev clean {scores['clean']:.3f} dB  q30 {scores['q30']:.3f} dB"
                  f"  {(time.time() - started) / step * 1000:.0f} ms a step", flush=True)
            running, sampled = 0.0, 0
            torch.save({"net": model.state_dict(), "ema": mean.state_dict(), "step": step}, args.out)


if __name__ == "__main__":
    main()
