"""Independent offline acceptance. Read inputs only. No OBS, network or camera commands."""
import argparse
import bisect
import csv
import hashlib
import json
import math
from collections import Counter, defaultdict
from pathlib import Path

FRESH_MS = 600
STATES = {"check", "offline", "hold", "possible", "prepare", "switch"}
NO_EVIDENCE = ["OBS Program / audience view", "human acceptance or response time",
               "independently attested game match ID", "action missed while using OBS"]


def number(v):
    return type(v) in (float, int) and math.isfinite(v)


def slot(v):
    return type(v) is int and 1 <= v <= 12


def percentile(values, p):
    if not values:
        return None
    a = sorted(values)
    i = (len(a) - 1) * p
    return round(a[int(i)] * (1 - i % 1) + a[math.ceil(i)] * (i % 1), 3)


def distribution(a):
    return {"n": len(a), "p10": percentile(a, .10), "median": percentile(a, .50),
            "p90": percentile(a, .90)}


def session(lines):
    """Distinguish source heartbeats, display opportunities, and actual adjacent game POVs."""
    counts, reasons, clock = Counter(), Counter(), []
    raw_leads, wrong_seq, last_seq = [], 0, None
    warnings, offers = [], []
    last = pending = active = None
    for line in lines:
        if not line.strip():
            continue
        counts["rows"] += 1
        try:
            row = json.loads(line)
            if not isinstance(row, dict):
                raise ValueError()
            ms, state, mid, pov, target = (row[k] for k in ("ms", "state", "match", "pov", "target"))
            rem, verified = row["remaining"], row["verified"]
            seq = row.get("seq")
            if "elapsedMs" in row:
                ms = row["elapsedMs"]
            if seq is not None:
                if type(seq) is not int or seq < 1:
                    raise ValueError()
                if last_seq is not None and seq != last_seq + 1:
                    wrong_seq += 1
                    last = pending = active = None
                last_seq = seq
            lead = row.get("rawLeadSec")
            if number(lead):
                raw_leads.append(lead)
            if type(ms) is not int or ms < 0 or state not in STATES:
                raise ValueError()
        except (ValueError, KeyError, TypeError, UnicodeError):
            counts["malformed"] += 1
            last = pending = active = None
            continue
        good = type(mid) is int and mid > 0 and slot(pov) and number(verified) and verified > 0
        bad_active = state in {"possible","prepare","switch","hold"} and (not good or row.get("confirmed") is not True or
                      (state != "hold" and (not slot(target) or target == pov)) or
                      (state == "switch" and (not number(rem) or not 0 < rem <= 2)))
        if bad_active:
            if "confirmed" not in row:
                counts["unverifiable_legacy_rows"] += 1
            counts["invalid_active_rows"] += 1
            last = pending = active = None
            continue
        gap = ms-last["ms"] if last else None
        adjacent = last is not None and 0 <= gap < FRESH_MS
        if gap is not None and not adjacent:
            counts["time_reversal" if gap < 0 else "log_gap"] += 1
            if gap >= 0:
                counts["unobserved_ms_after_ttl"] += gap-FRESH_MS
        same_match = adjacent and good and state not in ('check','offline') and last["good"] and mid == last["match"]
        same = same_match and pov == last["pov"]
        if same_match:
            counts["valid_adjacent_pairs"] += 1
            counts["valid_adjacent_ms"] += gap
            counts["game_pov_changes"] += not same
        if not same and same_match and active and ms < active[1]:
            counts["game_pov_changed_to_last_offered" if active[0][2] == pov else "game_pov_changed_to_other"] += 1
        if not same:
            pending = active = None
        key = (mid, pov, target)
        if state in ("prepare", "possible"):
            if pending is None or pending[0] != key:
                pending = key, ms
                counts["warning_starts"] += 1
            active = None
        elif state == "switch":
            if active is None or active[0] != key or ms >= active[1]:
                counts["switch_starts"] += 1
                offers.append(min(rem, FRESH_MS/1000))
                lead = (ms-pending[1])/1000 if pending and pending[0] == key else 0
                warnings.append(lead)
            active = (key, ms+min(FRESH_MS, 1000*rem))
            pending = None
        else:
            pending = active = None
        if good and state not in ("check", "offline"):
            clock.append(verified)
        if state in ("check", "offline"):
            # Don't expose arbitrary producer strings (hero names and IDs) in summary.
            reasons[state] += 1
        counts["valid_rows"] += 1
        last = {"ms": ms, "pov": pov, "match":mid, "good":good and state not in ("check","offline")}
    return {"scope":"recorded producer rows, not display/client verification",
            "counts":dict(counts), "waiting_rows":dict(reasons),
            "nonconsecutive_sequences":wrong_seq, "raw_source_minus_hud_s":distribution(raw_leads),
            "source_clock_negative_rows":sum(x<0 for x in raw_leads),
            "advance_lt1s_1to2_ge2s":[sum(x<1 for x in warnings),sum(1<=x<2 for x in warnings),sum(x>=2 for x in warnings)],
            "verified_prefix_s_sample_weighted":distribution(clock),
            "advance_before_action_s":distribution(warnings),
            "first_record_freshness_s_not_human_reaction":distribution(offers),
            "game_pov_changes_per_10min":round(600000*counts["game_pov_changes"]/counts["valid_adjacent_ms"],2) if counts["valid_adjacent_ms"] else None,
            "at_row_cap":counts["rows"]>=100000,"unmeasured":NO_EVIDENCE}


