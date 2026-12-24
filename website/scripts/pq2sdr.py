# A 3D LUT from PQ BT.2020 RGB (full range, as ffmpeg's scale filter delivers it) to SDR BT.709.
# Used by scripts/films.sh for the HDR10 film.
import sys

N = 33
m1, m2 = 2610 / 16384, 2523 / 4096 * 128
c1, c2, c3 = 3424 / 4096, 2413 / 4096 * 32, 2392 / 4096 * 32
WHITE = 203.0  # nits mapped to SDR reference white (BT.2408)
PEAK = 4000.0 / WHITE


def pq(e):
    p = max(e, 0.0) ** (1 / m2)
    return 10000.0 * (max(p - c1, 0.0) / (c2 - c3 * p)) ** (1 / m1)


def rolloff(x):
    # Unchanged up to 0.7 of white, then an extended Reinhard to the file's peak.
    k = 0.7
    if x <= k:
        return x
    y = (x - k) / (1 - k)
    p = (PEAK - k) / (1 - k)
    return k + (1 - k) * y * (1 + y / (p * p)) / (1 + y)


def oetf(l):
    l = min(max(l, 0.0), 1.0)
    return 4.5 * l if l < 0.018 else 1.099 * l**0.45 - 0.099


M = [
    [1.6605, -0.5876, -0.0728],
    [-0.1246, 1.1329, -0.0083],
    [-0.0182, -0.1006, 1.1187],
]

out = [f"LUT_3D_SIZE {N}"]
for b in range(N):
    for g in range(N):
        for r in range(N):
            rgb = [pq(v / (N - 1)) / WHITE for v in (r, g, b)]
            # Tone-map the luminance, then let anything still too bright for SDR turn
            # towards white, the way strong light looks, instead of clipping into one hue.
            y = 0.2627 * rgb[0] + 0.6780 * rgb[1] + 0.0593 * rgb[2]
            gain = rolloff(y) / y if y > 1e-9 else 0.0
            lin = [max(sum(M[i][j] * rgb[j] for j in range(3)), 0.0) * gain for i in range(3)]
            top = max(lin)
            yl = min(rolloff(y), 1.0)
            if top > 1.0:
                k = (1.0 - yl) / (top - yl) if top > yl else 0.0
                lin = [yl + (c - yl) * k for c in lin]
            out.append(" ".join(f"{oetf(c):.6f}" for c in lin))
open(sys.argv[1], "w").write("\n".join(out) + "\n")
