#!/usr/bin/env python3
"""Writes the licences the Android application shows (About the player), for what is in it.

    scripts/android/licenses.py [<file>]      default: android/app/src/main/assets/Licenses.txt

The file says, in this order: whose the player is, under which licence (the GPL, version 3)
and which commit of its source this build was made from; the libraries compiled into its core
(scripts/android/build-libraries.sh), each with its version, where its source is and the
source's checksum, how FFmpeg was configured, and its licence texts out of that source; the
code of others compiled in with the player's own; the Android libraries the interface is
made with; the Rust crates of the core; the GPL's own text, last, being long. The LGPL asks
that a person be able to put their own build of a library in: the file says where the
player's source is and which scripts build it.

It stops rather than leave something out: when FFmpeg came out under another licence than the
LGPL 2.1, when a library's licence text is not where it is looked for, when the application
uses an Android library that is not named here, when a crate has no licence text, when the
repository's LICENSE is no longer the GPL version 3 this file names, when a
library as built is of another version than build-libraries.sh names (one built before the
script was changed and not built again), since its source would then be named wrongly.

$BSV_ANDROID_HOME is where the libraries' sources and builds are (default: target/android).
"""
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
HOME = Path(os.environ.get("BSV_ANDROID_HOME") or ROOT / "target/android")
SOURCE = "https://github.com/crash2bash/bitspring-video"

# What each library of build-libraries.sh is: the name it goes by, its licence, the licence
# texts in its source, and what its licence asks to be said.
LIBRARIES = {
    "ffmpeg": ("FFmpeg", "LGPL-2.1-or-later", ["LICENSE.md", "COPYING.LGPLv2.1"],
               "This software is based in part on the work of the Independent JPEG Group "
               "(libavcodec's jrevdct.c, jfdctfst.c and jfdctint, as FFmpeg's LICENSE.md asks)."),
    "libass": ("libass", "ISC", ["COPYING"], ""),
    # Its two drivers for bitmap fonts were given to it under licences of their own, which
    # ask for their notices to go with every copy; both are in the library as built.
    "freetype": ("FreeType", "FTL", ["LICENSE.TXT", "docs/FTL.TXT", "src/bdf/README", "src/pcf/README"],
                 "Under the FreeType License (FTL), chosen of the two. Portions of this software "
                 "are copyright © 2026 The FreeType Project (https://freetype.org). All rights "
                 "reserved. Its BDF and PCF drivers are under the licences in their README files, "
                 "below."),
    "fribidi": ("GNU FriBidi", "LGPL-2.1-or-later", ["COPYING"], ""),
    "harfbuzz": ("HarfBuzz", "MIT-Modern-Variant", ["COPYING"], ""),
}

# The Android libraries the interface may be made with, by the start of their group's name:
# whose they are. All are under the Apache License 2.0.
ANDROID = {
    "androidx.": "The Android Open Source Project",
    "org.jetbrains.kotlin": "JetBrains s.r.o. and Kotlin Programming Language contributors",
    "org.jetbrains.kotlinx": "JetBrains s.r.o. and Kotlin Programming Language contributors",
    "org.jetbrains:": "JetBrains s.r.o.",
    "com.google.guava:": "The Guava Authors",
    "org.jspecify:": "The JSpecify Authors",
}


def fail(why):
    sys.exit(f"licenses.py: {why}")


def read(path):
    try:
        text = Path(path).read_text(errors="replace").strip()
    except OSError:
        fail(f"no licence text at {path}")
    if not text:
        fail(f"an empty licence text at {path}")
    return text


def heading(text):
    return ["", "", text, "=" * len(text), ""]


def sources():
    """name -> (version, address, sha256), out of build-libraries.sh: said once, there."""
    script = (ROOT / "scripts/android/build-libraries.sh").read_text()
    table = re.search(r'^SOURCES="\n(.*?)^"', script, re.S | re.M)
    if not table:
        fail("the table of sources is not in build-libraries.sh")
    found = {}
    for line in table.group(1).splitlines():
        name, version, address, checksum = line.split()
        found[name] = (version, address, checksum)
    if set(found) != set(LIBRARIES):
        fail(f"build-libraries.sh builds {sorted(found)}, and {sorted(LIBRARIES)} are known here")
    return found


