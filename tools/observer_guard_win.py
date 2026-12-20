"""Windows-only primitives for a non-interactive benchmark. No desktop switch/input capture."""
from __future__ import annotations

import ctypes as C
from ctypes import wintypes as W
from contextlib import contextmanager
import msvcrt
import os
from pathlib import Path
import subprocess
import uuid

K = C.WinDLL("kernel32", use_last_error=True)
U = C.WinDLL("user32", use_last_error=True)
P = C.WinDLL("psapi", use_last_error=True)
PTR = C.c_void_p
SIZE = C.c_size_t
U64 = C.c_uint64
BYTEREF = C.POINTER(W.BYTE)
DWORDREF = C.POINTER(W.DWORD)
INVALID = C.c_void_p(-1).value


def api(dll, name, args, rest=W.BOOL):
    f = getattr(dll, name)
    f.argtypes, f.restype = args, rest
    return f


def ok(value):
    if not value:
        raise C.WinError(C.get_last_error())
    return value


class Startup(C.Structure):
    _fields_ = [("cb", W.DWORD), ("reserved", W.LPWSTR), ("desktop", W.LPWSTR),
                ("title", W.LPWSTR), *[(k, W.DWORD) for k in
                ("x", "y", "w", "h", "xchars", "ychars", "fill", "flags")],
                ("show", W.WORD), ("reserved_len", W.WORD), ("reserved_bytes", BYTEREF),
                ("stdin", W.HANDLE), ("stdout", W.HANDLE), ("stderr", W.HANDLE)]


class Child(C.Structure):
    _fields_ = [("process", W.HANDLE), ("thread", W.HANDLE), ("pid", W.DWORD), ("tid", W.DWORD)]


class BasicLimits(C.Structure):
    _fields_ = [("per_process_time", C.c_int64), ("per_job_time", C.c_int64),
                ("flags", W.DWORD), ("min_ws", SIZE), ("max_ws", SIZE),
                ("active_limit", W.DWORD), ("affinity", SIZE), ("priority", W.DWORD),
                ("scheduling", W.DWORD)]


class Limits(C.Structure):
    _fields_ = [("basic", BasicLimits), ("io_counters", U64 * 6),
                ("process_memory", SIZE), ("job_memory", SIZE),
                ("peak_process", SIZE), ("peak_job", SIZE)]


class Mem(C.Structure):
    _fields_ = [("length", W.DWORD), ("load", W.DWORD),
                *[(s, U64) for s in ("total", "available", "page", "free_page", "virt", "free_virt", "extended")]]


class Pmem(C.Structure):
    _fields_ = [("cb", W.DWORD), ("faults", W.DWORD),
                *[(s, SIZE) for s in ("peak_ws", "ws", "peak_pool", "pool", "peak_np", "np", "page", "peak_page", "private")]]


class Pe(C.Structure):
    _fields_ = [("size", W.DWORD), ("usage", W.DWORD), ("pid", W.DWORD),
                ("heapid", SIZE), ("module", W.DWORD), ("threads", W.DWORD), ("parent", W.DWORD),
                ("prio", W.LONG), ("flags", W.DWORD), ("image", W.WCHAR * 260)]


close = api(K, "CloseHandle", [W.HANDLE])
mkdesk = api(U, "CreateDesktopW", [W.LPCWSTR, W.LPCWSTR, PTR, W.DWORD, W.DWORD, PTR], W.HANDLE)
closedesk = api(U, "CloseDesktop", [W.HANDLE])
mkjob = api(K, "CreateJobObjectW", [PTR, W.LPCWSTR], W.HANDLE)
jobinfo = api(K, "SetInformationJobObject", [W.HANDLE, W.DWORD, PTR, W.DWORD])
spawn = api(K, "CreateProcessW", [W.LPCWSTR, W.LPWSTR, PTR, PTR, W.BOOL, W.DWORD, PTR, W.LPCWSTR,
                                 C.POINTER(Startup), C.POINTER(Child)])
assign = api(K, "AssignProcessToJobObject", [W.HANDLE, W.HANDLE])
resume = api(K, "ResumeThread", [W.HANDLE], W.DWORD)
terminate = api(K, "TerminateProcess", [W.HANDLE, W.UINT])
wait = api(K, "WaitForSingleObject", [W.HANDLE, W.DWORD], W.DWORD)
exitcode = api(K, "GetExitCodeProcess", [W.HANDLE, DWORDREF])
times = api(K, "GetProcessTimes", [W.HANDLE, PTR, PTR, PTR, PTR])
pmem = api(P, "GetProcessMemoryInfo", [W.HANDLE, PTR, W.DWORD])
num_handles = api(K, "GetProcessHandleCount", [W.HANDLE, DWORDREF])
systemmem = api(K, "GlobalMemoryStatusEx", [PTR])
systimes = api(K, "GetSystemTimes", [PTR, PTR, PTR])
snapshot = api(K, "CreateToolhelp32Snapshot", [W.DWORD, W.DWORD], W.HANDLE)
first = api(K, "Process32FirstW", [W.HANDLE, C.POINTER(Pe)])
nextproc = api(K, "Process32NextW", [W.HANDLE, C.POINTER(Pe)])
openproc = api(K, "OpenProcess", [W.DWORD, W.BOOL, W.DWORD], W.HANDLE)
imagepath = api(K, "QueryFullProcessImageNameW", [W.HANDLE, W.DWORD, W.LPWSTR, DWORDREF])


