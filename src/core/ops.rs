//! The Git workflows BloodGit offers. Nothing here forces, rewrites pushed history, or
//! contacts a remote unless the caller asks for fetch, pull or push by name.

use crate::diff::Diff;
use crate::git::{native, Error, Repo, Result};
use std::path::{Path, PathBuf};

/// Diffs beyond this size are cut off; nobody reviews 16 MB of text by eye.
pub const DIFF_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileEntry {
    /// Repository-relative path with forward slashes, as Git prints it.
    pub path: String,
    /// Previous path of a rename or copy.
    pub orig: Option<String>,
    /// Status in the index and in the working tree, `.` when unchanged, `?` when untracked.
    pub index: u8,
    pub work: u8,
    pub conflict: bool,
    pub submodule: bool,
}

impl FileEntry {
    pub fn staged(&self) -> bool {
        !self.conflict && self.index != b'.' && self.index != b'?'
    }
    pub fn unstaged(&self) -> bool {
        self.conflict || self.work != b'.'
    }
    pub fn untracked(&self) -> bool {
        self.index == b'?'
    }
    pub fn letter(&self, staged: bool) -> char {
        if self.conflict {
            '!'
        } else if staged {
            self.index as char
        } else {
            self.work as char
        }
    }
}

pub fn status_word(letter: char) -> &'static str {
    match letter {
        'M' => "modified",
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'T' => "type changed",
        '?' => "untracked",
        '!' => "conflicted",
        _ => "changed",
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// Current branch, or None when HEAD is detached.
    pub branch: Option<String>,
    /// HEAD commit, or None before the first commit.
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub stashes: u32,
    pub files: Vec<FileEntry>,
    /// "merge", "rebase"... when one is unfinished.
    pub in_progress: Option<&'static str>,
}