def ffmpeg_configurations():
    """How FFmpeg was configured for each processor, as [(processor, options)]; and it is the LGPL's."""
    said = []
    # One for every processor the libraries were built for, as check_built() asks of the
    # versions: a build whose configuration is gone would go out unchecked and unsaid.
    processors = sorted(p.name for p in HOME.glob("prefix/*") if p.is_dir())
    if not processors:
        fail(f"no libraries under {HOME}/prefix: run scripts/android/build-libraries.sh")
    for processor in processors:
        config = HOME / "build" / processor / "ffmpeg/config.h"
        try:
            text = config.read_text()
        except OSError:
            fail(f"no build of FFmpeg for {processor} under {HOME}/build: run scripts/android/build-libraries.sh")
        licence = re.search(r'^#define FFMPEG_LICENSE "(.*)"$', text, re.M)
        if not licence or licence.group(1) != "LGPL version 2.1 or later":
            fail(f"FFmpeg in {config.parent} came out as \"{licence and licence.group(1)}\", not the LGPL 2.1")
        options = re.search(r'^#define FFMPEG_CONFIGURATION "(.*)"$', text, re.M)
        if not options:
            fail(f"{config} does not say how FFmpeg was configured")
        # Where things lay on the machine that built it is nobody's to know, and says nothing.
        options = re.sub(r"(=)/\S*?/prefix/[\w-]+", r"\1<prefix>", options.group(1))
        options = re.sub(r"/\S*?/ndk/[\w.]+", "<ndk>", options)
        said.append((processor, options))
    return said


def whose(name, folder):
    """The copyright notice of a library under the LGPL, as the library itself gives it.

    The file opens with the player's own notice, and the LGPL (section 6) asks that a work
    which shows such notices show the library's among them."""
    if name == "ffmpeg":
        # FFmpeg has no file that says it; its programs print this line, with the year of the build.
        years = {year for config in sorted(HOME.glob("build/*/ffmpeg/config.h"))
                 for year in re.findall(r"^#define CONFIG_THIS_YEAR (\d+)$", config.read_text(), re.M)}
        if len(years) != 1:
            fail(f"FFmpeg's builds under {HOME}/build do not say one year for its notice: {sorted(years)}")
        return [f"Copyright (c) 2000-{years.pop()} the FFmpeg developers"]
    if name == "fribidi":
        head = "\n".join(read(folder / "lib/fribidi.c").splitlines()[:40])
        said = re.findall(r"^ \* (Copyright \(C\) .+)$", head, re.M)
        if not said:
            fail(f"{folder}/lib/fribidi.c no longer opens with whose FriBidi is")
        return said
    fail(f"{name} is under the LGPL, and where its copyright notice is has not been said here")


def built_version(name, prefix, build):
    """The version a library as built says it is, read where each one says it."""
    def found(path, pattern):
        try:
            return re.findall(pattern, path.read_text(errors="replace"), re.M)
        except OSError:
            fail(f"{path} is not there: run scripts/android/build-libraries.sh")
    if name == "ffmpeg":
        said = found(build / "ffmpeg/libavutil/ffversion.h", r'^#define FFMPEG_VERSION "(.*)"$')
    elif name == "freetype":
        # Its pkg-config file numbers the library's interface, not the release.
        said = [".".join(found(prefix / "include/freetype2/freetype/freetype.h",
                               r"^#define FREETYPE_(?:MAJOR|MINOR|PATCH)\s+(\d+)$"))]
    else:
        said = found(prefix / f"lib/pkgconfig/{name}.pc", r"^Version:\s*(\S+)$")
    return said[0] if said else ""


