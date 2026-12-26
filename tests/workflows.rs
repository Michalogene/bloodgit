mod common;
use bloodgit_core::*;
use common::*;

fn first_diff(r: &Repo, path: &str, staged: bool) -> Diff {
    r.file_diff(&r.entry(path).unwrap(), staged, &|| false).unwrap()
}

#[test]
fn opens_from_a_subfolder_and_explains_non_repos() {
    let (s, _) = Sandbox::with_commit("open");
    s.write("work/deep/er/x", "x");
    let r = s.open("work/deep/er");
    assert_eq!(r.name(), "work");
    let git = Git::locate().unwrap();
    // A sandbox lives below no repository unless BloodGit itself is one; use a bare repo for the refusal.
    s.git(".", &["init", "-q", "--bare", "bare.git"]);
    assert!(matches!(Repo::open(&git, &s.dir.join("bare.git")), Err(Error::Refused(_))));
    assert!(matches!(Repo::open(&git, &s.dir.join("missing")), Err(Error::Refused(_))));
    assert!(matches!(Repo::open(&git, std::path::Path::new("C:\\")), Err(Error::NotARepo(_))));
}

#[test]
fn first_commit_in_an_empty_repository() {
    let s = Sandbox::new("unborn");
    s.git(".", &["init", "-q", "work"]);
    let r = s.open("work");
    let st = r.status().unwrap();
    assert_eq!((st.branch.as_deref(), st.head), (Some("main"), None));
    assert!(r.log(None, 0, 10).unwrap().is_empty());
    let refused = |amend, why| matches!(r.commit("x", amend), Err(Error::Refused(m)) if m.contains(why));
    assert!(refused(true, "no commit to amend") && refused(false, "Nothing is staged"));
    s.write("work/new.txt", "hi\n");
    s.git("work", &["add", "-N", "new.txt"]);
    assert!(refused(false, "Nothing is staged"));
    r.stage(&paths(&["new.txt"])).unwrap();
    r.unstage(&paths(&["new.txt"])).unwrap();
    assert_eq!(r.status().unwrap().staged(), 0);
    r.stage_all().unwrap();
    assert_eq!(r.commit("start", false).unwrap().subject, "start");
}

#[test]
fn stages_unusual_names_literally() {
    let (s, r) = Sandbox::with_commit("names");
    for n in ["[ab].txt", "a b.txt", "-dash.txt", "日本 é.txt", "sub/#x.txt", "b.txt"] {
        s.write(&format!("work/{n}"), "x\n");
    }
    // "[ab].txt" as a pattern would match b.txt too.
    r.stage(&paths(&["[ab].txt", "-dash.txt", "日本 é.txt", "sub\\#x.txt"])).unwrap();
    let st = r.status().unwrap();
    let staged: Vec<_> = st.files.iter().filter(|f| f.staged()).map(|f| f.path.as_str()).collect();
    assert_eq!(staged.len(), 4, "{staged:?}");
    assert!(!staged.contains(&"b.txt"));
    assert_eq!(first_diff(&r, "日本 é.txt", true).adds, 1);
    r.unstage(&paths(&["[ab].txt"])).unwrap();
    assert_eq!(r.status().unwrap().staged(), 3);
    assert!(r.stage(&[]).is_err());
}

#[test]
fn diffs_every_kind_of_change() {
    let (s, r) = Sandbox::with_commit("diffs");
    s.write("work/gone.txt", "bye\n");
    s.write("work/old.txt", "1\n2\n3\n4\n5\n6\n7\n8\n");
    r.stage_all().unwrap();
    r.commit("more", false).unwrap();
    s.write("work/a.txt", "one\nTWO\nthree\n");
    std::fs::remove_file(s.dir.join("work/gone.txt")).unwrap();
    std::fs::write(s.dir.join("work/bin"), [0u8, 1, 2]).unwrap();
    s.write("work/new.txt", "n1\nn2");
    s.git("work", &["mv", "old.txt", "moved.txt"]);
    let d = first_diff(&r, "a.txt", false);
    assert_eq!((d.adds, d.dels, d.partial), (1, 1, true));
    assert_eq!(first_diff(&r, "gone.txt", false).dels, 1);
    assert!(first_diff(&r, "bin", false).binary);
    assert_eq!(first_diff(&r, "new.txt", false).adds, 2);
    let m = r.entry("moved.txt").unwrap();
    assert_eq!((m.orig.as_deref(), m.letter(true)), (Some("old.txt"), 'R'));
    assert!(first_diff(&r, "moved.txt", true).note.unwrap().contains("old.txt"));
}