impl Status {
    pub fn staged(&self) -> usize {
        self.files.iter().filter(|f| f.staged()).count()
    }
    pub fn unstaged(&self) -> usize {
        self.files.iter().filter(|f| f.unstaged()).count()
    }
    pub fn conflicts(&self) -> usize {
        self.files.iter().filter(|f| f.conflict).count()
    }
    pub fn head_label(&self) -> String {
        match (&self.branch, &self.head) {
            (Some(b), _) => b.clone(),
            (None, Some(h)) => format!("detached at {}", &h[..h.len().min(7)]),
            _ => "no branch".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    /// Branches and tags pointing here, e.g. `HEAD -> main`, `tag: v1`.
    pub refs: Vec<String>,
    pub subject: String,
}

impl Commit {
    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommitFile {
    pub path: String,
    pub orig: Option<String>,
    pub letter: char,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub upstream: Option<String>,
    pub time: i64,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stash {
    pub index: usize,
    pub message: String,
}

const STASH_TAG: &str = "BloodGit: ";
const LOG_FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s";
const DIFF_FLAGS: [&str; 7] =
    ["--no-ext-diff", "--no-textconv", "--no-color", "--submodule=short", "--src-prefix=a/", "--dst-prefix=b/", "-U3"];

fn never() -> bool {
    false
}

/// Joins paths with NUL for --pathspec-from-file, so any number of files and any file name works.
fn pathspec(paths: &[String]) -> Result<Vec<u8>> {
    if paths.is_empty() {
        return Err(Error::Refused("No files were given.".into()));
    }
    let mut v = Vec::new();
    for p in paths {
        if p.is_empty() || p.contains('\0') {
            return Err(Error::Refused("A file path is empty or invalid.".into()));
        }
        v.extend_from_slice(p.replace('\\', "/").as_bytes());
        v.push(0);
    }
    Ok(v)
}

const FROM_STDIN: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];

impl Repo {
    // ---------------------------------------------------------------- reading

    pub fn status(&self) -> Result<Status> {
        let out = self
            .read(&[
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--show-stash",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ])?
            .ok()?;
        let mut s = parse_status(&out.stdout);
        s.in_progress = self.in_progress();
        Ok(s)
    }

    fn in_progress(&self) -> Option<&'static str> {
        [
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase"),
            ("MERGE_HEAD", "merge"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
            ("BISECT_LOG", "bisect"),
        ]
        .into_iter()
        .find(|(f, _)| self.git_dir.join(f).exists())
        .map(|(_, n)| n)
    }

    /// Message Git prepared for the pending merge, cherry-pick or revert.
    pub fn prepared_message(&self) -> Option<String> {
        let t = std::fs::read_to_string(self.git_dir.join("MERGE_MSG")).ok()?;
        let t: Vec<&str> = t.lines().filter(|l| !l.starts_with('#')).collect();
        let t = t.join("\n").trim().to_string();
        (!t.is_empty()).then_some(t)
    }

    /// Diff of one file: index against HEAD when `staged`, else working tree against index.
    pub fn file_diff(&self, f: &FileEntry, staged: bool, cancelled: &dyn Fn() -> bool) -> Result<Diff> {
        if f.untracked() && !staged {
            return self.new_file_diff(&f.path);
        }
        let mut args = vec!["diff"];
        args.extend(DIFF_FLAGS);
        if f.conflict {
            // Against our side: shows the conflict markers and everything the merge brought in.
            args.push("--ours");
        } else if staged {
            args.extend(["--cached", "-M"]);
        }
        args.push("--");
        args.push(&f.path);
        if staged {
            args.extend(f.orig.as_deref());
        }
        let out = self.read_limited(&args, DIFF_LIMIT, cancelled)?.ok()?;
        let mut d = Diff::parse(out.stdout, out.truncated);
        d.partial &= !f.conflict && !f.submodule;
        Ok(d)
    }

    fn new_file_diff(&self, rel: &str) -> Result<Diff> {
        use std::io::Read;
        if rel.ends_with('/') {
            return Ok(Diff::note("This folder is a separate Git repository."));
        }
        let path = self.path_of(rel);
        let err = |e: std::io::Error| Error::Refused(format!("Could not read {rel}: {e}"));
        let meta = std::fs::symlink_metadata(&path).map_err(err)?;
        if meta.is_symlink() {
            let to = std::fs::read_link(&path).map_err(err)?;
            return Ok(Diff::note(format!("Symbolic link to {}", to.display())));
        }
        let mut data = Vec::new();
        std::fs::File::open(&path).and_then(|f| f.take(DIFF_LIMIT as u64).read_to_end(&mut data)).map_err(err)?;
        Ok(Diff::from_new_file(&data, meta.len() > DIFF_LIMIT as u64))
    }

    /// Commits reachable from `rev` (HEAD when None), newest first.
    pub fn log(&self, rev: Option<&str>, skip: usize, count: usize) -> Result<Vec<Commit>> {
        let rev = match rev {
            Some(r) => self.resolve(r)?,
            None => "HEAD".into(),
        };
        let (skip, count) = (format!("--skip={skip}"), format!("--max-count={count}"));
        let out = self.read(&[
            "log",
            "-z",
            "--no-show-signature",
            "--decorate=short",
            LOG_FORMAT,
            &skip,
            &count,
            &rev,
            "--",
        ])?;
        if out.code != 0 {
            let m = out.message();
            // A repository without commits has an empty history, which is not a failure.
            if self.read(&["rev-parse", "--verify", "-q", "HEAD"])?.code != 0 {
                return Ok(Vec::new());
            }
            return Err(Error::Git(m));
        }
        Ok(parse_log(&out.stdout))
    }

    /// Turns a user-supplied revision into a commit hash. Options cannot sneak through.
    pub fn resolve(&self, rev: &str) -> Result<String> {
        if rev.is_empty() || rev.starts_with('-') || rev.contains('\0') {
            return Err(Error::Refused(format!("\"{rev}\" is not a valid revision.")));
        }
        let spec = format!("{rev}^{{commit}}");
        let out = self.read(&["rev-parse", "--verify", "-q", &spec])?;
        if out.code != 0 {
            return Err(Error::Refused(format!("No commit matches \"{rev}\".")));
        }
        Ok(out.text().trim().to_string())
    }

    pub fn commit_info(&self, rev: &str) -> Result<Commit> {
        self.log(Some(rev), 0, 1)?.pop().ok_or_else(|| Error::Refused(format!("No commit matches \"{rev}\".")))
    }

    /// Full commit message.
    pub fn message(&self, hash: &str) -> Result<String> {
        let out = self.read(&["log", "-1", "--no-show-signature", "--format=%B", hash, "--"])?.ok()?;
        Ok(out.text().trim().to_string())
    }

    /// Files a commit changed. Merges are compared with their first parent.
    pub fn commit_files(&self, c: &Commit) -> Result<Vec<CommitFile>> {
        let mut args = vec!["diff-tree", "-r", "-M", "-z", "--name-status", "--no-commit-id"];
        push_range(&mut args, c);
        Ok(parse_name_status(&self.read(&args)?.ok()?.stdout))
    }

    pub fn commit_diff(&self, c: &Commit, f: &CommitFile, cancelled: &dyn Fn() -> bool) -> Result<Diff> {
        let mut args = vec!["diff-tree", "-p", "-M", "--no-commit-id"];
        args.extend(DIFF_FLAGS);
        push_range(&mut args, c);
        args.push("--");
        args.push(&f.path);
        args.extend(f.orig.as_deref());
        let out = self.read_limited(&args, DIFF_LIMIT, cancelled)?.ok()?;
        let mut d = Diff::parse(out.stdout, out.truncated);
        d.partial = false;
        Ok(d)
    }

    /// Raw patch text for many files at once (CLI and agents).
    pub fn raw_diff(&self, staged: bool, paths: &[String], limit: usize) -> Result<(String, bool)> {
        let mut args = vec!["diff", "-M"];
        args.extend(DIFF_FLAGS);
        if staged {
            args.push("--cached");
        }
        args.push("--");
        args.extend(paths.iter().map(String::as_str));
        let out = self.read_limited(&args, limit, &never)?.ok()?;
        Ok((out.text(), out.truncated))
    }

    pub fn raw_commit_diff(&self, c: &Commit, limit: usize) -> Result<(String, bool)> {
        let mut args = vec!["diff-tree", "-p", "-r", "-M", "--no-commit-id"];
        args.extend(DIFF_FLAGS);
        push_range(&mut args, c);
        let out = self.read_limited(&args, limit, &never)?.ok()?;
        Ok((out.text(), out.truncated))
    }

    pub fn branches(&self) -> Result<Vec<Branch>> {
        let out = self
            .read(&[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname)%00%(HEAD)%00%(upstream:short)%00%(committerdate:unix)%00%(symref)%00%(contents:subject)",
                "refs/heads",
                "refs/remotes",
            ])?
            .ok()?;
        Ok(parse_branches(&out.text()))
    }

    pub fn stashes(&self) -> Result<Vec<Stash>> {
        let out = self.read(&["stash", "list", "-z", "--format=%gs"])?.ok()?;
        Ok(out
            .text()
            .split('\0')
            .filter(|s| !s.is_empty())
            .enumerate()
            .map(|(index, m)| Stash { index, message: m.to_string() })
            .collect())
    }

    /// Newest stash BloodGit made while leaving `branch`.
    pub fn stash_for(&self, branch: &str) -> Result<Option<Stash>> {
        let want = format!("{STASH_TAG}{branch}");
        // Git stores "On <branch>: <message>".
        Ok(self.stashes()?.into_iter().find(|s| s.message.split_once(": ").is_some_and(|(_, m)| m == want)))
    }

    // ---------------------------------------------------------------- index

    pub fn stage(&self, paths: &[String]) -> Result<()> {
        let list = pathspec(paths)?;
        self.check_markers(Some(paths))?;
        let mut a = vec!["--literal-pathspecs", "add", "-A"];
        a.extend(FROM_STDIN);
        self.write(&a, Some(&list))?.ok().map(drop)
    }

    pub fn stage_all(&self) -> Result<()> {
        self.check_markers(None)?;
        self.write(&["add", "-A"], None)?.ok().map(drop)
    }

    /// Files whose conflicts are unresolved. Reads only the index, so it is fast in any repository.
    fn unmerged(&self) -> Result<Vec<String>> {
        let text = self.read(&["ls-files", "--unmerged", "-z"])?.ok()?.text();
        let mut files: Vec<String> =
            text.split('\0').filter_map(|l| l.split_once('\t').map(|x| x.1.to_string())).collect();
        files.dedup(); // up to three index entries per file
        Ok(files)
    }

    /// Whether the index differs from HEAD. Does not look at the working tree.
    fn anything_staged(&self) -> Result<bool> {
        let out = self.read(&[
            "diff",
            "--cached",
            "--quiet",
            "--no-ext-diff",
            "--ignore-submodules=none",
            "--ita-invisible-in-index", // `git add -N` stages nothing yet
        ])?;
        match out.code {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::Git(out.message())),
        }
    }

    /// Staging a conflicted file tells Git it is resolved. Refuses while the file still holds
    /// conflict markers, so "stage all" cannot slip them into a commit.
    fn check_markers(&self, paths: Option<&[String]>) -> Result<()> {
        for f in &self.unmerged()? {
            let chosen = paths.is_none_or(|p| {
                p.iter().any(|p| {
                    let p = p.replace('\\', "/");
                    let p = p.trim_end_matches('/');
                    p == "." || f == p || f.strip_prefix(p).is_some_and(|rest| rest.starts_with('/'))
                })
            });
            if !chosen {
                continue;
            }
            let data = std::fs::read(self.path_of(f)).unwrap_or_default(); // deleted is a resolution
            let has = |m: &[u8]| data.split(|&b| b == b'\n').any(|l| l.starts_with(m));
            if has(b"<<<<<<< ") && has(b">>>>>>> ") {
                return Err(Error::Refused(format!(
                    "{f} still has conflict markers. Edit the file to resolve them, then stage it."
                )));
            }
        }
        Ok(())
    }

    /// Removes files from the index only; working files are untouched.
    pub fn unstage(&self, paths: &[String]) -> Result<()> {
        let list = pathspec(paths)?;
        let mut a = vec!["--literal-pathspecs", "reset", "-q"];
        a.extend(FROM_STDIN);
        self.write(&a, Some(&list))?.ok().map(drop)
    }

    pub fn unstage_all(&self) -> Result<()> {
        self.write(&["reset", "-q"], None)?.ok().map(drop)
    }

    /// Stages (or with `staged`, unstages) only the diff lines for which `keep` is true.
    pub fn apply_lines(&self, diff: &Diff, staged: bool, keep: impl Fn(usize) -> bool) -> Result<()> {
        let patch = diff
            .patch(staged, keep)
            .ok_or_else(|| Error::Refused("These lines cannot be staged on their own.".into()))?;
        let mut a = vec!["apply", "--cached", "--whitespace=nowarn"];
        if staged {
            a.push("--reverse");
        }
        a.push("-");
        let out = self.write(&a, Some(&patch))?;
        if out.code != 0 {
            return Err(Error::Git(format!(
                "The file changed since this diff was read. Refresh and try again.\n{}",
                out.message()
            )));
        }
        Ok(())
    }

    /// Stages or unstages hunks by the ids reported by [`Diff::hunk_id`].
    pub fn apply_hunks(&self, path: &str, staged: bool, ids: &[String]) -> Result<()> {
        let f = self.entry(path)?;
        let d = self.file_diff(&f, staged, &never)?;
        let mut picked = Vec::new();
        for id in ids {
            let i = (0..d.hunks.len())
                .find(|&i| d.hunk_id(i) == *id)
                .ok_or_else(|| Error::Refused(format!("{path} has no hunk {id}. List the hunks again.")))?;
            picked.push(d.hunks[i]);
        }
        self.apply_lines(&d, staged, |l| picked.iter().any(|h| (h.start..h.end).contains(&l)))
    }

    pub fn entry(&self, path: &str) -> Result<FileEntry> {
        let p = path.replace('\\', "/");
        self.status()?
            .files
            .into_iter()
            .find(|f| f.path == p)
            .ok_or_else(|| Error::Refused(format!("{path} has no changes.")))
    }

    // ---------------------------------------------------------------- commits

    /// Commits the index. The message travels over stdin, so any text is safe. Hooks and
    /// signing run exactly as they do on the command line.
    pub fn commit(&self, message: &str, amend: bool) -> Result<Commit> {
        if message.trim().is_empty() {
            return Err(Error::Refused("Write a commit message first.".into()));
        }
        // A commit takes only the index, so these checks skip the working tree: scanning it is
        // slow in large repositories. Conflicts need their own query because `diff --cached`
        // leaves out conflicted files that HEAD does not have.
        let (unmerged, ready) = std::thread::scope(|t| {
            let unmerged = t.spawn(|| self.unmerged());
            let ready = if amend {
                self.check_amend()
            } else if self.in_progress() == Some("merge") {
                Ok(()) // a merge may change nothing
            } else {
                self.anything_staged().and_then(|yes| match yes {
                    true => Ok(()),
                    false => Err(Error::Refused("Nothing is staged.".into())),
                })
            };
            (unmerged.join().expect("no panic while reading the index"), ready)
        });
        if !unmerged?.is_empty() {
            return Err(Error::Refused("Resolve and stage the conflicted files first.".into()));
        }
        ready?;
        let mut a = vec!["commit", "--quiet", "-F", "-"];
        if amend {
            a.push("--amend");
        }
        self.write(&a, Some(message.as_bytes()))?.ok()?;
        self.commit_info("HEAD")
    }

    /// Amending replaces the last commit, so it is refused once that commit is on a remote.
    pub fn check_amend(&self) -> Result<()> {
        if self.read(&["rev-parse", "--verify", "-q", "HEAD"])?.code != 0 {
            return Err(Error::Refused("There is no commit to amend yet.".into()));
        }
        if let Some(op) = self.in_progress() {
            return Err(Error::Refused(format!("Finish the {op} before amending.")));
        }
        let out = self.read(&["branch", "-r", "--contains", "HEAD", "--format=%(refname:short)"])?.ok()?;
        if let Some(r) = out.text().lines().next() {
            return Err(Error::Refused(format!(
                "The last commit is already on {r}. Make a new commit instead of amending."
            )));
        }
        Ok(())
    }

    // ---------------------------------------------------------------- branches

    fn check_branch_name(&self, name: &str) -> Result<()> {
        let bad = || Error::Refused(format!("\"{name}\" is not a valid branch name."));
        if name.is_empty() || name.starts_with('-') || name == "@" || name == "HEAD" || name.contains('\0') {
            return Err(bad());
        }
        let full = format!("refs/heads/{name}");
        match self.read(&["check-ref-format", &full])?.code {
            0 => Ok(()),
            _ => Err(bad()),
        }
    }

    fn has_ref(&self, full: &str) -> Result<bool> {
        Ok(self.read(&["show-ref", "--verify", "--quiet", full])?.code == 0)
    }

    /// Switches branch without ever forcing. Compatible local edits come along; if Git would
    /// have to overwrite any, nothing changes and [`Error::WouldOverwrite`] is returned.
    /// A remote branch such as `origin/topic` gets a local tracking branch.
    pub fn switch(&self, name: &str) -> Result<String> {
        self.check_branch_name(name)?;
        let out;
        let mut local = name.to_string();
        if self.has_ref(&format!("refs/heads/{name}"))? {
            out = self.write(&["switch", "--quiet", "--no-guess", name], None)?;
        } else if self.has_ref(&format!("refs/remotes/{name}"))? {
            let remotes = self.read(&["remote"])?.ok()?.text();
            // Remote names may contain slashes; take the longest that fits.
            let short = remotes
                .lines()
                .filter_map(|r| name.strip_prefix(r)?.strip_prefix('/'))
                .min_by_key(|s| s.len())
                .ok_or_else(|| Error::Refused(format!("No remote owns \"{name}\".")))?;
            local = short.to_string();
            if self.has_ref(&format!("refs/heads/{short}"))? {
                out = self.write(&["switch", "--quiet", "--no-guess", short], None)?;
            } else {
                out = self.write(&["switch", "--quiet", "-c", short, "--track", name], None)?;
            }
        } else {
            return Err(Error::Refused(format!("There is no branch named \"{name}\".")));
        }
        if out.code != 0 {
            let m = out.message();
            return Err(if m.contains("would be overwritten") { Error::WouldOverwrite(m) } else { Error::Git(m) });
        }
        Ok(local)
    }

    /// Creates a branch at HEAD and switches to it, keeping local edits.
    pub fn create_branch(&self, name: &str) -> Result<()> {
        self.check_branch_name(name)?;
        self.write(&["switch", "--quiet", "--no-track", "-c", name], None)?.ok().map(drop)
    }

    /// Stashes everything (untracked files too), then switches. If the switch fails the
    /// changes are put back.
    pub fn stash_and_switch(&self, name: &str) -> Result<String> {
        let s = self.status()?;
        if let Some(op) = s.in_progress {
            return Err(Error::Refused(format!("Finish the {op} before switching.")));
        }
        let from = s.branch.clone().unwrap_or_else(|| "detached".into());
        if s.files.is_empty() {
            return self.switch(name);
        }
        let before = self.stash_top()?;
        let msg = format!("{STASH_TAG}{from}");
        self.write(&["stash", "push", "--quiet", "--include-untracked", "-m", &msg], None)?.ok()?;
        let made = self.stash_top()?;
        self.switch(name).map_err(|e| {
            if made.is_some() && made != before {
                if let Err(e2) = self.restore_stash(0) {
                    return Error::Git(format!("{e}\nYour changes are safe in the stash: {e2}"));
                }
            }
            e
        })
    }

    fn stash_top(&self) -> Result<Option<String>> {
        let o = self.read(&["rev-parse", "--verify", "-q", "refs/stash"])?;
        Ok((o.code == 0).then(|| o.text()))
    }

    /// Puts a stash back, with its staged state when possible. Git keeps the stash if this fails.
    pub fn restore_stash(&self, index: usize) -> Result<()> {
        let r = format!("stash@{{{index}}}");
        if self.write(&["stash", "pop", "--quiet", "--index", &r], None)?.code == 0 {
            return Ok(());
        }
        let out = self.write(&["stash", "pop", "--quiet", &r], None)?;
        if out.code != 0 {
            return Err(Error::Git(format!(
                "The stashed changes were not fully restored and remain in the stash.\n{}",
                out.message()
            )));
        }
        Ok(())
    }

    // ---------------------------------------------------------------- remotes (explicit only)

    pub fn remotes(&self) -> Result<Vec<String>> {
        Ok(self.read(&["remote"])?.ok()?.text().lines().map(str::to_string).collect())
    }

    pub fn fetch(&self) -> Result<()> {
        self.write(&["fetch", "--quiet"], None)?.ok().map(drop)
    }

    /// Fast-forward only: a pull never creates a surprise merge or rewrites local commits.
    pub fn pull(&self) -> Result<()> {
        let out = self.write(&["pull", "--quiet", "--ff-only"], None)?;
        if out.code != 0 {
            let m = out.message();
            let low = m.to_lowercase();
            return Err(if low.contains("not possible to fast-forward") || low.contains("diverging") {
                Error::Refused(
                    "This branch and its upstream have both moved on. Merge or rebase in a terminal; BloodGit only fast-forwards.".into(),
                )
            } else {
                Error::Git(m)
            });
        }
        Ok(())
    }

    /// Pushes only the current branch, never with force. Publishes it when it has no upstream.
    pub fn push(&self) -> Result<String> {
        let s = self.status()?;
        let branch = s.branch.ok_or_else(|| Error::Refused("Switch to a branch before pushing.".into()))?;
        if s.head.is_none() {
            return Err(Error::Refused("There is nothing to push yet.".into()));
        }
        let full = format!("refs/heads/{branch}");
        let out = self
            .read(&["for-each-ref", "--format=%(upstream:remotename)%00%(upstream:remoteref)", &full])?
            .ok()?
            .text();
        let (remote, target) = out.trim_end().split_once('\0').unwrap_or(("", ""));
        if !remote.is_empty() && !target.is_empty() {
            let spec = format!("{full}:{target}");
            self.write(&["push", "--quiet", remote, &spec], None)?.ok()?;
            return Ok(format!("{remote}/{}", target.trim_start_matches("refs/heads/")));
        }
        let remotes = self.remotes()?;
        let remote = match remotes.as_slice() {
            [] => return Err(Error::Refused("This repository has no remote to push to.".into())),
            [one] => one,
            many => many.iter().find(|r| *r == "origin").ok_or_else(|| {
                Error::Refused("Several remotes exist and none is called origin. Set an upstream in a terminal.".into())
            })?,
        };
        let spec = format!("{full}:{full}");
        self.write(&["push", "--quiet", "--set-upstream", remote, &spec], None)?.ok()?;
        Ok(format!("{remote}/{branch}"))
    }

    // ---------------------------------------------------------------- discarding, with undo

    pub fn path_of(&self, rel: &str) -> PathBuf {
        self.root.join(native(rel))
    }

    /// Reverts unstaged edits and removes untracked files, after copying the current contents
    /// to `.git/bloodgit/discarded`, where [`Repo::undo_discard`] finds them.
    pub fn discard(&self, files: &[FileEntry]) -> Result<Discarded> {
        if files.is_empty() {
            return Err(Error::Refused("No files were given.".into()));
        }
        if let Some(f) = files.iter().find(|f| f.conflict || f.submodule || f.path.ends_with('/')) {
            return Err(Error::Refused(format!(
                "{} is a conflict, submodule or nested repository, so BloodGit will not discard it.",
                f.path
            )));
        }
        let base = self.git_dir.join("bloodgit").join("discarded");
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let dir = base.join(format!("{stamp:015}"));
        let io =
            |p: &str, e: std::io::Error| Error::Refused(format!("Nothing was discarded: could not back up {p}: {e}"));
        let mut done = Discarded { dir: dir.clone(), files: Vec::new() };
        // Back up everything before touching anything.
        for f in files {
            self.check_inside(&f.path)?;
            let from = self.path_of(&f.path);
            let meta = std::fs::symlink_metadata(&from).ok();
            let existed = meta.is_some();
            if let Some(m) = meta {
                // Copying through a link would back up, and later overwrite, something else.
                if !m.is_file() || f.work == b'T' {
                    let _ = std::fs::remove_dir_all(&dir);
                    return Err(Error::Refused(format!(
                        "Nothing was discarded: {} is a link or folder. Use Git in a terminal for it.",
                        f.path
                    )));
                }
                let to = dir.join(native(&f.path));
                if let Some(p) = to.parent() {
                    std::fs::create_dir_all(p).map_err(|e| io(&f.path, e))?;
                }
                std::fs::copy(&from, &to).map_err(|e| io(&f.path, e))?;
            }
            done.files.push((f.path.clone(), existed));
        }
        let tracked: Vec<String> = files.iter().filter(|f| !f.untracked()).map(|f| f.path.clone()).collect();
        if !tracked.is_empty() {
            let mut a = vec!["--literal-pathspecs", "checkout", "--quiet"];
            a.extend(FROM_STDIN);
            self.write(&a, Some(&pathspec(&tracked)?))?.ok()?;
        }
        for f in files.iter().filter(|f| f.untracked()) {
            std::fs::remove_file(self.path_of(&f.path))
                .map_err(|e| Error::Refused(format!("Could not remove {}: {e}", f.path)))?;
        }
        prune(&base, 20);
        Ok(done)
    }

    pub fn undo_discard(&self, d: &Discarded) -> Result<()> {
        for (rel, existed) in &d.files {
            self.check_inside(rel)?;
            let to = self.path_of(rel);
            let r = if *existed {
                to.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|_| std::fs::copy(d.dir.join(native(rel)), &to).map(drop))
            } else {
                std::fs::remove_file(&to)
            };
            r.map_err(|e| Error::Refused(format!("Could not restore {rel}: {e}. A copy is in {}", d.dir.display())))?;
        }
        Ok(())
    }

    fn check_inside(&self, rel: &str) -> Result<()> {
        let p = Path::new(rel);
        let plain = p.components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if plain && !rel.is_empty() {
            Ok(())
        } else {
            Err(Error::Refused(format!("{rel} is outside the repository.")))
        }
    }
}

#[derive(Debug, Clone)]
pub struct Discarded {
    pub dir: PathBuf,
    /// Path, and whether the file existed before it was discarded.
    pub files: Vec<(String, bool)>,
}

/// Keeps the newest `keep` backups. Only touches BloodGit's own folder.
fn prune(base: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.len() == 15 && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    dirs.sort();
    let extra = dirs.len().saturating_sub(keep);
    for d in &dirs[..extra] {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn push_range<'a>(args: &mut Vec<&'a str>, c: &'a Commit) {
    match c.parents.first() {
        Some(p) => args.extend([p.as_str(), c.hash.as_str()]),
        None => args.extend(["--root", c.hash.as_str()]),
    }
}

// -------------------------------------------------------------------- parsers

pub fn parse_status(raw: &[u8]) -> Status {
    let mut s = Status::default();
    let mut it = raw.split(|&b| b == 0).map(String::from_utf8_lossy);
    while let Some(rec) = it.next() {
        let Some((tag, rest)) = rec.split_once(' ') else { continue };
        match tag {
            "#" => {
                let (key, val) = rest.split_once(' ').unwrap_or((rest, ""));
                match key {
                    "branch.oid" if val != "(initial)" => s.head = Some(val.into()),
                    "branch.head" if val != "(detached)" => s.branch = Some(val.into()),
                    "branch.upstream" => s.upstream = Some(val.into()),
                    "branch.ab" => {
                        let mut n = val.split(' ').map(|n| n[1..].parse().unwrap_or(0));
                        s.ahead = n.next().unwrap_or(0);
                        s.behind = n.next().unwrap_or(0);
                    }
                    "stash" => s.stashes = val.parse().unwrap_or(0),
                    _ => {}
                }
            }
            "?" => s.files.push(FileEntry { path: rest.into(), index: b'?', work: b'?', ..Default::default() }),
            "1" | "2" | "u" => {
                // Fields before the path: 7 for ordinary, 8 for renames, 9 for conflicts.
                let n = match tag {
                    "1" => 8,
                    "2" => 9,
                    _ => 10,
                };
                let f: Vec<&str> = rest.splitn(n, ' ').collect();
                let (Some(xy), Some(path)) = (f.first().map(|x| x.as_bytes()), f.get(n - 1)) else { continue };
                if xy.len() < 2 {
                    continue;
                }
                s.files.push(FileEntry {
                    path: path.to_string(),
                    orig: (tag == "2").then(|| it.next().unwrap_or_default().into_owned()),
                    index: xy[0],
                    work: xy[1],
                    conflict: tag == "u",
                    submodule: f.get(1).is_some_and(|x| x.starts_with('S')),
                });
            }
            _ => {}
        }
    }
    s
}

pub fn parse_log(raw: &[u8]) -> Vec<Commit> {
    raw.split(|&b| b == 0)
        .filter_map(|rec| {
            let t = String::from_utf8_lossy(rec);
            let mut f = t.splitn(7, '\x1f');
            Some(Commit {
                hash: f.next().map(|h| h.trim().to_string()).filter(|h| !h.is_empty())?,
                parents: f.next()?.split_whitespace().map(str::to_string).collect(),
                author: f.next()?.to_string(),
                email: f.next()?.to_string(),
                time: f.next()?.parse().unwrap_or(0),
                refs: f.next()?.split(", ").filter(|r| !r.is_empty()).map(str::to_string).collect(),
                subject: f.next()?.to_string(),
            })
        })
        .collect()
}

pub fn parse_name_status(raw: &[u8]) -> Vec<CommitFile> {
    let mut it = raw.split(|&b| b == 0).map(|b| String::from_utf8_lossy(b).into_owned());
    let mut v = Vec::new();
    while let Some(code) = it.next() {
        let Some(letter) = code.trim().chars().next() else { continue };
        let Some(first) = it.next() else { break };
        if matches!(letter, 'R' | 'C') {
            let Some(path) = it.next() else { break };
            v.push(CommitFile { path, orig: Some(first), letter });
        } else {
            v.push(CommitFile { path: first, orig: None, letter });
        }
    }
    v
}

pub fn parse_branches(text: &str) -> Vec<Branch> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(6, '\0').collect();
            let [full, head, up, time, symref, subject] = f[..] else { return None };
            if !symref.is_empty() {
                return None; // origin/HEAD is an alias, not a branch
            }
            let (name, remote) = match full.strip_prefix("refs/heads/") {
                Some(n) => (n, false),
                None => (full.strip_prefix("refs/remotes/")?, true),
            };
            Some(Branch {
                name: name.into(),
                remote,
                current: head == "*",
                upstream: (!up.is_empty()).then(|| up.into()),
                time: time.parse().unwrap_or(0),
                subject: subject.into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_records() {
        let raw = b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -3\0# stash 1\x001 .M N... 100644 100644 100644 a b src/a file.rs\x002 R. N... 100644 100644 100644 a b R100 new.rs\0old name.rs\0u UU N... 1 2 3 4 a b c both.txt\0? new \xc3\xa9.txt\0";
        let s = parse_status(raw);
        assert_eq!((s.branch.as_deref(), s.ahead, s.behind, s.stashes), (Some("main"), 2, 3, 1));
        assert_eq!(s.files.len(), 4);
        assert_eq!(s.files[0].path, "src/a file.rs");
        assert!(s.files[0].unstaged() && !s.files[0].staged());
        assert_eq!(s.files[1].orig.as_deref(), Some("old name.rs"));
        assert!(s.files[1].staged() && !s.files[1].unstaged());
        assert!(s.files[2].conflict && s.files[2].path == "both.txt" && !s.files[2].staged());
        assert_eq!(s.files[3].path, "new é.txt");
        assert_eq!((s.staged(), s.unstaged()), (1, 3));
    }

    #[test]
    fn unborn_and_detached() {
        let s = parse_status(b"# branch.oid (initial)\0# branch.head main\0");
        assert_eq!((s.head, s.branch.as_deref()), (None, Some("main")));
        let s = parse_status(b"# branch.oid 0123456789\0# branch.head (detached)\0");
        assert_eq!(s.head_label(), "detached at 0123456");
    }

    #[test]
    fn log_records() {
        let c = parse_log(b"h1\x1fp1 p2\x1fAnn\x1fa@x\x1f12\x1fHEAD -> main, tag: v1\x1fSubject \x1f odd\0h2\x1f\x1fB\x1f\x1fx\x1f\x1f\0");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].parents, ["p1", "p2"]);
        assert_eq!(c[0].refs, ["HEAD -> main", "tag: v1"]);
        assert_eq!(c[0].subject, "Subject \x1f odd");
        assert!(c[1].parents.is_empty() && c[1].refs.is_empty());
    }

    #[test]
    fn name_status_records() {
        let f = parse_name_status(b"M\0a\0R090\0old\0new\0D\0z\0");
        assert_eq!(f.len(), 3);
        assert_eq!((f[1].orig.as_deref(), f[1].path.as_str(), f[1].letter), (Some("old"), "new", 'R'));
    }

    #[test]
    fn branch_records() {
        let b = parse_branches("refs/heads/a/b\0*\0origin/a\x0012\0\0Sub\nrefs/remotes/origin/HEAD\0 \0\x0012\0refs/remotes/origin/a\0x\nrefs/remotes/origin/a\0 \0\x0012\0\0x\n");
        assert_eq!(b.len(), 2);
        assert!(b[0].current && b[0].name == "a/b" && b[1].remote && b[1].name == "origin/a");
    }
}
