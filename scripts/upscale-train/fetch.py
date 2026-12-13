#!/usr/bin/env python3
"""Fetch the pictures the upscaling network is trained on. Nothing here is kept in the repository.

    scripts/upscale-train/fetch.py <folder> [--only tos4k,tos1080,sintel4k,clips]

About 13 GB. Every source may be used to train weights that ship under the MIT licence:

  tos4k     Tears of Steel, the 4096x1714 16-bit master: up to 100 places in the film (90
            are far enough from titles and judged frames), three frames running at each,
            10.5 GB. (CC) Blender Foundation | mango.blender.org, CC BY 3.0
  tos1080   the same film's 1920x800 release: up to 300 places (249), five frames at each
  sintel4k  Sintel at 4096x1744: up to 80 places (73), three frames each. Drawn, not filmed:
            it is here so that drawn pictures do not get worse. (c) Blender Foundation |
            durian.blender.org, CC BY 3.0
  clips     six 1280x720 camera clips that Xiph lists as public domain (FourPeople, Johnny,
            KristenAndSara, vidyo1, vidyo3, vidyo4): twelve places each, five frames each
  photos    only when asked for by name (--only photos): 400 photographs from Wikimedia Commons' Quality images that their authors gave
            to the public domain (CC0), at least 4000 pixels wide, 4 GB. `photos/SOURCES.tsv`
            says whose each is. Commons turns away a client that does not name a contact
            after a few files, as it did on 2026-12-11: the weights in the player were
            trained without these

Left out because their terms do not allow it: Netflix's open content and UVG (no commercial
use), the SVT and TUM clips at Xiph (for testing codecs), DIV2K (research). Those, and frames
of Big Buck Bunny, are what the result is judged on (scripts/upscale-check.sh); 240 frames
either side of the frames of Tears of Steel and Sintel judged there are left out too.

The choice of frames is fixed (a seeded draw), so that a second run fetches the same ones; a
file already there at its full size is not fetched again.
"""
import argparse
import concurrent.futures
import json
import os
import random
import re
import sys
import time
import urllib.parse
import urllib.request

AGENT = "bsv-upscale-train/0.1 (fetches open pictures for training; python-urllib)"
XIPH = "https://media.xiph.org"
# Frames judged by scripts/upscale-check.sh (see /Volumes/Dev/bsv-upscale-research/media).
JUDGED = {"tos": [1500, 4500, 7500, 10500, 13500, 16000], "sintel": [2500, 6000, 9500, 13000, 16500]}
CLIPS = ["FourPeople_1280x720_60", "Johnny_1280x720_60", "KristenAndSara_1280x720_60",
         "vidyo1_720p_60fps", "vidyo3_720p_60fps", "vidyo4_720p_60fps"]


def get(url, first=None, last=None, tries=8):
    for attempt in range(tries):
        try:
            request = urllib.request.Request(url, headers={"User-Agent": AGENT})
            if first is not None:
                request.add_header("Range", f"bytes={first}-{last}")
            with urllib.request.urlopen(request, timeout=120) as response:
                return response.read()
        except Exception as error:  # a dropped connection, or a server that asks for patience
            if attempt == tries - 1:
                raise
            print(f"  again ({error}): {url[:90]}", file=sys.stderr, flush=True)
            if getattr(error, "code", 0) == 429:
                time.sleep(float(error.headers.get("Retry-After") or 0) or 60 * (attempt + 1))


def save(url, path, pause=0):
    """Fetch url to path unless it is there whole already. Returns the bytes fetched."""
    if os.path.exists(path) and os.path.getsize(path) > 0:
        return 0
    time.sleep(pause)
    data = get(url)
    with open(path + ".part", "wb") as f:
        f.write(data)
    os.replace(path + ".part", path)
    return len(data)


def together(jobs, workers, pause=0):
    """Run (url, path) jobs a few at a time and say how it goes."""
    done = size = 0
    with concurrent.futures.ThreadPoolExecutor(workers) as pool:
        for got in pool.map(lambda job: save(*job, pause), jobs):
            done += 1
            size += got
            if done % 25 == 0 or done == len(jobs):
                print(f"  {done}/{len(jobs)}  {size / 1e9:.2f} GB", flush=True)


def listing(url):
    """An Apache index as {name: bytes, roughly}."""
    text = re.sub(r"<[^>]*>", " ", get(url).decode("utf-8", "replace"))
    scale = {"": 1, "K": 1e3, "M": 1e6, "G": 1e9}
    return {name: float(n) * scale[unit] for name, n, unit in
            re.findall(r"(\S+\.(?:tif|png))\s+\d{4}-\d\d-\d\d \d\d:\d\d\s+([\d.]+)([KMG]?)\s", text)}


