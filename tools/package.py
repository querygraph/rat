#!/usr/bin/env python3
"""Build rat for one kind of computer, and put it into an archive with its license and those of all that it is made of.

    python3 tools/package.py aarch64-apple-darwin [--out dist]

The archive has nothing of this machine in it: no path, user or time. The same sources and tools give the same archive. Needs
Python 3.10 or newer and nothing else."""
import argparse
import gzip
import hashlib
import io
import json
import os
import pathlib
import subprocess
import sys
import tarfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGETS = ("aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-unknown-linux-musl")
NOTICES = ("license", "licence", "copying", "notice", "unlicense")


def cargo(*args, **more):
    return subprocess.run(["cargo", *args], cwd=ROOT, check=True, **more)


def metadata(target):
    done = cargo("metadata", "--locked", "--format-version", "1", "--filter-platform", target, stdout=subprocess.PIPE)
    return json.loads(done.stdout)


def used(meta):
    """The packages that end up in the program: no build scripts and no tests."""
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    found, left = set(), [meta["resolve"]["root"]]
    while left:
        at = left.pop()
        if at in found:
            continue
        found.add(at)
        left += [d["pkg"] for d in nodes[at]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((p for p in meta["packages"] if p["id"] in found), key=lambda p: (p["name"], p["version"]))


def notices(packages, root):
    """What the licenses ask for: each package with the texts that came with it."""
    parts = ["rat is made of these packages, each under its own license.\n"]
    for p in packages:
        if p["id"] == root:
            continue
        folder = pathlib.Path(p["manifest_path"]).parent
        files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(NOTICES))
        # A package from a repository with several has the texts at the top of it.
        if not files and p["source"] and p["source"].startswith("git+"):
            files = sorted(f for f in folder.parent.iterdir() if f.is_file() and f.name.lower().startswith(NOTICES))
        if not files and not p["license"]:
            sys.exit(f"{p['name']} {p['version']} says nothing about its license")
        parts.append(f"\n{'=' * 80}\n{p['name']} {p['version']}: {p['license']}\n{p['repository'] or ''}\n")
        parts += [f"\n{f.name}\n\n{f.read_text(encoding='utf-8', errors='replace').strip()}\n" for f in files]
    return "".join(parts)


def build(target):
    home = pathlib.Path(os.environ.get("CARGO_HOME") or pathlib.Path.home() / ".cargo")
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True).stdout.strip()
    hidden = [(str(ROOT), "/rat"), (str(home), "/cargo"), (sysroot, "/rust"), (str(pathlib.Path.home()), "/home")]
    env = dict(os.environ)
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(f"--remap-path-prefix={a}={b}" for a, b in reversed(hidden))
    env["CFLAGS"] = " ".join(f"-ffile-prefix-map={a}={b}" for a, b in reversed(hidden))
    env["MACOSX_DEPLOYMENT_TARGET"] = "11.0"
    cargo("build", "--release", "--locked", "--target", target, env=env)
    folder = pathlib.Path(env.get("CARGO_TARGET_DIR") or ROOT / "target")
    program = (folder / target / "release" / "rat").read_bytes()
    for path, _ in hidden:
        if path.encode() in program:
            sys.exit(f"the program for {target} has a path of this machine in it: {path}")
    return program


def archive(title, files):
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for name, (content, mode) in sorted(files.items()):
            entry = tarfile.TarInfo(f"{title}/{name}")
            entry.size, entry.mode = len(content), mode
            tar.addfile(entry, io.BytesIO(content))
    packed = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=packed, mtime=0) as gz:
        gz.write(raw.getvalue())
    return packed.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("target", choices=TARGETS)
    parser.add_argument("--out", type=pathlib.Path, default=ROOT / "dist")
    given = parser.parse_args()
    meta = metadata(given.target)
    root = meta["resolve"]["root"]
    version = next(p["version"] for p in meta["packages"] if p["id"] == root)
    title = f"rat-{version}-{given.target}"
    packed = archive(title, {
        "rat": (build(given.target), 0o755),
        "LICENSE": ((ROOT / "LICENSE").read_bytes(), 0o644),
        "NOTICE": ((ROOT / "NOTICE").read_bytes(), 0o644),
        "FONTS.txt": ((ROOT / "assets/site/OFL.txt").read_bytes(), 0o644),
        "THIRD-PARTY.txt": (notices(used(meta), root).encode(), 0o644),
    })
    given.out.mkdir(parents=True, exist_ok=True)
    (given.out / f"{title}.tar.gz").write_bytes(packed)
    # In the form that `shasum -a 256 -c` reads.
    line = f"{hashlib.sha256(packed).hexdigest()}  {title}.tar.gz\n"
    (given.out / f"{title}.tar.gz.sha256").write_text(line)
    print(line, end="")


if __name__ == "__main__":
    main()
