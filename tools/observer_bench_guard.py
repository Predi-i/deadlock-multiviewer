#!/usr/bin/env python3
"""Run ONE sealed replay probe on an unused Windows machine, never a game or an encoder.

No arbitrary child command, no client, preview/window capture, audio, input, or network options.
The mandatory --assets directory must be a separate benchmark copy, not installed assets.
Output is a new directory; an interrupted run is kept with its fail reason.
"""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import sys
import time


def conflict(images, own=0):
    names = {"deadlock.exe", "cs2.exe", "ams2.exe", "ams2avx.exe", "obs32.exe", "obs64.exe",
             "ffmpeg.exe", "gamebarftserver.exe", "overwolfencoder.exe", "cargo.exe", "rustc.exe",
             "link.exe", "lld-link.exe", "cl.exe", "obs.exe", "streamlabs desktop.exe"}
    for pid, name, path in images:
        if pid == own:
            continue
        name, path = name.casefold(), path.casefold()
        if name in names or (name.startswith(("observer ", "deadlock multiviewer", "deadlock_multiviewer", "deadlock-multiviewer", "automobilista"))
            and name.endswith(".exe")):
            return "busy: game, recorder, build or another viewer"
        if any(s in path for s in ("\\steamapps\\common\\", "\\epic games\\", "\\gog galaxy\\games\\")):
            return "busy: another application under a game library"
    return None


def check_metrics(available, gpu, own, preflight):
    if available < (8 if preflight else 5):
        raise RuntimeError("low available system memory")
    if not gpu.get("engine"):
        raise RuntimeError("WDDM activity unavailable; will not assume idle")
    if max((v for pid, v in gpu["engine"].items() if pid != own), default=0) > (42 if preflight else 65):
        raise RuntimeError("other renderer busy")


# All full-match inputs are pinned byte-for-byte before use. The 2026-12-21 short
# fixture serves rendering ONLY, not tuning the suggestion policy. Positive sealed
# ticks are qualified against an independent parser (the raw packet envelope also
# has tick zero, which is not a presented scene). Never infer length from game time.
CANONICAL = "144508467.dem"
FIXTURES = {
    CANONICAL: ("66c0f39a59aab7af98068f0521b5dacaa333f3950340009ce7b4c46cd9f84357",380034250,1,146155),
    "155670384.verified.dem": ("251ace735c22d4fec40aafb750c0b960397aa08fbe9361ad4af9e9daae672d88",194447951,1,73658),
}

def full_coverage(proof, thirds, fixture):
    _,_,first,last=fixture
    return (proof.get("complete") and proof.get("decoderEof") and
        proof.get("firstInputTick")==first and proof.get("lastInputTick")==last and
        proof.get("finalTickShown")==last and proof.get("latchedSnapshots")==proof.get("inputSnapshots")==last-first+1
        and proof.get("sourceGaps")==0 and proof.get("wallPace",{}).get("tracksRealTime") is True
        and len(proof.get("firstToLastAfterStart",[])) >= (last-first)//(64*60)
        and len(thirds)==3 and all(b["frames"]>300 and b.get("mapReadyFrames",0)>0 and b.get("all12RigsReadyFrames",0)>0
            and b.get("rosterValidFrames",0)>0 and len(b.get("encodedPerSlot",[]))==12
            and min(b["encodedPerSlot"])>0 for b in thirds))

def verify_inputs(viewer, replay, assets, approved_hash, kind):
    if not viewer.is_file() or viewer.suffix.casefold() != ".exe" or not approved_hash:
        raise ValueError("expected an identified viewer build")
    observed = digest(viewer)
    if observed.casefold() != approved_hash.casefold():
        raise ValueError("viewer SHA-256 mismatch; not starting it")
    if not replay.is_file() or replay.name not in FIXTURES or (kind!="full-match" and replay.name!=CANONICAL):
        raise ValueError("expected the critical input replay")
    if not assets.is_dir() or not (assets/"cache/dl_midtown/fingerprint.json").is_file():
        raise ValueError("staged assets/cache missing")
    if any(s in str(assets).casefold() for s in ("steamapps","deadlock multiviewer test","deadlock multiviewer tournament")):
        raise ValueError("use a private benchmark copy, never installed assets")
    return observed


