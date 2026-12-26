//! Agent-facing operations and the MCP stdio server.
//!
//! `bgit --json` and the MCP tools go through [`call`], so both return the same data and obey
//! the same rules. There is deliberately no tool for discarding, forcing or contacting a remote.

use crate::git::{Error, Git, Repo, Result};
use crate::json::{obj, Json};
use crate::ops::*;
use crate::util::date;
use std::io::{BufRead, Write};
use std::path::PathBuf;

const DEFAULT_TEXT: usize = 64 * 1024;

pub struct Tool {
    pub name: &'static str,
    pub writes: bool,
    pub about: &'static str,
    /// JSON Schema for the arguments.
    schema: &'static str,
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "status",
        writes: false,
        about: "Current branch, upstream distance, unfinished operations, and every staged, changed, untracked or conflicted file.",
        schema: r#"{"type":"object","properties":{}}"#,
    },
    Tool {
        name: "diff",
        writes: false,
        about: "Unified diff of tracked changes. Shows unstaged changes, or staged ones when staged is true. Untracked files are listed by status, not here.",
        schema: r#"{"type":"object","properties":{"staged":{"type":"boolean"},"paths":{"type":"array","items":{"type":"string"},"description":"Limit to these repository-relative files or folders."},"max_bytes":{"type":"integer","description":"Cut the text at this size. Default 65536."}}}"#,
    },
    Tool {
        name: "hunks",
        writes: false,
        about: "The hunks of one changed file, each with an id that stage or unstage accepts. Use it to build focused commits from part of a file.",
        schema: r#"{"type":"object","properties":{"path":{"type":"string"},"staged":{"type":"boolean"}},"required":["path"]}"#,
    },
    Tool {
        name: "stage",
        writes: true,
        about: "Stage whole files (paths), everything (all), or parts of one file (path and hunks). Returns the new status.",
        schema: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"}},"all":{"type":"boolean"},"path":{"type":"string"},"hunks":{"type":"array","items":{"type":"string"}}}}"#,
    },
    Tool {
        name: "unstage",
        writes: true,
        about: "Remove files or hunks from the index. Working files are not changed. Returns the new status.",
        schema: r#"{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"}},"all":{"type":"boolean"},"path":{"type":"string"},"hunks":{"type":"array","items":{"type":"string"}}}}"#,
    },
    Tool {
        name: "commit",
        writes: true,
        about: "Commit what is staged. Hooks run as usual. Amending is refused once the last commit is on a remote.",
        schema: r#"{"type":"object","properties":{"message":{"type":"string"},"amend":{"type":"boolean"}},"required":["message"]}"#,
    },
    Tool {
        name: "log",
        writes: false,
        about: "Commit history, newest first.",
        schema: r#"{"type":"object","properties":{"limit":{"type":"integer","description":"Default 20, at most 1000."},"skip":{"type":"integer"},"rev":{"type":"string","description":"Branch, tag or commit to start from. Default HEAD."}}}"#,
    },
    Tool {
        name: "show",
        writes: false,
        about: "One commit: full message, changed files and patch. Merges are compared with their first parent.",
        schema: r#"{"type":"object","properties":{"rev":{"type":"string"},"max_bytes":{"type":"integer","description":"Cut the patch at this size. Default 65536."}},"required":["rev"]}"#,
    },
    Tool {
        name: "branches",
        writes: false,
        about: "Local and remote-tracking branches, most recently used first.",
        schema: r#"{"type":"object","properties":{}}"#,
    },
    Tool {
        name: "switch",
        writes: true,
        about: "Switch branch without forcing. If local edits would be overwritten nothing changes and an error is returned; set stash to put them aside first. Set create to make a new branch at HEAD.",
        schema: r#"{"type":"object","properties":{"branch":{"type":"string"},"create":{"type":"boolean"},"stash":{"type":"boolean"}},"required":["branch"]}"#,
    },
];

fn strings(v: Option<&Json>, name: &str) -> Result<Vec<String>> {
    let Some(v) = v else { return Ok(Vec::new()) };
    v.arr()
        .and_then(|a| a.iter().map(|s| s.str().map(str::to_string)).collect())
        .ok_or_else(|| Error::Refused(format!("{name} must be a list of strings.")))
}

