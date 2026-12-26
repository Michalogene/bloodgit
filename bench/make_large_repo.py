"""Creates a disposable large repository with git fast-import: make_large_repo.py <folder> [files] [commits]"""
import os, subprocess, sys, pathlib
root = pathlib.Path(sys.argv[1]); files = int(sys.argv[2]) if len(sys.argv) > 2 else 20000
commits = int(sys.argv[3]) if len(sys.argv) > 3 else 50000
if root.exists(): sys.exit(f"{root} already exists")
root.mkdir(parents=True)
env = dict(os.environ, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
def git(*a, **k): return subprocess.run(["git", "-C", str(root), *a], check=True, env=env, **k)
git("init", "-q", "-b", "main"); git("config", "core.autocrlf", "false"); git("config", "gc.auto", "0")
p = subprocess.Popen(["git", "-C", str(root), "fast-import", "--quiet"], stdin=subprocess.PIPE, env=env); w = p.stdin.write
def data(s): b = s.encode(); w(b"data %d\n" % len(b)); w(b); w(b"\n")
path = lambda i: f"src/mod{i // 400:03}/part{i // 40 % 10}/file{i:05}.rs"
body = lambda i, v: "".join(f"pub fn item_{i}_{n}(x: u32) -> u32 {{ x + {n + v} }}\n" for n in range(30))
t = 1_600_000_000
def commit(msg):
    w(b"commit refs/heads/main\ncommitter Bench Bot <bench@example.invalid> %d +0000\n" % t); data(msg)
commit("Import the tree")
for i in range(files): w(b"M 100644 inline %s\n" % path(i).encode()); data(body(i, 0))
for c in range(1, commits):
    t += 1800; commit(f"Change {c}: adjust module {c % 50}")
    i = c * 7919 % files; w(b"M 100644 inline %s\n" % path(i).encode()); data(body(i, c))
p.stdin.close(); assert p.wait() == 0
git("reset", "-q", "--hard"); print("ready:", root)
