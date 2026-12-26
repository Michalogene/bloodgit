//! bgit: BloodGit's workflows on the command line, and an MCP server for coding agents.

use bloodgit_core::json::{obj, Json};
use bloodgit_core::{mcp, Error, Git, Repo};
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
bgit - BloodGit on the command line

Usage: bgit [-C <folder>] [--json] <command>

  status                          Branch and changed files
  diff [--staged] [<path>...]     Unified diff of tracked changes
  hunks [--staged] <path>         Hunks of one file, with ids
  stage <path>... | --all         Stage files
  stage <path> --hunk <id>...     Stage parts of one file
  unstage <path>... | --all       Unstage files (--hunk works too)
  commit -m <message> [--amend]   Commit what is staged (-m - reads stdin)
  log [-n <count>] [--skip <n>] [<rev>]
  show <rev>                      Message, files and patch of a commit
  branches                        Local and remote branches
  switch <branch>                 Switch without overwriting local edits
      --create                    Make the branch first
      --stash                     Put local edits aside first
  fetch | pull | push             Contact the remote (pull only fast-forwards;
                                  push never forces)
  open                            Open the BloodGit app here
  mcp [--read-only]               MCP server on stdio, limited to this repository

Paths are relative to the repository root. Exit codes: 0 done, 1 failed, 2 bad usage.
";

/// Pretty text goes to a closed pipe when used with `head`; that is not an error.
fn out(s: &str) {
    let _ = std::io::stdout().write_all(s.as_bytes());
}