def check_built(found):
    """Every library, for every processor, is of the version whose source is named."""
    prefixes = sorted(p for p in HOME.glob("prefix/*") if p.is_dir())
    if not prefixes:
        fail(f"no libraries under {HOME}/prefix: run scripts/android/build-libraries.sh")
    for prefix in prefixes:
        for name, (version, _, _) in found.items():
            said = built_version(name, prefix, HOME / "build" / prefix.name)
            if said != version:
                fail(f"{name} as built for {prefix.name} is {said or 'of no version it says'}, and "
                     f"build-libraries.sh names {version}: build the libraries again")


def libraries():
    listed, sections = [], []
    configurations = ffmpeg_configurations()
    found = sources()
    check_built(found)
    for name, (version, address, checksum) in sorted(found.items(), key=lambda s: LIBRARIES[s[0]][0].lower()):
        title, licence, texts, note = LIBRARIES[name]
        folder = HOME / "src" / name / f"{name}-{version}"
        listed.append(f"- {title} {version}: {licence}")
        section = heading(f"{title} {version}") + [
            *(whose(name, folder) if "LGPL" in licence else []),
            f"Licence: {licence}",
            f"Source: {address}",
            f"SHA-256 of that source: {checksum}",
        ]
        if name == "ffmpeg":
            section += [f"Configured for {abi} with: {options}" for abi, options in configurations]
        if note:
            section += ["", note]
        if "LGPL" in licence:
            section += ["",
                        "This library is compiled into libbitspring_video_core.so. To put your own build",
                        "of it in, from the source above or changed: the player's source is at",
                        f"{SOURCE}, where scripts/android/build-libraries.sh",
                        "builds the libraries from the sources it names and scripts/android/build-app.sh",
                        "builds the application with them."]
        for text in texts:
            section += ["", f"--- {text} ---", "", read(folder / text)]
        sections += section
    return listed, sections


def android_libraries():
    out = subprocess.run(
        ["./gradlew", "-q", "--console=plain", ":app:dependencies", "--configuration", "releaseRuntimeClasspath"],
        cwd=ROOT / "android", capture_output=True, text=True)
    if out.returncode != 0:
        fail("Gradle could not say what the application is made with:\n" + out.stderr[-2000:])
    found = {}
    for group, name, version in re.findall(r"([\w.\-]+):([\w.\-]+):(\S+(?: -> \S+)?)", out.stdout):
        found[f"{group}:{name}"] = version.split(" -> ")[-1]
    if not any(key.startswith("androidx.compose.") for key in found):
        fail("Gradle named no Compose library: its answer was not understood")
    lines = []
    for key in sorted(found):
        owner = next((who for start, who in ANDROID.items() if key.startswith(start)), None)
        if owner is None:
            fail(f"the application uses {key}, whose licence is not named in scripts/android/licenses.py")
        lines.append(f"{key} {found[key]} — {owner}")
    return lines