def check_cache_stamp(assets, root):
    """Only stat three named files; never open/scan a game archive."""
    cache = assets/"cache/dl_midtown"
    fp = json.loads((cache/"fingerprint.json").read_text(encoding="utf-8-sig"))
    def stamp(p):
        st = p.stat()
        return [st.st_size, st.st_mtime_ns]
    expected = {"map": [fp["map_vpk_len"], fp["map_vpk_mtime_ns"]],
                "pak": [fp["pak_vpk_len"], fp["pak_vpk_mtime_ns"]],
                "core": fp["core_vpk_stamp"]}
    core = root/"game/core/pak01_dir.vpk"
    actual = {"map": stamp(root/"game/citadel/maps/dl_midtown.vpk"),
              "pak": stamp(root/"game/citadel/pak01_dir.vpk"),
              "core": stamp(core) if core.is_file() else None}
    if fp.get("version") != 14 or not fp.get("albedo_page_count") or expected != actual:
        raise RuntimeError("staged map fingerprint does not match installed resource metadata: refusing before launch")
    needed = ["vis.bin","clusters.bin","lightmap.bin","collision.bin","ziplines.json",
              *(f"albedo-{i}.bin" for i in range(fp["albedo_page_count"]))]
    if any(not (cache/n).is_file() or not (cache/n).stat().st_size for n in needed):
        raise RuntimeError("staged map payload missing: refusing before launch")