def places(sizes, pattern, count, run, judged, seed):
    """Choose `count` places in a film, `run` frames at each: spread over its length, away
    from the judged frames, and not titles or black (those files are small)."""
    by_number = {int(re.search(r"(\d+)\.\w+$", name).group(1)): name for name in sizes
                 if re.fullmatch(pattern, name)}
    numbers = sorted(by_number)
    middle = sorted(sizes[by_number[n]] for n in numbers)[len(numbers) // 2]
    good = lambda n: (all(n + i in by_number and sizes[by_number[n + i]] > 0.5 * middle for i in range(run))
                      and all(abs(n + i - j) > 240 for j in judged for i in range(run)))
    rng = random.Random(seed)
    chosen = []
    step = len(numbers) / count
    for k in range(count):
        for _ in range(200):
            n = numbers[min(len(numbers) - 1, int((k + rng.random()) * step))]
            if good(n):
                chosen.append([by_number[n + i] for i in range(run)])
                break
    return chosen


def film(folder, url, pattern, count, run, judged, seed, workers=6):
    os.makedirs(folder, exist_ok=True)
    runs = places(listing(url), pattern, count, run, judged, seed)
    print(f"{os.path.basename(folder)}: {len(runs)} places, {run} frames each, from {url}", flush=True)
    together([(url + name, os.path.join(folder, name)) for names in runs for name in names], workers)


def clips(folder, count=12, run=5, seed=4):
    """Runs of frames cut out of uncompressed files by asking for byte ranges."""
    os.makedirs(folder, exist_ok=True)
    rng = random.Random(seed)
    for clip in CLIPS:
        url = f"{XIPH}/video/derf/y4m/{clip}.y4m"
        head = get(url, 0, 255)
        header = head[:head.index(b"\n") + 1]
        w, h = (int(re.search(rb" %s(\d+)" % key, header).group(1)) for key in (b"W", b"H"))
        assert b"C420" in header or b" C" not in header, header
        frame = len(b"FRAME\n") + w * h * 3 // 2
        frames = 600
        for k in range(count):
            start = min(frames - run, int((k + rng.random()) * frames / count))
            path = os.path.join(folder, f"{clip}_{start:04d}.y4m")
            if os.path.exists(path):
                continue
            first = len(header) + start * frame
            data = get(url, first, first + run * frame - 1)
            assert data[:6] == b"FRAME\n" and len(data) == run * frame, (clip, start)
            with open(path + ".part", "wb") as f:
                f.write(header + data)
            os.replace(path + ".part", path)
        print(f"clips: {clip} {w}x{h}", flush=True)


def photos(folder, count=400, seed=5):
    """Photographs under CC0 from Wikimedia Commons' Quality images, as their authors
    uploaded them (the site's smaller copies are compressed again)."""
    os.makedirs(folder, exist_ok=True)
    api = "https://commons.wikimedia.org/w/api.php?"

    def ask(**q):
        for attempt in range(30):  # the search says it is too busy now and then
            answer = json.loads(get(api + urllib.parse.urlencode({"format": "json", "action": "query", **q})))
            if "query" in answer:
                time.sleep(2)
                return answer
            print(f"  again in a while: {answer.get('error', {}).get('code')}", file=sys.stderr, flush=True)
            time.sleep(20)
        sys.exit("Wikimedia Commons did not answer")

    titles, offset = [], 0
    while offset is not None and offset < 6000:
        answer = ask(list="search", srnamespace=6, srlimit=500, sroffset=offset, srsort="create_timestamp_asc",
                     srsearch='incategory:"CC-Zero" incategory:"Quality images" filetype:bitmap filemime:image/jpeg filew:>3999 fileh:>2499')
        titles += [hit["title"] for hit in answer["query"]["search"]]
        offset = answer.get("continue", {}).get("sroffset")
    random.Random(seed).shuffle(titles)
    chosen, rows = [], []
    for i in range(0, len(titles), 25):
        if len(chosen) >= count:
            break
        answer = ask(titles="|".join(titles[i:i + 25]), prop="imageinfo", iiprop="url|size|mime|extmetadata",
                     iiextmetadatafilter="LicenseShortName|Artist|AttributionRequired")
        for page in answer["query"]["pages"].values():
            info = (page.get("imageinfo") or [{}])[0]
            meta = {k: v.get("value", "") for k, v in info.get("extmetadata", {}).items()}
            # Only what the page itself calls CC0, of a size worth having and not enormous.
            if meta.get("LicenseShortName") != "CC0" or not 3e6 < info.get("size", 0) < 30e6:
                continue
            name = re.sub(r"[^\w.-]+", "_", page["title"].removeprefix("File:"))
            artist = re.sub(r"<[^>]*>", "", meta.get("Artist", "")).strip().replace("\t", " ").replace("\n", " ")
            chosen.append((info["url"], os.path.join(folder, name)))
            rows.append(f"{name}\tCC0\t{artist}\t{info['descriptionurl']}\n")
            if len(chosen) >= count:
                break
    with open(os.path.join(folder, "SOURCES.tsv"), "w") as f:
        f.write("file\tlicence\tauthor\tpage\n" + "".join(rows))
    print(f"photos: {len(chosen)} of {len(titles)} found", flush=True)
    # Wikimedia turns away a client it does not know that asks for much at once: one file at
    # a time, and a rest before each. Slow (an hour or so).
    together(chosen, 1, pause=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder")
    parser.add_argument("--only", default="tos1080,sintel4k,clips,tos4k")
    args = parser.parse_args()
    at = lambda name: os.path.join(args.folder, name)
    for part in args.only.split(","):
        if part == "tos4k":
            film(at(part), f"{XIPH}/tearsofsteel/tearsofsteel-4k-tiff/", r"graded_edit_\d+\.tif", 100, 3, JUDGED["tos"], 1)
        elif part == "tos1080":
            film(at(part), f"{XIPH}/tearsofsteel/tearsofsteel-1080-png/", r"graded_edit_final_\d+\.png", 300, 5, JUDGED["tos"], 2)
        elif part == "sintel4k":
            film(at(part), f"{XIPH}/sintel/sintel-4k-png/", r"\d+\.png", 80, 3, JUDGED["sintel"], 3)
        elif part == "clips":
            clips(at(part))
        elif part == "photos":
            photos(at(part))
        else:
            sys.exit(f"unknown part {part}")


if __name__ == "__main__":
    main()
