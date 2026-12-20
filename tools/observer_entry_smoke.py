"""Opt-in OFF AIR smoke of the exact packaged double-click route on a private Windows desktop.
Optional --demo selects a single pinned local file using ONLY this private Job's controls. No global input, screenshot, game, OBS or phone pairing. Closes ONLY the engine it launched.
"""
import argparse
from contextlib import ExitStack
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import time
from observer_portable import digest, ENGINE, verify

def bridge_entries():
    # Inspect the one expected spectator port locally. Do not connect or send any payload.
    import socket
    dll=C.WinDLL("iphlpapi",use_last_error=True)
    table=dll.GetExtendedTcpTable
    table.argtypes=[C.c_void_p,C.POINTER(W.DWORD),W.BOOL,W.ULONG,W.ULONG,W.ULONG]
    table.restype=W.DWORD
    size=W.DWORD()
    rc=table(None,C.byref(size),False,2,5,0) # AF_INET, TCP_TABLE_OWNER_PID_ALL
    if rc!=122 or not 4<=size.value<=16*1024*1024:
        raise RuntimeError("Cannot verify loopback port ownership")
    buf=C.create_string_buffer(size.value)
    for _ in range(3):
        rc=table(buf,C.byref(size),False,2,5,0)
        if rc!=122:break
        if not 4<=size.value<=16*1024*1024:raise RuntimeError("Unexpected TCP inventory length")
        buf=C.create_string_buffer(size.value)
    if rc:raise RuntimeError("Cannot verify loopback port ownership")
    count=W.DWORD.from_buffer(buf).value
    if count>(len(buf)-4)//24:raise RuntimeError("Incomplete TCP ownership inventory")
    rows=[]
    for i in range(count):
        fields=(W.DWORD*6).from_buffer(buf,4+i*24)
        if socket.ntohs(fields[2]&0xffff)==47821:
            rows.append((fields[0],socket.inet_ntoa(int(fields[1]).to_bytes(4,"little")),fields[5]))
    return rows

def local_replay_motion(rows):
    # Source::Demo and an empty start share a source enum; a loaded scene has actual timeline ticks.
    # This proves advances in the selected recording after UI action, NOT pixels or human sight.
    ticks=[r["tick"] for r in rows if type(r.get("tick")) is int and r["tick"]>0]
    return (len(ticks)>=3 and all(a<=b for a,b in zip(ticks,ticks[1:]))
            and ticks[-1]-ticks[0]>=32)

