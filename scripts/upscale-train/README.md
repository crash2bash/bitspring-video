# Training the upscaler

The player's upscaler is a network with the size and shape of
[ArtCNN](https://github.com/Artoriuz/ArtCNN) C4F16 (12,340 numbers) and weights of our own,
trained on film. This folder is everything that made them, in the order it is run. It needs
ffmpeg with libx264, libx265 and libsvtav1, and Python with PyTorch and NumPy; on a Mac the
training runs on the GPU. `<folder>` is a place with some 25 GB to spare, outside the
repository.

    fetch.py <folder>                     the frames (13 GB), each source's licence in its head
    prep.py clean <folder>                pieces of them, for pairs made as training goes
    prep.py coded <folder>                pairs put through x264, x265 and SVT-AV1
    judge.py make <folder> dev <frames>   a set to watch training by, made as the bench makes its own

    train.py clean <folder> --out a-clean.pt --steps 100000 --every 10000
    train.py clean <folder> --out faithful.pt --init a-clean.pt --crisp 0.04 --steps 20000 --every 5000 --lr 2e-4
    train.py coded <folder> --out a-coded.pt --steps 100000 --every 10000
    train.py coded <folder> --out restoring.pt --init a-coded.pt --crisp 0.12 --steps 20000 --every 5000 --lr 2e-4

    net.py write faithful.pt ../../crates/engine/shaders/film/Film_C4F16.glsl "BitSpring Film C4F16" about-faithful.txt
    net.py write restoring.pt ../../crates/engine/shaders/film/Film_C4F16_Restoring.glsl "BitSpring Film C4F16 Restoring" about-restoring.txt

    ../upscale-check.sh <frames the networks never saw>

That is what was run on 2026-12-11 (an M4 Max: forty minutes to an hour for each long
training, ten for each short one), with frames of Big Buck Bunny, Tears of Steel and Sintel
as the set `dev`. A second run gives weights near those that ship, not the same ones: the
pairs are drawn afresh on another machine, and since that day a training no longer has its
draws begun again each time it stops to be judged. What each step does and why is at the
head of its file. What is worth
knowing before changing any of it:

- **The pairs.** A file's picture was made from a master by a scaler nobody recorded, so each
  pair draws one of twelve (ffmpeg's bicubic most often, Lanczos, Spline36, box, bilinear and
  others; a quarter of the time in linear light), 8 or 10 bits, video range mostly. The
  restoring network's pairs also went through a real encoder at a quality drawn for each, and
  two frames in three are predicted ones.
- **The renderer debands first.** libplacebo's high-quality preset, which the player uses
  unless told otherwise, debands a plane before a shader hooked on it runs: flat areas are
  averaged and a little noise is added. The network is trained on pictures that had that
  done (`pairs.deband`). The bench leaves debanding out, as the player's other two presets
  do, and `judge.py score --plain` does as the bench; the networks were measured both ways
  (below).
- **Edges.** The loss takes in a piece's edges, where the network sees zeros beyond them, as
  it does at the edge of a picture. Without that the outer fourteen pixels of every picture
  came out wrong.
- **PSNR against VMAF.** Trained to the truth alone (`a-clean.pt`, `a-coded.pt`) a network is
  the nearest to it by PSNR and a little soft: VMAF put it under ArtCNN's, which was trained
  on drawings and draws edges harder than film has them. `--crisp` has the network aim at the
  truth with its detail raised by that much (an unsharp mask two pixels wide): 4% for the
  faithful network and 12% for the restoring one put both above ArtCNN's by both measures.
  The amounts were chosen with the bench's twenty film frames in view; the weights never saw
  those frames. A wider mask buys VMAF more cheaply still, because VMAF rewards contrast as
  such; that was left alone.
- **What was not used.** `fetch.py --only photos` fetches 400 photographs under CC0 from
  Wikimedia Commons, for more variety than two films give, and `prep.py --only` with
  `photos` in its list takes them in. On 2026-12-11 Commons turned the
  script away after six files (it wants a client that names a contact), so the weights that
  ship were trained without them.

What came of it, on 2026-12-11 (an M4 Max), as PSNR of luma in dB and VMAF, ours against
ArtCNN's weights and, where given, Lanczos. The faithful network is judged on a picture
doubled (x2) and the restoring one on a picture doubled after x264 at crf 30 (q30):

| Frames | Case | Ours | ArtCNN's | Lanczos |
|---|---|---|---|---|
| 20 of other films, the bench as it is | x2 | 40.41, 95.59 | 40.11, 94.62 | 39.65, 89.92 |
| | q30 | 34.49, 69.97 | 34.40, 69.00 | 34.47, 64.58 |
| the same, debanded first as the player does at high quality | x2 | 40.16, 95.34 | 39.85, 94.38 | 39.55, 89.91 |
| | q30 | 34.46, 69.93 | 34.37, 68.90 | 34.46, 64.60 |
| the same as HDR10 (PQ, 10 bits, made from the SDR frames) | x2 | 42.30, 95.58 | 42.09, 94.94 | 41.46, 90.31 |
| 4 of Big Buck Bunny (in the set `dev`) | x2 | 48.55, 97.47 | 47.64, 96.46 | 47.73, 92.67 |
| | q30 | 39.04, 71.42 | 38.86, 70.05 | 38.91, 66.41 |
| 18 fetched afterwards, which settled nothing | x2 | 40.04, 96.92 | 39.90, 96.06 | 38.76, 89.87 |
| | x1.33 | 44.36, 98.76 | 44.86, 98.37 | 45.18, 95.51 |
| | q30 | 33.32, 72.88 | 33.33, 72.04 | 33.35, 66.01 |

The last three rows are the ones to go by, and they are not a clean win. The eighteen are
ten of Netflix's 4K clips at Xiph (BoxingPractice, Dancers, DrivingPOV, RitualDance,
RollerCoaster, SquareAndTimelapse, Tango, ToddlerFountain, TunnelFlag, WindAndNature) and
eight camera clips at 1080p (aspen, controlled_burn, red_kayak, rush_field_cuts, snow_mnt,
speed_bag, touchdown_pass, west_wind_easy), the middle frame of each. On the ten, which are
4K made smaller as our training pictures were, ours is ahead by PSNR on nine when doubling.
On the eight, which are a camera's own 1080p and sharp to the pixel, it is behind on five,
and far behind where the picture is leaves or lettering: aspen 32.81 dB against 34.08 doubled
and 35.75 against 39.53 a third larger (Lanczos: 33.34 and 42.76); west_wind_easy 36.75
against 38.91 a third larger (Lanczos 43.25). The network trained to the truth alone
(`a-clean.pt`) does the same there (36.44 and 37.10), so it is not `--crisp` but what the
networks were trained on: every truth was a larger master made smaller, or a soft one, and
none was a camera's picture with detail and noise at the size of a pixel. That is the next
thing to put right: such pictures among the truths, and another set of frames to judge by.

The restoring network is not for a clean picture: there it is further from the truth than
Lanczos by PSNR (39.02 dB against 39.65 on the twenty frames), as ArtCNN's is (38.93). Both
networks take the GPU what ArtCNN's take, to the hundredth of a millisecond: 7.2 ms a picture
from 1080p to 4K.