def available_gib():
    m = Mem(length=C.sizeof(Mem))
    ok(systemmem(C.byref(m)))
    return m.available / (1024**3)


def system_ticks():
    idle, kern, user = U64(), U64(), U64()
    ok(systimes(C.byref(idle), C.byref(kern), C.byref(user)))
    return idle.value, kern.value + user.value


def pid_images():
    """Only for an in-memory safety decision. Do not write a process inventory."""
    snap = snapshot(2, 0)
    if snap == INVALID:
        raise C.WinError(C.get_last_error())
    result = []
    try:
        item = Pe(size=C.sizeof(Pe))
        ok(first(snap, C.byref(item)))
        while True:
            name, fn = item.image.casefold(), ""
            hp = openproc(0x1000, False, item.pid)
            if hp:
                try:
                    path = C.create_unicode_buffer(2048)
                    n = W.DWORD(len(path))
                    if imagepath(hp, 0, path, C.byref(n)):
                        fn = path.value.casefold()
                finally:
                    close(hp)
            result.append((item.pid, name, fn))
            if not nextproc(snap, C.byref(item)):
                if C.get_last_error() != 18:  # ERROR_NO_MORE_FILES
                    raise C.WinError(C.get_last_error())
                break
    finally:
        close(snap)
    return result


@contextmanager
def isolated(argv, cwd, out, env, max_gib=8):
    # No inherited job handle, no switching/foreground API, no command shell.
    # Start suspended: a child which cannot be assigned never executes user code.
    name = "DMV_Bench_" + uuid.uuid4().hex
    desk = ok(mkdesk(name, None, None, 0, 0x000F01FF, None))
    job = None
    child = Child()
    bound = False
    try:
        job = ok(mkjob(None, None))
        limits = Limits()
        limits.basic.flags = 0x2000 | 0x200  # KILL_ON_JOB_CLOSE | JOB_MEMORY
        limits.job_memory = max_gib * 1024**3
        ok(jobinfo(job, 9, C.byref(limits), C.sizeof(limits)))
        with open(os.devnull, "rb") as null, out.open("xb") as log:
            hin, hout = (msvcrt.get_osfhandle(f.fileno()) for f in (null, log))
            for handle in (hin, hout):
                os.set_handle_inheritable(handle, True)
            si = Startup(cb=C.sizeof(Startup), desktop=name, flags=0x100,
                         stdin=hin, stdout=hout, stderr=hout)
            command = C.create_unicode_buffer(subprocess.list2cmdline([str(x) for x in argv]))
            block = C.create_unicode_buffer("\0".join(f"{k}={env[k]}" for k in sorted(env, key=str.casefold))+"\0")
            flags = 0x00000004 | 0x00000400 | 0x08000000 | 0x00004000
            # CREATE_SUSPENDED | UNICODE_ENVIRONMENT | NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
            try:
                ok(spawn(str(argv[0]), command, None, None, True, flags,
                         block, str(cwd), C.byref(si), C.byref(child)))
            finally:
                for handle in (hin, hout):
                    os.set_handle_inheritable(handle, False)
            if not assign(job, child.process):
                e = C.get_last_error()
                terminate(child.process, 1)
                raise C.WinError(e)
            bound = True
            if resume(child.thread) == 0xFFFFFFFF:
                raise C.WinError(C.get_last_error())
            close(child.thread)
            child.thread = None
            # Python-only attribute, not a PROCESS_INFORMATION member. Borrowed
            # until scope exit; callers must not close it or use it afterwards.
            child.owner_job = job
            try:
                yield child, name
            finally:
                child.owner_job = None
    finally:
        if child.process and not bound:
            terminate(child.process, 1)  # including any early failure before assignment
        if job:
            close(job)  # all our descendants; never touch an unrelated process
        if child.process:
            wait(child.process, 5000)
            close(child.process)
        if child.thread:
            close(child.thread)
        closedesk(desk)


def sample(child):
    m = Pmem(cb=C.sizeof(Pmem))
    kernel, user, made, done, handles = U64(), U64(), U64(), U64(), W.DWORD()
    ok(pmem(child.process, C.byref(m), C.sizeof(m)))
    ok(times(child.process, C.byref(made), C.byref(done), C.byref(kernel), C.byref(user)))
    ok(num_handles(child.process, C.byref(handles)))
    unit = 1024**2
    return {"working_mib": m.ws/unit, "private_mib": m.private/unit,
            "peak_working_mib": m.peak_ws/unit, "peak_commit_mib": m.peak_page/unit,
            "cpu_secs": (kernel.value + user.value)/10**7, "handles": handles.value}


def exit_status(child):
    result = wait(child.process, 0)
    if result == 258:
        return None
    if result != 0:
        raise C.WinError(C.get_last_error())
    code = W.DWORD()
    ok(exitcode(child.process, C.byref(code)))
    return code.value