def exchange_markers(hits, n):
    """Independent per-pair exchanges, not editorial importance or original training labels."""
    bins = defaultdict(set)
    for tick, a, b, hp, _ in hits:
        i = (tick-1)//16
        if hp>0 and 0 <= i < n and 0 <= a < 12 and 0 <= b < 12 and (a<6)!=(b<6):
            bins[tuple(sorted((a,b)))].add(i)
    for pair, values in sorted(bins.items()):
        s = sorted(values)
        prev = accepted = -10**9
        for j, i in enumerate(s):
            # Current and next 11 bins; one onset per pair inside 8 s.
            if i-prev>=16 and i-accepted>=32 and j+2<len(s) and s[j+2]<i+12:
                yield i, pair
                accepted = i
            prev = i


def bit(mask, q):
    return bool(q and mask & (1 << (q-1)))


def context_from_metadata(path,mid,n):
    m=json.loads(path.read_bytes())["match_info"]
    pause=sorted((int(x["game_time_s"]),int(x["pause_duration_s"])) for x in m["match_pauses"] if x["pause_duration_s"]>0)
    if int(m["match_id"])!=mid or n!=4*(int(m["duration_s"])+sum(d for _,d in pause)):
        raise ValueError(f"{path.name}: match/tick extent mismatch")
    players=m["players"]
    if len(players)!=12 or sorted(int(p["team"]) for p in players)!=[0]*6+[1]*6:
        raise ValueError(f"{path.name}: roster mismatch")
    snapshots=[{int(s["time_stamp_s"]):int(s["net_worth"]) for s in p["stats"] if "net_worth" in s} for p in players]
    table=[]
    for stamp in sorted(set.intersection(*(set(x) for x in snapshots))):
        sums=[sum(s[stamp] for s,p in zip(snapshots,players) if int(p["team"])==team) for team in (0,1)]
        if sum(sums)>0:
            table.append((stamp, "uneven" if abs(sums[0]-sums[1])*20 >= sum(sums) else "balanced"))
    deaths=[[(int(x["game_time_s"]),int(x["death_duration_s"])) for x in p["death_details"] if x["death_duration_s"]>0] for p in players]
    def group(i):
        sec=i/4; paused=0
        for start,duration in pause:
            if sec<start+paused:break
            if sec<start+paused+duration:return "unknown","unknown"
            paused+=duration
        game=sec-paused
        econ=next((group for stamp,group in reversed(table) if 0<=game-stamp<=180),"unknown")
        alive=[sum(not any(start<=game<start+dur for start,dur in intervals)
                   for intervals,p in zip(deaths,players) if int(p["team"])==team) for team in (0,1)]
        return econ,"equal" if alive[0]==alive[1] else "unequal"
    return group


