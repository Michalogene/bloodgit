# Measurements

BloodGit 0.1.0 release build, 26 December 2026. Windows 11 Home, Ryzen 7 7435HS, 16 GB RAM, Git 2.54.0, 125% scaling.
Medians of 5 runs with warm disk caches and other programs open but idle. MB is 1024 × 1024 bytes for memory.

- **Small**: the demo repository from `tools/make_demo.sh`.
- **Large**: 20,000 files and 50,000 commits from `bench/make_large_repo.py`.

## App

| | Small | Large |
|---|---|---|
| Process start to visible window | 113 ms | 125 ms |
| Process start to status shown | 143 ms | 561 ms |
| Changes view, private memory | 8.5 MB | 8.4 MB |
| Changes view, working set | 23.5 MB | 23.6 MB |
| History view, private memory | 9.0 MB | 9.5 MB |

The very first launch from a freshly extracted folder took 308 ms in one trial of an earlier build.

One process, 6 threads, about 210 handles. In an earlier build of this version, scrolling through all 50,000 commits
raised private memory to 43.5 MB. Git processes run briefly during operations and are not included.

## Operations

`bgit` against the equivalent plain `git` command, in ms. BloodGit adds safety checks and structured output, and starts
several Git processes, so it is slower than one bare command. `show` runs three.

| | Small: bgit | Small: git | Large: bgit | Large: git |
|---|---|---|---|---|
| status | 111 | 60 | 480 | 439 |
| log, 200 commits | 104 | 52 | 107 | 55 |
| diff | 103 | 54 | 373 | 327 |
| show HEAD | 197 | 53 | 203 | 55 |
| branches | 100 | 52 | 105 | 52 |

### The check before a commit

BloodGit used to scan every file once more before committing. It now reads only the index and refs, see
[ARCHITECTURE.md](ARCHITECTURE.md). `bgit commit` alone with one staged file, 9 runs, alternating between the builds:

| Milliseconds | Before | After |
|---|---|---|
| Large | 942 (926-963) | 560 (549-582) |
| Small | 272 (267-280) | 275 (271-293) |

So it saves about 0.4 s in the large repository and nothing in the small one. The "before" build was never released.

## Size and dependencies

| | |
|---|---|
| `bloodgit.exe` | 768,512 bytes |
| `bgit.exe` | 555,520 bytes |
| Libraries loaded | Windows system DLLs only |
| Git for Windows, required | 353,733,950 bytes installed on the test machine; most developers already have it |

A computer without Git needs that too, so the complete footprint there is about 355 MB.

## Against GitHub Desktop 4.0.1

Same computer and day, 5 runs per app and repository, alternating between the apps. Medians, with the range in brackets.

| Milliseconds | Small: BloodGit | Small: Desktop | Large: BloodGit | Large: Desktop |
|---|---|---|---|---|
| Launch to visible window | 124 (119-126) | 758 (735-769) | 119 (112-220) | 751 (748-763) |
| Launch to files and diff shown | 234 (219-268) | 1528 (1496-1535) | 652 (639-736) | 2089 (2046-2540) |
| Click a file, diff shown | 77 (66-81) | 351 (288-402) | 88 (75-99) | 325 (298-360) |
| First click on History | 158 (146-186) | **122 (114-144)** | 177 (162-187) | 226 (199-249) |
| Commit all changes | 420 (389-435) | 805 (767-810) | 1359 (1319-1384) | 1650 (1631-1722) |
| Switch branch, history shown | 382 (358-393) | 3009 (2964-3041) | 1455 (1419-1483) | 4660 (4560-6192) |

| Memory, MB | Small: BloodGit | Small: Desktop | Large: BloodGit | Large: Desktop |
|---|---|---|---|---|
| Private, after launch | 7 | 324 | 7 | 316 |
| Private, after the operations | 9 | 363 | 10 | 366 |
| Working set, summed over processes | 22 | 416 | 22 | 412 |
| Processes | 1 | 4 | 1 | 4 |

| Size | BloodGit | GitHub Desktop |
|---|---|---|
| Download | 0.8 MB | 289,211,168 bytes |
| On disk after install | 1,324,032 bytes of programs | 1,014,068,060 bytes: 723 MB app, 289 MB kept update package |
| Git | separate, 354 MB | included |
| **Total on a computer without Git** | **about 355 MB** | **1,014 MB** |

**Where GitHub Desktop is faster.** It opens history sooner in the small repository, by about 0.04 s. In an earlier session
the same day it also won the large commit, 1638 against 2078 ms; that was before the change above.

**Why its branch switch is slow.** Its own log gives 2.8 to 3.6 s for these switches on the small repository, so the time is
not an effect of the measurement. One part is `git submodule update`, which it ran after checkout; BloodGit does not
update submodules.

### Method

`bench/compare.ps1` sends the same mouse clicks to both windows and records their pictures about every 25 ms. An operation
ends when the picture stops changing. Each commit and switch is then checked in Git; all 20 of each succeeded.

- Both windows: 1202 × 828 pixels during operations, dark theme, kept above all others. Both show the same content.
- Commit boxes and status messages are left out of the timing. GitHub Desktop animates its commit box about 0.8 s after
  its content is ready; counting that would have been unfair.
- GitHub Desktop: official installer, hash and signature checked, not signed in, usage metrics off, separate profile.
- Taking a picture makes BloodGit repaint, so its times include a little extra work. CPU use is not reported for this reason.
- A run starts only when the pointer has been still for 10 s and the processor is at 30% or less; it was at 4 to 14% each
  time. A run disturbed by the pointer is thrown away; none was in these sets.
- Four earlier attempts were discarded. One counted the animation above. One stopped recording before the switch had
  finished. In one, other windows covered the apps, and GitHub Desktop does not draw while covered. One was cut short
  because the computer was in use.
- One computer, one display, synthetic repositories, no remote, warm caches. Other setups will differ.
- The first tables on this page come from separate runs at a larger window size, so their figures differ slightly.

## Reproduce

Every run, median and range is in `launch/benchmarks.json`, written by `bench/summary.py` from the raw data.
The raw files are not in the repository; the scripts below produce new ones.

Run the first line in Git Bash, the others in PowerShell. Python 3 is needed for the large repository.

```
sh tools/make_demo.sh target/demo
python bench\make_large_repo.py bench\data\large
powershell -File bench\measure.ps1 -Small target\demo\ember -Large bench\data\large
```

For the comparison, remove the demo repository's remote and `eviction` branch and give both repositories a branch named
`topic` at an older commit. Start GitHub Desktop once with the profile named in `bench/compare.ps1`, skip sign-in and add
both repositories. Put a test `user.name` and `user.email` in `bench\data\desktop\home\.gitconfig`. Then:

```
powershell -File bench\compare.ps1 -Repo target\demo\ember -Label small -Row 3 -DesktopRow 4 -Start 5000
powershell -File bench\compare.ps1 -Repo bench\data\large -Label large -Row 2 -DesktopRow 5 -Start 7000 -SwitchFor 9000
```

`bench\commit.ps1` times commits alone, and `bench\exit.ps1` checks that closing the app leaves no Git process behind.
`compare.ps1` clicks at fixed positions, so another GitHub Desktop version or display scale needs them adjusted.
