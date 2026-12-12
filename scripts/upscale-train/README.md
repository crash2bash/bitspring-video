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
    train.py clean <folder> --out faithful.pt --init a-clean.pt --crisp 0.05 --steps 20000 --every 10000 --lr 2e-4
    train.py coded <folder> --out a-coded.pt --steps 100000 --every 10000
    train.py coded <folder> --out restoring.pt --init a-coded.pt --crisp 0.14 --steps 20000 --every 10000 --lr 2e-4

    net.py write faithful.pt ../../crates/engine/shaders/film/Film_C4F16.glsl "BitSpring Film C4F16" about-faithful.txt
    net.py write restoring.pt ../../crates/engine/shaders/film/Film_C4F16_Restoring.glsl "BitSpring Film C4F16 Restoring" about-restoring.txt

    ../upscale-check.sh <frames the networks never saw>

That is what was run on 2026-12-12 (an M4 Max: an hour or so for each long training, a
quarter of one for each short one), with frames of Big Buck Bunny, Tears of Steel and Sintel
as the set `dev`. The Mac restarted during the night and cut both long trainings at 80,000
steps; they were taken up from there for 20,000 and 30,000 more at a lower rate (`--init`,
`--lr 1e-4` and `2e-4`), which is not quite the one run written above. A second run gives
weights near those that ship, not the same ones: the pairs are drawn afresh on another
machine, and a step that drew noise to no purpose was taken out of the training afterwards,
which moves every draw after it. What each step does and why is at the head of its file. What is worth knowing
before changing any of it:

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
- **Soft pictures.** The first weights (2026-12-11) were trained on pictures sharp to the
  pixel alone: masters made two to four times smaller. On eighteen frames fetched afterwards
  they were behind ArtCNN's by 1 to 4 dB on three (aspen, west_wind_easy, rush_field_cuts)
  and by half a decibel overall where a picture is made a third larger. Those three are the
  softest of the eighteen: next to nothing above two thirds of the highest frequency a
  picture of their size can hold, and full of texture all the same. A film's picture is
  often so, shot or finished smaller than the file that holds it, and a network that never
  saw one draws detail into it finer than it has. So four truths in five are now the middle
  of a picture made larger by up to twice in each direction (`pairs.enlarged`; `--enlarged`
  of `train.py` and `prep.py`), and the masters are also taken at a third and a quarter. Short
  trainings with a quarter, 45%, 70%, 90% and all of the truths enlarged gained by PSNR
  with every step, on the three soft frames most (0.7 dB with a quarter, 2.1 to 2.3 dB with
  all) and on the others a little, and lost VMAF, which `--crisp` buys back. A camera's noise and sharpening on the truths
  (`pairs.camera`, `--camera`), tried for the same trouble before its cause was measured,
  changed nothing and is off.
- **PSNR against VMAF.** Trained to the truth alone a network is the nearest to it by PSNR
  and a little soft: VMAF puts it under ArtCNN's, which was trained on drawings and draws
  edges harder than film has them. `--crisp` has the network aim at the truth with its detail
  raised by that much (an unsharp mask two pixels wide): 5% for the faithful network and 14%
  for the restoring one put both above ArtCNN's by both measures (7% and 18%, also tried,
  give up more PSNR than is needed). A wider mask buys VMAF more cheaply still, because VMAF
  rewards contrast as such; that was left alone.
- **Which frames settled what.** Thirty-eight frames of other films, never trained on, were
  in view while all of the above was chosen: twenty of Xiph's 1080p clips and Netflix's
  (the bench's first set) and the eighteen named above (ten of Netflix's 4K clips at Xiph,
  eight camera clips at 1080p; the middle frame of each). Twenty more were fetched before
  the retraining and not looked at until the weights were written: two frames each of
  MeridianTalk, Motorcycle, MountainBike, Skater227, TreesAndGrass, WalkingInStreet,
  WorldCup, WorldCup_far, Neon1224 and NocturneDance from the AOM test clips
  (media.xiph.org/video/aomctc/test_set). They are the ones to go by. They have now been
  used: whoever trains again needs frames of their own to judge by.
- **One's own films.** `prep.py --only films` takes a frame every forty seconds or so from
  the video files named in `<folder>/films/train.txt`, as they are and at half size, and
  `train.py --films` takes them in with the rest (without it they are left out, and it says
  so). What comes of it is for the use of whoever has
  those films: write the shaders into a folder `upscaler` beside the player's settings, not
  into the repository. Tried on 2026-12-12 with fifteen films and series (mostly 2160p HDR10
  at 10 to 97 Mbit/s; 10,493 pieces beside the 8,379 of the open material; 30,000 steps on
  from the open weights), judged on twenty frames of two films kept back, a picture doubled:
  54.33 dB against 54.27 without them at the films' own size (the case of a 1080p file on a
  4K screen; ArtCNN's 51.90), 49.29 against 49.24 with the frames made half as large first.
  With fewer truths enlarged (30%) the second rose to 49.55 and the fresh frames fell from
  40.78 to 40.62. The restoring network, on the same frames through x264 at crf 30: 42.28 dB
  against 42.27. (All of this before `--crisp`, by PyTorch.) Nothing worth having: twelve thousand numbers are held by their count and
  not by what they were shown. The weights that ship saw none of those films.
