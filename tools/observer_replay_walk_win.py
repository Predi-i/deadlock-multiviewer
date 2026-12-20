"""Opt-in real UI traversal of ONE approved replay. See observer_entry_smoke for the outer guards.
No SendInput, screenshots, desktop switch or game/OBS control. Uses standard Windows components.
"""
from __future__ import annotations

from contextlib import contextmanager
import ctypes as C
from ctypes import wintypes as W
import hashlib
import os
from pathlib import Path
import re
import subprocess


@contextmanager
def walk(*, desktop, job, engine_pid, engine, demo, out):
    import observer_guard_win as w
    engine = Path(engine).resolve(strict=True)
    demo = Path(demo).resolve(strict=True)
    out = Path(out)
    if not re.fullmatch(r"DMV_Bench_[0-9a-f]{32}", desktop):
        raise ValueError("Not a private benchmark desktop")
    if engine.name.casefold() != "observer live.exe" or not engine.is_file():
        raise ValueError("Not the packaged replay engine")
    blind = Path(r"D:\GitHub2\temp\DMV-Tournament-2027\W2\A\first-visit\first-visit.dem")
    if (demo.name != "144508467.dem" and demo != blind) or demo.stat().st_size != 380034250:
        raise ValueError("Not the approved rehearsal recording")
    if demo == blind and demo.with_suffix(".dlns.json").exists():
        raise ValueError("Unexpected sidecar on the no-preset first-visit path")
    with demo.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != "66c0f39a59aab7af98068f0521b5dacaa333f3950340009ce7b4c46cd9f84357":
            raise ValueError("Unexpected rehearsal recording contents")
    if out.exists() or not out.parent.is_dir():
        raise ValueError("A new result file in the outer smoke directory is required")
    in_job = w.api(w.K, "IsProcessInJob", [W.HANDLE, W.HANDLE, C.POINTER(W.BOOL)])
    dup = w.api(w.K, "DuplicateHandle", [W.HANDLE, W.HANDLE, W.HANDLE, C.POINTER(W.HANDLE),
                                         W.DWORD, W.BOOL, W.DWORD])
    own = w.api(w.K, "GetCurrentProcess", [], W.HANDLE)()
    # Do not lend the kill/assign rights of the harness's owned Job.
    handle = W.HANDLE()
    hp=w.ok(w.openproc(0x1000,False,int(engine_pid)))
    try:
        member=W.BOOL()
        name=C.create_unicode_buffer(32768)
        count=W.DWORD(len(name))
        if (not in_job(hp,job,C.byref(member)) or not member.value
            or not w.imagepath(hp,0,name,C.byref(count))
            or Path(name.value).resolve()!=engine):
            raise ValueError("The exact packaged engine must belong to this Job")
        w.ok(dup(own,job,own,C.byref(handle),0x0004,True,0))  # JOB_OBJECT_QUERY
    finally:
        w.close(hp)
    try:
        ps=Path(os.environ["SystemRoot"])/"System32"/"WindowsPowerShell"/"v1.0"/"powershell.exe"
        si=subprocess.STARTUPINFO()
        si.lpAttributeList={"handle_list":[handle.value]}
        argv=[str(ps),"-NoLogo","-NoProfile","-NonInteractive","-File",
              str(Path(__file__).with_suffix(".ps1")), "-Desktop",desktop,"-EnginePid",str(engine_pid),
              "-QueryJob",str(handle.value),"-Engine",str(engine),"-Demo",str(demo),"-Out",str(out.resolve())]
        child=subprocess.Popen(argv,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,
                               startupinfo=si,close_fds=True,creationflags=subprocess.CREATE_NO_WINDOW)
    finally:
        w.close(handle)
    try:
        yield child
    finally:
        if child.poll() is None:
            child.kill()  # only this exact helper; destroying the engine belongs to the outer smoke
        child.wait(timeout=10)
