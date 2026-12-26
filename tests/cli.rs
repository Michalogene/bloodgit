mod common;
use bloodgit_core::json::Json;
use common::*;
use std::io::Write;
use std::process::{Command, Stdio};

fn bgit(s: &Sandbox, args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_bgit"))
        .current_dir(s.dir.join("work"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(stdin.unwrap_or("").as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    let t = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (o.status.code().unwrap(), t(o.stdout), t(o.stderr))
}

#[test]
fn a_whole_session_on_the_command_line() {
    let (s, _r) = Sandbox::with_commit("cli");
    s.write("work/a.txt", "one\n2\nthree\n");
    s.write("work/b.txt", "b\n");
    let (code, out, _) = bgit(&s, &["status"], None);
    assert!(code == 0 && out.contains("modified     a.txt") && out.contains("untracked    b.txt"), "{out}");
    assert!(bgit(&s, &["diff"], None).1.contains("-two\n+2"));

    let (_, out, _) = bgit(&s, &["--json", "hunks", "a.txt"], None);
    let j = Json::parse(&out).unwrap();
    let id = j.get("hunks").unwrap().arr().unwrap()[0].get("id").unwrap().str().unwrap().to_string();
    assert_eq!(bgit(&s, &["stage", "a.txt", "--hunk", &id], None).0, 0);
    let (code, out, _) = bgit(&s, &["commit", "-m", "-"], Some("From stdin\n\nBody"));
    assert!(code == 0 && out.contains("From stdin"), "{out}");
    assert!(bgit(&s, &["show", "HEAD"], None).1.contains("Body"));
    assert!(bgit(&s, &["log", "-n", "1"], None).1.contains("From stdin (Test User)"));
    assert_eq!(bgit(&s, &["switch", "--create", "topic"], None).1, "Now on topic\n");
    assert!(bgit(&s, &["branches"], None).1.contains("* topic"));
}

#[test]
fn exit_codes_and_errors() {
    let (s, _r) = Sandbox::with_commit("cli-err");
    for bad in [
        &["frob"][..],
        &["status", "x"],
        &["commit"],
        &["stage"],
        &["--nope"],
        &["log", "-n", "x"],
        &["stage", "--all", "a.txt"],
        &[],
    ] {
        assert_eq!(bgit(&s, bad, None).0, 2, "{bad:?}");
    }
    let (code, out, _) = bgit(&s, &["--json", "commit", "-m", "x"], None);
    assert_eq!((code, out.as_str()), (1, "{\"error\":\"Nothing is staged.\"}\n"));
    let (code, _, err) = bgit(&s, &["-C", "C:\\", "status"], None);
    assert!(code == 1 && err.contains("not inside a Git working tree"));
    assert_eq!(bgit(&s, &["help"], None).0, 0);
}

#[test]
fn mcp_session_over_stdio() {
    let (s, _r) = Sandbox::with_commit("mcp");
    s.write("work/a.txt", "one\ntwo\nthree\nfour\n");
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"stage","arguments":{"paths":["a.txt"]}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"commit","arguments":{"message":"By agent"}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"commit","arguments":{"message":"Empty"}}}"#,
    ]
    .join("\n");
    let (code, out, _) = bgit(&s, &["mcp"], Some(&input));
    let replies: Vec<Json> = out.lines().map(|l| Json::parse(l).unwrap()).collect();
    assert_eq!((code, replies.len()), (0, 5));
    let result = |i: usize| replies[i].get("result").unwrap().clone();
    assert_eq!(result(1).get("tools").unwrap().arr().unwrap().len(), 10);
    assert_eq!(result(2).get("structuredContent").unwrap().get("staged_count").unwrap().num(), Some(1.0));
    assert_eq!(result(3).get("structuredContent").unwrap().get("subject").unwrap().str(), Some("By agent"));
    assert_eq!(result(4).get("isError").unwrap().bool(), Some(true));
    assert_eq!(s.git("work", &["log", "-1", "--format=%s"]), "By agent");
}
