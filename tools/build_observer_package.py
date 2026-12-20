"""Assemble a local side-by-side candidate. Inputs must be existing, opt-in and verified."""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
from observer_portable import ENGINE, MANIFEST, REQUIRED, digest, verify

NAME = "Deadlock Multiviewer"
ASSET_DIRS = ("cache", "combat", "demo", "fonts", "heroes", "heroes-lod", "rehearsals")
ASSET_FILES = ("hero-names.json", "hero-stances.json")

def regular_tree(root, base=None):
    """Do not copy links/junctions which could escape the authorised asset directory."""
    base = root if base is None else base
    for p in sorted(root.iterdir()):
        st = p.lstat()
        if p.is_symlink() or getattr(st, "st_file_attributes", 0) & 1024:
            raise ValueError(f"Refusing link/reparse point: {p}")
        if p.is_dir():
            yield from regular_tree(p, base)
        elif stat.S_ISREG(st.st_mode):
            yield p.relative_to(base)
        else:
            raise ValueError(f"Not an ordinary package input: {p}")

def record(root):
    rows = {}
    manifest = root / MANIFEST
    for rel in regular_tree(root):
        p = root / rel
        if p != manifest:
            rows[rel.as_posix()] = {"bytes": p.stat().st_size, "sha256": digest(p)}
    return rows

def assert_source(assets, engine, segno):
    required = list(ASSET_FILES) + [n.removeprefix("runtime/assets/") for n in REQUIRED if n.startswith("runtime/assets/")]
    for rel in required:
        if not (assets / rel).is_file() or not (assets / rel).stat().st_size:
            raise ValueError("Missing or empty asset: " + rel)
    for name in ASSET_DIRS:
        if not (assets / name).is_dir():
            raise ValueError("Missing asset folder: " + name)
    if len(list((assets / "heroes").glob("*.glb"))) < 12:
        raise ValueError("Incomplete hero files")
    if len(list((assets / "heroes-lod").glob("*.glb"))) < 12:
        raise ValueError("Incomplete hero LOD files")
    with engine.open("rb") as f:
        if f.read(2) != b"MZ":
            raise ValueError("Missing native Windows executable")
    for p in (segno / "__init__.py", segno / "LICENSE"):
        if not p.is_file():
            raise ValueError("Missing QR library or its licence: " + str(p))

def reference_assets(manifest, checksum):
    if digest(manifest).casefold() != checksum.casefold():
        raise ValueError("Reference asset manifest hash mismatch")
    rows = {}
    with manifest.open(encoding="utf-8") as f:
        for line in f:
            path, sha, size = json.loads(line)
            if "runtime/assets/" + path in rows:
                raise ValueError("Duplicate reference path")
            rows["runtime/assets/" + path] = {"bytes":size, "sha256":sha}
    return rows

def build(args):
    engine, assets, sg, builddir, dest = [getattr(args, k).resolve() for k in ("engine", "assets", "segno", "work", "dest")]
    baseline = reference_assets(args.asset_manifest, args.asset_manifest_sha256)
    assert_source(assets, engine, sg)
    if dest.exists() or builddir.exists() or not dest.parent.is_dir():
        raise ValueError("Use fresh working/output paths and keep the previous version intact")
    if dest.is_relative_to(builddir) or builddir.is_relative_to(dest) or assets.is_relative_to(dest) or dest.is_relative_to(assets):
        raise ValueError("Inputs, scratch and destination must be separate")
    builddir.mkdir(parents=True)
    src = Path(__file__).resolve().parent
    subprocess.run([sys.executable, "-m", "PyInstaller", "--noconfirm", "--onedir", "--windowed",
                    "--noupx", "--name", NAME, "--specpath", str(builddir), "--workpath", str(builddir / "work"),
                    "--distpath", str(builddir / "dist"), "--paths", str(sg.parent), "--hidden-import", "segno",
                    str(src / "observer_portable.py")], check=True,
                   env={**os.environ, "PYINSTALLER_CONFIG_DIR": str(builddir / "pyi-cache"),
                        "PYTHONDONTWRITEBYTECODE":"1"})
    # First assemble out of sight, then rename in the same filesystem; no in-place replacement.
    stage = dest.with_name("." + dest.name + ".assembling")
    if stage.exists():
        raise ValueError("Previous staging directory exists; refusing to overwrite: " + str(stage))
    shutil.copytree(builddir / "dist" / NAME, stage)
    runtime = stage / "runtime"
    runtime.mkdir()
    shutil.copy2(engine, stage / ENGINE)
    shutil.copy2(sg / "LICENSE", runtime / "segno-LICENSE.txt")
    if (Path(sys.base_prefix) / "LICENSE.txt").is_file():
        shutil.copy2(Path(sys.base_prefix) / "LICENSE.txt", runtime / "python-LICENSE.txt")
    if args.use_prepared_assets:
        prepared = args.use_prepared_assets.resolve()
        if (prepared.name != "assets" or prepared.parent.name != "A-pack-input"
                or prepared == assets or prepared.is_relative_to(dest)
                or prepared.anchor.casefold() != stage.anchor.casefold()):
            raise ValueError("Expected the private same-volume A-pack-input/assets staging copy")
        prepared.rename(runtime / "assets")
    else:
        for rel in regular_tree(assets):
            if rel.parts[0] not in ASSET_DIRS and str(rel) not in ASSET_FILES:
                continue
            p = runtime / "assets" / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(assets / rel, p)
    shutil.copy2(src.parent / "docs" / "observer-tournament-start.txt", stage / "Начать.txt")
    rows = record(stage)
    actual = {k:v for k,v in rows.items() if k.startswith("runtime/assets/")}
    if actual != baseline:
        raise ValueError("Packaged assets do not match the independently sealed reference")
    if rows[ENGINE]["sha256"] != digest(engine):
        raise ValueError("Engine changed during packaging")
    manifest = {"schema": 1, "engine_sha256": rows[ENGINE]["sha256"], "base_head": args.base_head,
                "reference_assets_sha256": args.asset_manifest_sha256,
                "assembled_utc": datetime.now(timezone.utc).isoformat(), "files": rows}
    (stage / MANIFEST).write_text(json.dumps(manifest, separators=(",", ":"), ensure_ascii=False), encoding="utf-8")
    checked = verify(stage, full=True)
    if not checked["ok"]:
        raise ValueError(str(checked))
    stage.rename(dest)
    print(json.dumps({"directory": str(dest), "files": len(rows), "engine": rows[ENGINE],
                      "launcher": rows[NAME+".exe"], "manifest": digest(dest / MANIFEST)}))

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("engine", "assets", "segno", "work", "dest"):
        p.add_argument("--"+key, type=Path, required=True)
    p.add_argument("--use-prepared-assets", type=Path)
    p.add_argument("--asset-manifest", type=Path, required=True)
    p.add_argument("--asset-manifest-sha256", required=True)
    p.add_argument("--base-head", required=True, help="Local base commit before recorded release changes")
    build(p.parse_args())

