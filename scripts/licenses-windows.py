#!/usr/bin/env python3
"""Writes the licences of everything in the Windows player's folder.

    scripts/licenses-windows.py --libraries <prefix> --packages <NuGet folder>
                                --assets <the application's obj/project.assets.json>
                                --rust <licence file of Rust's library> <player folder>

Run by scripts/release-windows.sh. It leaves two files in the player's folder:

Licenses.txt: whose the player is, under which licence (the GPL, version 3) and which commit
of its source this build was made from; the libraries scripts/build-libraries-windows.sh
made, each with its version, where its source is and its licence texts; Microsoft's parts
(.NET, the Windows App SDK, WebView2) with theirs; the code of others compiled in with the
player's own; the Rust crates of the core; the GPL's own text, last, being long.

Licenses-Rust.html: the notices of Rust's own library, as Rust gives them.

Every file in the folder has to be accounted for, byte for byte: the player's own, one that
build-libraries-windows.sh made, or one out of a NuGet package the application names. It
stops at anything else, at a library or crate without a licence text, and at an FFmpeg that is
not the LGPL's: nothing is given out without its licence.
"""
import argparse
import hashlib
import importlib.util
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# What the player says of itself, and how its texts are read, is said once, for Android TV.
spec = importlib.util.spec_from_file_location("licenses", ROOT / "scripts/android/licenses.py")
shared = importlib.util.module_from_spec(spec)
spec.loader.exec_module(shared)
read, heading, SOURCE = shared.read, shared.heading, shared.SOURCE

# The player's own files, and those the application's build makes out of its own.
OWN = re.compile(r"^(BitSpringVideo\.(exe|dll|pdb|pri|deps\.json|runtimeconfig\.json)|"
                 r"bitspring-video\.exe|bitspring_video_core\.dll|(App|MainWindow)\.xbf|"
                 r"Assets/(icon|Document[\w-]*)\.ico)$")
WRITTEN = {"Licenses.txt", "Licenses-Rust.html"}
FFMPEG = {"avcodec", "avfilter", "avformat", "avutil", "swresample", "swscale"}

# Crates that name a licence and carry no text of it: the text, in this repository.
CRATE_TEXTS = {"dasp_sample": ["assets/licenses/dasp-MIT.txt"]}
# Packages whose licence is an address and not a text.
ADDRESSES = {
    "microsoft.windows.sdk.net.ref":
        "Microsoft Software License Terms, Windows SDK: https://aka.ms/WinSDKLicenseURL",
}
NOTICES = re.compile(r"^(licen[cs]e|notice|third-?party-?notices)(\.txt|\.md)?$", re.I)


def fail(why):
    sys.exit(f"licenses-windows.py: {why}")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def stem(leaf):
    """avcodec-63.dll -> avcodec"""
    return re.sub(r"-\d+$", "", leaf.rsplit(".", 1)[0])


def info(folder):
    with open(folder / "LICENSE-INFO", encoding="utf-8") as f:
        return dict(line.rstrip("\n").split(": ", 1) for line in f if ": " in line)


def packages_of(folder, root, assets):
    """[(name, version, folder)] of the NuGet packages the application is made of.

    Those it was built with are in what NuGet wrote down as it fetched them (the application's
    own list leaves out the ones with no .NET code in them), the runtimes' in its own list."""
    said = {key: library for key, library in json.loads(assets.read_text())["libraries"].items()
            if library["type"] == "package"}
    said |= {key: library
             for key, library in json.loads((folder / "BitSpringVideo.deps.json").read_text())["libraries"].items()
             if library["type"] in ("package", "runtimepack")}
    found = []
    for key in said:
        name, version = key.removeprefix("runtimepack.").split("/")
        where = root / name.lower() / version
        if not where.is_dir():
            fail(f"{where} is not there")
        found.append((name, version, where))
    if not found:
        fail("the application names no packages")
    return found