fn text(v: &Json, name: &str) -> Result<String> {
    v.get(name).and_then(Json::str).map(str::to_string).ok_or_else(|| Error::Refused(format!("{name} is required.")))
}

fn flag(v: &Json, name: &str) -> bool {
    v.get(name).and_then(Json::bool).unwrap_or(false)
}

fn count(v: &Json, name: &str, default: usize, max: usize) -> usize {
    v.get(name).and_then(Json::num).map_or(default, |n| (n.max(0.0) as usize).min(max))
}

/// Runs one operation by name.
pub fn call(repo: &Repo, name: &str, args: &Json) -> Result<Json> {
    match name {
        "status" => Ok(status_json(repo, &repo.status()?)),
        "diff" => {
            let paths = strings(args.get("paths"), "paths")?;
            let (patch, truncated) =
                repo.raw_diff(flag(args, "staged"), &paths, count(args, "max_bytes", DEFAULT_TEXT, usize::MAX))?;
            Ok(obj([("patch", patch.into()), ("truncated", truncated.into())]))
        }
        "hunks" => {
            let path = text(args, "path")?;
            let staged = flag(args, "staged");
            let f = repo.entry(&path)?;
            let d = repo.file_diff(&f, staged, &|| false)?;
            if !d.partial {
                return Err(Error::Refused(format!(
                    "{path} has no separately stageable hunks. Stage or unstage the whole file."
                )));
            }
            let hunks: Json = (0..d.hunks.len())
                .map(|i| {
                    let h = d.hunks[i];
                    let body: Vec<String> = (h.start + 1..h.end)
                        .map(|l| {
                            let mark = match d.lines[l].kind {
                                crate::LineKind::Add => "+",
                                crate::LineKind::Del => "-",
                                crate::LineKind::Context => " ",
                                _ => "",
                            };
                            format!("{mark}{}", d.text(l))
                        })
                        .collect();
                    obj([
                        ("id", d.hunk_id(i).into()),
                        ("old_start", h.old_start.into()),
                        ("new_start", h.new_start.into()),
                        ("text", body.join("\n").into()),
                    ])
                })
                .collect();
            Ok(obj([("path", path.into()), ("staged", staged.into()), ("hunks", hunks)]))
        }
        "stage" | "unstage" => {
            let undo = name == "unstage";
            let paths = strings(args.get("paths"), "paths")?;
            let hunks = strings(args.get("hunks"), "hunks")?;
            if flag(args, "all") {
                if undo {
                    repo.unstage_all()?
                } else {
                    repo.stage_all()?
                }
            } else if !hunks.is_empty() {
                repo.apply_hunks(&text(args, "path")?, undo, &hunks)?;
            } else {
                let mut all = paths;
                all.extend(args.get("path").and_then(Json::str).map(str::to_string));
                if undo {
                    repo.unstage(&all)?
                } else {
                    repo.stage(&all)?
                }
            }
            Ok(status_json(repo, &repo.status()?))
        }
        "commit" => {
            let c = repo.commit(&text(args, "message")?, flag(args, "amend"))?;
            Ok(commit_json(&c))
        }
        "log" => {
            let rev = args.get("rev").and_then(Json::str);
            let l = repo.log(rev, count(args, "skip", 0, usize::MAX), count(args, "limit", 20, 1000))?;
            Ok(obj([("commits", l.iter().map(commit_json).collect())]))
        }
        "show" => {
            let c = repo.commit_info(&text(args, "rev")?)?;
            let max = count(args, "max_bytes", DEFAULT_TEXT, usize::MAX);
            // Three separate reads; side by side they take as long as one.
            let (files, message, patch) = std::thread::scope(|s| {
                let files = s.spawn(|| repo.commit_files(&c));
                let message = s.spawn(|| repo.message(&c.hash));
                let patch = repo.raw_commit_diff(&c, max);
                (files.join().unwrap_or(Err(Error::Cancelled)), message.join().unwrap_or(Err(Error::Cancelled)), patch)
            });
            let (patch, truncated) = patch?;
            let files: Json = files?
                .into_iter()
                .map(|f| {
                    obj([
                        ("path", f.path.into()),
                        ("status", status_word(f.letter).into()),
                        ("previous_path", f.orig.into()),
                    ])
                })
                .collect();
            Ok(obj([
                ("commit", commit_json(&c)),
                ("message", message?.into()),
                ("files", files),
                ("patch", patch.into()),
                ("truncated", truncated.into()),
            ]))
        }
        "branches" => {
            let b: Json = repo
                .branches()?
                .into_iter()
                .map(|b| {
                    obj([
                        ("name", b.name.into()),
                        ("current", b.current.into()),
                        ("remote", b.remote.into()),
                        ("upstream", b.upstream.into()),
                        ("last_commit", date(b.time).into()),
                        ("subject", b.subject.into()),
                    ])
                })
                .collect();
            Ok(obj([("branches", b)]))
        }
        "switch" => {
            let branch = text(args, "branch")?;
            let now = if flag(args, "create") {
                repo.create_branch(&branch)?;
                branch
            } else if flag(args, "stash") {
                repo.stash_and_switch(&branch)?
            } else {
                repo.switch(&branch)?
            };
            Ok(obj([("branch", now.into()), ("status", status_json(repo, &repo.status()?))]))
        }
        _ => Err(Error::Refused(format!("Unknown operation \"{name}\"."))),
    }
}

