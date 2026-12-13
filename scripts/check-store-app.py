"""Check the final bundle before productbuild. This runs entirely on the build Mac."""
import argparse
from pathlib import Path
import plistlib
import re
import subprocess


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def output(*args):
    return subprocess.check_output(args, stderr=subprocess.STDOUT, text=True)


def version(text):
    return tuple(int(n) for n in text.split("."))


def uuid(path):
    return set(re.findall(r"UUID: (\S+)", output("xcrun", "dwarfdump", "--uuid", path)))


def check(app, team):
    contents = app / "Contents"
    resources = contents / "Resources"
    frameworks = contents / "Frameworks"
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    binary = contents / "MacOS" / info["CFBundleExecutable"]
    identifier = info["CFBundleIdentifier"]
    require(identifier == "app.bitspring.video", "Unexpected bundle identifier")
    require(info["LSApplicationCategoryType"] == "public.app-category.video", "Check category")
    require(info["ITSAppUsesNonExemptEncryption"] is False, "Review export declaration")
    require(re.fullmatch(r"[0-9]+(\.[0-9]+){0,2}", info["CFBundleShortVersionString"]),
            "Invalid marketing version")
    require((resources / info["CFBundleIconFile"]).with_suffix(".icns").is_file(), "Missing app icon")
    subprocess.run(["python3", "scripts/check-localizations.py", str(resources)], check=True)
    for source in Path("packaging/app-store").glob("*.lproj"):
        lang = source.stem
        folder = resources / f"{lang}.lproj"
        policy = (folder / "Privacy.txt").read_text()
        home = "https://video.bitspring.app/" + ("" if lang == "en" else lang.lower() + "/")
        for item in [home + "support/", home + "privacy/", "~/Library/Containers/app.bitspring.video"]:
            require(item in policy, f"Missing {lang} privacy information: {item}")
        strings = plistlib.loads(subprocess.check_output([
            "plutil", "-convert", "xml1", "-o", "-", folder / "InfoPlist.strings"]))
        for key in info:
            if key.endswith("UsageDescription"):
                require(strings.get(key, "").strip(), f"Missing {lang} usage description for {key}")
    notices = (resources / "Licenses.txt").read_text()
    for name in ("ffmpeg", "libplacebo", "RIFE", "ArtCNN", "winit v"):
        require(name in notices, f"Missing notice for {name}")
    expected = plistlib.loads(Path("packaging/app-store/BitSpringVideo.entitlements").read_bytes())
    if team:
        expected.update({"com.apple.application-identifier": f"{team}.{identifier}",
                         "com.apple.developer.team-identifier": team})
    signed = plistlib.loads(subprocess.check_output(
        ["codesign", "-d", "--entitlements", "-", "--xml", app], stderr=subprocess.DEVNULL))
    require(signed == expected, "Signed entitlements differ from the store configuration")
    require((contents / "embedded.provisionprofile").exists() == bool(team),
            "Unexpected or missing distribution profile")
    if team:
        # App Store Connect 90255. The package is installed by root in /Applications.
        for item in (app, *app.rglob("*")):
            if item.is_symlink():
                continue
            bits = 0o005 if item.is_dir() else 0o004
            require(item.stat().st_mode & bits == bits, f"Not readable by all users: {item}")
    symbols = app.parent / "bitspring-video.dSYM"
    ids = uuid(binary)
    require(ids and uuid(symbols) == ids, "Debug symbols do not match this executable")
    libraries = sorted(frameworks.glob("*.dylib"))
    require((frameworks / "libMoltenVK.dylib").is_file(), "Missing Metal driver")
    archs = set(output("lipo", "-archs", binary).split())
    for file in [binary, *libraries]:
        require(archs <= set(output("lipo", "-archs", file).split()), f"Missing slice in {file}")
        targets = re.findall(r"minos (\S+)", output("xcrun", "vtool", "-show-build", file))
        require(targets and all(version(t) <= version(info["LSMinimumSystemVersion"]) for t in targets),
                f"Deployment target mismatch in {file}")
        if team:
            signature = output("codesign", "-dvv", file)
            require(f"TeamIdentifier={team}\n" in signature and "(runtime)" in signature,
                    f"Check team and hardened runtime on {file}")
        for row in output("otool", "-L", file).splitlines()[1:]:
            ref = row.strip().split(" (compatibility")[0]
            if ref.startswith(("/System/Library/", "/usr/lib/")):
                continue
            require(ref.startswith(("@rpath/", "@loader_path/", "@executable_path/../Frameworks/"))
                    and (frameworks / Path(ref).name).is_file(),
                    f"Non-portable reference in {file.name}: {ref}")
    print(f"Verified {identifier} {info['CFBundleShortVersionString']} ({info['CFBundleVersion']}), "
          f"{len(libraries)} libraries, dSYM, entitlements and localized resources")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("app", type=Path)
    parser.add_argument("--team", help="Required distribution Team ID")
    args = parser.parse_args()
    check(args.app, args.team)
