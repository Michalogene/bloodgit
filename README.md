# BloodGit

A native Git client for Windows: 1.3 MB of executables, 7 to 10 MB of private memory in the measured workflow, a window
in about 0.12 s. It needs [Git for Windows](https://git-scm.com/download/win), installed separately.

Open a repository, review the diff, stage files or single lines, commit, browse history, switch branches safely.
No Electron, no web view, no background service, no account, no telemetry.

**[Download v0.1.0](https://github.com/Michalogene/bloodgit/releases/tag/v0.1.0)** (64-bit Windows, portable zip)

![Reviewing changes](docs/changes-dark.png)

## Requirements

- Windows 10 or 11, 64-bit. Developed and tested on Windows 11 only.
- **[Git for Windows](https://git-scm.com/download/win) 2.25 or newer, installed separately.** BloodGit drives the
  Git you already have, so your configuration, hooks, signing and credential manager keep working. It is not bundled.

Nothing else: no .NET, WebView2 or Visual C++ redistributable.

## Install

1. Install [Git for Windows](https://git-scm.com/download/win) if `git --version` does not already work in a terminal.
2. Download `BloodGit-0.1.0-win-x64.zip` from the [release page](https://github.com/Michalogene/bloodgit/releases/tag/v0.1.0).
3. Unzip it anywhere and run `bloodgit.exe`. There is no installer.

To remove it, delete the folder and `%LOCALAPPDATA%\BloodGit`. To keep settings beside the program instead, create an
empty `bloodgit-settings.txt` there.

The executables are not code-signed, so SmartScreen may warn on first launch. Compare the zip's hash with
the `.sha256` file on the release page, or build from source.

```powershell
(Get-FileHash .\BloodGit-0.1.0-win-x64.zip -Algorithm SHA256).Hash.ToLower()
```

## What it does

- **Changes**: staged and unstaged files, unified diffs with syntax and word highlighting, staging by file, hunk or line.
- **Commits**: message and description, amend for commits that are not on a remote yet.
- **History**: 200 commits at once, more as you scroll, with filtering and per-file diffs.
- **Branches**: switch, create, and set local edits aside when they are in the way.
- **Remotes**: fetch, fast-forward pull, push of the current branch. Only when you ask.
- Refreshes itself when files change. Dark, light and system themes, per-monitor DPI, snap layouts.

| Key | Action | Key | Action |
|---|---|---|---|
| Ctrl+O | Open a folder | Ctrl+G | Write a commit message |
| Ctrl+R | Switch repository | Ctrl+Enter | Commit |
| Ctrl+B | Switch or create branch | Ctrl+F | Filter history |
| Ctrl+1 / Ctrl+2 | Changes / History | Tab | Move between list, diff, fields |
| Space | Stage or unstage selection | Enter | Stage selected lines (in diff) |
| Ctrl+S / Ctrl+Shift+S | Stage / unstage all | Ctrl+C | Copy lines or commit hash |
| Delete | Discard, with undo | Ctrl+Shift+T | Fetch |
| F5 | Refresh | Ctrl+Shift+P / Ctrl+P | Pull / Push |

## Safety

- Never forces: no force push, no forced switch, no history rewriting beyond amending an unpublished commit.
- Pull only fast-forwards. If histories have diverged it stops and says so.
- Discarding saves a copy in `.git\bloodgit\discarded` first (last 20 kept), and offers Undo.
- Files that still contain conflict markers cannot be staged.
- Never touches your global Git configuration or credentials, and never contacts a remote on its own. The first push of
  a branch, or switching to a remote one, lets Git record its upstream in that repository's `.git\config`.

Repositories can define hooks and filters that Git runs. As with Git itself, only open repositories you trust.

## Command line and coding agents

`bgit.exe`, in the same folder, runs the same code as the app. Add the folder to your `PATH`, or type the full path.
Add `--json` for machine-readable output.

```powershell
bgit status
bgit hunks src/cache.rs
bgit stage src/cache.rs --hunk <id>
bgit commit -m "Bound the cache"
bgit switch my-feature --stash
```

Run `bgit help` for every command. Exit codes: 0 done, 1 failed, 2 bad usage.

`bgit mcp` is a local [Model Context Protocol](https://modelcontextprotocol.io) server over stdio. In your
agent's MCP configuration, with your own two paths:

```json
{
  "mcpServers": {
    "bloodgit": {
      "command": "C:\\Tools\\BloodGit\\bgit.exe",
      "args": ["-C", "C:\\path\\to\\repo", "mcp"]
    }
  }
}
```

Tools: `status`, `diff`, `hunks`, `stage`, `unstage`, `commit`, `log`, `show`, `branches`, `switch`. The server is
bound to one repository and has no tool to push, discard or force. Add `--read-only` to remove every tool that writes.

## Measurements

Both apps on the same Windows 11 PC and repositories, with the same clicks. Medians of 5 runs,
alternating between the apps, 26 December 2026. "Small" is a demo repository with a handful of files; "large" has 20,000
files and 50,000 commits. An operation ends when the window's picture stops changing.

| | BloodGit 0.1.0 | GitHub Desktop 4.0.1 |
|---|---|---|
| Download | 0.8 MB | 289 MB |
| Installed size | 1.3 MB, plus Git (354 MB) | 1,014 MB, includes Git |
| Private memory after launch, small | 7 MB | 324 MB |
| Private memory after the operations below, large | 10 MB | 366 MB |
| Changes shown after launch, small / large | 0.23 / 0.65 s | 1.53 / 2.09 s |
| Show a file's diff, small / large | 0.08 / 0.09 s | 0.35 / 0.33 s |
| Open history, small / large | 0.16 / 0.18 s | **0.12** / 0.23 s |
| Commit everything, small / large | 0.42 / 1.36 s | 0.81 / 1.65 s |
| Switch branch, small / large | 0.38 / 1.46 s | 3.01 / 4.66 s |

GitHub Desktop is quicker at opening history in a small repository. It also does far more: GitHub accounts,
pull requests, cloning, merging. Part of its branch switch goes to updating submodules, which BloodGit does not do.

BloodGit's memory grows with use: scrolling through all 50,000 commits took an earlier build to 43.5 MB. The Git processes
it starts are not counted. These are results from one computer with synthetic repositories; yours will differ.
[docs/BENCHMARKS.md](docs/BENCHMARKS.md) has the method, ranges and caveats, and
[launch/benchmarks.json](launch/benchmarks.json) every run.

## Limitations

- No merge, rebase or conflict editor: use your editor or Git, then finish the commit here.
- No clone, pull requests, issues, sign-in, submodule, LFS or worktree management.
- Hunk and line staging covers modified text files, not new, deleted or renamed ones.
- **Not usable with a screen reader**: the interface is custom-drawn and only its text fields are exposed.
  The daily workflow has keyboard shortcuts, but this is the main gap to close.
- English only. Colour emoji are drawn in one colour.
- SSH keys with a passphrase need an agent; there is no terminal to prompt in.
- 64-bit Intel/AMD only. ARM64 is untested.

## Build and test

Needs Rust 1.82+ with the MSVC toolchain and the Windows SDK.

```powershell
cargo build --release
cargo test
powershell -File tools\package.ps1
```

The first build downloads the crates; `package.ps1` then works offline. Tests create throwaway repositories under
`target` with their own Git configuration. The interface tests drive the real window without taking focus.

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains the design, including why this is Rust and not Blood.

## License

[MIT](LICENSE). Not affiliated with GitHub or the Git project. Third-party code: [THIRD-PARTY.md](THIRD-PARTY.md).