#[test]
fn hostile_diff_settings_do_not_change_output() {
    let (s, r) = Sandbox::with_commit("config");
    for (k, v) in [
        ("diff.noprefix", "true"),
        ("diff.external", "does-not-exist"),
        ("color.ui", "always"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.context", "0"),
        ("core.fsmonitor", "does-not-exist"),
        ("status.short", "true"),
        ("log.showSignature", "true"),
        ("core.quotePath", "true"),
    ] {
        s.git("work", &["config", k, v]);
    }
    let r2 = s.open("work");
    s.write("work/a.txt", "one\n2\nthree\n");
    let d = first_diff(&r2, "a.txt", false);
    assert_eq!((d.adds, d.dels, d.lines.len()), (1, 1, 5));
    r2.apply_lines(&d, false, |_| true).unwrap();
    assert_eq!(r.status().unwrap().staged(), 1);
    assert_eq!(r2.log(None, 0, 5).unwrap().len(), 1);
}

#[test]
fn stages_and_unstages_single_hunks_and_lines() {
    let (s, r) = Sandbox::with_commit("hunks");
    let base: Vec<String> = (1..=30).map(|n| format!("line {n}")).collect();
    s.write("work/f.txt", &(base.join("\r\n") + "\r\n"));
    r.stage_all().unwrap();
    r.commit("base", false).unwrap();
    let mut new = base.clone();
    new[1] = "changed 2".into();
    new[27] = "changed 28".into();
    new.insert(28, "extra".into());
    s.write("work/f.txt", &(new.join("\r\n") + "\r\n"));

    let d = first_diff(&r, "f.txt", false);
    assert_eq!(d.hunks.len(), 2);
    let (a, b) = (d.hunk_id(0), d.hunk_id(1));
    r.apply_hunks("f.txt", false, std::slice::from_ref(&a)).unwrap();
    let left = first_diff(&r, "f.txt", false);
    assert_eq!((left.hunks.len(), left.hunk_id(0)), (1, b.clone()));
    assert!(r.apply_hunks("f.txt", false, std::slice::from_ref(&a)).is_err());

    // Stage only the added line of the second hunk.
    let extra = (0..left.lines.len()).find(|&i| left.text(i) == "extra").unwrap();
    r.apply_lines(&left, false, |i| i == extra).unwrap();
    let idx = s.git("work", &["show", ":f.txt"]);
    assert!(
        idx.contains("changed 2\r") && idx.contains("extra") && idx.contains("line 28") && !idx.contains("changed 28")
    );

    // Take the first hunk back out; the extra line stays.
    r.apply_hunks("f.txt", true, &[a]).unwrap();
    let idx = s.git("work", &["show", ":f.txt"]);
    assert!(idx.contains("line 2\r") && !idx.contains("changed 2\r") && idx.contains("extra"));
    // The working file never moved.
    assert_eq!(s.read("work/f.txt"), new.join("\r\n") + "\r\n");
}

#[test]
fn stale_hunks_are_refused_without_damage() {
    let (s, r) = Sandbox::with_commit("stale");
    s.write("work/a.txt", "ONE\ntwo\nthree\n");
    let d = first_diff(&r, "a.txt", false);
    s.write("work/a.txt", "x\ny\nz\n");
    r.stage_all().unwrap();
    assert!(r.apply_lines(&d, false, |_| true).is_err());
    assert_eq!(s.git("work", &["show", ":a.txt"]), "x\ny\nz");
}

#[test]
fn commits_text_exactly_and_guards_amend() {
    let (s, r) = Sandbox::with_commit("commit");
    assert!(matches!(r.commit("x", false), Err(Error::Refused(_))));
    s.write("work/a.txt", "1\n");
    r.stage_all().unwrap();
    assert!(r.commit("  \n", false).is_err());
    let msg = "Résumé: \"quotes\" $(x) %PATH%\n\n# kept heading\n- body";
    let c = r.commit(msg, false).unwrap();
    assert_eq!(r.message(&c.hash).unwrap(), msg);
    let c2 = r.commit("Better", true).unwrap();
    assert_eq!((c2.subject.as_str(), &c2.parents), ("Better", &c.parents));
    // Once pushed, history is left alone.
    s.git(".", &["init", "-q", "--bare", "hub.git"]);
    s.git("work", &["remote", "add", "origin", "../hub.git"]);
    assert_eq!(r.push().unwrap(), "origin/main");
    let e = r.commit("Again", true).unwrap_err().to_string();
    assert!(e.contains("origin/main"), "{e}");
}

/// `commit` decides without scanning the working tree. In every state here its answer must be
/// the one a full status scan gives, and a refusal must leave HEAD and the index alone.
#[test]
fn commit_checks_agree_with_a_full_status() {
    type Setup = fn(&Sandbox);
    fn conflict(s: &Sandbox, ours: Option<&str>, theirs: Option<&str>) {
        for (branch, text) in [("theirs", theirs), ("main", ours)] {
            s.git("work", if branch == "main" { &["switch", "-q", "main"] } else { &["switch", "-qc", "theirs"] });
            match text {
                Some(t) => s.write("work/a.txt", t),
                None => std::fs::remove_file(s.dir.join("work/a.txt")).unwrap(),
            }
            s.git("work", &["commit", "-qam", branch]);
        }
        let _ = std::process::Command::new("git").current_dir(s.dir.join("work")).args(["merge", "theirs"]).output();
    }
    const LINK: &str = "160000,1111111111111111111111111111111111111111,sub";
    let nothing = "Nothing is staged";
    let resolve = "Resolve and stage";
    let cases: [(&str, &str, Setup); 20] = [
        ("clean", nothing, |_| {}),
        ("edited", nothing, |s| s.write("work/a.txt", "x\n")),
        ("same size edit", nothing, |s| s.write("work/a.txt", "ONE\ntwo\nthree\n")),
        ("rewritten unchanged", nothing, |s| s.write("work/a.txt", "one\ntwo\nthree\n")),
        ("deleted", nothing, |s| std::fs::remove_file(s.dir.join("work/a.txt")).unwrap()),
        ("untracked", nothing, |s| s.write("work/n.txt", "x\n")),
        ("intent to add", nothing, |s| {
            s.write("work/n.txt", "x\n");
            s.git("work", &["add", "-N", "n.txt"]);
        }),
        ("staged edit", "", |s| {
            s.write("work/a.txt", "x\n");
            s.git("work", &["add", "."]);
        }),
        ("staged, then edited back", "", |s| {
            s.write("work/a.txt", "x\n");
            s.git("work", &["add", "."]);
            s.write("work/a.txt", "one\ntwo\nthree\n");
        }),
        ("staged delete", "", |s| drop(s.git("work", &["rm", "-q", "--cached", "a.txt"]))),
        ("staged rename", "", |s| drop(s.git("work", &["mv", "a.txt", "b.txt"]))),
        ("staged mode", "", |s| drop(s.git("work", &["update-index", "--chmod=+x", "a.txt"]))),
        ("staged submodule, told to ignore it", "", |s| {
            s.git("work", &["config", "diff.ignoreSubmodules", "all"]);
            s.git("work", &["update-index", "--add", "--cacheinfo", LINK]);
        }),
        ("external diff tool that sees nothing", "", |s| {
            s.git("work", &["config", "diff.external", "true"]);
            s.git("work", &["config", "diff.trustExitCode", "true"]);
            s.write("work/a.txt", "x\n");
            s.git("work", &["add", "."]);
        }),
        ("both edited", resolve, |s| conflict(s, Some("ours\n"), Some("theirs\n"))),
        ("deleted by us", resolve, |s| conflict(s, None, Some("theirs\n"))),
        ("deleted by them", resolve, |s| conflict(s, Some("ours\n"), None)),
        ("conflict beside a staged file", resolve, |s| {
            conflict(s, None, Some("theirs\n"));
            s.write("work/n.txt", "x\n");
            s.git("work", &["add", "n.txt"]);
        }),
        ("merge that changes nothing", "", |s| {
            s.git("work", &["switch", "-qc", "theirs"]);
            s.git("work", &["commit", "-q", "--allow-empty", "-m", "empty"]);
            s.git("work", &["switch", "-q", "main"]);
            s.git("work", &["merge", "-q", "--no-ff", "--no-commit", "theirs"]);
        }),
        ("cherry-pick emptied", nothing, |s| {
            conflict(s, Some("ours\n"), Some("theirs\n"));
            s.git("work", &["merge", "--abort"]);
            let mut c = std::process::Command::new("git");
            let _ = c.current_dir(s.dir.join("work")).args(["cherry-pick", "theirs"]).output();
            s.git("work", &["checkout", "-q", "HEAD", "--", "a.txt"]);
        }),
    ];
    std::thread::scope(|t| {
        for (i, (name, want, setup)) in cases.into_iter().enumerate() {
            t.spawn(move || {
                let (s, r) = Sandbox::with_commit(&format!("agree{i}"));
                setup(&s);
                let st = r.status().unwrap();
                let by_status = if st.conflicts() > 0 {
                    resolve
                } else if st.staged() == 0 && st.in_progress != Some("merge") {
                    nothing
                } else {
                    ""
                };
                assert_eq!(by_status, want, "{name}: status");
                let state = || (s.git("work", &["rev-parse", "HEAD"]), s.git("work", &["ls-files", "-s"]));
                let before = state();
                match r.commit("x", false) {
                    Ok(c) => {
                        assert_eq!((want, &c.parents[0]), ("", &before.0), "{name}");
                        assert_eq!(state().1, before.1, "{name}: exactly the index was committed");
                        assert_eq!(
                            s.git("work", &["diff", "--cached", "--raw", "--ignore-submodules=none"]),
                            "",
                            "{name}"
                        );
                    }
                    Err(Error::Refused(m)) => {
                        assert!(!want.is_empty() && m.starts_with(want), "{name}: {m}");
                        assert_eq!(state(), before, "{name}");
                    }
                    Err(e) => panic!("{name}: {e}"),
                }
                // Amending is refused in the middle of a merge or cherry-pick, and with conflicts.
                if !want.is_empty() && st.in_progress.is_some() {
                    assert!(matches!(r.commit("x", true), Err(Error::Refused(_))), "{name}: amend");
                    assert_eq!(state(), before, "{name}: amend");
                }
            });
        }
    });
}

#[test]
fn commit_fails_closed_when_the_index_is_unreadable() {
    let (s, r) = Sandbox::with_commit("badindex");
    s.write("work/a.txt", "x\n");
    r.stage_all().unwrap();
    let head = s.git("work", &["rev-parse", "HEAD"]);
    std::fs::write(s.dir.join("work/.git/index"), "not an index").unwrap();
    assert!(matches!(r.commit("x", false), Err(Error::Git(_))));
    assert!(matches!(r.commit("x", true), Err(Error::Git(_))));
    assert_eq!(s.git("work", &["rev-parse", "HEAD"]), head);
}

#[test]
fn hooks_can_reject_a_commit() {
    let (s, r) = Sandbox::with_commit("hook");
    s.write("work/.git/hooks/pre-commit", "#!/bin/sh\necho 'lint failed' >&2\nexit 1\n");
    s.write("work/a.txt", "1\n");
    r.stage_all().unwrap();
    assert_eq!(r.commit("x", false), Err(Error::Git("lint failed".into())));
    assert_eq!(r.status().unwrap().staged(), 1);
}

#[test]
fn history_pages_and_shows_merges() {
    let (s, r) = Sandbox::with_commit("history");
    s.git("work", &["switch", "-qc", "topic"]);
    s.write("work/t.txt", "t\n");
    r.stage_all().unwrap();
    r.commit("topic work", false).unwrap();
    s.git("work", &["switch", "-q", "main"]);
    s.write("work/m.txt", "m\n");
    r.stage_all().unwrap();
    r.commit("main work", false).unwrap();
    s.git("work", &["merge", "-q", "--no-ff", "-m", "join", "topic"]);
    let all = r.log(None, 0, 100).unwrap();
    assert_eq!((all.len(), all[0].parents.len()), (4, 2));
    assert_eq!(r.log(None, 2, 1).unwrap()[0], all[2]);
    assert!(all[0].refs.iter().any(|x| x == "HEAD -> main"));
    let files = r.commit_files(&all[0]).unwrap();
    assert_eq!((files.len(), files[0].path.as_str()), (1, "t.txt"));
    assert_eq!(r.commit_diff(&all[0], &files[0], &|| false).unwrap().adds, 1);
    let root = r.commit_files(&all[3]).unwrap();
    assert_eq!((root[0].letter, root[0].path.as_str()), ('A', "a.txt"));
    assert!(r.resolve("--output=x").is_err() && r.resolve("nope").is_err());
}

#[test]
fn switching_never_loses_edits() {
    let (s, r) = Sandbox::with_commit("switch");
    r.create_branch("feature/x").unwrap();
    s.write("work/a.txt", "feature\n");
    r.stage_all().unwrap();
    r.commit("feature", false).unwrap();
    r.switch("main").unwrap();

    // An unrelated edit comes along.
    s.write("work/note.txt", "mine\n");
    r.switch("feature/x").unwrap();
    assert_eq!(s.read("work/note.txt"), "mine\n");
    r.switch("main").unwrap();

    // A clashing edit blocks the switch and stays put.
    s.write("work/a.txt", "precious\n");
    assert!(matches!(r.switch("feature/x"), Err(Error::WouldOverwrite(_))));
    assert_eq!((s.read("work/a.txt").as_str(), r.status().unwrap().branch.as_deref()), ("precious\n", Some("main")));

    // Stash, switch, come back, restore.
    r.stash_and_switch("feature/x").unwrap();
    assert_eq!(s.read("work/a.txt"), "feature\n");
    assert!(!s.dir.join("work/note.txt").exists());
    r.switch("main").unwrap();
    assert!(r.stash_for("feature/x").unwrap().is_none());
    let st = r.stash_for("main").unwrap().unwrap();
    r.restore_stash(st.index).unwrap();
    assert_eq!((s.read("work/a.txt").as_str(), s.read("work/note.txt").as_str()), ("precious\n", "mine\n"));
    assert!(r.stashes().unwrap().is_empty());

    // A failed switch puts the stash straight back.
    assert!(r.stash_and_switch("no-such-branch").is_err());
    assert_eq!(s.read("work/a.txt"), "precious\n");
    assert!(r.stashes().unwrap().is_empty());
    for bad in ["", "-f", "a..b", "HEAD", "a b", "@{-1}", "x.lock"] {
        assert!(r.create_branch(bad).is_err(), "{bad}");
    }
}

#[test]
fn conflicts_are_reported_and_resolvable() {
    let (s, r) = Sandbox::with_commit("conflict");
    r.create_branch("other").unwrap();
    s.write("work/a.txt", "theirs\n");
    r.stage_all().unwrap();
    r.commit("theirs", false).unwrap();
    r.switch("main").unwrap();
    s.write("work/a.txt", "ours\n");
    r.stage_all().unwrap();
    r.commit("ours", false).unwrap();
    let _ = std::process::Command::new("git").current_dir(&r.root).args(["merge", "other"]).output();
    let st = r.status().unwrap();
    assert_eq!((st.in_progress, st.conflicts()), (Some("merge"), 1));
    let d = first_diff(&r, "a.txt", false);
    assert!((0..d.lines.len()).any(|i| d.text(i).starts_with("<<<<<<<")) && !d.partial);
    assert!(r.commit("x", false).is_err());
    assert!(r.discard(&st.files).is_err());
    assert!(r.stash_and_switch("other").is_err());
    // Leftover markers cannot be staged by accident; unrelated files can.
    s.write("work/free.txt", "x\n");
    for refused in [r.stage_all(), r.stage(&paths(&["a.txt"])), r.stage(&paths(&["."]))] {
        assert!(matches!(&refused, Err(Error::Refused(m)) if m.contains("a.txt")), "{refused:?}");
    }
    r.stage(&paths(&["free.txt"])).unwrap();
    assert_eq!(r.status().unwrap().conflicts(), 1);
    s.write("work/a.txt", "both\n");
    r.stage(&paths(&["a.txt"])).unwrap();
    assert!(r.prepared_message().unwrap().starts_with("Merge branch 'other'"));
    assert_eq!(r.commit("merged", false).unwrap().parents.len(), 2);
}

#[test]
fn discard_can_be_undone() {
    let (s, r) = Sandbox::with_commit("discard");
    s.write("work/gone.txt", "g\n");
    r.stage_all().unwrap();
    r.commit("g", false).unwrap();
    s.write("work/a.txt", "edited\n");
    s.write("work/dir/new.txt", "new\n");
    s.write("work/keep.txt", "keep\n");
    std::fs::remove_file(s.dir.join("work/gone.txt")).unwrap();
    let files: Vec<_> = r.status().unwrap().files.into_iter().filter(|f| f.path != "keep.txt").collect();
    assert_eq!(files.len(), 3);
    let d = r.discard(&files).unwrap();
    assert_eq!(s.read("work/a.txt"), "one\ntwo\nthree\n");
    assert_eq!((s.read("work/gone.txt").as_str(), s.read("work/keep.txt").as_str()), ("g\n", "keep\n"));
    assert!(!s.dir.join("work/dir/new.txt").exists());
    r.undo_discard(&d).unwrap();
    assert_eq!((s.read("work/a.txt").as_str(), s.read("work/dir/new.txt").as_str()), ("edited\n", "new\n"));
    assert!(!s.dir.join("work/gone.txt").exists());
    let evil = FileEntry { path: "../x".into(), index: b'?', work: b'?', ..Default::default() };
    assert!(r.discard(&[evil]).is_err());
}

#[test]
fn syncs_with_a_local_remote_and_never_forces() {
    let (s, r) = Sandbox::with_commit("sync");
    assert!(r.push().is_err());
    s.git(".", &["init", "-q", "--bare", "hub.git"]);
    s.git("work", &["remote", "add", "origin", "../hub.git"]);
    r.push().unwrap();
    s.git(".", &["clone", "-q", "hub.git", "peer"]);
    let peer = s.open("peer");
    s.write("peer/p.txt", "p\n");
    peer.stage_all().unwrap();
    peer.commit("peer", false).unwrap();
    s.git("peer", &["push", "-q", "origin", "HEAD:refs/heads/topic"]);
    assert_eq!(peer.push().unwrap(), "origin/main");

    r.fetch().unwrap();
    assert_eq!(r.status().unwrap().behind, 1);
    r.pull().unwrap();
    assert_eq!(s.read("work/p.txt"), "p\n");

    // Remote-only branches become local tracking branches.
    assert!(r.branches().unwrap().iter().any(|b| b.remote && b.name == "origin/topic"));
    assert_eq!(r.switch("origin/topic").unwrap(), "topic");
    assert_eq!(r.status().unwrap().upstream.as_deref(), Some("origin/topic"));
    r.switch("main").unwrap();

    // Both sides move: pull refuses to merge, push refuses to overwrite.
    for (repo, dir) in [(&peer, "peer"), (&r, "work")] {
        s.write(&format!("{dir}/{dir}.txt"), "d\n");
        repo.stage_all().unwrap();
        repo.commit(dir, false).unwrap();
    }
    peer.push().unwrap();
    assert!(r.push().is_err());
    let e = r.pull().unwrap_err();
    assert!(matches!(&e, Error::Refused(m) if m.contains("fast-forward")), "{e:?}");
    assert_eq!(s.git("hub.git", &["log", "-1", "--format=%s", "main"]), "peer");
}

#[test]
fn reads_leave_the_index_lock_alone_and_can_be_cancelled() {
    let (s, r) = Sandbox::with_commit("locks");
    s.write("work/a.txt", "changed\n");
    let lock = s.dir.join("work/.git/index.lock");
    std::fs::write(&lock, "").unwrap();
    assert_eq!(r.status().unwrap().unstaged(), 1);
    assert_eq!(first_diff(&r, "a.txt", false).adds, 1);
    assert!(r.stage_all().is_err());
    std::fs::remove_file(&lock).unwrap();
    let f = r.entry("a.txt").unwrap();
    assert!(matches!(r.file_diff(&f, false, &|| true), Err(Error::Cancelled)));
}
