#!/usr/bin/env python3
"""Build one public release archive plus its SHA-256 file for the one-line installers.

Usage: release_archive.py --version v0.1.8 --target aarch64-apple-darwin --bin-dir target/release --output dist

Produces `kortex-<version>-<target>.tar.gz` (`.zip` for Windows targets) holding a single top-level
folder with the binaries, LICENSE, README, the quick-start page and third-party notices, and
`<archive>.sha256` in `sha256sum` format. Output is deterministic: sorted entries, fixed timestamps.
Nothing is built, downloaded or executed here.
"""
import argparse
import gzip
import hashlib
import io
import pathlib
import re
import sys
import tarfile
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
EPOCH = 1_700_000_000  # fixed timestamp for reproducible archives
MAX_BINARY = 256 * 1024 * 1024


def collect(bin_dir: pathlib.Path, windows: bool):
    exe = ".exe" if windows else ""
    files = {}
    kortex = bin_dir / f"kortex{exe}"
    if not kortex.is_file() or kortex.is_symlink():
        raise SystemExit(f"missing release binary: {kortex}")
    files[f"kortex{exe}"] = (kortex, 0o755)
    viewer = bin_dir / f"kortex-viewer{exe}"
    if viewer.is_file() and not viewer.is_symlink():
        files[f"kortex-viewer{exe}"] = (viewer, 0o755)
    for name in ("LICENSE", "README.md", "LICENSE_PENDING.md"):
        if (ROOT / name).is_file():
            files[name] = (ROOT / name, 0o644)
    if (ROOT / "docs/QUICKSTART.html").is_file():
        files["docs/QUICKSTART.html"] = (ROOT / "docs/QUICKSTART.html", 0o644)
    notices = ROOT / "packaging/notices"
    if notices.is_dir():
        for path in sorted(notices.rglob("*")):
            if path.is_file() and not path.is_symlink():
                files["notices/" + path.relative_to(notices).as_posix()] = (path, 0o644)
    # The embedded embedding model is Apache-2.0: ship its licence and provenance with every archive.
    model = ROOT / "crates/kortex-search/model"
    for name in ("LICENSE-Apache-2.0", "README.md"):
        if (model / name).is_file():
            files[f"notices/all-MiniLM-L6-v2/{name}"] = (model / name, 0o644)
    for source, _ in files.values():
        if source.stat().st_size > MAX_BINARY:
            raise SystemExit(f"{source} is larger than the {MAX_BINARY} byte limit")
    return files


def build(version, target, bin_dir, output):
    if not re.fullmatch(r"v[0-9A-Za-z._+-]+", version):
        raise SystemExit("version must look like v1.2.3")
    if not re.fullmatch(r"[a-z0-9_]+(-[a-z0-9_]+){2,3}", target):
        raise SystemExit("target must be a Rust target triple")
    windows = "windows" in target
    name = f"kortex-{version}-{target}"
    files = collect(pathlib.Path(bin_dir), windows)
    output = pathlib.Path(output)
    output.mkdir(parents=True, exist_ok=True)
    archive = output / (name + (".zip" if windows else ".tar.gz"))
    if windows:
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as zf:
            for rel in sorted(files):
                source, mode = files[rel]
                info = zipfile.ZipInfo(f"{name}/{rel}", date_time=(2023, 11, 14, 22, 13, 20))
                info.external_attr = (mode & 0xFFFF) << 16
                info.compress_type = zipfile.ZIP_DEFLATED
                zf.writestr(info, source.read_bytes())
    else:
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w", format=tarfile.PAX_FORMAT) as tf:
            for rel in sorted(files):
                source, mode = files[rel]
                data = source.read_bytes()
                info = tarfile.TarInfo(f"{name}/{rel}")
                info.size, info.mode, info.mtime = len(data), mode, EPOCH
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                tf.addfile(info, io.BytesIO(data))
        with archive.open("wb") as out:
            with gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=EPOCH, compresslevel=9) as gz:
                gz.write(buffer.getvalue())
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    (output / (archive.name + ".sha256")).write_text(f"{digest}  {archive.name}\n")
    return archive, digest


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--version", required=True)
    parser.add_argument("--target", required=True)
    parser.add_argument("--bin-dir", default="target/release")
    parser.add_argument("--output", default="dist")
    args = parser.parse_args()
    archive, digest = build(args.version, args.target, args.bin_dir, args.output)
    print(f"{archive}  sha256={digest}")


if __name__ == "__main__":
    sys.exit(main())
