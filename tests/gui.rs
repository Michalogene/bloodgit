//! Drives the real window with posted messages and checks what happened to the repository.
//! Windows open without taking the keyboard focus.

mod common;
use bloodgit_core::Repo;
use common::*;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// Command numbers from src/gui/app.rs.
const CHANGES: usize = 102;
const HISTORY: usize = 103;
const BRANCHES: usize = 105;
const COMMIT: usize = 106;
const STAGE_ALL: usize = 107;
const UNSTAGE_ALL: usize = 108;
const TOGGLE: usize = 109;
const DISCARD: usize = 110;
const PUSH: usize = 113;
const TOAST_ACTION: usize = 116;
const CONFIRM: usize = 117;
const CANCEL: usize = 118;
const RESTORE_STASH: usize = 120;
const SUMMARY: i32 = 0;
const BODY: i32 = 1;
const OVERLAY: i32 = 3;

struct Ui {
    child: Child,
    hwnd: HWND,
}

impl Ui {
    fn start(s: &Sandbox, name: &str) -> Ui {
        let child = Command::new(env!("CARGO_BIN_EXE_bloodgit"))
            .arg(s.dir.join("work"))
            .env("BLOODGIT_SETTINGS_DIR", s.dir.join("settings"))
            .show_window(SW_SHOWNOACTIVATE.0 as u16)
            .spawn()
            .unwrap();
        let mut ui = Ui { child, hwnd: HWND::default() };
        until(name, || {
            let mut find = (ui.child.id(), HWND::default());
            unsafe {
                let _ = EnumWindows(Some(pick), LPARAM(&mut find as *mut _ as isize));
            }
            ui.hwnd = find.1;
            !find.1.is_invalid()
        });
        ui
    }

    fn cmd(&self, id: usize) {
        unsafe { PostMessageW(Some(self.hwnd), WM_COMMAND, WPARAM(id), LPARAM(0)).unwrap() }
    }

    fn key(&self, vk: usize) {
        unsafe { PostMessageW(Some(self.hwnd), WM_KEYDOWN, WPARAM(vk), LPARAM(0)).unwrap() }
    }

    fn text(&self, id: i32, t: &str) {
        let v: Vec<u16> = t.encode_utf16().chain([0]).collect();
        unsafe {
            let e = GetDlgItem(Some(self.hwnd), id).unwrap();
            SendMessageW(e, WM_SETTEXT, None, Some(LPARAM(v.as_ptr() as isize)));
        }
    }

    fn title(&self) -> String {
        let mut b = [0u16; 300];
        let n = unsafe { GetWindowTextW(self.hwnd, &mut b) } as usize;
        String::from_utf16_lossy(&b[..n])
    }

    fn wait_title(&self, part: &str) {
        until(&format!("title with {part:?}, have {:?}", self.title()), || self.title().contains(part));
    }

