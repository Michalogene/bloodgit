"""Turns the raw comparison runs into launch/benchmarks.json and prints the medians: summary.py [folder with small.csv and large.csv]"""
import csv, json, pathlib, statistics, sys
root = pathlib.Path(__file__).resolve().parent.parent
raw = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else root / "bench/data/desktop"
names = {"Window": ("launch_to_window", "ms"), "Ready": ("launch_to_files_and_diff", "ms"), "Diff": ("click_file_to_diff", "ms"),
  "History": ("open_history", "ms"), "Commit": ("commit_all", "ms"), "Switch": ("switch_branch", "ms"), "Private": ("private_memory", "MB"),
  "PrivateAfter": ("private_memory_after_operations", "MB"), "WorkingSet": ("working_set", "MB"), "Processes": ("processes", "count")}
out = {}
for repo in ("small", "large"):
    rows = list(csv.DictReader(open(raw / f"{repo}.csv", encoding="utf-8-sig")))
    bad = [r for r in rows if r["CommitDone"] != "True" or r["SwitchDone"] != "True" or {r["Seen"], r["SeenAtStart"]} - {"front", "5/5"}]
    if bad: sys.exit(f"{repo}: {len(bad)} runs failed a check or were covered by another window")
    for app, label in (("BloodGit", "bloodgit"), ("Previous", "bloodgit_previous_build"), ("Desktop", "github_desktop")):
        if not any(r["App"] == app for r in rows): continue
        for col, (name, unit) in names.items():
            v = [float(r[col].replace(",", ".")) for r in rows if r["App"] == app]
            d = {"unit": unit, "median": round(statistics.median(v), 1), "min": round(min(v), 1), "max": round(max(v), 1), "runs": [round(x, 1) for x in v]}
            out.setdefault(name, {}).setdefault(repo, {})[label] = d
for name, repos in out.items():
    print(f"{name:32}", "   ".join(f"{r}: {d['bloodgit']['median']:.0f} ({d['bloodgit']['min']:.0f}-{d['bloodgit']['max']:.0f}) vs {d['github_desktop']['median']:.0f} ({d['github_desktop']['min']:.0f}-{d['github_desktop']['max']:.0f})" for r, d in repos.items()))
(root / "launch").mkdir(exist_ok=True)
info = json.loads((root / "bench/context.json").read_text(encoding="utf-8"))
(root / "launch/benchmarks.json").write_text(json.dumps({**info, "results": out}, indent=1), encoding="utf-8")
