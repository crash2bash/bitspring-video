#!/usr/bin/env python3
"""Copy every non-system library an application needs into its bundle.

    gather-libraries.py [--licenses <file>] [--only-from <folder>] <App.app> [extra library ...]

Starting from the executable (and any extra libraries named, for ones loaded at run time
rather than linked), follows the chain of dependencies, copies each library into
Contents/Frameworks and rewrites the references so that they are found there. Libraries that
are part of macOS stay where they are.

With --licenses, also writes the licence of every library copied into <file>: whose the app
is and under which licence (the repository's NOTICE, with the notices of the code of others
compiled in with it), then for each project the libraries came from, its licence's name and its licence texts as
the project installed them. A library built by scripts/build-libraries-macos.sh is known by
the share/licenses/<project>/LICENSE-INFO files beside it, each naming the libraries the
project is in (a library may hold more than one project: glslang is linked into libplacebo),
with its version, licence, source and a note; the other files in that folder are its texts.
A library from Homebrew is known by its keg (Cellar/<name>/<version>), whose licence files
and `brew info` say what it is under. A library that is neither stops the bundling: nothing
is given out without its licence.

With --only-from, every library found through the executable and the extra libraries must
lie in that folder (the extra libraries named are exempt themselves): the app is not to
take any of Homebrew's by mistake.
"""

import json
import os
import re
import shutil
import subprocess
import sys

SYSTEM = ("/usr/lib/", "/System/")
SEARCH = ["/opt/homebrew/lib", "/usr/local/lib"]


def dependencies(path):
    """The install names a binary refers to, without its own."""
    out = subprocess.run(["otool", "-L", path], capture_output=True, text=True, check=True).stdout
    names = [line.strip().split(" (")[0] for line in out.splitlines()[1:] if line.strip()]
    own = subprocess.run(["otool", "-D", path], capture_output=True, text=True).stdout.splitlines()[1:]
    return [n for n in names if n not in own]


def locate(name, referrer):
    """The file on disk behind an install name, or None for a system library."""
    if name.startswith(SYSTEM):
        return None
    if name.startswith("@"):
        leaf = name.split("/", 1)[1]
        places = [os.path.dirname(os.path.realpath(referrer))] + SEARCH
        for place in places:
            candidate = os.path.join(place, leaf)
            if os.path.exists(candidate):
                return candidate
            candidate = os.path.join(place, os.path.basename(leaf))
            if os.path.exists(candidate):
                return candidate
        # @rpath/libswift*.dylib and the like live in the system.
        return None
    return name if os.path.exists(name) else None


LICENSE_FILES = re.compile(r"^(LICEN[CS]E|COPYING|NOTICE)", re.IGNORECASE)

# Where what a keg says of itself is not what holds for the libraries taken from it: the
# licence to name instead, the texts to give in place of its own ("texts") or beside them
# ("more"), from this repository, and a note.
CORRECTIONS = {
    # Its keg has no licence text in it.
    "glib": {"license": "LGPL-2.1-or-later", "texts": ["assets/licenses/LGPL-2.1.txt"]},
    # Homebrew names gettext's tools' GPL with it, and its keg holds the GPL's text; libintl,
    # the one library taken from it, is under the LGPL (see libintl.h).
    "gettext": {"license": "LGPL-2.1-or-later", "texts": ["assets/licenses/LGPL-2.1.txt"],
                "note": "Only libintl is included, which is under the LGPL 2.1 or later; "
                        "the GPL of gettext's programs does not apply to it."},
    # The same: the GPL is that of a program of fribidi's (its getopt), not of the library.
    "fribidi": {"license": "LGPL-2.1-or-later"},
    # Its keg's LICENSE.TXT only says which of two licences to choose; the FreeType License
    # itself (docs/FTL.TXT of FreeType 2.15.0) asks for this credit where the program's
    # documentation is.
    "freetype": {"more": ["assets/licenses/FTL.TXT"],
                 "note": "Under the FreeType License (FTL), chosen of the two. Portions of "
                         "this software are copyright © 2026 The FreeType Project "
                         "(https://freetype.org). All rights reserved."},
    # Homebrew says MIT; its LICENSE.TXT is LLVM's.
    "libomp": {"license": "Apache-2.0 WITH LLVM-exception"},
    "glslang": {"note": "The GPL-3.0-or-later part is Bison's parser skeleton, which may be "
                        "used under the Bison exception given in the text below."},
}
CELLAR = re.compile(r"^(.*/Cellar/([^/]+)/([^/]+))/")


