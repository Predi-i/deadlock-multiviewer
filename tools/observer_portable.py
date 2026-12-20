"""Frozen Windows entry point for Deadlock Multiviewer. No system configuration changes."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import subprocess
import sys

ENGINE = "runtime/Observer Live.exe"
MANIFEST = "runtime/package-manifest.json"
REQUIRED = (ENGINE, "runtime/assets/hero-names.json", "runtime/assets/hero-stances.json",
            "runtime/assets/demo/broadcast.bin", "runtime/assets/cache/dl_midtown/collision.bin",
            "runtime/assets/cache/dl_midtown/clusters.bin", "runtime/assets/cache/dl_midtown/vis.bin")

def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()

def verify(root, full=False):
    """Normal starts check only critical files. A separate read-only full check hashes every entry."""
    root = Path(root).resolve()
    failures = []
    changed_cache = []
    checked = 0
    try:
        manifest = json.loads((root / MANIFEST).read_text(encoding="utf-8"))
        if manifest.get("schema") != 1 or not isinstance(manifest["files"], dict):
            raise ValueError("Invalid manifest")
        rows = manifest["files"]
        for name in REQUIRED:
            if name not in rows:
                failures.append("missing manifest entry: " + name)
        for name in (rows if full else [n for n in REQUIRED if n in rows]):
            p = PurePosixPath(name)
            if not p.parts or p.is_absolute() or ".." in p.parts or "\\" in name or ":" in name:
                raise ValueError("Unexpected manifest path")
            path = root.joinpath(*p.parts)
            if not path.resolve().is_relative_to(root):
                raise ValueError("Manifest path outside package")
            checked += 1
            cache = name.startswith("runtime/assets/cache/dl_midtown/")
            if not path.is_file():
                if cache:
                    changed_cache.append(name)
                    if not full and not path.exists():
                        # An interrupted refresh may leave a single derived cache missing.
                        # The renderer rebuilds its own map only from the user's installed game.
                        continue
                failures.append("missing: " + name)
                continue
            row = rows[name]
            if cache and not full:
                # The renderer may legitimately refresh these files after a Steam update.
                # A normally rebuilt cache must not brick the next ordinary launch.
                if path.stat().st_size == 0:
                    changed_cache.append(name)  # let the normal native loader rebuild this derived cache
            elif path.stat().st_size != row["bytes"]:
                failures.append("size: " + name)
                if cache:
                    changed_cache.append(name)
            elif full and digest(path) != row["sha256"]:
                failures.append("sha256: " + name)
                if cache:
                    changed_cache.append(name)
    except (OSError, ValueError, UnicodeError, KeyError, TypeError, AttributeError) as ex:
        failures.append(str(ex))
    return {"ok": not failures, "mode": "full" if full else "start", "checked": checked,
            "errors": failures, "changed_map_cache": changed_cache, "game_started": False, "obs_started": False}

def native_popen(*args, **kwargs):
    # The native viewer should use its own DLL search path, not the embedded Python/Tk path.
    if sys.platform != "win32" or not getattr(sys, "frozen", False):
        return subprocess.Popen(*args, **kwargs)
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    set_dir = kernel.SetDllDirectoryW
    set_dir.argtypes = [ctypes.c_wchar_p]
    set_dir.restype = ctypes.c_int
    if not set_dir(None):
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        return subprocess.Popen(*args, **kwargs)
    finally:
        set_dir(sys._MEIPASS)

def write_session_report(log, to=None):
    """No client/OBS activity; only the private journal selected by the operator."""
    from observer_acceptance import session, plain_session
    log = Path(log)
    to = Path(to) if to is not None else log.with_suffix(".summary.txt")
    with log.open("rb") as f:
        summary = plain_session(session(f))
    with to.open("x", encoding="utf-8-sig") as f:
        f.write(summary + "\n")

class Instance:
    """Hold only a session-local lease. Never kill another program or change Windows settings."""
    def __init__(self, name=r"Local\DeadlockMultiviewer-Tournament-OneOperator"):
        self.name = name
        self.handle = None
    def __enter__(self):
        if sys.platform != "win32":
            return True
        k = ctypes.WinDLL("kernel32", use_last_error=True)
        create = k.CreateMutexW
        create.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_wchar_p]
        create.restype = ctypes.c_void_p
        ctypes.set_last_error(0)
        self.handle = create(None, False, self.name)
        if not self.handle:
            raise ctypes.WinError(ctypes.get_last_error())
        return ctypes.get_last_error() != 183
    def __exit__(self, *exc):
        if self.handle:
            close = ctypes.WinDLL("kernel32", use_last_error=True).CloseHandle
            close.argtypes = [ctypes.c_void_p]
            close.restype = ctypes.c_int
            close(self.handle)
            self.handle = None

def package_main(root, argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-check", type=Path, metavar="NEW_REPORT_JSON")
    parser.add_argument("--session-report", nargs=2, type=Path, metavar=("LOG_JSONL", "NEW_TXT"))
    args = parser.parse_args(argv)
    if args.session_report is not None:
        if args.self_check is not None:
            parser.error("Choose either --self-check or --session-report")
        write_session_report(*args.session_report)
        return 0
    result = verify(root, full=args.self_check is not None)
    if args.self_check is not None:
        # Never overwrite the operator's previous artifact, even on failure.
        with args.self_check.open("x", encoding="utf-8") as f:
            json.dump(result, f, ensure_ascii=False, indent=2)
        return 0 if result["ok"] else 2
    if not result["ok"]:
        from tkinter import messagebox
        messagebox.showerror("Deadlock Multiviewer", "Неполная папка программы. Не копируй EXE отдельно.\n"
                             + "\n".join(result["errors"][:8]))
        return 2
    from live_scenes import launch
    from observer_first_run import launch_with_recovery
    with Instance() as first:
        if not first:
            from tkinter import messagebox
            messagebox.showinfo("Deadlock Multiviewer", "Multiviewer уже запущен. Вернись в его окно или закрой его перед запуском другой версии.")
            return 0
        return launch_with_recovery(launch, native_popen, root / "runtime",
                                    root / "Live Sessions", write_session_report)

if __name__ == "__main__":
    sys.exit(package_main(Path(sys.executable).resolve().parent, sys.argv[1:]))

