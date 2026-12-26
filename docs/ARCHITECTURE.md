# Architecture

```
bloodgit.exe  window, input, drawing (src/gui) ─┐
                                                ├─ bloodgit_core (src/core) ─ git.exe
bgit.exe      command line and MCP server ──────┘
```

**Git does the Git work.** The core starts the installed `git.exe` and parses its machine-readable output. Hooks,
filters, signing, credentials and unusual repository formats therefore behave as they do in a terminal. The cost is
roughly 40 ms per process start on the test machine, so reads run in the background and in parallel where possible.

**One core, two front ends.** The app, the CLI and the MCP server call the same functions, so safety rules (conflict
markers, amend checks, stash and restore) hold everywhere.

**Win32, drawn by hand.** The interface is painted into a bitmap by a small software rasteriser, with DirectWrite
providing glyphs. Direct2D was tried first: even its software targets loaded a full 3D stack. On the same machine
replacing it cut private memory from 27.8 to about 8.7 MB and threads from 23 to 6. A repaint takes about 7 ms.
Text fields are native Windows controls. The price is accessibility, see the README's limitations.

**Large repositories.** Only visible rows are laid out, history loads in pages, diffs are size-limited and cancellable,
and results that arrive for an old selection are dropped. A folder watcher triggers refreshes, throttled when status
is slow. Scanning 20,000 files is still Git's work: `git status` is most of the wait.

**Checks before a commit.** A commit takes the index, not the working tree, so its checks read only the index and refs:
`git ls-files --unmerged` for conflicts, `git diff --cached --quiet` for staged changes, and the last commit's remote
branches for amending. The two index checks run at once. They are separate because `git diff --cached` leaves out
conflicted files that HEAD does not have. A test puts 20 repository states through a commit and requires the same answer
as a full `git status`; if the index cannot be read, the commit is refused.

**Dependencies.** Microsoft's `windows` and `windows-core` crates, plus the crates those bring in. JSON, diff parsing,
highlighting and MCP are small modules here. The C runtime is linked statically.

## Why not Blood

[Blood](https://github.com/anomalyco/blood) was assessed in December 2026 from its repository and documentation only;
nothing was built with it. At v0.0.23 it described itself as pre-alpha, Windows as experimental, and promised no
backward compatibility before 1.0. Its Windows UI package used Direct3D 12, and its documentation said that package's
tests had not been re-run on the current compiler. For a tool trusted with people's work, that was too much risk.
Rust gave the same native footprint on a stable toolchain. The core's narrow interface leaves room to revisit this.