def stem(leaf):
    """libavcodec.63.dylib -> libavcodec"""
    return leaf.split(".")[0]


def read_info(path):
    with open(path) as f:
        return dict(line.rstrip("\n").split(": ", 1) for line in f if ": " in line)


def origins_of(source, leaf):
    """[(name, version, folder with its licence files, LICENSE-INFO fields)] for a library."""
    real = os.path.realpath(source)
    keg = CELLAR.match(real)
    if keg:
        return [(keg.group(2), keg.group(3), keg.group(1), {})]
    folder = os.path.dirname(real)
    for _ in range(4):
        licenses = os.path.join(folder, "share", "licenses")
        if os.path.isdir(licenses):
            found = []
            for project in sorted(os.listdir(licenses)):
                info = os.path.join(licenses, project, "LICENSE-INFO")
                if os.path.isfile(info):
                    fields = read_info(info)
                    if stem(leaf) in fields.get("libraries", "").split():
                        found.append((fields["name"], fields["version"],
                                      os.path.dirname(info), fields))
            if found:
                return found
            break
        folder = os.path.dirname(folder)
    sys.exit(f"no licence known for {source}: neither a Homebrew keg nor named in a "
             "share/licenses/*/LICENSE-INFO beside it")


def keg_source(folder, name):
    """The source archive a keg was built from, as its bill of materials records it."""
    try:
        with open(os.path.join(folder, "sbom.spdx.json")) as f:
            packages = json.load(f).get("packages", [])
    except (OSError, ValueError):
        return None
    for package in packages:
        where = package.get("downloadLocation", "")
        # The other entry of the same name is Homebrew's own build of it.
        if package.get("name") == name and where.startswith("http") and "ghcr.io" not in where:
            return where
    return None


def write_licenses(path, app, copied):
    """The licence file: see the top of this file."""
    projects = {}  # name -> {version, folder, fields, libraries}
    for leaf, source in sorted(copied.items()):
        for name, version, folder, fields in origins_of(source, leaf):
            entry = projects.setdefault(name, {"version": version, "folder": folder,
                                               "fields": fields, "libraries": []})
            entry["libraries"].append(leaf)

    kegs = sorted(n for n, p in projects.items() if not p["fields"])
    brew = {}
    if kegs:
        out = subprocess.run(["brew", "info", "--json=v2", *kegs], capture_output=True,
                             text=True, check=True).stdout
        brew = {f["name"]: f for f in json.loads(out)["formulae"]}

    app_name = os.path.splitext(os.path.basename(app.rstrip("/")))[0]
    root = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
    # The player's own: what NOTICE says of it, first; the GPL's text, being long, last.
    with open(os.path.join(root, "NOTICE")) as f:
        notice = f.read().strip()
    with open(os.path.join(root, "LICENSE")) as f:
        own = f.read().strip()
    if not own.startswith("GNU GENERAL PUBLIC LICENSE"):
        sys.exit("LICENSE is not the GNU General Public License: say here what it is now")

    lines = [f"{app_name}", "", notice, "",
             "The text of the GNU General Public License is at the end of this file.", "", "",
             "Libraries", "=========", "",
             f"{app_name} includes the libraries below, in Contents/Frameworks, each under the",
             "licence named for it. The full texts follow the list.", ""]
    sections = []
    for name in sorted(projects, key=str.lower):
        p = projects[name]
        fields = p["fields"]
        formula = brew.get(name, {})
        if fields:
            fix = {"note": fields["note"]} if "note" in fields else {}
        else:
            fix = CORRECTIONS.get(name, {})
        licence = (fields.get("license") or fix.get("license") or formula.get("license")
                   or "see the text below")
        home = formula.get("homepage", "")
        lines.append(f"- {fields.get('name', name)} {p['version']}: {licence}")
        if "texts" in fix:
            texts = [os.path.join(root, t) for t in fix["texts"]]
        elif fields:
            # The folder the build made holds the texts and LICENSE-INFO, nothing else.
            texts = sorted(os.path.join(p["folder"], f) for f in os.listdir(p["folder"])
                           if f != "LICENSE-INFO")
        else:
            texts = sorted(os.path.join(p["folder"], f) for f in os.listdir(p["folder"])
                           if LICENSE_FILES.match(f)
                           and os.path.isfile(os.path.join(p["folder"], f)))
            texts += [os.path.join(root, t) for t in fix.get("more", [])]
        if not texts:
            sys.exit(f"{name}: no licence text in {p['folder']}")
        head = f"{fields.get('name', name)} {p['version']}"
        section = ["", "", head, "=" * len(head), "",
                   f"Licence: {licence}",
                   "Libraries: " + ", ".join(p["libraries"])]
        if home:
            section.append(f"Home: {home}")
        source = fields.get("source") or keg_source(p["folder"], name)
        if source:
            section.append(f"Source: {source}")
        if "configuration" in fields:
            section.append(f"Configured with: {fields['configuration']}")
        if "note" in fix:
            section += ["", fix["note"]]
        if "LGPL" in licence:
            section += ["",
                        "These libraries are linked dynamically and may be replaced by your own",
                        "build of them, from the source above or changed: put yours in",
                        "Contents/Frameworks under the same names and sign the app again",
                        "(codesign --force --deep --sign - on the app is enough for your Mac)."]
        for text in texts:
            with open(text, errors="replace") as f:
                section += ["", f"--- {os.path.basename(text)} ---", "", f.read().rstrip()]
        sections += section
    head = "GNU General Public License, version 3"
    sections += ["", "", head, "=" * len(head), "", f"The licence {app_name} itself is under.", "", own]
    with open(path, "w") as f:
        f.write("\n".join(lines + sections) + "\n")
    print(f"licences of {len(projects)} projects in {os.path.relpath(path, app)}")


