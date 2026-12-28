"""Writes the licences of all Rust packages linked into the program: python tools/licenses.py <output file>."""
import json
import subprocess
import sys
from pathlib import Path

TARGET = "x86_64-pc-windows-msvc"
NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")


def cargo(*args):
    return subprocess.run(["cargo", *args, "--locked"], check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout


def texts(package):
    folder = Path(package["manifest_path"]).parent
    return [f.read_text("utf-8", "replace").strip() for f in sorted(folder.iterdir())
            if f.is_file() and f.name.upper().startswith(NAMES)]


# `cargo tree` knows what is really linked; `cargo metadata` knows the folders.
tree = cargo("tree", "-p", "farsiyar", "-e", "normal", "--target", TARGET, "--prefix", "none", "-f", "{p}")
linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
metadata = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
packages = sorted((p for p in metadata["packages"]
                   if (p["name"], "v" + p["version"]) in linked and p["name"] != "farsiyar"),
                  key=lambda p: (p["name"], p["version"]))

users, without = {}, []
for p in packages:
    name = f"{p['name']} {p['version']}"
    found = texts(p)
    for text in found:
        # the same licence with other line breaks is one text
        users.setdefault(" ".join(text.split()), (text, []))[1].append(name)
    if not found:
        without.append(f"{name} - {p['license']} - {', '.join(p['authors']) or 'its contributors'}")

rule = "\n\n" + "=" * 80 + "\n"
lines = [f"{p['name']} {p['version']} - {p['license'] or 'see its text'}"
         f" - {p['repository'] or 'https://crates.io/crates/' + p['name']}" for p in packages]
parts = ["FarsiYar contains these Rust packages. The source of each is at the address next to it.\n\n" + "\n".join(lines)]
parts.append("These come without a licence text of their own. Their licence and authors:\n\n" + "\n".join(without))
parts += [", ".join(names) + "\n\n" + text for text, names in users.values()]
Path(sys.argv[1]).write_text(rule.join(parts) + "\n", "utf-8")
print(f"{len(packages)} packages, {len(users)} licence texts, {len(without)} packages without a text")