fn status_json(repo: &Repo, s: &Status) -> Json {
    let files: Json = s
        .files
        .iter()
        .map(|f| {
            obj([
                ("path", f.path.as_str().into()),
                ("staged", if f.staged() { status_word(f.letter(true)).into() } else { Json::Null }),
                ("unstaged", if f.unstaged() { status_word(f.letter(false)).into() } else { Json::Null }),
                ("previous_path", f.orig.as_deref().into()),
            ])
        })
        .collect();
    obj([
        ("root", repo.root.display().to_string().into()),
        ("branch", s.branch.as_deref().into()),
        ("head", s.head.as_deref().into()),
        ("upstream", s.upstream.as_deref().into()),
        ("ahead", s.ahead.into()),
        ("behind", s.behind.into()),
        ("in_progress", s.in_progress.into()),
        ("staged_count", s.staged().into()),
        ("unstaged_count", s.unstaged().into()),
        ("conflicts", s.conflicts().into()),
        ("stashes", s.stashes.into()),
        ("files", files),
    ])
}

pub fn commit_json(c: &Commit) -> Json {
    obj([
        ("hash", c.hash.as_str().into()),
        ("subject", c.subject.as_str().into()),
        ("author", c.author.as_str().into()),
        ("email", c.email.as_str().into()),
        ("date", date(c.time).into()),
        ("refs", c.refs.iter().map(String::as_str).collect()),
        ("parents", c.parents.iter().map(String::as_str).collect()),
    ])
}

// ------------------------------------------------------------------------ MCP

const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub struct Server {
    /// The one repository this server may touch.
    pub repo: PathBuf,
    pub read_only: bool,
}

