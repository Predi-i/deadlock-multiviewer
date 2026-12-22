"""Offline cohort only. No game, OBS, external connection, launcher, package changes or writes to inputs."""
import argparse, hashlib, json, os, re, subprocess, time
from pathlib import Path
from observer_acceptance import rehearsal, session

TEST="ingest::live::live_rehearsal::cohort_dem_full_live_rehearsal"
def sha(p):
    with p.open("rb") as f:return hashlib.file_digest(f,"sha256").hexdigest()

def validate(receipt,audit,mid):
    def require(ok,message):
        if not ok:raise ValueError(message)
    require(receipt["id"]==mid,"wrong match fixture")
    require(receipt["decoded"]>0 and receipt["first"]>=0 and receipt["last"]>receipt["first"],"no complete source span")
    require(receipt["delivered"]+receipt["withheld"]==receipt["decoded"],"unaccounted input frames")
    require(receipt["gameCommands"]==0 and receipt["eofSuppressed"] is True,"unexpected game command or stale EOF")
    require(receipt["oldReceiversRevoked"]==3 and len(receipt["faultSamples"])==7 and min(receipt["faultSamples"])>0,"fault coverage incomplete")
    totals=audit["totals"]
    for field in ("carry_visible_cue_during_must_clear","leaked_cue","unconfirmed_or_bad_pov","advice_without_checked_window",
                  "advice_before_epoch_confirmation","lead_mismatch","cursor_after_head","raw_while_source_stale",
                  "script_action_without_offer","unknown_source_epoch_input"):
        require(totals.get(field,0)==0,f"{field}: {totals.get(field)}")
    require(totals["joined"]>0 and totals["must_clear"]>0,"empty trace or fault coverage")
    require(not any(audit["last_unpaired_states"].get(k,0) for k in ("switch","prepare","possible")),"unexplained terminal advice")
    # Quiet passages are valid. A zero here is explicitly reported as NOT EXERCISED, never passed.
    return {"actual_offer_interruption":receipt["activeOfferInterrupted"],"stable_ignored_offer":receipt["ignoredStableOneSecond"]}

def write(path,data):
    with path.open("x",encoding="utf-8") as f:json.dump(data,f,indent=2)

def run(args):
    from observer_bench_guard import conflict
    import observer_guard_win as win
    items=json.loads(args.manifest.read_text(encoding="utf-8-sig"))
    chosen={}
    for item in items:
        path=Path(item["FullName"]).resolve(strict=True)
        m=re.fullmatch(r"([0-9]+)(?:\.verified)?\.dem",path.name,re.ASCII|re.IGNORECASE)
        if not m or path.name!=item["Name"] or path.stat().st_size!=item["Length"]:raise ValueError("fixture identity mismatch")
        mid=int(m[1])
        if mid in chosen:raise ValueError("duplicate match")
        chosen[mid]=path
    if len(set(args.ids))!=len(args.ids) or any(mid not in chosen for mid in args.ids):raise ValueError("match not in inventory")
    exe=args.test_exe.resolve(strict=True)
    if sha(exe)!=args.sha.lower():raise ValueError("unexpected test binary")
    if not args.collision.is_file():raise ValueError("missing private collision fixture")
    prior=subprocess.run([str(exe),"--list"],capture_output=True,check=True)
    if (TEST+": test").encode() not in prior.stdout:raise ValueError("binary lacks exact cohort test")
    args.out.mkdir(exist_ok=False)
    for mid in args.ids:
        if conflict(win.pid_images()):raise RuntimeError("another game, build, renderer or recording is active; batch not started/resumed")
        p=chosen[mid];dest=args.out/str(mid);dest.mkdir(exist_ok=False)
        ident=sha(p); start=time.monotonic()
        env=dict(os.environ,DM_LIVE_REHEARSAL_LEAD=args.lead,DM_LIVE_REHEARSAL_DEM=str(p),DM_LIVE_REHEARSAL_LOG=str(dest/"journal.jsonl"),DM_LIVE_REHEARSAL_INPUTS=str(dest/"inputs.jsonl"),DM_MIX_COLLISION=str(args.collision.resolve()))
        result={"match":mid,"dem_sha256":ident,"test_sha256":args.sha.lower(),"scope":"real recording and native ingest, synthetic transport and HUD; no real client or OBS","ok":False}
        try:
            with (dest/"runner.log").open("xb") as log:
                with subprocess.Popen([str(exe),TEST,"--exact","--ignored","--test-threads=1","--nocapture"],cwd=dest,env=env,stdout=log,stderr=subprocess.STDOUT,
                        creationflags=subprocess.CREATE_NO_WINDOW|subprocess.BELOW_NORMAL_PRIORITY_CLASS) as proc:
                    try:
                        while proc.poll() is None:
                            if conflict(win.pid_images(),proc.pid):raise RuntimeError("interrupted: another game, build or renderer started")
                            if time.monotonic()-start>args.timeout:raise RuntimeError("per-match timeout")
                            time.sleep(2)
                    finally:
                        if proc.poll() is None:proc.terminate()
                    if proc.returncode!=0:raise RuntimeError(f"strict native assertions failed ({proc.returncode})")
            records=[json.loads(line.split("QA-RECEIPT:",1)[1]) for line in (dest/"runner.log").read_text(encoding="utf-8",errors="replace").splitlines() if "QA-RECEIPT:" in line]
            if len(records)!=1:raise RuntimeError("missing/duplicate native receipt")
            with (dest/"journal.jsonl").open("rb") as r,(dest/"inputs.jsonl").open("rb") as i: audit=rehearsal(r,i)
            with (dest/"journal.jsonl").open("rb") as r: report=session(r)
            if records[0].get("syntheticLeadProfile")!=args.lead:raise ValueError("unverified transport scenario")
            result["native"]=records[0];result["scenario"]=validate(records[0],audit,mid)
            result["paired"]=audit["totals"];result["session"]=report;result["ok"]=True
        except Exception as error:
            result["error"]=str(error)
        finally:
            result["wall_seconds"]=round(time.monotonic()-start,2);write(dest/"result.json",result)
        print(f'{mid}: {"pass" if result["ok"] else result["error"]}',flush=True)
        if not result["ok"]:return 2
    return 0
if __name__=="__main__":
    q=argparse.ArgumentParser(description=__doc__)
    for n in ("manifest","out","collision","test-exe"):q.add_argument("--"+n,type=Path,required=True)
    q.add_argument("--lead",choices=["standard","limited-variable"],default="standard");q.add_argument("--sha",required=True);q.add_argument("--timeout",type=int,default=2400);q.add_argument("ids",nargs="+",type=int)
    raise SystemExit(run(q.parse_args()))