    /// Closes the window normally and returns the exit code.
    fn close(mut self) -> i32 {
        unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() }
        let mut code = None;
        until("exit", || {
            code = self.child.try_wait().unwrap();
            code.is_some()
        });
        code.unwrap().code().unwrap()
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        // Killing the app could strand a git.exe it is starting, so ask first.
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(3) && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

unsafe extern "system" fn pick(h: HWND, l: LPARAM) -> BOOL {
    let find = &mut *(l.0 as *mut (u32, HWND));
    let mut pid = 0;
    GetWindowThreadProcessId(h, Some(&mut pid));
    if pid == find.0 && IsWindowVisible(h).as_bool() {
        find.1 = h;
        return FALSE;
    }
    TRUE
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(15), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Lets a picker finish loading its list; it has no outward sign of being ready.
fn settle() {
    std::thread::sleep(Duration::from_millis(500));
}

fn staged(r: &Repo) -> usize {
    r.status().map_or(99, |s| s.staged())
}

#[test]
fn stage_commit_and_live_refresh() {
    let (s, r) = Sandbox::with_commit("gui-commit");
    let ui = Ui::start(&s, "window");
    ui.wait_title("work · main (0 changes)");

    // Saving files elsewhere shows up without asking.
    s.write("work/a.txt", "one\n2\nthree\n");
    s.write("work/b.txt", "b\n");
    ui.wait_title("(2 changes)");

    ui.cmd(STAGE_ALL);
    until("staged", || staged(&r) == 2);
    settle();
    ui.cmd(UNSTAGE_ALL);
    until("unstaged", || staged(&r) == 0);
    settle();
    ui.cmd(TOGGLE); // the selected file only
    until("one staged", || staged(&r) == 1);
    settle();

    ui.cmd(COMMIT); // no summary yet, so nothing may happen
    settle();
    assert_eq!(r.log(None, 0, 9).unwrap().len(), 1);
    ui.text(SUMMARY, "Écrit depuis l'app");
    ui.text(BODY, "First line\r\nSecond \"line\"");
    ui.cmd(COMMIT);
    until("commit", || r.log(None, 0, 9).unwrap().len() == 2);
    let c = r.commit_info("HEAD").unwrap();
    assert_eq!(r.message(&c.hash).unwrap(), "Écrit depuis l'app\n\nFirst line\nSecond \"line\"");
    ui.wait_title("(1 change)");

    ui.cmd(HISTORY);
    settle();
    ui.key(0x28);
    ui.cmd(CHANGES);
    assert_eq!(ui.close(), 0);
    let saved = s.read("settings/bloodgit-settings.txt");
    assert!(saved.contains("work") && saved.contains("window="), "{saved}");
}

#[test]
fn blocked_switch_offers_a_stash() {
    let (s, r) = Sandbox::with_commit("gui-switch");
    r.create_branch("topic").unwrap();
    s.write("work/a.txt", "topic\n");
    r.stage_all().unwrap();
    r.commit("topic", false).unwrap();
    r.switch("main").unwrap();
    s.write("work/a.txt", "precious\n");
    let ui = Ui::start(&s, "window");
    ui.wait_title("main (1 change)");

    ui.cmd(BRANCHES);
    settle();
    ui.text(OVERLAY, "topic");
    settle();
    ui.key(0x0D);
    settle();
    settle();
    // The question is open and nothing has moved; other commands wait for the answer.
    ui.cmd(STAGE_ALL);
    settle();
    assert_eq!((s.read("work/a.txt").as_str(), staged(&r)), ("precious\n", 0));
    ui.cmd(CONFIRM);
    ui.wait_title("topic (0 changes)");
    assert_eq!(s.read("work/a.txt"), "topic\n");

    ui.cmd(BRANCHES);
    settle();
    ui.text(OVERLAY, "main");
    settle();
    ui.key(0x0D);
    ui.wait_title("main (0 changes)");
    settle();
    ui.cmd(RESTORE_STASH);
    until("restored", || s.read("work/a.txt") == "precious\n");

    ui.cmd(BRANCHES);
    settle();
    ui.text(OVERLAY, "brand new");
    settle();
    ui.key(0x0D);
    ui.wait_title("brand-new (1 change)");
    assert_eq!(ui.close(), 0);
}

#[test]
fn discard_asks_then_undoes() {
    let (s, _r) = Sandbox::with_commit("gui-discard");
    s.write("work/a.txt", "draft\n");
    let ui = Ui::start(&s, "window");
    ui.wait_title("(1 change)");
    ui.cmd(DISCARD);
    settle();
    ui.cmd(CANCEL);
    settle();
    assert_eq!(s.read("work/a.txt"), "draft\n");
    ui.cmd(DISCARD);
    settle();
    ui.cmd(CONFIRM);
    until("discarded", || s.read("work/a.txt") == "one\ntwo\nthree\n");
    ui.wait_title("(0 changes)");
    settle();
    ui.cmd(TOAST_ACTION);
    until("undone", || s.read("work/a.txt") == "draft\n");
    assert_eq!(ui.close(), 0);
}

#[test]
fn survives_bad_input_and_odd_folders() {
    let s = Sandbox::new("gui-odd");
    // An empty repository, every command number, junk messages, tiny and huge sizes.
    s.git(".", &["init", "-q", "work"]);
    let ui = Ui::start(&s, "window");
    ui.wait_title("work · main (0 changes)");
    for id in (0..140).filter(|i| ![100, 121, 122].contains(i)) {
        ui.cmd(id); // skips the folder dialog, Explorer and the terminal
    }
    for vk in [0x1B, 0x28, 0x26, 0x22, 0x21, 0x24, 0x23, 0x20, 0x2E, 0x09, 0x09, 0x09, 0x0D, 0x1B] {
        ui.key(vk);
    }
    for (w, h) in [(300, 200), (2400, 1500), (900, 700)] {
        unsafe {
            SetWindowPos(ui.hwnd, None, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE).unwrap();
        }
        settle();
    }
    for msg in [WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SIZE] {
        unsafe { PostMessageW(Some(ui.hwnd), msg, WPARAM(0), LPARAM(0x7FFF_7FFF)).unwrap() }
    }
    ui.wait_title("work · main (0 changes)");
    assert_eq!(ui.close(), 0);
}

#[test]
fn never_pushes_by_itself() {
    let (s, r) = Sandbox::with_commit("gui-push");
    s.git(".", &["init", "-q", "--bare", "hub.git"]);
    s.git("work", &["remote", "add", "origin", "../hub.git"]);
    let ui = Ui::start(&s, "window");
    ui.wait_title("(0 changes)");
    s.write("work/a.txt", "new\n");
    ui.wait_title("(1 change)");
    ui.text(SUMMARY, "Local only");
    settle();
    ui.cmd(COMMIT);
    until("commit", || r.log(None, 0, 9).unwrap().len() == 2);
    settle();
    assert_eq!(s.git("hub.git", &["for-each-ref"]), "");
    ui.cmd(PUSH);
    until("pushed", || !s.git("hub.git", &["for-each-ref"]).is_empty());
    assert_eq!(ui.close(), 0);
}