def digest(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as f:
        for b in iter(lambda: f.read(1024*1024), b""):
            h.update(b)
    return h.hexdigest()


def sealed_stage(assets, replay):
    """Match the actual resource stamp to its separately sealed distribution receipt."""
    root = assets.parent
    fresh = (root/"assets-manifest.fresh.ndjson", root/"receipt.fresh.json")
    original = (root/"assets-manifest.ndjson", root/"receipt.json")
    manifest, receipt = fresh if any(p.exists() for p in fresh) else original
    if not manifest.is_file() or not receipt.is_file():
        raise RuntimeError("private staged-assets seal incomplete")
    observed = json.loads(receipt.read_text(encoding="utf-8-sig"))
    if observed.get("manifest_sha256") != digest(manifest) or not observed.get("full_hash_readback"):
        raise RuntimeError("staged assets receipt does not match manifest")
    fixture=FIXTURES.get(replay.name)
    source_hash, source_bytes = (fixture[:2] if fixture is not None
                                  else (observed.get("replay_sha256"),observed.get("replay_bytes")))
    if replay.name==CANONICAL and (observed.get("replay_sha256"),observed.get("replay_bytes"))!=(source_hash,source_bytes):
        raise RuntimeError("staged receipt does not identify the canonical control")
    if source_bytes != replay.stat().st_size or source_hash != digest(replay):
        raise RuntimeError("replay no longer matches the staged fixture")
    stamp_key = "cache/dl_midtown/fingerprint.json"
    stamp = assets/stamp_key
    with manifest.open(encoding="utf-8-sig") as src:
        entries = [r for l in src if (r := json.loads(l))[0] == stamp_key]
    if len(entries) != 1 or entries[0][1:] != [digest(stamp), stamp.stat().st_size]:
        raise RuntimeError("staged cache fingerprint does not match sealed manifest")
    return {"replay_sha256":source_hash,"fixture":replay.name, **{k:observed[k] for k in ("manifest_sha256","assets_count","bytes")}}


def child_env():
    # Do not inherit operators' diagnostic/live/debug switches.
    env = {k:v for k,v in os.environ.items() if not k.upper().startswith(("DM_", "WGPU_", "RUST_LOG", "DEADLOCK_"))}
    env.update(DM_PROFILE="1", DM_NO_FOCUS="1")
    return env


def runset(viewer, replay, assets, dst, kind, cap=30, cadence="full"):
    if cap not in (30,60) or cadence not in ("full","balanced","low"):
        raise ValueError("unapproved benchmark profile")
    if kind == "full-match":
        if replay.name not in FIXTURES:
            raise ValueError("unapproved full-render fixture")
        # --seconds is
        # deliberately absent: only a parser EOF and the displayed final tick
        # can pass a full-match benchmark. The enclosing process has a wall cap.
        return [str(viewer),"--assets",str(assets),"--replay-file",str(replay),
                "--profile-full-replay","--cadence",cadence,"--fps-cap",str(cap),
                "--benchmark",str(dst/"benchmark.json")],child_env(),FIXTURES[replay.name][3]/64+180
    interval, pov, seconds = {
        "warmup": ("19873:23073", 4, 52),
        "dense": ("98673:103792", 10, 78),
        "soak": ("98673:103792", 10, 180),
        "focus": ("13313:14336", 10, 13),
    }[kind]
    opts = ["--assets", str(assets), "--replay-file", str(replay), "--cadence", cadence,
            "--fps-cap", str(cap), "--benchmark", str(dst/"benchmark.json"), "--seconds", str(seconds)]
    env = child_env()
    if kind == "focus":
        env["DM_DEMO_WINDOW"] = interval
        opts += ["--focus", str(pov)]
    else:
        opts += ["--dlns-window", interval, "--dlns-mode", "scenes", "--dlns-pov", str(pov),
                 "--dlns-log", str(dst/"steps.ndjson")]
    return [str(viewer), *opts], env, seconds


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--kind", choices=("warmup", "dense", "soak", "focus", "full-match"), default="warmup")
    parser.add_argument("--fps-cap", type=int, choices=(30,60), default=30)
    parser.add_argument("--cadence", choices=("full","balanced","low"), default="full")
    parser.add_argument("--viewer", type=Path)
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--replay", type=Path)
    parser.add_argument("--installed-root", type=Path, help="known installed root for file metadata preflight; never launches the game")
    parser.add_argument("--sha256")
    parser.add_argument("--no-profile", action="store_true", help="control run without per-frame console profiling")
    parser.add_argument("--safety-selftest", action="store_true", help="Only an isolated sleeping Python, no renderer")
    args = parser.parse_args()
    if os.name!="nt":
        parser.error("Windows only")
    from observer_guard_gpu import GPU
    import observer_guard_win as w
    dst = args.out.resolve()
    dst.mkdir(parents=False, exist_ok=False)
    result = {"status": "BLOCKED", "kind": args.kind, "safety_selftest": args.safety_selftest}
    gpu = GPU()
    logpos, logtail = 0, b""
    try:
        if args.safety_selftest:
            # Read back the child thread's desktop name. Never switch to it.
            code = ("import ctypes as c,time;u=c.windll.user32;k=c.windll.kernel32;"
                    "u.GetThreadDesktop.argtypes=[c.c_ulong];u.GetThreadDesktop.restype=c.c_void_p;"
                    "h=u.GetThreadDesktop(k.GetCurrentThreadId());b=c.create_unicode_buffer(256);n=c.c_ulong();"
                    "q=u.GetUserObjectInformationW(c.c_void_p(h),2,b,c.sizeof(b),c.byref(n));"
                    "print(b.value if q else 'unknown',flush=True);time.sleep(20)")
            started = time.monotonic()
            with w.isolated([sys.executable,"-B","-c",code], dst, dst/"selftest.log", child_env(), 1) as (proc,name):
                while time.monotonic()-started < 4 and not (dst/"selftest.log").read_bytes().strip():
                    time.sleep(.05)
                actual = (dst/"selftest.log").read_text().strip()
                if actual != name or w.exit_status(proc) is not None:
                    raise RuntimeError("child did not attest its non-default desktop")
                pid = proc.pid
                # File is closed after child termination, so no desktop GUI involved.
                if not w.sample(proc)["working_mib"]:
                    raise RuntimeError("process sampling failed")
            hp = w.openproc(0x100000, False, pid)
            if hp:
                try:
                    if w.wait(hp,0) != 0:
                        raise RuntimeError("job child survived scope exit")
                finally:
                    w.close(hp)
            result.update(status="SELFTEST_ONLY", non_default_desktop=True, teardown_verified=True)
            return 0
        if not (args.viewer and args.replay and args.assets and args.installed_root):
            raise ValueError("viewer, hash, private assets, installed root and replay all required")
        viewer, replay, assets = (p.resolve(strict=True) for p in (args.viewer,args.replay,args.assets))
        game = args.installed_root.resolve(strict=True)
        check_cache_stamp(assets, game)
        exe_hash = verify_inputs(viewer, replay, assets, args.sha256,args.kind)
        cache = assets/"cache/dl_midtown"
        stamps = {p.name:(p.stat().st_size,p.stat().st_mtime_ns) for p in cache.iterdir() if p.is_file()}
        if len(stamps)<7:
            raise ValueError("incomplete staged map cache")
        cpu = w.system_ticks()
        for _ in range(3):
            time.sleep(.8)
            busy = conflict(w.pid_images())
            if busy:
                raise RuntimeError(busy)
            check_metrics(w.available_gib(), gpu.poll(), 0, True)
            now = w.system_ticks()
            dt = now[1]-cpu[1]
            if dt<=0 or 1-(now[0]-cpu[0])/dt > .55:
                raise RuntimeError("CPU is busy or unknown")
            cpu = now
        argv, env, seconds = runset(viewer, replay, assets, dst, args.kind, args.fps_cap, args.cadence)
        env["DEADLOCK_DIR"] = str(game)  # pin the same verified read-only asset origin
        if args.no_profile:
            env.pop("DM_PROFILE", None)
        result.update(status="STARTING", exe_sha256=exe_hash, args=argv[1:], profile=not args.no_profile,
                      map_fingerprint_sha256=digest(cache/"fingerprint.json"), checked_installed_resource_stat=True,
                      max_job_gib=8, cap_fps=args.fps_cap, cadence=args.cadence.title())
        package = sealed_stage(assets, replay)
        span = argv[argv.index("--dlns-window")+1] if "--dlns-window" in argv else env.get("DM_DEMO_WINDOW","full-file")
        pov = argv[argv.index("--dlns-pov")+1] if "--dlns-pov" in argv else argv[argv.index("--focus")+1] if "--focus" in argv else None
        run = {"exe_hash":exe_hash,"span":span,"pov":int(pov) if pov else None,"seconds":seconds if args.kind!="full-match" else FIXTURES[replay.name][3]/64,
               "profile":not args.no_profile,"cap_fps":args.fps_cap,"cadence":args.cadence.title(), **package}
        (dst/"run.json").write_text(json.dumps(run,indent=2),encoding="utf-8")
        started = time.monotonic()
        with (dst/"samples.ndjson").open("x", encoding="utf-8") as metrics:
            with w.isolated(argv, viewer.parent, dst/"console.log", env) as (proc, _):
                while True:
                    code = w.exit_status(proc)
                    if code is not None:
                        if code:
                            raise RuntimeError(f"viewer exit {code:#x}")
                        break
                    busy = conflict(w.pid_images(), proc.pid)
                    if busy:
                        raise RuntimeError(busy)
                    elapsed = time.monotonic()-started
                    if elapsed > seconds+120:
                        raise RuntimeError("wall deadline")
                    gpu_sample = gpu.poll()
                    check_metrics(w.available_gib(),gpu_sample,proc.pid,False)
                    with (dst/"console.log").open("rb") as console:
                        console.seek(logpos)
                        tail = logtail + console.read()
                        logpos = console.tell()
                        logtail = tail[-64:]
                    if b"Building dl_midtown cache from" in tail:
                        raise RuntimeError("installed-resource stamp does not match; aborted cache rebuild")
                    if any(p.suffix==".tmp" for p in cache.iterdir()):
                        raise RuntimeError("staged map cache was being rebuilt; incomparable")
                    try:
                        row = {"elapsed":round(elapsed,4), **w.sample(proc)}
                    except OSError:
                        if w.exit_status(proc) == 0:
                            break
                        raise
                    for label, key, scale in (("engine","gpu_busiest_engine_pct",1),
                                              ("dedicated","gpu_dedicated_mib",1024**2),
                                              ("shared","gpu_shared_mib",1024**2)):
                        if proc.pid in gpu_sample.get(label,{}):
                            row[key] = round(gpu_sample[label][proc.pid]/scale,3)
                    metrics.write(json.dumps(row)+"\n")
                    metrics.flush()
                    time.sleep(.9)
        if stamps != {p.name:(p.stat().st_size,p.stat().st_mtime_ns) for p in cache.iterdir() if p.is_file()}:
            raise RuntimeError("staged map cache changed; incomparable")
        bench = json.loads((dst/"benchmark.json").read_text(encoding="utf-8-sig"))
        if not bench.get("passed") or not bench.get("samples"):
            raise RuntimeError("benchmark missing, empty or rejected by viewer")
        if args.kind == "full-match":
            proof=bench.get("fullMatch",{})
            if not full_coverage(proof,bench.get("steadyThirds",[]),FIXTURES[replay.name]):
                raise RuntimeError("full-match coverage does not match the independent sealed fixture")
        if args.kind == "warmup":
            from observer_warmup import audit
            from observer_perf import rows
            result["startup_cue"] = audit(rows(dst/"steps.ndjson"))
        result.update(status="COMPLETED", benchmark_passed=bench["passed"], wall_seconds=time.monotonic()-started)
        return 0
    except (OSError, ValueError, RuntimeError) as e:
        result.update(status="BLOCKED",reason=str(e))
        return 2
    finally:
        gpu.close()
        (dst/"guard.json").write_text(json.dumps(result,indent=2),encoding="utf-8")
        print(result["status"], result.get("reason",""))


if __name__ == "__main__":
    raise SystemExit(main())
