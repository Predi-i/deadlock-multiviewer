"""Read-only WDDM performance counters. Missing values stay missing, never become 0."""
import ctypes as C
from ctypes import wintypes as W

D = C.WinDLL("pdh")


class Value(C.Structure):
    _fields_ = [("status", W.DWORD), ("value", C.c_double)]


class Item(C.Structure):
    _fields_ = [("name", W.LPWSTR), ("value", Value)]


def api(name, args):
    fn = getattr(D, name)
    fn.restype = W.DWORD
    fn.argtypes = args
    return fn


H = W.HANDLE
openq = api("PdhOpenQueryW", [W.LPCWSTR, C.c_size_t, C.POINTER(H)])
add = api("PdhAddEnglishCounterW", [H, W.LPCWSTR, C.c_size_t, C.POINTER(H)])
collect = api("PdhCollectQueryData", [H])
arr = api("PdhGetFormattedCounterArrayW", [H, W.DWORD, C.POINTER(W.DWORD),
                                            C.POINTER(W.DWORD), C.c_void_p])
close = api("PdhCloseQuery", [H])


class GPU:
    def __init__(self):
        self.q = H()
        self.counters = {}
        if openq(None, 0, C.byref(self.q)) == 0:
            for label, path in (("engine", r"\GPU Engine(*)\Utilization Percentage"),
                                ("dedicated", r"\GPU Process Memory(*)\Dedicated Usage"),
                                ("shared", r"\GPU Process Memory(*)\Shared Usage")):
                c = H()
                if add(self.q, path, 0, C.byref(c)) == 0:
                    self.counters[label] = c
            collect(self.q)

    def poll(self):
        if not self.q or collect(self.q):
            return {}
        result = {}
        for label, c in self.counters.items():
            n, size = W.DWORD(), W.DWORD()
            rc = arr(c, 0x200, C.byref(size), C.byref(n), None)
            if rc != 0x800007D2 or not (0 < size.value < 8*1024*1024):
                continue
            buf = C.create_string_buffer(size.value)
            if arr(c, 0x200, C.byref(size), C.byref(n), buf):
                continue
            if n.value > len(buf)//C.sizeof(Item):
                continue
            a = C.cast(buf, C.POINTER(Item))
            bypid = {}
            for i in range(n.value):
                if a[i].value.status not in (0, 1) or not a[i].name:
                    continue
                parts = a[i].name.casefold().split("_", 2)
                if len(parts) != 3 or parts[0] != "pid" or not parts[1].isdigit():
                    continue
                pid = int(parts[1])
                v = float(a[i].value.value)
                if v < 0:
                    continue
                bypid[pid] = max(bypid.get(pid, 0), v) if label=="engine" else bypid.get(pid, 0)+v
            if bypid:
                result[label] = bypid
        return result

    def close(self):
        if self.q:
            close(self.q)
            self.q = None