def crates():
    """The crates compiled into the core, each with the numbers of its licence texts, and the texts."""
    target = "aarch64-linux-android"
    common = ["--locked", "--offline"]
    packages = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version=1", "--filter-platform", target, *common], cwd=ROOT))["packages"]
    linked = set(subprocess.check_output(
        ["cargo", "tree", "-p", "bsv-androidhost", "--target", target, "-e", "normal",
         "--prefix", "none", "--format", "{p}", *common], cwd=ROOT, text=True).splitlines())
    lines, texts = [], {}
    for package in packages:
        key = f"{package['name']} v{package['version']}"
        # A crate with no source is the player's own; (proc-macro) follows the name of one
        # that only writes code as the core is built.
        if not package["source"] or key not in linked:
            continue
        folder = Path(package["manifest_path"]).parent
        files = sorted(f for f in folder.iterdir() if f.is_file()
                       and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")))
        if not files:
            fail(f"no licence text in {folder}")
        numbers = [str(texts.setdefault(read(f), len(texts) + 1)) for f in files]
        lines.append(f"{key} — {package['license']} [{', '.join(numbers)}]")
    if not any(line.startswith("serde_json v") for line in lines):
        fail("the core's crates were not found")
    return lines, [f"[{number}]\n{text}" for text, number in texts.items()]


def shader_notices():
    """Whose the shaders compiled into the core say they are: the files name one more than ArtCNN's LICENSE does."""
    said = []
    for shader in sorted((ROOT / "crates/engine/shaders").glob("*/*.glsl")):
        for notice in re.findall(r"^// (Copyright \(c\) .+)$", shader.read_text(), re.M):
            if notice not in said:
                said.append(notice)
    if not said:
        fail("the shaders in crates/engine/shaders no longer say whose they are")
    return said


def own():
    """Whose the player is and under which licence, and the licence's text."""
    text = read(ROOT / "LICENSE")
    if not re.match(r"\s*GNU GENERAL PUBLIC LICENSE\s+Version 3,", text):
        fail("LICENSE is not the GNU General Public License, version 3: say here what it is now")
    notice = read(ROOT / "NOTICE")
    whose = re.search(r"^Copyright \(c\) .*$", notice, re.M)
    if not whose:
        fail("NOTICE names nobody the player is the work of")
    # What was given out under the MIT License before stays under it for whoever has it:
    # NOTICE keeps that notice, under a heading of its own, and it goes out with every build.
    earlier = re.search(r"^([^\n]*previously distributed under the MIT License)\n-+\n\n(.*?)(?=\n\n[^\n]+\n-+\n)",
                        notice, re.M | re.S)
    if not earlier:
        fail("NOTICE no longer keeps the notice of what was given out under the MIT License")
    said = [" ".join(whose.group(0).split()), "",
            "BitSpring Video is free software: you can redistribute it and/or modify it under the",
            "terms of the GNU General Public License, version 3 only, as published by the Free",
            "Software Foundation. It is distributed in the hope that it will be useful, but WITHOUT",
            "ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A",
            "PARTICULAR PURPOSE. The licence's text is at the end of this file.", "",
            f"Its source is at {SOURCE}."]
    # Which source this very build is of: the commit, and whether the tree had more than it.
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True)
    if commit.returncode == 0:
        changed = subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, capture_output=True, text=True).stdout.strip()
        said.append(f"This build was made from commit {commit.stdout.strip()}"
                    + (", with changes that are not in it." if changed else "."))
    said += ["", "", earlier.group(1), "-" * len(earlier.group(1)), "", earlier.group(2).strip()]
    return said, text


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "android/app/src/main/assets/Licenses.txt"
    said, licence = own()
    listed, sections = libraries()
    used = android_libraries()
    rust, rust_texts = crates()
    lines = ["BitSpring Video", "", *said]
    lines += heading("Libraries") + [
        "BitSpring Video for Android includes the libraries below, compiled into its core",
        "(libbitspring_video_core.so), each under the licence named for it. The full texts follow",
        "the list.", "", *listed, *sections]
    lines += heading("Compiled in with the player's own code") + [
        "The shape of the network and the code of the shaders that make a picture larger are",
        "those of ArtCNN (https://github.com/Artoriuz/ArtCNN). Its shader files say:", "",
        *shader_notices(), "",
        "and the project's own licence:", "",
        read(ROOT / "crates/engine/shaders/artcnn/LICENSE")]
    lines += heading("Android libraries") + [
        "The interface is made with the libraries below, each under the Apache License 2.0,",
        "whose text follows the list.", "", *used, "", "--- Apache License 2.0 ---", "",
        read(ROOT / "assets/licenses/Apache-2.0.txt")]
    lines += heading("Rust crates") + [
        "The core is made with the crates below. The number after each is that of its licence",
        "text, which follow the list.", "", *rust, "", "\n\n".join(rust_texts)]
    lines += heading("GNU General Public License, version 3") + [
        "The licence BitSpring Video itself is under.", "", licence]
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(lines) + "\n")
    print(f"licences of {len(listed)} libraries, {len(used)} Android libraries and {len(rust)} crates in {out}")


if __name__ == "__main__":
    main()
