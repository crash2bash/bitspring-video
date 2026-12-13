# How near the truth the pictures are that the player drew between two. See motion-check.sh.
#
#   score.py <folder of drawn pictures> <every picture of the stretch, 8-bit brightness>
#            <width> <height> <pictures a second of what was played>
#
# A drawn picture's file is named by the time of the later of the two pictures it was drawn
# between, in the milliseconds of the Matroska file that was played, then its size and the
# bytes of one sample. What was played holds every second picture of the stretch, so the
# one drawn between its pictures i-1 and i stands where picture 2i-1 was.
import glob
import os
import sys
from fractions import Fraction

import numpy as np

folder, everything, width, height = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
rate = float(Fraction(sys.argv[5]))
truth = np.memmap(everything, dtype=np.uint8, mode="r").reshape(-1, height, width)


def psnr(a, b):
    mse = np.mean((a.astype(np.float64) - b.astype(np.float64)) ** 2)
    return 99.0 if mse == 0 else 10 * np.log10(255.0 * 255.0 / mse)


rows = []
for path in sorted(glob.glob(os.path.join(folder, "*.plane"))):
    stamp, size, sample = os.path.basename(path)[: -len(".plane")].split("_")
    w, h = (int(v) for v in size.split("x"))
    if (w, h) != (width, height):
        continue
    left_out = 2 * round(int(stamp) * rate / 1000) - 1
    if left_out < 1 or left_out + 1 >= len(truth):
        continue
    if sample != "1":
        continue  # what is played here is 8-bit
    drawn = np.fromfile(path, dtype=np.uint8).reshape(h, w)
    before, after = truth[left_out - 1], truth[left_out + 1]
    mixed = (before.astype(np.float64) + after) / 2
    # The mean of drawn less truth, in 8-bit levels: a picture made lighter or darker as a
    # whole (a range of levels taken for another, as a test clip once was) costs PSNR the way
    # a wrong movement does, and is told apart by this.
    offset = float(np.mean(drawn.astype(np.float64) - truth[left_out]))
    rows.append((left_out, psnr(drawn, truth[left_out]), psnr(before, truth[left_out]), psnr(mixed, truth[left_out]), offset))

pairs = (len(truth) - 1) // 2
if not rows:
    sys.exit("no picture was drawn between two: was the player's window on screen?")
mean = lambda column: sum(row[column] for row in rows) / len(rows)
print(f"{len(rows)} pictures drawn between two, of {pairs} pairs (none is drawn across a cut)")
print(f"  brightness against the picture left out, PSNR in dB:")
print(f"    drawn from the movement   {mean(1):6.2f}")
print(f"    the picture before, held  {mean(2):6.2f}")
print(f"    the two neighbours mixed  {mean(3):6.2f}")
print(f"  drawn less the picture left out, mean of 8-bit levels: {mean(4):+.2f}"
      f" (from {min(row[4] for row in rows):+.2f} to {max(row[4] for row in rows):+.2f})")
worst = sorted(rows, key=lambda row: row[1] - max(row[2], row[3]))[:5]
print("  where it did least for the picture (picture of the stretch: drawn, held, mixed):")
for left_out, drawn, held, mixed, _ in worst:
    print(f"    {left_out:5d}: {drawn:6.2f} {held:6.2f} {mixed:6.2f}")