def account(folder, prefix, packages):
    """Where every file is from: {project of ours: [libraries]}, {package: number of files}."""
    projects = {}
    for text in sorted((prefix / "share/licenses").glob("*/LICENSE-INFO")):
        fields = info(text.parent)
        for library in fields["libraries"].split():
            projects.setdefault(library, []).append(text.parent.name)
    # Every file of the packages, by name: the same name may be in several.
    packed = {}
    for package in packages:
        for path in package[2].rglob("*"):
            if path.is_file():
                packed.setdefault(path.name.lower(), []).append((package, path))
    ours, theirs, strangers = {}, {}, []
    for path in sorted(p for p in folder.rglob("*") if p.is_file()):
        name = path.relative_to(folder).as_posix()
        if OWN.match(name) or name in WRITTEN:
            continue
        built = prefix / "bin" / name
        if built.is_file():
            if digest(built) != digest(path):
                fail(f"{name} is not the one build-libraries-windows.sh made")
            if stem(name) not in projects:
                fail(f"no LICENSE-INFO names {name}")
            for project in projects[stem(name)]:
                ours.setdefault(project, []).append(name)
            continue
        size, sum_ = path.stat().st_size, None
        for package, candidate in packed.get(path.name.lower(), []):
            if candidate.stat().st_size == size:
                sum_ = sum_ or digest(path)
                if digest(candidate) == sum_:
                    theirs[package] = theirs.get(package, 0) + 1
                    break
        else:
            strangers.append(name)
    if strangers:
        fail("nobody knows whose these are:\n  " + "\n  ".join(strangers))
    return ours, theirs


def check_ffmpeg(folder):
    """Each FFmpeg library in the folder says of itself what it is under."""
    seen = set()
    for path in folder.glob("*.dll"):
        if stem(path.name) in FFMPEG:
            said = re.search(rb"(?:lib)?" + stem(path.name).encode() + rb" license: ([^\0]+)", path.read_bytes())
            if not said or said.group(1) != b"LGPL version 2.1 or later":
                fail(f"{path.name} says it is under {said and said.group(1)}")
            seen.add(stem(path.name))
    if not {"avcodec", "avformat", "avutil"} <= seen:
        fail("FFmpeg is not in the folder")


def libraries(ours, prefix):
    listed, sections = [], []
    for project in sorted(ours, key=str.lower):
        folder = prefix / "share/licenses" / project
        fields = info(folder)
        texts = sorted(p for p in folder.iterdir() if p.name != "LICENSE-INFO")
        if not texts:
            fail(f"no licence text in {folder}")
        title = f"{fields['name']} {fields['version']}"
        listed.append(f"- {title}: {fields['license']}")
        section = heading(title)
        if "copyright" in fields:
            section.append(fields["copyright"])
        section += [f"Licence: {fields['license']}", f"Files: {', '.join(ours[project])}",
                    f"Source: {fields['source']}"]
        if "configuration" in fields:
            section.append(f"Configured with: {fields['configuration']}")
        if "note" in fields:
            section += ["", fields["note"]]
        if "LGPL" in fields["license"]:
            section += ["",
                        "This library is a file of its own beside the player, and may be replaced by your",
                        "own build of it, from the source above or changed: put yours there under the",
                        f"same name. scripts/build-libraries-windows.sh in the player's source",
                        f"({SOURCE}) says how this one was built."]
        for text in texts:
            section += ["", f"--- {text.name} ---", "", read_text(text)]
        sections += section
    return listed, sections


def read_text(path):
    """A licence text as it is, whichever way the project wrote it down."""
    raw = path.read_bytes()
    for encoding in ("utf-8-sig", "utf-16", "cp1252"):
        try:
            text = raw.decode(encoding).replace("\r\n", "\n").strip()
            break
        except UnicodeError:
            continue
    if not text:
        fail(f"an empty licence text at {path}")
    return text


def microsoft(theirs):
    """Microsoft's packages, and their texts, each text once."""
    listed, texts = [], {}
    for name, version, folder in sorted(theirs, key=lambda p: p[0].lower()):
        files = sorted(p for p in folder.iterdir() if p.is_file() and NOTICES.match(p.name))
        said = next(folder.glob("*.nuspec")).read_text(encoding="utf-8-sig")
        expression = re.search(r'<license type="expression">(.*?)</license>', said)
        licence = expression.group(1) if expression else ADDRESSES.get(name.lower(), "Microsoft's terms")
        if not files and name.lower() not in ADDRESSES:
            fail(f"no licence text in {folder}")
        numbers = [str(texts.setdefault(read_text(f), len(texts) + 1)) for f in files]
        listed.append(f"- {name} {version}: {licence}" + (f" [{', '.join(numbers)}]" if numbers else ""))
    return listed, [f"[{number}]\n\n{text}\n" for text, number in texts.items()]