def archive_one(path,metadata=None):
    case = json.loads(path.with_suffix(".fixture").read_bytes())
    with path.open(encoding="utf-8",newline="") as fp:
        rows=[tuple(map(int,(r["tick"],r["program"],r["prepare"],r["offer"],r["preview"]))) for r in csv.DictReader(fp)]
    f=case["frames"]; n=len(f)
    if n != len(rows) or not n or str(case["mid"])!=path.stem:
        raise ValueError(f"{path.name}: incomplete fixture")
    for i, (t,p,a,b,c) in enumerate(rows):
        if t!=1+16*i or p!=f[i][4] or not all(0<=q<=12 for q in (p,a,b,c)) or sum(bool(q) for q in (a,b,c))>1:
            raise ValueError(f"{path.name}: trace mismatch at {i}")
    orig=[r[1] for r in rows]; model=orig.copy(); touched=set()
    counts=Counter(samples=n)
    ok=[q!=0 and not x[3] and bit(x[0],q) for q,x in zip(orig,f)]
    advance=[]
    overlays=[]
    lane=defaultdict(int)
    for event_tick,mask in case.get("lane_hits",[]):lane[(event_tick-1)//16]|=mask
    damage=defaultdict(set)
    for event_tick,a,b,hp,_ in case["hits"]:
        if hp>0 and 0<=a<12 and 0<=b<12 and (a<6)!=(b<6):
            damage[(event_tick-1)//16].add((1<<a)|(1<<b))
    for i,(t,p,prep,q,pre) in enumerate(rows):
        if i and ok[i-1] and ok[i]:
            counts["known_adjacent_bins"]+=1
            counts["recorded_camera_changes"]+=orig[i-1]!=p
        if not q or (i and rows[i-1][3]==q and orig[i-1]==p):continue
        counts["offer_starts"]+=1
        j=i
        while j and rows[j-1][1]==p and (rows[j-1][2] or rows[j-1][4])==q: j-=1
        sec=(i-j)/4; advance.append(sec)
        counts["advance_lt1s" if sec<1 else "advance_1_to_lt2s" if sec<2 else "advance_ge2s"]+=1
        first=i+4; end=first+16
        if end>n or not all(ok[i:end]): counts["skip_unknown_pause_or_tail"]+=1; continue
        if any(rows[k][1]!=p or rows[k][3]!=q for k in range(i,first+1)):
            counts["skip_changed_before_plus1s"]+=1; continue
        if not all(bit(f[k][0],q) for k in range(first,end)):
            counts["skip_unavailable_target"]+=1; continue
        if any(k in touched for k in range(first,end)):
            counts["skip_overlapping_offers"]+=1;continue
        counts["modelled_takes"]+=1
        if any(bit(f[k][2],orig[k]) for k in range(first,end)) and not any(bit(f[k][2],q) for k in range(first,end)):
            counts["lost_objective_window_proxy"]+=1
            oc=sum(bit(f[k][2],orig[k]) for k in range(first,end))
            if oc>=4:counts["objective_lost_at_least_1s"]+=1
            if oc>=8:counts["objective_lost_at_least_2s"]+=1
            if oc==16:counts["objective_lost_all_4s"]+=1
            if any(bit(lane.get(k,0),orig[k]) for k in range(first,end)):counts["objective_loss_has_original_lane_damage_bin"]+=1
            if any(bit(lane.get(k,0),q) for k in range(first,end)):counts["objective_loss_has_alternate_lane_damage_bin"]+=1
        model[first:end]=[q]*16; touched.update(range(first,end));overlays.append((first,end))
    markers=sorted(exchange_markers(case["hits"],n))
    groups=defaultdict(Counter)
    cg=context_from_metadata(metadata,int(case["mid"]),n) if metadata else None
    # Concurrent = another disjoint pair beginning within +/-2 s.
    passed=[]
    for pos,(i,(a,b)) in enumerate(markers):
        if i+12>n or not all(ok[i:i+12]):
            counts["exchange_ungraded"]+=1;continue
        mask=(1<<a)|(1<<b)
        frames=range(i,i+12)
        def seen(pathview):return sum(f[k][1][pathview[k]-1]&mask==mask for k in frames)>=4
        if not any(allflag >= 4 for allflag in (
            sum(bit(f[k][0],s+1) and f[k][1][s]&mask==mask for k in frames) for s in range(12))):
            counts["exchange_no_single_available_view"]+=1;continue
        one,two=seen(orig),seen(model)
        counts["exchange_eligible"]+=1;counts["historical_seen"]+=one;counts["overlay_seen"]+=two
        counts["gained"]+=two and not one;counts["lost"]+=one and not two
        mask_active=f[i][0]
        available="equal" if (mask_active&63).bit_count()==(mask_active>>6).bit_count() else "unequal"
        groups_here=["active_slots_"+available]
        if cg:
            econ,alive=cg(i);groups_here.extend(["economy_"+econ,"metadata_alive_"+alive])
        for group in groups_here:
            g=groups[group];g["n"]+=1;g["historical_seen"]+=one;g["overlay_seen"]+=two
            g["gained"]+=two and not one;g["lost"]+=one and not two
        passed.append((i,{a,b},one,two))
    l=r=0
    for j,(i,pair,one,two) in enumerate(passed):
        while l<j and passed[l][0]<i-8:l+=1
        while r<len(passed) and passed[r][0]<=i+8:r+=1
        if any(abs(i-k)<=8 and pair.isdisjoint(p) for k,p,_,_ in passed[max(0,l):r]):
            counts["concurrent_pairs"]+=1;counts["concurrent_historical_seen"]+=one;counts["concurrent_overlay_seen"]+=two
    # Exploratory, not a precision ground truth: assign only markers whose onset falls within a take.
    for first,end in overlays:
        transitions=[(old,new) for k,_,old,new in passed if first<=k<end]
        if not transitions:
            counts["takes_without_eligible_onset"]+=1
            def contact(which):
                return any(any(f[k][1][which[k]-1]&mask==mask for mask in damage.get(k,())) for k in range(first,end))
            old,new=contact(orig),contact(model)
            counts["zero_onset_current_pair_hit_seen"]+=old
            counts["zero_onset_candidate_pair_hit_seen"]+=new
            counts["zero_onset_current_only_hit_seen"]+=old and not new
            counts["zero_onset_candidate_only_hit_seen"]+=new and not old
            counts["zero_onset_neither_hit_seen"]+=not (old or new)
        elif not any(new and not old for old,new in transitions):counts["takes_without_gained_onset"]+=1
        else:counts["takes_with_gained_onset"]+=1
    for tick,a,b in case["kills"]:
        k=(tick-1)//16
        if not (0<=k<n and ok[k]):continue
        mask=(1<<a)|(1<<b)
        historic=(f[k][1][orig[k]-1]&mask)==mask
        hypothetical=(f[k][1][model[k]-1]&mask)==mask
        counts["recorded_kill_tag_known"]+=1
        counts["kill_bin_pair_historical"]+=historic;counts["kill_bin_pair_overlay"]+=hypothetical
        counts["kill_bin_pair_gained"]+=hypothetical and not historic
        counts["kill_bin_pair_lost"]+=historic and not hypothetical
    return {"match":case["mid"],"edition":case["edition"],"counts":dict(counts),"context":{k:dict(v) for k,v in groups.items()},
            "median_advance_s":percentile(advance,.5)},advance


def archive(folder,metadata_roots=()):
    maps=[]; times=[]; counts=Counter(); digest=hashlib.sha256(); context=defaultdict(Counter); meta_digest=hashlib.sha256(); meta_n=0
    for path in sorted(folder.glob("*.paired")):
        for source in (path,path.with_suffix(".fixture")):
            digest.update(source.name.encode()+b"\x00"+hashlib.sha256(source.read_bytes()).digest())
        matches=[d/(path.stem+".metadata.json") for d in metadata_roots if (d/(path.stem+".metadata.json")).is_file()]
        if len(matches)>1:raise ValueError(f"ambiguous metadata for {path.name}")
        metadata=matches[0] if matches else None
        if metadata:
            meta_digest.update(metadata.name.encode()+b"\x00"+hashlib.sha256(metadata.read_bytes()).digest());meta_n+=1
        m,a=archive_one(path,metadata);maps.append(m);times+=a;counts.update(m["counts"])
        for group,v in m["context"].items():context[group].update(v)
    if not maps:raise ValueError("no paired traces")
    return {"scope":"historical DLNS HUD path and local 1 s response/4 s override, not new live telemetry",
            "matches":maps,"context":{k:dict(v) for k,v in context.items()},
            "metadata_matches":meta_n,"metadata_sha256":meta_digest.hexdigest() if meta_n else None,"input_set_sha256":digest.hexdigest(),"totals":dict(counts),"advance_s":distribution(times),
            "recorded_camera_changes_per_10min":round(2400*counts["recorded_camera_changes"]/counts["known_adjacent_bins"],2) if counts["known_adjacent_bins"] else None,
            "unmeasured":NO_EVIDENCE+["instantaneous net worth and human editorial value", "fractions of real fights shown"]}


def rehearsal(rows, inputs):
    """Join independently by monotonic simulation time (not by sequence index)."""
    out={}; counts=Counter(); phases=defaultdict(Counter)
    for line in rows:
        rec=json.loads(line)
        ms=rec["elapsedMs"]
        if type(ms) is not int or ms in out:
            raise ValueError("ambiguous or missing producer elapsedMs")
        out[ms]=rec
    by_time=out.copy(); times=sorted(by_time)
    last=None; last_epoch=None; has_confirmation=False; last_action=None
    for line in inputs:
        sim=json.loads(line); ms=sim["elapsedMs"]
        if type(ms) is not int or (last is not None and ms<=last):
            raise ValueError("scenario times must be strictly increasing")
        last=ms; phase=sim["phase"]; c=phases[phase];c["steps"]+=1
        epoch=sim.get("sourceEpoch")
        # In v1 a single extra freecam challenge was emitted between the normal 8-Hz rows.
        # It changes ONLY the HUD camera, and contains no change of source. Treating a
        # missing field as a new epoch invented before-confirmation actions in intact logs.
        if ("sourceEpoch" not in sim and phase=="freecam during active switch"
                and sim.get("action")=="interrupt active switch"
                and sim.get("expectClear") is True and sim.get("sentFrames")==0
                and sim.get("sentHero") is None):
            epoch=last_epoch
            c["legacy_camera_only_input_no_source_change"]+=1
        elif epoch is None:
            c["unknown_source_epoch_input"]+=1
        if epoch!=last_epoch:
            has_confirmation=False;last_action=None;last_epoch=epoch
        if sim.get("confirm") is True:has_confirmation=True
        rec=out.pop(ms,None)
        if rec is None:
            c["unknown_no_same_time_row"]+=1
            prev=bisect.bisect_right(times,ms)-1
            if prev>=0:
                dt=ms-times[prev]; previous=by_time[times[prev]];state=previous["state"]
                ttl=1000*previous["remaining"] if state=="switch" and number(previous.get("remaining")) else FRESH_MS
                if dt<min(FRESH_MS,ttl):
                    c["carry_fresh_prior_not_native_state"]+=1
                    c["sampled_last_record_"+state]+=1
                    if sim.get("expectClear") is True and state in ("possible","prepare","switch"):
                        c["carry_visible_cue_during_must_clear"]+=1
                else:c["carry_expired"]+=1
            else:c["no_prior_record"]+=1
            continue
        c["joined"]+=1;c["sampled_last_record_"+rec["state"]]+=1
        active=rec["state"] in {"switch","possible","prepare"}
        strict = sim.get("expectClear") is True
        if strict:
            c["must_clear"]+=1
            if active:c["leaked_cue"]+=1
        if active:
            c["advice_rows"]+=1
            if epoch is not None and not has_confirmation:c["advice_before_epoch_confirmation"]+=1
            if rec.get("confirmed") is not True or not slot(rec.get("pov")) or not slot(rec.get("target")) or rec["pov"]==rec["target"]:
                c["unconfirmed_or_bad_pov"]+=1
            if not number(rec.get("verified")) or rec["verified"]<=0:
                c["advice_without_checked_window"]+=1
        lead,head,hud=(rec.get(k) for k in ("rawLeadSec","headSec","hudSec"))
        if number(lead):
            c["raw_lead_rows"]+=1
            if number(rec.get("sourceAgeMs")) and rec["sourceAgeMs"]>=6000:c["raw_while_source_stale"]+=1
            if not number(head) or not number(hud) or abs(lead-(head-hud)) > .002:
                c["lead_mismatch"]+=1
            if rec.get("cursorTick") is not None and rec.get("headTick") is not None and rec["cursorTick"]>rec["headTick"]:
                c["cursor_after_head"]+=1
        # These are commanded by a script, not human decisions or observed OBS actions.
        if last_action:
            action_at,action_target=last_action
            if ms-action_at>=2000:
                c["scripted_take_not_observed_by_2s"]+=1;last_action=None
            elif rec.get("pov")==action_target:
                c["subsequent_game_pov_matches_script_target"]+=1;last_action=None
        if sim.get("action") in ("accept next sample","ignore"):
            c["scripted_accept" if sim["action"]=="accept next sample" else "scripted_ignore"]+=1
            if rec["state"]!="switch":c["script_action_without_offer"]+=1
            elif sim["action"]=="accept next sample":last_action=(ms,rec.get("target"))
    for c in phases.values():counts.update(c)
    return {"scope":"paired offline simulation/producer; no human or OBS",
            "totals":dict(counts),"phase":{k:dict(v) for k,v in phases.items()},
            "rows_without_input":len(out),"last_unpaired_states":dict(Counter(r["state"] for r in out.values()))}


def plain_session(r):
    c=r["counts"]
    at=lambda k: c.get(k,0)
    d=lambda item: "нет измерений" if not item["n"] else f'{item["p10"]} / {item["median"]} / {item["p90"]} с'
    active=at("switch_starts")
    if not r["verified_prefix_s_sample_weighted"]["n"]:
        opening="За эту сессию журнал не подтверждает ни одного интервала готовности Live. Отсутствие предложений здесь ничего не говорит о ходе матча."
    elif not active:
        opening="Подтверждённый сигнал был, но в этих интервалах предложений сменить камеру не зарегистрировано."
    else:
        opening=f"За подтверждённые интервалы зарегистрировано предложений сменить камеру: {active}. Это предложения, а не команды игре или OBS."
    return "\n".join((
        "Журнал наблюдателя (не запись OBS):",
        opening,
        f'Строк: {at("rows")}; повреждённых: {at("malformed")}; невалидных активных: {at("invalid_active_rows")}.',
        f'Предупреждений: {at("warning_starts")}; отдельных предложений сменить камеру: {active}.',
        f'Время от первого непрерывного предупреждения до предложения, p10 / медиана / p90: {d(r["advance_before_action_s"])}.',
        f'Оценка разницы часов источника и HUD, p10 / медиана / p90: {d(r["raw_source_minus_hud_s"])}.',
        f'Подтверждённое окно, p10 / медиана / p90: {d(r["verified_prefix_s_sample_weighted"])}.',
        f'Изменений наблюдаемой игровой камеры: {at("game_pov_changes")}; совпали с ещё открытым предложением: {at("game_pov_changed_to_last_offered")}. Совпадение не доказывает осознанное принятие.',
        f'Проверенные интервалы: {at("valid_adjacent_ms")/1000:.1f} с; разрывов >=600 мс: {at("log_gap")}; перестановок времени: {at("time_reversal")}; нарушений последовательности: {r["nonconsecutive_sequences"]}.',
        'Нет измерения картинки OBS, реакции человека и пропущенных при работе с OBS моментов.',
        'Достигнут лимит журнала; остаток сессии неизвестен.' if r["at_row_cap"] else "",
    )).rstrip()


def trace_rows(path):
    with path.open(encoding="utf-8",newline="") as fp:
        return [tuple(map(int,(r["tick"],r["program"],r["prepare"],r["offer"],r["preview"]))) for r in csv.DictReader(fp)]


def study_input(path, metadata_roots):
    case=json.loads(path.with_suffix(".fixture").read_bytes()); f=case["frames"];n=len(f)
    base=trace_rows(path);validate_trace(base,case)
    orig=[r[1] for r in base];ok=[bool(q and not x[3] and bit(x[0],q)) for q,x in zip(orig,f)]
    damage=defaultdict(set);kill_bins=[]
    for tick,a,b,hp,_ in case["hits"]:
        if hp>0 and 0<=a<12 and 0<=b<12 and (a<6)!=(b<6):
            damage[(tick-1)//16].add((1<<a)|(1<<b))
    for tick,a,b in case["kills"]:
        k=(tick-1)//16
        if not (0<=k<n and ok[k]):continue
        mask=(1<<a)|(1<<b);kill_bins.append((k,mask))
    meta=[d/(path.stem+".metadata.json") for d in metadata_roots if (d/(path.stem+".metadata.json")).is_file()]
    if len(meta)>1:raise ValueError("ambiguous metadata for "+path.stem)
    context=context_from_metadata(meta[0],int(case["mid"]),n) if meta else None
    markers=[]
    for i,(a,b) in sorted(exchange_markers(case["hits"],n)):
        if i+12>n or not all(ok[i:i+12]):continue
        mask=(1<<a)|(1<<b); span=range(i,i+12)
        if not any(sum(bit(f[k][0],p+1) and f[k][1][p]&mask==mask for k in span)>=4 for p in range(12)):continue
        old=sum(f[k][1][orig[k]-1]&mask==mask for k in span)>=4
        important=any(i<=k<i+32 and km==mask for k,km in kill_bins)
        econ,alive=context(i) if context else ("unknown","unknown")
        markers.append((i,mask,old,important,econ,alive))
    conc=set();start=0
    for j,(k,mask,*_) in enumerate(markers):
        while markers[start][0]<k-8:start+=1
        for other in range(start,j):
            ik,im=markers[other][:2]
            if not (mask&im):conc.add((ik,im));conc.add((k,mask))
    return case,base,orig,ok,damage,kill_bins,markers,conc


def validate_trace(rows,case):
    n=len(case["frames"])
    if n==0 or len(rows)!=n:raise ValueError("incomplete trace / fixture")
    for i,(tick,p,a,b,c) in enumerate(rows):
        if tick!=1+16*i or p!=case["frames"][i][4] or not all(0<=q<=12 for q in (p,a,b,c)) or sum(bool(q) for q in (a,b,c))>1:
            raise ValueError(f"unmatched trace/program at {tick}")
        if (a or b or c) and (not p or (a or b or c)==p):raise ValueError(f"invalid reported target at {tick}")


def rate_one(source,rows,delay,from_warning):
    case,base,orig,ok,damage,kills,markers,conc=source;f=case["frames"];n=len(f);mid=case["mid"]
    model=orig.copy();c=Counter(); taken=[];owner={};objective_losses=set();impacted=set()
    lane=defaultdict(int)
    for t,bits in case.get("lane_hits",[]):lane[(t-1)//16]|=bits
    metrics=defaultdict(list);ids=defaultdict(set)
    for i,(_,p,pre,q,prev) in enumerate(rows):
        if not q or (i and rows[i-1][3]==q and orig[i-1]==p):continue
        c["offers"]+=1
        j=i
        while j and rows[j-1][1]==p and ok[j-1] and (rows[j-1][2] or rows[j-1][4])==q:j-=1
        advance=i-j;metrics["advance"].append(advance/4)
        first=i+(max(1,delay-advance) if from_warning else delay)
        # Exclusive endpoint of a two-second gold offer. It may terminate earlier.
        if first>=i+8 or first>=n:c["expired_or_eof"]+=1;continue
        if any(rows[k][1]!=p or rows[k][3]!=q for k in range(i,first+1)):
            c["offer_changed_or_closed"]+=1;continue
        end=first+16
        if end>n or not all(ok[i:end]):c["unknown_or_paused"]+=1;continue
        if not all(bit(f[k][0],q) for k in range(first,end)):c["target_unavailable"]+=1;continue
        if any(k in owner for k in range(first,end)):c["overlap_with_other_take"]+=1;continue
        taken.append(first);model[first:end]=[q]*16
        owner.update((k,first) for k in range(first,end))
        old_obj=sum(bit(f[k][2],orig[k]) for k in range(first,end));new_obj=sum(bit(f[k][2],q) for k in range(first,end))
        if old_obj and not new_obj:
            objective_losses.add(first);ids["objective_losses"].add((mid,i,p,q))
            ids["detail_objectives"].add((mid,1+16*i,1+16*first,p,q,old_obj/4,
                any(bit(lane.get(k,0),orig[k]) for k in range(first,end)),any(bit(lane.get(k,0),q) for k in range(first,end))))
        masks=set().union(*(damage.get(k,()) for k in range(first,end)))
        # Retrospective only: pair registered damage somewhere within these 4s.
        # Longest consecutive interval that a damage pair is present only on the alternative.
        peak=0
        for m in masks:
            run=0
            for k in range(first,end):
                target_mask=f[k][1][q-1];old_mask=f[k][1][orig[k]-1]
                run=run+1 if target_mask&m==m and old_mask&m!=m else 0
                peak=max(peak,run)
        metrics["longest_extra_contact_view_s"].append(peak/4)
    c["model_takes"]=len(taken);c["objective_losses"]=len(objective_losses)
    for i in range(1,n):
        if not (ok[i] and ok[i-1]):continue
        oldcut=orig[i]!=orig[i-1];newcut=model[i]!=model[i-1]
        c["historical_pov_transitions"]+=oldcut;c["model_pov_transitions"]+=newcut
        c["added_transition_times"]+=newcut and not oldcut;c["removed_transition_times"]+=oldcut and not newcut
    for i,m,old,important,econ,alive in markers:
        span=range(i,i+12);new=sum(f[k][1][model[k]-1]&m==m for k in span)>=4
        if new==old:continue
        mode="gains" if new else "losses";key=(mid,i,m);ids[mode].add(key);c[mode]+=1
        c[mode+"_same_pair_kill_8s"]+=important
        c[mode+"_concurrent"]+=(i,m) in conc
        c[mode+"_econ_"+econ]+=1;c[mode+"_alive_"+alive]+=1
        causal={owner[k] for k in span if k in owner and (f[k][1][model[k]-1]&m==m)!=(f[k][1][orig[k]-1]&m==m)}
        if not causal:raise ValueError("changed outcome without an intervention")
        phase=min(causal)
        side="cut_before_onset" if phase<i else "cut_after_onset" if phase>i else "cut_at_onset"
        c[mode+"_"+side]+=1
        if not new:
            pair=[a+1 for a in range(12) if bit(m,a+1)]
            ids["detail_losses"].add((mid,1+16*i,*pair,1+16*phase,(phase-i)/4,side,(i,m) in conc,
                important,econ,alive,bool(causal&objective_losses)))
        if not new and causal&objective_losses:
            c["losses_in_objective_risk_take"]+=1;impacted.update(causal&objective_losses)
    c["objective_risk_takes_with_lost_onset"]=len(impacted)
    for k,m in kills:
        old=f[k][1][orig[k]-1]&m==m;new=f[k][1][model[k]-1]&m==m
        if old!=new:
            mode="kill_bin_gains" if new else "kill_bin_losses";ids[mode].add((mid,k,m));c[mode]+=1
    return c,metrics,ids


def study(folder,split,policy,meta):
    total=defaultdict(Counter); allmetrics=defaultdict(lambda:defaultdict(list)); ids=defaultdict(lambda:defaultdict(set)); bymap=[]; num=0
    for path in sorted(folder.glob("*.paired")):
        mid=int(path.stem)
        # The six PREDECLARED development IDs; outside this set is held out from *old fitting*, not new.
        dev=mid in {151515556,151543724,151564134,151593353,151622057,151652821}
        if split=="development" and not dev or split=="held" and dev:continue
        source=study_input(path,meta);case,base=source[:2]
        if (case["edition"]==68)!=dev:raise ValueError("unexpected corpus/split: "+path.name)
        variants={"base":base}
        if policy:
            variant=trace_rows(policy/path.name);validate_trace(variant,case);variants["candidate"]=variant
        num+=1
        for variant,rows in variants.items():
            for delay in (4,6,8,10,12):
                for advanced in (False,True):
                    key=f"{variant}:{'warning' if advanced else 'gold'}:{delay/4:g}"
                    c,m,z=rate_one(source,rows,delay,advanced);total[key].update(c)
                    if delay==4 and not advanced:
                        bymap.append({"mid":mid,"variant":variant,"region":"APAC" if case["edition"] in (4,5) else "NA","gains":c["gains"],"losses":c["losses"],"takes":c["model_takes"],"objective_losses":c["objective_losses"]})
                    for k,v in m.items():allmetrics[key][k]+=v
                    for k,v in z.items():ids[key][k]|=v
    if not num:raise ValueError("no selected historical cases")
    comp={}
    if policy:
        for key,new in ids.items():
            if not key.startswith("candidate:"):continue
            base=ids["base:"+key.split(":",1)[1]];cr={}
            for fld in ("gains","losses","kill_bin_gains","kill_bin_losses","objective_losses"):
                a,b=base[fld],new[fld]
                cr[fld]={"before":len(a),"after":len(b),"retained":len(a&b),"new":len(b-a),"removed":len(a-b)}
            comp[key]=cr
    return {"scope":"retrospective model only: >2s after gold is not an actionable offer","split":split,"maps":num,"by_match_gold_1":bymap,
            "matrix":{k:{"counts":dict(v),"distributions":{n:distribution(a) for n,a in allmetrics[k].items()}} for k,v in total.items()},
            "comparison":comp,"primary_cases":{key:{fld:sorted(ids[key][fld]) for fld in ("detail_losses","detail_objectives")} for key in total if key.endswith(":gold:1")}}


def main():
    parser=argparse.ArgumentParser(description=__doc__);sub=parser.add_subparsers(dest="cmd",required=True)
    for name in ("session","archive"):
        arg=sub.add_parser(name);arg.add_argument("path",type=Path)
        if name=="archive":arg.add_argument("--metadata-root",action="append",default=[],type=Path,help="optional authorized match metadata folder, repeatable; never modified")
        if name=="session":arg.add_argument("--text",action="store_true",help="operator summary in Russian")
    paired=sub.add_parser("rehearsal");paired.add_argument("path",type=Path);paired.add_argument("scenario",type=Path);paired.add_argument("--output",type=Path,help="new private report")
    experiment=sub.add_parser("study");experiment.add_argument("path",type=Path);experiment.add_argument("--split",choices=["development","held","all"],required=True);experiment.add_argument("--policy-dir",type=Path);experiment.add_argument("--output",type=Path,help="new private JSON report; never overwrite");experiment.add_argument("--metadata-root",action="append",default=[],type=Path)
    args=parser.parse_args()
    if args.cmd=="session":
        with args.path.open("rb") as fp:report=session(fp)
    elif args.cmd=="study":report=study(args.path,args.split,args.policy_dir,args.metadata_root)
    elif args.cmd=="rehearsal":
        with args.path.open("rb") as rows,args.scenario.open("rb") as inputs:report=rehearsal(rows,inputs)
    else:report=archive(args.path,args.metadata_root)
    rendered=plain_session(report) if getattr(args,"text",False) else json.dumps(report,ensure_ascii=True,indent=2)
    if getattr(args,"output",None):
        with args.output.open("x", encoding="utf-8") as file:file.write(rendered+"\n")
    else:print(rendered)


if __name__=="__main__":main()
