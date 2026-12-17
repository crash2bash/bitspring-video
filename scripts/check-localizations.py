"""Check exact coverage of literal Swift UI messages, including positional arguments."""
from collections import Counter
import json
from pathlib import Path
import re
import sys

mac = Path("crates/player/macos")
catalogs = mac / "Locales"
bundle = Path(sys.argv[1]) if len(sys.argv) > 1 else catalogs
swift = (mac / "Localization.swift").read_text()
tags = set(re.findall(r'"([a-z]{2}(?:-[A-Za-z]+)?)"', swift.split("static let supported = [")[1].split("]")[0]))
keys = {json.loads(literal) for path in mac.glob("*.swift")
        for literal in re.findall(r'\bL\(("(?:\\.|[^"\\])*")', path.read_text())}


def check(actual, expected, label):
    if actual != expected:
        raise SystemExit(f"{label}: missing {expected - actual}, unexpected {actual - expected}")


for directory in [catalogs, Path("packaging/app-store"), bundle]:
    check({p.stem for p in directory.glob("*.lproj")}, tags, str(directory))
for tag in sorted(tags):
    relative = f"{tag}.lproj/Interface.json"
    messages = json.loads((bundle / relative).read_text())
    check(set(messages), keys, tag)
    if (bundle / relative).read_bytes() != (catalogs / relative).read_bytes():
        raise SystemExit(f"Stale resources: {relative}")
    for key, value in messages.items():
        if not value.strip() or (tag == "en" and key != value):
            raise SystemExit(f"{tag}: invalid translation for {key!r}")
        check(Counter(re.findall(r"{\d+}", value)), Counter(re.findall(r"{\d+}", key)), f"{tag}: {key}")
print(f"Checked {len(keys)} messages in {len(tags)} localizations")

# App Store Connect and macOS use different region codes for some languages.
store_tags = {"ar": "ar-SA", "de": "de-DE", "en": "en-US", "es": "es-ES",
              "fr": "fr-FR", "nb": "no", "nl": "nl-NL"}
metadata = Path("packaging/app-store/metadata")
check({p.stem for p in metadata.glob("*.json")},
      {store_tags.get(tag, tag) for tag in tags}, "App Store locales")
for path in metadata.glob("*.json"):
    listing = json.loads(path.read_text())
    for field, limit in [("name", 30), ("subtitle", 30), ("description", 4000), ("keywords", 100)]:
        text = listing[field].strip()
        size = len(text.encode("utf-8")) if field == "keywords" else len(text)
        if not 0 < size <= limit:
            raise SystemExit(f"{path}: invalid {field} length ({size})")
print(f"Checked {len(tags)} App Store listings")
