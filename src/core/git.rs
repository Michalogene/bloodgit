//! Locating Git and running it safely.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::RwLock;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// No usable git.exe was found.
    GitMissing,
    /// The folder is not inside a Git working tree.
    NotARepo(String),
    /// Git ran and reported a failure. Holds Git's own message.
    Git(String),
    /// The request was refused before running Git.
    Refused(String),
    /// Switching would overwrite local changes.
    WouldOverwrite(String),
    /// The request was superseded by a newer one.
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::GitMissing => f.write_str(
                "Git was not found. Install Git for Windows (git-scm.com), or set BLOODGIT_GIT to the full path of git.exe.",
            ),
            Error::NotARepo(p) => write!(f, "{p} is not inside a Git working tree."),
            Error::Git(m) | Error::Refused(m) | Error::WouldOverwrite(m) => f.write_str(m),
            Error::Cancelled => f.write_str("Cancelled."),
        }
    }
}
impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Oldest Git release with every option BloodGit relies on
/// (`--pathspec-from-file` for add/reset arrived in 2.25).
pub const MIN_GIT: (u32, u32) = (2, 25);

#[derive(Debug, Clone)]
pub struct Git {
    exe: PathBuf,
    /// PATH for child processes, when the real binary is launched directly.
    path_env: Option<OsString>,
}

pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// Output passed the caller's limit and Git was stopped early.
    pub truncated: bool,
}

impl Output {
    pub fn ok(self) -> Result<Output> {
        if self.code == 0 || self.truncated {
            Ok(self)
        } else {
            Err(Error::Git(self.message()))
        }
    }
    pub fn message(&self) -> String {
        let err = self.stderr.trim();
        if !err.is_empty() {
            return err.to_string();
        }
        let out = String::from_utf8_lossy(&self.stdout);
        let out = out.trim();
        if out.is_empty() {
            format!("Git exited with code {}.", self.code)
        } else {
            out.to_string()
        }
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

impl Git {
    /// Finds git.exe. Only absolute PATH entries are considered, so a `git.exe`
    /// planted in the current folder or repository is never picked up.
    pub fn locate() -> Result<Git> {
        if let Some(p) = std::env::var_os("BLOODGIT_GIT") {
            let p = PathBuf::from(p);
            return if p.is_absolute() && p.is_file() { Ok(Git::from_exe(p)) } else { Err(Error::GitMissing) };
        }
        let mut dirs: Vec<PathBuf> =
            std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        for (var, tail) in
            [("ProgramFiles", "Git\\cmd"), ("LOCALAPPDATA", "Programs\\Git\\cmd"), ("ProgramFiles(x86)", "Git\\cmd")]
        {
            if let Some(base) = std::env::var_os(var) {
                dirs.push(Path::new(&base).join(tail));
            }
        }
        dirs.into_iter()
            .filter(|d| d.is_absolute())
            .map(|d| d.join("git.exe"))
            .find(|p| p.is_file())
            .map(Git::from_exe)
            .ok_or(Error::GitMissing)
    }

    /// Git for Windows' `cmd\git.exe` is a launcher that starts the real binary as a
    /// second process. Starting the real one directly saves that cost on every call.
    fn from_exe(exe: PathBuf) -> Git {
        let root = exe.parent().and_then(Path::parent);
        if let Some(root) = root {
            for sys in ["mingw64", "clangarm64", "mingw32"] {
                let bin = root.join(sys).join("bin");
                let real = bin.join("git.exe");
                if real.is_file() && real != exe {
                    let mut paths = vec![bin, root.join("usr").join("bin")];
                    if let Some(p) = std::env::var_os("PATH") {
                        paths.extend(std::env::split_paths(&p));
                    }
                    if let Ok(joined) = std::env::join_paths(paths) {
                        return Git { exe: real, path_env: Some(joined) };
                    }
                }
            }
        }
        Git { exe, path_env: None }
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    pub fn version(&self) -> Result<String> {
        let mut c = self.command();
        c.arg("--version");
        let out = run(c, None, usize::MAX, &|| false)?.ok()?;
        let t = out.text();
        Ok(t.trim().trim_start_matches("git version ").to_string())
    }

    fn command(&self) -> Command {
        let mut c = Command::new(&self.exe);
        if let Some(p) = &self.path_env {
            c.env("PATH", p);
        }
        // Inherited when launched from a hook or an alias; they would redirect us to another repo.
        for v in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_PREFIX",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_NAMESPACE",
            "GIT_EXTERNAL_DIFF",
            "GIT_DIFF_OPTS",
        ] {
            c.env_remove(v);
        }
        c.env("GIT_TERMINAL_PROMPT", "0") // never wait on an invisible console
            .env("GIT_PAGER", "cat")
            .env("GIT_EDITOR", "true")
            .env("LC_ALL", "C.UTF-8")
            .env("LANGUAGE", "C");
        c.arg("--no-pager");
        no_window(&mut c);
        c
    }
}

#[cfg(windows)]
fn no_window(c: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(CREATE_NO_WINDOW);
}
#[cfg(not(windows))]
fn no_window(_: &mut Command) {}

/// Held for reading while a Git process is being created.
static STARTING: RwLock<()> = RwLock::new(());

/// Call right before the program ends. Windows creates a process suspended and then resumes it;
/// ending in between would leave a suspended git.exe behind for good.
pub fn stop_starting() {
    std::mem::forget(STARTING.write());
}

/// Runs a command to completion, draining stdout and stderr concurrently.
/// `cancelled` is polled between reads; when it returns true Git is stopped.
fn run(mut c: Command, stdin: Option<&[u8]>, limit: usize, cancelled: &dyn Fn() -> bool) -> Result<Output> {
    c.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let starting = STARTING.read();
    let spawned = c.spawn();
    drop(starting);
    let mut child = spawned.map_err(|e| Error::Git(format!("Could not start Git: {e}")))?;
    let mut child_in = child.stdin.take();
    let mut child_out = child.stdout.take().unwrap();
    let mut child_err = child.stderr.take().unwrap();

    std::thread::scope(|s| {
        if let (Some(data), Some(mut pipe)) = (stdin, child_in.take()) {
            s.spawn(move || {
                let _ = pipe.write_all(data);
            });
        }
        let err = s.spawn(move || {
            let mut kept = Vec::new();
            let mut buf = [0u8; 4096];
            // Keep draining past the cap so Git never blocks on a full pipe.
            while let Ok(n) = child_err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if kept.len() < 256 * 1024 {
                    kept.extend_from_slice(&buf[..n]);
                }
            }
            String::from_utf8_lossy(&kept).into_owned()
        });

        let mut stdout = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        let (mut truncated, mut stopped) = (false, false);
        loop {
            let n = match child_out.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if cancelled() {
                stopped = true;
            } else if stdout.len() + n > limit {
                stdout.extend_from_slice(&buf[..limit - stdout.len()]);
                truncated = true;
            } else {
                stdout.extend_from_slice(&buf[..n]);
            }
            if stopped || truncated {
                let _ = child.kill();
                break;
            }
        }
        drop(child_out);
        let status = child.wait();
        let stderr = err.join().unwrap_or_default();
        if stopped {
            return Err(Error::Cancelled);
        }
        let code = status.ok().and_then(|s| s.code()).unwrap_or(-1);
        Ok(Output { code, stdout, stderr, truncated })
    })
}

#[derive(Debug, Clone)]
pub struct Repo {
    pub git: Git,
    pub root: PathBuf,
    /// Per-worktree Git directory (holds HEAD, index, MERGE_HEAD...).
    pub git_dir: PathBuf,
    trust_fsmonitor: bool,
}

impl Repo {
    pub fn open(git: &Git, path: &Path) -> Result<Repo> {
        let shown = path.display().to_string();
        if !path.is_dir() {
            return Err(Error::Refused(format!("{shown} is not a folder.")));
        }
        // core.fsmonitor may name an arbitrary program. Honour the built-in daemon (a boolean),
        // never a hook path, so merely opening a repository cannot launch one.
        // Asked at the same time as the paths: starting a process is slow on Windows.
        let ask = |args: &[&str]| {
            let mut c = git.command();
            c.arg("-C").arg(path).args(args);
            run(c, None, 64 * 1024, &|| false)
        };
        let (out, monitor) = std::thread::scope(|s| {
            let m = s.spawn(|| ask(&["config", "--type=bool", "--get", "core.fsmonitor"]));
            (ask(&["rev-parse", "--show-toplevel", "--absolute-git-dir"]), m.join())
        });
        let out = out?;
        if out.code != 0 {
            let m = out.message();
            return Err(if m.contains("not a git repository") {
                Error::NotARepo(shown)
            } else if m.contains("must be run in a work tree") {
                Error::Refused(format!("{shown} is a bare repository; BloodGit needs a working tree."))
            } else {
                Error::Git(m)
            });
        }
        let text = out.text();
        let mut lines = text.lines();
        let (Some(root), Some(dir)) = (lines.next(), lines.next()) else {
            return Err(Error::Refused(format!("{shown} is a bare repository; BloodGit needs a working tree.")));
        };
        Ok(Repo {
            git: git.clone(),
            root: native(root),
            git_dir: native(dir),
            trust_fsmonitor: matches!(monitor, Ok(Ok(o)) if o.code == 0 && o.stdout.starts_with(b"true")),
        })
    }