def main():
    args = sys.argv[1:]
    licenses = only_from = None
    while args[:1] in (["--licenses"], ["--only-from"]):
        if args[0] == "--licenses":
            licenses = args[1]
        else:
            only_from = os.path.realpath(args[1]) + os.sep
        args = args[2:]
    app = args[0]
    frameworks = os.path.join(app, "Contents", "Frameworks")
    macos = os.path.join(app, "Contents", "MacOS")
    os.makedirs(frameworks, exist_ok=True)
    executable = os.path.join(macos, sorted(os.listdir(macos))[0])

    # binary in the bundle -> [(install name it uses, bundled file name)]
    rewrites = {executable: []}
    # file name in the bundle -> where it came from
    copied = {}
    queue = [(executable, executable)]

    for extra in args[1:]:
        leaf = os.path.basename(extra)
        target = os.path.join(frameworks, leaf)
        shutil.copyfile(os.path.realpath(extra), target)
        os.chmod(target, 0o755)
        copied[leaf] = extra
        rewrites[target] = []
        queue.append((target, extra))

    # Every reference is looked at, not only the first to each name: one library may be
    # found through two paths, but two different ones by the same name would end up as one.
    elsewhere = []
    while queue:
        binary, origin = queue.pop()
        for name in dependencies(binary):
            source = locate(name, origin)
            if source is None:
                continue
            leaf = os.path.basename(name)
            target = os.path.join(frameworks, leaf)
            rewrites[binary].append((name, leaf))
            real = os.path.realpath(source)
            if only_from and not real.startswith(only_from):
                elsewhere.append(f"{os.path.basename(binary)} -> {source}")
            if leaf in copied and os.path.realpath(copied[leaf]) != real:
                sys.exit(f"two different libraries are both called {leaf}: {copied[leaf]} and {source}")
            if leaf not in copied:
                shutil.copyfile(os.path.realpath(source), target)
                os.chmod(target, 0o755)
                copied[leaf] = source
                rewrites[target] = []
                queue.append((target, source))

    for binary, changes in rewrites.items():
        command = ["install_name_tool"]
        if binary != executable:
            command += ["-id", "@rpath/" + os.path.basename(binary)]
        for old, leaf in changes:
            command += ["-change", old, "@rpath/" + leaf]
        if len(command) > 1:
            subprocess.run(command + [binary], check=True, capture_output=True)
    subprocess.run(
        ["install_name_tool", "-add_rpath", "@executable_path/../Frameworks", executable],
        check=True, capture_output=True,
    )

    size = sum(os.path.getsize(os.path.join(frameworks, f)) for f in copied)
    print(f"{len(copied)} libraries, {size / 1e6:.0f} MB")

    # Nothing may still point outside the bundle and the system.
    stray = []
    for binary in rewrites:
        stray += [f"{os.path.basename(binary)} -> {n}" for n in dependencies(binary)
                  if not n.startswith(SYSTEM) and not n.startswith("@rpath/")]
    if stray:
        sys.exit("still referring outside the bundle:\n  " + "\n  ".join(stray))

    if elsewhere:
        sys.exit(f"libraries from elsewhere than {only_from}:\n  " + "\n  ".join(sorted(set(elsewhere))))

    if licenses:
        write_licenses(licenses, app, copied)


if __name__ == "__main__":
    main()
