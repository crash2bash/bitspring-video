"""Append notices for code compiled into the Mac executable to the dylib notices."""
import json
from pathlib import Path
import subprocess
import sys

# cargo tree excludes other workspace targets, other OSes and build-only dependencies.
target = subprocess.check_output(["rustc", "-vV"], text=True).split("host: ")[1].splitlines()[0]
common = ["--locked", "--offline", "--features", "bitspring-video/app-store"]
packages = json.loads(subprocess.check_output([
    "cargo", "metadata", "--format-version=1", "--filter-platform", target, *common
]))["packages"]
linked = set(subprocess.check_output([
    "cargo", "tree", "-p", "bitspring-video", "--target", target, "-e", "normal",
    "--prefix", "none", "--format", "{p}", *common
], text=True).splitlines())

# These crates reference MIT in Cargo.toml without including the upstream licence file.
# rust-dispatch and the early objc2 releases share Steven Sheldon's MIT notice.
def notices(package):
    path = Path(package["manifest_path"]).parent
    files = sorted(f for f in path.iterdir() if f.is_file() and
                   f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")))
    if files:
        return files
    repo = package["repository"] or ""
    name = package["name"]
    if name == "dasp_sample":
        return [Path("assets/licenses/dasp-MIT.txt")]
    if name == "dispatch":
        return [Path("assets/licenses/objc2-MIT.txt")]
    if repo == "https://github.com/madsmtm/objc2":
        return [Path("assets/licenses/objc2-MIT.txt"), Path("assets/licenses/objc2-modern-MIT.txt")]
    raise SystemExit(f"Missing licence text for {name}")


sections = ["Embedded components", "==================="]
for title, path in [("RIFE (nihui)", "crates/engine/rife/LICENSE"),
                    ("ArtCNN shader code", "crates/engine/shaders/artcnn/LICENSE")]:
    sections.extend([title, Path(path).read_text().strip()])
sections.append("Film upscaling training material includes Tears of Steel (mango.blender.org) "
                "and Sintel (durian.blender.org), © Blender Foundation, CC BY 3.0. "
                "https://creativecommons.org/licenses/by/3.0/")
sections.append("Rust dependencies")
texts = {}
count = 0
for p in packages:
    key = f"{p['name']} v{p['version']}"
    if not p["source"] or key not in linked:
        continue
    ids = []
    for path in notices(p):
        text = path.read_text().strip()
        if not text:
            raise SystemExit(f"Empty licence file {path.name}")
        ids.append(str(texts.setdefault(text, len(texts) + 1)))
    sections.append(f"{key} — {p['license']} [{', '.join(ids)}]")
    count += 1
if not count or not any(line.startswith("winit v") for line in sections):
    raise SystemExit("Unable to identify Mac player dependencies")
for text, number in texts.items():
    sections.append(f"[{number}]\n{text}")
with open(sys.argv[1], "a", encoding="utf-8") as output:
    output.write("\n\n" + "\n\n".join(sections) + "\n")
print(f"Embedded component notices include {count} Rust dependencies")