def packet(root, out, approved_launcher, approved_engine, demo=None):
    import observer_guard_win as w
    from observer_bench_guard import conflict, check_metrics
    from observer_guard_gpu import GPU
    if root != Path(r"D:\GitHub2\Deadlock Multiviewer Tournament Preview").resolve():
        raise RuntimeError("Only the new, separate tournament package is accepted")
    app, engine = root / "Deadlock Multiviewer.exe", root / ENGINE
    if (digest(app), digest(engine)) != (approved_launcher.lower(), approved_engine.lower()):
        raise RuntimeError("Unrecognised launcher or engine")
    if not verify(root)["ok"]:
        raise RuntimeError("Incomplete package")
    if demo is not None:
        demo=Path(demo).resolve()
        clean_demo=Path(r"D:\GitHub2\temp\DMV-Tournament-2027\W2\A\first-visit\first-visit.dem").resolve()
        if demo == clean_demo and set(demo.parent.iterdir()) != {demo}:
            raise RuntimeError("First-visit scenario must contain only the ordinary recording")
        if ((demo.name != "144508467.dem" and demo != clean_demo) or not demo.is_file() or demo.stat().st_size != 380034250 or
                digest(demo) != "66c0f39a59aab7af98068f0521b5dacaa333f3950340009ce7b4c46cd9f84357"):
            raise RuntimeError("Only the pinned ordinary local replay may be selected by this rehearsal")
    out.mkdir(exist_ok=False)
    osenv = {k:v for k,v in os.environ.items() if not k.upper().startswith(("DM_", "WGPU_", "RUST_LOG", "DEADLOCK_"))}
    sess = root / "Live Sessions"
    before = set(sess.glob("*.jsonl"))
    u,k=w.U,w.K
    mk=w.api(u,"OpenDesktopW",[W.LPCWSTR,W.DWORD,W.BOOL,W.DWORD],W.HANDLE)
    cb_type=C.WINFUNCTYPE(W.BOOL,W.HWND,W.LPARAM)
    windows=w.api(u,"EnumDesktopWindows",[W.HANDLE,cb_type,W.LPARAM])
    tid=w.api(u,"GetWindowThreadProcessId",[W.HWND,C.POINTER(W.DWORD)],W.DWORD)
    title=w.api(u,"GetWindowTextW",[W.HWND,W.LPWSTR,C.c_int],C.c_int)
    is_job=w.api(k,"IsProcessInJob",[W.HANDLE,W.HANDLE,C.POINTER(W.BOOL)])
    post=w.api(u,"PostMessageW",[W.HWND,W.UINT,W.WPARAM,W.LPARAM])
    result={"scope":"offline, ordinary launcher with no arguments; no game, OBS or match",
            "launcher":approved_launcher,"engine":approved_engine,"closed_own_engine":False}
    if demo is not None:
        result["scope"]="offline packaged ordinary launch and real private-desktop file picker, no game/OBS/live viewer"
        result["demo"]=demo.name
        result["requires_no_profile"]=demo==clean_demo
    gpu=GPU()
    try:
        # Warm the read-only performance counters before deciding the machine is idle.
        gpu.poll();time.sleep(1.05)
        if conflict(w.pid_images()): raise RuntimeError("Other game, recorder, viewer or build is running")
        if bridge_entries(): raise RuntimeError("Port 47821 in use; will not attach to an operator")
        check_metrics(w.available_gib(),gpu.poll(),0,True)
        with w.isolated([str(app)],root,out/"console.log",osenv) as (proc,name), ExitStack() as walkers:
            desk=w.ok(mk(name,0,False,0x0041))
            try:
                begin=time.monotonic();close_at=None; path=None; driver=None
                while time.monotonic()-begin<(210 if demo is not None else 85):
                    own={proc.pid}
                    candidates=[(pid,fn) for pid,_,fn in w.pid_images() if fn==str(engine).casefold()]
                    exact=[]
                    for pid,_ in candidates:
                        hp=w.openproc(0x1000,False,pid)
                        if hp:
                            try:
                                member=W.BOOL()
                                if is_job(hp,proc.owner_job,C.byref(member)) and member.value:
                                    own.add(pid);exact.append(pid)
                            finally:w.close(hp)
                    if conflict([r for r in w.pid_images() if r[0] not in own]):
                        raise RuntimeError("External process began during isolated smoke")
                    check_metrics(w.available_gib(),gpu.poll(),exact[0] if exact else 0,False)
                    fresh=set(sess.glob("*.jsonl"))-before
                    if len(fresh)>1:raise RuntimeError("Ambiguous new session")
                    if fresh:path=next(iter(fresh))
                    ports=bridge_entries()
                    if any(state!=2 or addr!="127.0.0.1" or owner not in own for state,addr,owner in ports):
                        raise RuntimeError("Unexpected use of the local spectator port")
                    if path and path.stat().st_size>0 and len(exact)==1 and ports==[(2,"127.0.0.1",exact[0])] and close_at is None:
                        data=path.read_bytes().splitlines()
                        rows=[json.loads(line) for line in data[:-1] if line]
                        if rows:
                            if any(r.get("state")!="offline" or r.get("match") is not None or r.get("target") is not None for r in rows):
                                raise RuntimeError("Unattached package unexpectedly acquired a match or offered a cut")
                            handles=[]
                            @cb_type
                            def pick(hwnd, _):
                                if tid(hwnd,C.byref(p:=W.DWORD())) and p.value==exact[0]:
                                    namebuf=C.create_unicode_buffer(256)
                                    if title(hwnd,namebuf,256) and namebuf.value=="Deadlock Multiviewer":
                                        handles.append(hwnd)
                                return True
                            w.ok(windows(desk,pick,0))
                            if len(handles)==1:
                                if demo is not None:
                                    if driver is None:
                                        from observer_replay_walk_win import walk
                                        driver=walkers.enter_context(walk(desktop=name,job=proc.owner_job,
                                            engine_pid=exact[0],engine=engine,demo=demo,out=out/"walk.json"))
                                    state=driver.poll()
                                    if state is None:
                                        time.sleep(.25);continue
                                    if state!=0:
                                        raise RuntimeError(f"Private replay control walk failed ({state}); see walk.json")
                                    receipt=json.loads((out/"walk.json").read_bytes())
                                    if receipt.get("ok") is not True:
                                        raise RuntimeError("No affirmative UI receipt")
                                    if not local_replay_motion(rows):
                                        time.sleep(.25);continue
                                    result["replay_advancing_after_verified_ui_actions"]=True
                                # Recheck ownership immediately before posting; only our engine may be the listener.
                                pid_now=W.DWORD()
                                if not tid(handles[0],C.byref(pid_now)) or pid_now.value != exact[0]:
                                    raise RuntimeError("Engine window owner changed")
                                hp=w.ok(w.openproc(0x1000,False,pid_now.value))
                                try:
                                    member=W.BOOL()
                                    if (not is_job(hp,proc.owner_job,C.byref(member)) or not member.value
                                        or bridge_entries()!=[(2,"127.0.0.1",pid_now.value)]):
                                        raise RuntimeError("Engine job or local listener changed")
                                    w.ok(post(handles[0],0x0010,0,0))
                                finally:w.close(hp)
                                result["closed_own_engine"]=True;result["loopback_only_no_client"]=True;close_at=time.monotonic()
                    code=w.exit_status(proc)
                    if code is not None:
                        if code!=0 or close_at is None:raise RuntimeError(f"Launcher exited unexpectedly: {code}")
                        result["launch_exit"]=code;break
                    time.sleep(.65)
                else:raise RuntimeError("Timed out; disposing only the private Job")
            finally:w.closedesk(desk)
        summary=path.with_suffix(".summary.txt")
        if not summary.is_file():raise RuntimeError("Missing automatic summary")
        # No writer remains: unlike the live tail read above, validate EVERY final record.
        rows=[json.loads(line) for line in path.read_bytes().splitlines()]
        if len(rows)<2 or any(not isinstance(r,dict) or r.get("state")!="offline"
                or "match" not in r or r["match"] is not None
                or "target" not in r or r["target"] is not None for r in rows):
            raise RuntimeError("Completed session was not entirely unattached OFF AIR")
        if demo is not None and (not result.get("replay_advancing_after_verified_ui_actions") or not local_replay_motion(rows)):
            raise RuntimeError("No verified replay trajectory in complete final journal")
        result["journal_rows"]=len(rows)
        result["all_final_rows_offline"]=True
        result["automatic_summary_sha256"]=digest(summary)
        result["journal_sha256"]=digest(path)
        # These are the two just-created files of this OFF AIR test; preserve them outside
        # the user's future session list, without moving or deleting any prior operator journal.
        for f in (path, summary):
            if f.resolve().parent!=sess.resolve() or (out/f.name).exists():raise RuntimeError("Unexpected report path")
            f.rename(out/f.name)
        result["ok"]=True
    except Exception as e:
        result.update(ok=False,error=str(e))
    finally:
        gpu.close()
        (out/"receipt.json").write_text(json.dumps(result,indent=2),encoding="utf-8")
    print(json.dumps(result))
    return 0 if result["ok"] else 2

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for k in ("package","out"):p.add_argument("--"+k,required=True,type=Path)
    p.add_argument("--launcher-sha256",required=True);p.add_argument("--engine-sha256",required=True)
    p.add_argument("--demo",type=Path,help="Walk the ordinary picker with the pinned 144508467 recording, on its own desktop")
    a=p.parse_args()
    raise SystemExit(packet(a.package.resolve(),a.out.resolve(),a.launcher_sha256,a.engine_sha256,a.demo))