def crates():
    """The crates compiled into the core and the bare player, and their licence texts."""
    target = "x86_64-pc-windows-gnu"
    common = ["--locked", "--offline"]
    packages = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version=1", "--filter-platform", target, *common], cwd=ROOT))["packages"]
    linked = set(subprocess.check_output(
        ["cargo", "tree", "-p", "bsv-winhost", "-p", "bitspring-video", "--target", target,
         "-e", "normal", "--prefix", "none", "--format", "{p}", *common],
        cwd=ROOT, text=True, encoding="utf-8").splitlines())
    lines, texts, missing = [], {}, []
    for package in packages:
        key = f"{package['name']} v{package['version']}"
        if not package["source"] or key not in linked:
            continue
        folder = Path(package["manifest_path"]).parent
        files = sorted(f for f in folder.iterdir() if f.is_file()
                       and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")))
        files = files or [ROOT / t for t in CRATE_TEXTS.get(package["name"], [])]
        if not files:
            missing.append(f"{key} ({package['license']}, {package['repository']})")
            continue
        numbers = [str(texts.setdefault(read_text(f), len(texts) + 1)) for f in files]
        lines.append(f"{key} — {package['license']} [{', '.join(numbers)}]")
    if missing:
        fail("no licence text for these crates:\n  " + "\n  ".join(missing))
    if not any(line.startswith("serde_json v") for line in lines):
        fail("the core's crates were not found")
    return lines, [f"[{number}]\n{text}" for text, number in texts.items()]


def main():
    if not sys.flags.utf8_mode:
        fail("run it with PYTHONUTF8=1: the texts are not in Windows' own encoding")
    parser = argparse.ArgumentParser()
    parser.add_argument("--libraries", type=Path, required=True)
    parser.add_argument("--packages", type=Path, required=True)
    parser.add_argument("--assets", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()

    said, licence = shared.own()
    ours, theirs = account(args.folder, args.libraries, packages_of(args.folder, args.packages, args.assets))
    check_ffmpeg(args.folder)
    listed, sections = libraries(ours, args.libraries)
    packages, package_texts = microsoft(theirs)
    rust, rust_texts = crates()
    lines = ["BitSpring Video", "", *said]
    lines += heading("Libraries") + [
        "BitSpring Video for Windows includes the libraries below, each a file of its own beside",
        "the player and under the licence named for it. The full texts follow the list.", "",
        *listed, *sections]
    lines += heading("Microsoft's components") + [
        "The application's interface is made with the packages below, whose files are given out",
        "with it unchanged, under Microsoft's licences for them and not under the player's. The",
        "numbers are those of the texts that follow the list.", "", *packages, "", *package_texts]
    lines += heading("Compiled in with the player's own code") + [
        "The shape of the network and the code of the shaders that make a picture larger are",
        "those of ArtCNN (https://github.com/Artoriuz/ArtCNN). Its shader files say:", "",
        *shared.shader_notices(), "",
        "and the project's own licence:", "",
        read(ROOT / "crates/engine/shaders/artcnn/LICENSE"), "",
        "The neural network that makes frames in between is RIFE as made ready for ncnn",
        "(https://github.com/nihui/rife-ncnn-vulkan), whose licence is:", "",
        read(ROOT / "crates/engine/rife/LICENSE")]
    lines += heading("Rust crates") + [
        "The core is made with the crates below. The number after each is that of its licence",
        "text, which follow the list. The notices of Rust's own library are in Licenses-Rust.html.",
        "", *rust, "", "\n\n".join(rust_texts)]
    lines += heading("GNU General Public License, version 3") + [
        "The licence BitSpring Video itself is under.", "", licence]
    # With Windows' line ends, for Notepad.
    (args.folder / "Licenses.txt").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\r\n")
    shutil.copyfile(args.rust, args.folder / "Licenses-Rust.html")
    print(f"licences of {len(listed)} libraries, {len(packages)} packages of Microsoft's and {len(rust)} crates")


if __name__ == "__main__":
    main()
