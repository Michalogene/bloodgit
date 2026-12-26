//! Disposable repositories under target/, isolated from the machine's real Git configuration.
#![allow(dead_code)]

use bloodgit_core::{Git, Repo};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;

pub struct Sandbox {
    pub dir: PathBuf,
}

/// Points Git at a throwaway config for this whole test process.
pub fn isolate() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR"));
        std::fs::create_dir_all(base).unwrap();
        let cfg = base.join(format!("gitconfig-{}", std::process::id()));
        std::fs::write(
            &cfg,
            "[user]\n\tname = Test User\n\temail = test@example.invalid\n[init]\n\tdefaultBranch = main\n[core]\n\tautocrlf = false\n[commit]\n\tgpgsign = false\n[credential]\n\thelper =\n[protocol \"file\"]\n\tallow = always\n",
        )
        .unwrap();
        std::env::set_var("GIT_CONFIG_GLOBAL", &cfg);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("BLOODGIT_SETTINGS_DIR", base.join("settings"));
    });
}

impl Sandbox {
    pub fn new(name: &str) -> Sandbox {
        isolate();
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name} é-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Sandbox { dir }
    }

    /// An initialised repository called `work` with one commit.
    pub fn with_commit(name: &str) -> (Sandbox, Repo) {
        let s = Sandbox::new(name);
        std::fs::create_dir(s.dir.join("work")).unwrap();
        s.git("work", &["init", "-q"]);
        s.write("work/a.txt", "one\ntwo\nthree\n");
        s.git("work", &["add", "."]);
        s.git("work", &["commit", "-qm", "first"]);
        let r = s.open("work");
        (s, r)
    }

    pub fn open(&self, sub: &str) -> Repo {
        Repo::open(&Git::locate().unwrap(), &self.dir.join(sub)).unwrap()
    }

    pub fn git(&self, sub: &str, args: &[&str]) -> String {
        let o = Command::new("git").current_dir(self.dir.join(sub)).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim_end().to_string()
    }

    pub fn write(&self, rel: &str, text: &str) {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            // Git marks objects read-only, which stops a plain delete on Windows.
            fn clear(p: &Path) {
                for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                    let Ok(m) = e.metadata() else { continue };
                    if m.is_dir() {
                        clear(&e.path());
                    } else if m.permissions().readonly() {
                        let mut perm = m.permissions();
                        #[allow(clippy::permissions_set_readonly_false)]
                        perm.set_readonly(false);
                        let _ = std::fs::set_permissions(e.path(), perm);
                    }
                }
            }
            clear(&self.dir);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

pub fn paths(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| s.to_string()).collect()
}