impl Server {
    /// Serves newline-delimited JSON-RPC until the client closes the stream.
    pub fn serve(&self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.split(b'\n') {
            let line = line?;
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            if let Some(reply) = self.handle(&String::from_utf8_lossy(&line)) {
                writeln!(output, "{reply}")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    pub fn handle(&self, line: &str) -> Option<Json> {
        let fail = |id: Json, code: i32, msg: String| {
            Some(obj([
                ("jsonrpc", "2.0".into()),
                ("id", id),
                ("error", obj([("code", code.into()), ("message", msg.into())])),
            ]))
        };
        let req = match Json::parse(line) {
            Ok(r) => r,
            Err(e) => return fail(Json::Null, -32700, format!("Invalid JSON: {e}")),
        };
        let id = req.get("id").cloned();
        let Some(method) = req.get("method").and_then(Json::str) else {
            return fail(id.unwrap_or(Json::Null), -32600, "Missing method".into());
        };
        let id = id?; // notifications get no reply
        let empty = Json::Obj(Vec::new());
        let params = req.get("params").unwrap_or(&empty);
        let result = match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Json::str).unwrap_or("");
                let version = PROTOCOLS.iter().find(|p| **p == asked).unwrap_or(&PROTOCOLS[0]);
                obj([
                    ("protocolVersion", (*version).into()),
                    ("capabilities", obj([("tools", obj([]))])),
                    (
                        "serverInfo",
                        obj([("name", "bloodgit".into()), ("version", env!("CARGO_PKG_VERSION").into())]),
                    ),
                    (
                        "instructions",
                        "Local Git workflows for one repository. Check status and diff before staging, stage only what belongs together, and use hunks to split a file across commits. Nothing here pushes, forces or discards.".into(),
                    ),
                ])
            }
            "ping" => obj([]),
            "tools/list" => obj([("tools", self.tools())]),
            "tools/call" => {
                let name = params.get("name").and_then(Json::str).unwrap_or("");
                let Some(tool) = TOOLS.iter().find(|t| t.name == name) else {
                    return fail(id, -32602, format!("Unknown tool \"{name}\""));
                };
                match self.run(tool, params.get("arguments").unwrap_or(&empty)) {
                    Ok(v) => obj([
                        ("content", Json::Arr(vec![obj([("type", "text".into()), ("text", v.to_string().into())])])),
                        ("structuredContent", v),
                        ("isError", false.into()),
                    ]),
                    Err(e) => obj([
                        ("content", Json::Arr(vec![obj([("type", "text".into()), ("text", e.to_string().into())])])),
                        ("isError", true.into()),
                    ]),
                }
            }
            _ => return fail(id, -32601, format!("Unknown method \"{method}\"")),
        };
        Some(obj([("jsonrpc", "2.0".into()), ("id", id), ("result", result)]))
    }

    fn run(&self, tool: &Tool, args: &Json) -> Result<Json> {
        if self.read_only && tool.writes {
            return Err(Error::Refused(format!("{} is disabled: this server is read-only.", tool.name)));
        }
        let repo = Repo::open(&Git::locate()?, &self.repo)?;
        call(&repo, tool.name, args)
    }

    fn tools(&self) -> Json {
        TOOLS
            .iter()
            .filter(|t| !(self.read_only && t.writes))
            .map(|t| {
                obj([
                    ("name", t.name.into()),
                    ("description", t.about.into()),
                    ("inputSchema", Json::parse(t.schema).unwrap_or(Json::Null)),
                    (
                        "annotations",
                        obj([
                            ("readOnlyHint", (!t.writes).into()),
                            ("destructiveHint", false.into()),
                            ("openWorldHint", false.into()),
                        ]),
                    ),
                ])
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(read_only: bool) -> Server {
        Server { repo: "Z:\\missing".into(), read_only }
    }

    #[test]
    fn handshake_and_errors() {
        let s = server(false);
        let r = s
            .handle(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#)
            .unwrap();
        assert_eq!(r.get("result").unwrap().get("protocolVersion").unwrap().str(), Some("2025-06-18"));
        assert!(s.handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        let code = |l: &str| s.handle(l).unwrap().get("error").unwrap().get("code").unwrap().num();
        assert_eq!(code("{oops"), Some(-32700.0));
        assert_eq!(code(r#"{"id":1,"method":"nope"}"#), Some(-32601.0));
        assert_eq!(code(r#"{"id":1,"method":"tools/call","params":{"name":"push"}}"#), Some(-32602.0));
    }

    #[test]
    fn read_only_hides_and_blocks_writes() {
        let s = server(true);
        let l = s.handle(r#"{"id":"a","method":"tools/list"}"#).unwrap().to_string();
        assert!(l.contains("\"status\"") && !l.contains("\"commit\""));
        let r = s
            .handle(r#"{"id":2,"method":"tools/call","params":{"name":"commit","arguments":{"message":"x"}}}"#)
            .unwrap();
        assert_eq!(r.get("result").unwrap().get("isError").unwrap().bool(), Some(true));
    }

    #[test]
    fn schemas_are_valid_json() {
        for t in TOOLS {
            assert!(Json::parse(t.schema).is_ok(), "{}", t.name);
        }
    }
}