    pub fn name(&self) -> String {
        self.root.file_name().unwrap_or(self.root.as_os_str()).to_string_lossy().into_owned()
    }

    fn command<I, S>(&self, read_only: bool, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut c = self.git.command();
        c.current_dir(&self.root);
        if !self.trust_fsmonitor {
            c.args(["-c", "core.fsmonitor=false"]);
        }
        if read_only {
            // Background reads must never hold index.lock while the user runs Git elsewhere.
            c.env("GIT_OPTIONAL_LOCKS", "0");
            // A file called "*.c" is a file, not a pattern. Writes that take paths pass
            // --literal-pathspecs themselves, so hooks do not inherit this setting.
            c.env("GIT_LITERAL_PATHSPECS", "1");
        }
        c.args(args);
        c
    }

    /// Runs a read-only Git command.
    pub fn read(&self, args: &[&str]) -> Result<Output> {
        run(self.command(true, args), None, usize::MAX, &|| false)
    }

    /// Runs a read-only Git command with an output limit and a cancellation check.
    pub fn read_limited(&self, args: &[&str], limit: usize, cancelled: &dyn Fn() -> bool) -> Result<Output> {
        run(self.command(true, args), None, limit, cancelled)
    }

    /// Runs a Git command that changes the repository.
    pub fn write(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<Output> {
        run(self.command(false, args), stdin, usize::MAX, &|| false)
    }
}

/// Git prints forward slashes; the rest of Windows prefers backslashes.
pub fn native(p: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(p.replace('/', "\\"))
    } else {
        PathBuf::from(p)
    }
}