fn usage(msg: &str) -> ExitCode {
    eprintln!("bgit: {msg}\nRun \"bgit help\" for usage.");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = Vec::new();
    for a in std::env::args_os().skip(1) {
        match a.into_string() {
            Ok(a) => args.push(a),
            Err(_) => return usage("arguments must be valid Unicode"),
        }
    }
    let mut dir = PathBuf::from(".");
    let mut json = false;
    let mut cmd = String::new();
    let (mut words, mut hunks): (Vec<String>, Vec<String>) = Default::default();
    let mut message: Option<String> = None;
    let (mut limit, mut skip) = (None, None);
    let mut flags: Vec<&'static str> = Vec::new();
    const FLAGS: [&str; 7] = ["--staged", "--all", "--amend", "--create", "--stash", "--read-only", "--cached"];

    let mut it = args.into_iter();
    let mut literal = false;
    while let Some(a) = it.next() {
        macro_rules! value {
            () => {
                match it.next() {
                    Some(v) => v,
                    None => return usage(&format!("{a} needs a value")),
                }
            };
        }
        if literal || !a.starts_with('-') || a == "-" {
            if cmd.is_empty() {
                cmd = a
            } else {
                words.push(a)
            }
            continue;
        }
        match a.as_str() {
            "--" => literal = true,
            "-C" | "--repo" => dir = value!().into(),
            "--json" => json = true,
            "-m" | "--message" => message = Some(value!()),
            "--hunk" => hunks.push(value!()),
            "-n" | "--limit" | "--skip" => {
                let Ok(n) = value!().parse::<usize>() else { return usage(&format!("{a} needs a number")) };
                if a == "--skip" {
                    skip = Some(n)
                } else {
                    limit = Some(n)
                }
            }
            "-A" => flags.push("--all"),
            "-c" => flags.push("--create"),
            "-h" | "--help" => cmd = "help".into(),
            "-V" | "--version" => cmd = "version".into(),
            _ => match FLAGS.iter().find(|f| **f == a) {
                Some(f) => flags.push(f),
                None => return usage(&format!("unknown option {a}")),
            },
        }
    }
    let has = |f: &str| flags.contains(&f);
    let staged = has("--staged") || has("--cached");

    match cmd.as_str() {
        "" | "help" => {
            out(HELP);
            return ExitCode::from(if cmd.is_empty() { 2 } else { 0 });
        }
        "version" => {
            let git = Git::locate().and_then(|g| g.version()).unwrap_or_else(|_| "not found".into());
            out(&format!("bgit {} (git {git})\n", env!("CARGO_PKG_VERSION")));
            return ExitCode::SUCCESS;
        }
        "mcp" => {
            let repo = std::path::absolute(&dir).unwrap_or(dir);
            let s = mcp::Server { repo, read_only: has("--read-only") };
            return match s.serve(std::io::stdin().lock(), std::io::stdout().lock()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::from(1),
            };
        }
        _ => {}
    }

    // Everything else maps onto one shared operation.
    let list = |w: &[String]| -> Json { w.iter().map(String::as_str).collect() };
    let mut f: Vec<(String, Json)> = Vec::new();
    let mut put = |k: &str, v: Json| f.push((k.to_string(), v));
    let one = words.len() == 1;
    match cmd.as_str() {
        "status" | "branches" | "fetch" | "pull" | "push" | "open" if words.is_empty() => {}
        "diff" => {
            put("staged", staged.into());
            put("paths", list(&words));
            put("max_bytes", (usize::MAX as f64).into());
        }
        "hunks" if one => {
            put("path", words[0].as_str().into());
            put("staged", staged.into());
        }
        "stage" | "unstage" if has("--all") && words.is_empty() && hunks.is_empty() => put("all", true.into()),
        "stage" | "unstage" if !hunks.is_empty() && one && !has("--all") => {
            put("path", words[0].as_str().into());
            put("hunks", list(&hunks));
        }
        "stage" | "unstage" if hunks.is_empty() && !words.is_empty() && !has("--all") => put("paths", list(&words)),
        "commit" if words.is_empty() => {
            let Some(mut m) = message else { return usage("commit needs -m <message>") };
            if m == "-" {
                m.clear();
                if std::io::Read::read_to_string(&mut std::io::stdin(), &mut m).is_err() {
                    return usage("the message on stdin is not valid UTF-8");
                }
            }
            put("message", m.into());
            put("amend", has("--amend").into());
        }
        "log" if words.len() <= 1 => {
            put("limit", limit.unwrap_or(20).into());
            put("skip", skip.unwrap_or(0).into());
            if one {
                put("rev", words[0].as_str().into());
            }
        }
        "show" if one => {
            put("rev", words[0].as_str().into());
            put("max_bytes", (usize::MAX as f64).into());
        }
        "switch" if one => {
            put("branch", words[0].as_str().into());
            put("create", has("--create").into());
            put("stash", has("--stash").into());
        }
        c if [
            "status", "branches", "fetch", "pull", "push", "open", "hunks", "stage", "unstage", "commit", "log",
            "show", "switch",
        ]
        .contains(&c) =>
        {
            return usage(&format!("wrong arguments for {c}"));
        }
        c => return usage(&format!("unknown command \"{c}\"")),
    }

    let result = Git::locate().and_then(|g| Repo::open(&g, &dir)).and_then(|repo| match cmd.as_str() {
        "fetch" => repo.fetch().map(|_| obj([("fetched", true.into())])),
        "pull" => repo.pull().map(|_| obj([("pulled", true.into())])),
        "push" => repo.push().map(|to| obj([("pushed_to", to.into())])),
        "open" => open_app(&repo).map(|_| obj([("opened", true.into())])),
        c => mcp::call(&repo, c, &Json::Obj(f)),
    });
    match result {
        Ok(v) if json => out(&format!("{v}\n")),
        Ok(v) => out(&pretty(&cmd, &v)),
        Err(e) => {
            if json {
                out(&format!("{}\n", obj([("error", e.to_string().into())])));
            } else {
                eprintln!("bgit: {e}");
            }
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

fn open_app(repo: &Repo) -> Result<(), Error> {
    let app = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("bloodgit.exe")))
        .filter(|p| p.is_file())
        .ok_or_else(|| Error::Refused("bloodgit.exe is not next to bgit.exe.".into()))?;
    std::process::Command::new(app)
        .arg(&repo.root)
        .spawn()
        .map(drop)
        .map_err(|e| Error::Refused(format!("Could not start BloodGit: {e}")))
}

fn pretty(cmd: &str, v: &Json) -> String {
    let s = |v: &Json, k: &str| v.get(k).and_then(Json::str).unwrap_or("").to_string();
    let n = |v: &Json, k: &str| v.get(k).and_then(Json::num).unwrap_or(0.0) as usize;
    let list = |v: &Json, k: &str| v.get(k).and_then(Json::arr).unwrap_or(&[]).to_vec();
    let mut t = String::new();
    match cmd {
        "status" | "stage" | "unstage" => {
            let branch = match (s(v, "branch"), s(v, "head")) {
                (b, _) if !b.is_empty() => b,
                (_, h) => format!("detached at {}", h.get(..7).unwrap_or("?")),
            };
            t += &format!("On {branch}");
            if !s(v, "upstream").is_empty() {
                t += &format!(" (upstream {}, ahead {}, behind {})", s(v, "upstream"), n(v, "ahead"), n(v, "behind"));
            }
            t.push('\n');
            if !s(v, "in_progress").is_empty() {
                t += &format!("Unfinished {}\n", s(v, "in_progress"));
            }
            let files = list(v, "files");
            for (title, key) in [("Staged", "staged"), ("Not staged", "unstaged")] {
                let rows: Vec<_> = files.iter().filter(|f| !s(f, key).is_empty()).collect();
                if !rows.is_empty() {
                    t += &format!("\n{title}:\n");
                    for f in rows {
                        t += &format!("  {:<12} {}\n", s(f, key), s(f, "path"));
                    }
                }
            }
            if files.is_empty() {
                t += "Nothing to commit\n";
            }
        }
        "diff" => t = s(v, "patch"),
        "hunks" => {
            for h in list(v, "hunks") {
                t += &format!("hunk {} (line {})\n{}\n\n", s(&h, "id"), n(&h, "new_start"), s(&h, "text"));
            }
        }
        "commit" => t = format!("{} {}\n", &s(v, "hash")[..7], s(v, "subject")),
        "log" => {
            for c in list(v, "commits") {
                t += &format!(
                    "{} {}  {} ({})\n",
                    s(&c, "hash").get(..7).unwrap_or(""),
                    &s(&c, "date")[..10],
                    s(&c, "subject"),
                    s(&c, "author")
                );
            }
        }
        "show" => {
            let c = v.get("commit").cloned().unwrap_or(Json::Null);
            t = format!(
                "commit {}\n{} <{}>\n{}\n\n{}\n\n",
                s(&c, "hash"),
                s(&c, "author"),
                s(&c, "email"),
                s(&c, "date"),
                s(v, "message")
            );
            for f in list(v, "files") {
                t += &format!("  {:<12} {}\n", s(&f, "status"), s(&f, "path"));
            }
            t += &format!("\n{}", s(v, "patch"));
        }
        "branches" => {
            for b in list(v, "branches") {
                let mark = if b.get("current").and_then(Json::bool) == Some(true) { '*' } else { ' ' };
                t += &format!("{mark} {:<32} {}  {}\n", s(&b, "name"), &s(&b, "last_commit")[..10], s(&b, "subject"));
            }
        }
        "switch" => t = format!("Now on {}\n", s(v, "branch")),
        "push" => t = format!("Pushed to {}\n", s(v, "pushed_to")),
        "fetch" => t = "Fetched\n".into(),
        "pull" => t = "Up to date with the upstream\n".into(),
        _ => {}
    }
    t
}