- **Bringing down in linear light.** Where the picture is a third larger the renderer
  brings the doubled picture down, and until 2026-12-12 did so in linear light, as it makes
  any picture smaller. The network is taught to give back the values a file holds, and a
  file's picture was made from its master on those values: what the network draws at the
  size of a pixel comes out wrong when averaged as light. On the values themselves
  (libplacebo's `disable_linear_scaling`, which the renderer now sets for a picture the
  network doubled and that is then brought down) the thirty-eight frames give 45.81 dB
  against 45.19 with our weights and 45.25 against 44.72 with ArtCNN's, VMAF the same to a
  twentieth; the untouched twenty 44.57 dB against 44.14, VMAF 97.84 against 98.07; the soft,
  textured frames named above 1 to 7 dB more; and HDR10, where the values are furthest from
  light, 47.18 dB and 98.27 against 43.80 and 95.64, which was under Lanczos alone. The
  bench's truth favours whatever treats values as its small pictures were made, on them, as
  most files' are; `net, down as light` in the bench is the old way, for whoever would look
  again. `judge.py` brings down on the values too.
- **What was not used.** `fetch.py --only photos` fetches 400 photographs under CC0 from
  Wikimedia Commons, for more variety than two films give, and `prep.py --only` with
  `photos` in its list takes them in. On 2026-12-11 Commons turned the
  script away after six files (it wants a client that names a contact), so the weights that
  ship were trained without them.

What came of it, on 2026-12-12 (an M4 Max), as PSNR of luma in dB and VMAF, ours against
ArtCNN's weights and Lanczos. The faithful network is judged on a picture doubled (x2) and
on one made a third larger (x1.33), the restoring one on a picture doubled after x264 at
crf 30 (q30):

| Frames | Case | Ours | ArtCNN's | Lanczos |
|---|---|---|---|---|
| 20 kept untouched until the end | x2 | 39.03, 94.36 | 38.44, 93.70 | 37.43, 87.53 |
| | x1.33 | 44.57, 97.84 | 43.81, 97.42 | 42.86, 94.20 |
| | q30 | 33.21, 70.49 | 33.06, 69.58 | 32.93, 63.55 |
| 20 in view from the start | x2 | 40.58, 95.78 | 40.11, 94.62 | 39.65, 89.92 |
| | x1.33 | 45.35, 98.29 | 44.84, 97.66 | 44.53, 95.17 |
| | q30 | 34.57, 70.21 | 34.40, 69.00 | 34.47, 64.58 |
| 18 in view since 2026-12-11 | x2 | 40.70, 96.67 | 39.90, 96.06 | 38.76, 89.87 |
| | x1.33 | 46.31, 98.78 | 45.70, 98.44 | 45.18, 95.51 |
| | q30 | 33.59, 72.90 | 33.33, 72.04 | 33.35, 66.01 |
| the first 20 as HDR10 (PQ, 10 bits, made from the SDR frames) | x2 | 42.39, 95.85 | 42.09, 94.94 | 41.46, 90.31 |
| | x1.33 | 47.18, 98.27 | 46.94, 97.73 | 46.46, 95.32 |
| 4 of Big Buck Bunny (in the set `dev`) | x2 | 48.67, 97.25 | 47.64, 96.46 | 47.73, 92.67 |
| | q30 | 39.08, 71.59 | 38.86, 70.05 | 38.91, 66.41 |

Frame by frame on the untouched twenty, ours is ahead of ArtCNN's by PSNR on every frame
at x2 and x1.33 (by 0.14 to 1.32 dB and 0.21 to 1.30 dB), and by VMAF on every frame at x2
and eighteen at x1.33 (the worst 0.07 behind); at q30 on nineteen by each (the worst: 0.01
dB behind on one, VMAF 0.15 behind on another). It is ahead of Lanczos by PSNR on 20, 18 and
18 of them. On the eighteen it is ahead of ArtCNN's by PSNR on 18, 17 and 17 and by VMAF on
15, 14 and 16, and of Lanczos by PSNR on 18, 16 and 14. The three soft frames that the first
weights lost by 1 to 4 dB: aspen 35.22 dB against ArtCNN's 34.08 doubled and 42.07 against
41.73 a third larger (Lanczos 42.76); west_wind_easy 42.26 against 38.94 and 46.86 against
44.93 (Lanczos 43.25); rush_field_cuts 37.06 against 36.73 and 42.86 against 42.79 (Lanczos
42.42).

The bench leaves the renderer's debanding out. With it, as the player does at high quality
(`judge.py score` without `--plain`, the network run by PyTorch), the first twenty frames
give 40.50 dB and 96.05 against ArtCNN's 40.05 and 94.88 at x2, and 34.57 and 70.39 against
34.40 and 69.23 at q30.

The restoring network is not for a clean picture: there it is further from the truth than
Lanczos by PSNR on the first twenty frames (39.17 dB against 39.65), as ArtCNN's is (38.93),
though nearer than Lanczos on the other two sets (37.68 against 37.43 on the untouched
twenty). Both networks take the GPU what ArtCNN's take: 7.2 ms a picture from 1080p to 4K,
7.9 ms to 2560x1440.
