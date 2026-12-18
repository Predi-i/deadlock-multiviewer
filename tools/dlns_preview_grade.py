"""Grade paired 4 Hz Scenes logs exported by the native paired_archive test."""
import argparse
import csv
from collections import Counter
from pathlib import Path
from statistics import median


def grade(path):
    with path.open(encoding="utf-8") as file:
        data = [tuple(map(int, row)) for row in list(csv.reader(file))[1:]]
    counts = Counter(samples=len(data))
    lead_times = []
    events = []
    for i, (tick, current, prep, offer, preview) in enumerate(data):
        assert tick == 16 * i + 1 and sum(bool(x) for x in (prep, offer, preview)) <= 1
        if preview and (not i or data[i-1][4] != preview):
            # One announcement is linked only across uninterrupted display of
            # that address, including any firm hold for a push on the same POV.
            j = i
            while j < len(data) and data[j][1] == current and (data[j][4] or data[j][2]) == preview:
                j += 1
            if j == len(data) or data[j][1] == 0:
                outcome = "unknown"
            elif data[j][1] != current:
                outcome = "selected_target" if data[j][1] == preview else "selected_other"
            elif data[j][3] == preview:
                outcome = "confirmed"
            elif data[j][3] or data[j][2]:
                outcome = "different"
            elif j-i < 12:
                outcome = "withdrawn"
            else:
                outcome = "expired"
            counts["previews"] += 1
            counts[outcome] += 1
            events.append((path.stem, tick, current, preview, outcome, (j-i)/4))
        if not offer or (i and data[i-1][3] == offer):
            continue
        counts["offers"] += 1
        end = i+1
        while end < len(data) and data[end][3] == offer and data[end][1] == current:
            end += 1
        for label, early in (("before", False), ("after", True)):
            start = i
            while start and data[start-1][1] == current:
                prev = data[start-1]
                if prev[2] != offer and not (early and prev[4] == offer):
                    break
                start -= 1
            bins = i-start
            counts[label+"_warned"] += int(bins > 0)
            counts[label+"_2s"] += int(bins >= 8)
            counts[label+"_3s"] += int(bins >= 12)
            counts[label+"_bins"] += bins
            if early and bins:
                lead_times.append(bins/4)
            # Hypothetical response from first correct uninterrupted notice.
            # Allow at least 250 ms after an actual offer opens; end exclusive.
            for delay in (6, 10, 12, 16, 20):
                counts[f"{label}_ready_{delay/4:g}"] += int(max(i+1, start+delay) < end)
    assert counts["after_warned"] >= counts["before_warned"]
    return counts, events, lead_times


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    args = parser.parse_args()
    matches, events, leads = {}, [], []
    total = Counter()
    for path in sorted(args.folder.glob("*.paired")):
        row, cases, advance = grade(path)
        matches[path.stem] = row
        total.update(row)
        events.extend(cases)
        leads.extend(advance)
    if not matches:
        parser.error("No paired logs")
    with (args.folder/"by-match.csv").open("x", encoding="utf-8", newline="") as file:
        out = csv.writer(file)
        out.writerow(["match", *total])
        for match, row in [*matches.items(), ("all", total)]:
            out.writerow([match, *(row[k] for k in total)])
    with (args.folder/"notices.csv").open("x", encoding="utf-8", newline="") as file:
        out = csv.writer(file)
        out.writerow(["match","tick","program","preview","outcome","seconds_until_resolution"])
        out.writerows(events)
    print(len(matches), "matches", dict(total))
    if leads:
        print("Median warning among offers with advance notice:", median(leads))


if __name__ == "__main__":
    main()
