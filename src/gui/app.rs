//! Application state and behaviour. Painting lives in `view.rs`, window plumbing in `main.rs`.
//!
//! Git always runs on background threads. Results come back as [`Msg`] values; anything that
//! answers an outdated question is dropped.

use crate::gfx::*;
use crate::watch::Watcher;
use bloodgit_core::settings::Settings;
use bloodgit_core::util::plural;
use bloodgit_core::*;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_RESULT: u32 = WM_APP + 1;
pub const WM_FILES: u32 = WM_APP + 2;
pub const TIMER_FILES: usize = 1;
pub const TIMER_ANIM: usize = 2;
pub const TIMER_TOAST: usize = 3;

/// Every action, by number. Menus, shortcuts and automated tests all send these as WM_COMMAND.
pub mod cmd {
    pub const OPEN: u16 = 100;
    pub const REFRESH: u16 = 101;
    pub const CHANGES: u16 = 102;
    pub const HISTORY: u16 = 103;
    pub const REPOS: u16 = 104;
    pub const BRANCHES: u16 = 105;
    pub const COMMIT: u16 = 106;
    pub const STAGE_ALL: u16 = 107;
    pub const UNSTAGE_ALL: u16 = 108;
    pub const TOGGLE: u16 = 109;
    pub const DISCARD: u16 = 110;
    pub const FETCH: u16 = 111;
    pub const PULL: u16 = 112;
    pub const PUSH: u16 = 113;
    pub const HELP: u16 = 114;
    pub const COPY: u16 = 115;
    pub const TOAST_ACTION: u16 = 116;
    pub const CONFIRM: u16 = 117;
    pub const CANCEL: u16 = 118;
    pub const AMEND: u16 = 119;
    pub const RESTORE_STASH: u16 = 120;
    pub const EXPLORER: u16 = 121;
    pub const TERMINAL: u16 = 122;
    pub const COPY_PATH: u16 = 123;
    pub const COPY_HASH: u16 = 124;
    pub const COPY_MESSAGE: u16 = 125;
    pub const THEME_SYSTEM: u16 = 126;
    pub const THEME_DARK: u16 = 127;
    pub const THEME_LIGHT: u16 = 128;
    pub const STAGE_LINES: u16 = 130;
    pub const SELECT_ALL: u16 = 131;
}

pub const E_SUMMARY: usize = 0;
pub const E_BODY: usize = 1;
pub const E_SEARCH: usize = 2;
pub const E_OVERLAY: usize = 3;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Changes,
    History,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pane {
    Changes,
    Log,
    Files,
    Diff,
    Overlay,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    None,
    Command(u16),
    Tab(Tab),
    Row(usize),
    RowToggle(usize),
    SectionToggle(bool),
    LogRow(usize),
    FileRow(usize),
    OverlayRow(usize),
    Recent(usize),
    Hunk(usize),
    DiffArea,
    Thumb(Pane),
    Splitter,
    Field(usize),
    ToggleBody,
    Scrim,
    Inert,
    Minimize,
    Maximize,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Row {
    Section { staged: bool, count: usize },
    File { index: usize, staged: bool },
}

#[derive(Clone, PartialEq)]
pub enum DiffKey {
    Work { entry: FileEntry, staged: bool },
    Commit { commit: Commit, file: CommitFile },
}

impl DiffKey {
    pub fn path(&self) -> &str {
        match self {
            DiffKey::Work { entry, .. } => &entry.path,
            DiffKey::Commit { file, .. } => &file.path,
        }
    }
    fn same_place(&self, o: &DiffKey) -> bool {
        match (self, o) {
            (DiffKey::Work { entry: a, staged: x }, DiffKey::Work { entry: b, staged: y }) => {
                a.path == b.path && x == y
            }
            (DiffKey::Commit { commit: a, file: x }, DiffKey::Commit { commit: b, file: y }) => {
                a.hash == b.hash && x == y
            }
            _ => false,
        }
    }
}

pub struct Detail {
    pub commit: Commit,
    pub body: String,
    pub files: Vec<CommitFile>,
    pub cursor: usize,
    pub open: bool,
}

#[derive(Clone)]
pub enum Pending {
    Discard(Vec<FileEntry>),
    StashAndSwitch(String),
}

pub enum Overlay {
    None,
    Repos,
    Branches,
    Help,
    Confirm { title: String, text: String, button: &'static str, then: Pending },
}

#[derive(Clone)]
pub enum OverlayRow {
    OpenFolder,
    Repo(PathBuf),
    Branch(usize),
    Create(String),
}

#[derive(Clone)]
pub enum Undo {
    Discard(Discarded),
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub icon: char,
    pub action: Option<(&'static str, Undo)>,
}

const DONE: char = '\u{E73E}';

pub enum Out {
    Text(String),
    Committed(Commit),
    Discarded(Discarded),
    AmendReady(String),
    Switched(String),
    Quiet,
}

pub struct Opened {
    repo: Repo,
    /// The first status, already being read.
    fresh: Receiver<(Duration, Result<Fresh>)>,
}

/// Opens a repository in the background and goes straight on to read its status.
/// Needs no window, so start-up can call it first and draw while Git works.
pub fn begin_open(path: PathBuf) -> Receiver<Result<Opened>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let repo = match Git::locate().and_then(|g| Repo::open(&g, &path)) {
            Ok(r) => r,
            Err(e) => return drop(tx.send(Err(e))),
        };
        let (status_tx, fresh) = channel();
        let _ = tx.send(Ok(Opened { repo: repo.clone(), fresh }));
        let _ = status_tx.send(read_fresh(&repo));
    });
    rx
}

fn read_fresh(repo: &Repo) -> (Duration, Result<Fresh>) {
    let t = Instant::now();
    let res = std::thread::scope(|s| {
        let remotes = s.spawn(|| repo.remotes());
        let status = repo.status()?;
        let stash = match &status.branch {
            Some(b) if status.stashes > 0 => repo.stash_for(b)?,
            _ => None,
        };
        Ok(Fresh {
            stash,
            remotes: remotes.join().unwrap_or(Ok(Vec::new()))?.len(),
            message: status.in_progress.and_then(|_| repo.prepared_message()),
            status,
        })
    });
    (t.elapsed(), res)
}

pub struct Fresh {
    status: Status,
    stash: Option<Stash>,
    remotes: usize,
    message: Option<String>,
}

pub enum Msg {
    Opened(PathBuf, Result<Opened>),
    Status(u64, Duration, Result<Fresh>),
    Diff(u64, DiffKey, Result<Diff>),
    Log(u64, usize, Result<Vec<Commit>>),
    Detail(u64, Commit, Result<(String, Vec<CommitFile>)>),
    Branches(u64, Result<Vec<Branch>>),
    Done(u64, Option<String>, Result<Out>),
}

/// Work that runs a modal loop and so must wait until the app is no longer borrowed.
pub enum After {
    PickFolder,
    Menu(Vec<(u16, &'static str, bool)>),
}

#[derive(Default, Clone, Copy)]
pub struct Scroll {
    pub y: f32,
    pub content: f32,
    pub area: R,
}

impl Scroll {
    pub fn layout(&mut self, area: R, content: f32) {
        self.area = area;
        self.content = content;
        self.y = self.y.clamp(0.0, (content - area.h).max(0.0));
    }
    pub fn reveal(&mut self, top: f32, h: f32) {
        if top < self.y {
            self.y = top;
        } else if top + h > self.y + self.area.h {
            self.y = top + h - self.area.h;
        }
    }
    pub fn thumb(&self) -> Option<R> {
        if self.content <= self.area.h + 0.5 || self.area.h < 40.0 {
            return None;
        }
        let h = (self.area.h * self.area.h / self.content).max(28.0);
        let y = self.y / (self.content - self.area.h) * (self.area.h - h);
        Some(r(self.area.right() - 10.0, self.area.y + y, 10.0, h))
    }
}

pub enum Drag {
    None,
    Thumb(Pane, f32),
    Splitter,
    Lines(usize),
}

pub const ROW: f32 = 28.0;
pub const LOG_ROW: f32 = 50.0;
pub const LINE: f32 = 20.0;
pub const OV_ROW: f32 = 40.0;
const LOG_FIRST: usize = 200;
const LOG_PAGE: usize = 2000;
/// While a filter is typed, older history loads by itself up to this many commits.
const LOG_FILTER_CAP: usize = 50_000;

pub struct App {
    pub hwnd: HWND,
    pub g: Option<Gfx>,
    pub settings: Settings,
    pub git: Result<Git>,
    pub repo: Option<Arc<Repo>>,
    pub opening: Option<PathBuf>,
    session: u64,
    watcher: Option<Watcher>,

    pub status: Status,
    pub loaded: bool,
    pub remotes: usize,
    pub stash: Option<Stash>,
    status_busy: bool,
    status_again: bool,
    status_cost: Duration,
    status_at: Instant,
    prefilled: bool,

    pub tab: Tab,
    pub rows: Vec<Row>,
    pub cursor: usize,
    anchor: usize,
    pub selected: BTreeSet<usize>,

    pub diff: Option<Arc<Diff>>,
    pub shown: Option<DiffKey>,
    pub wanted: Option<DiffKey>,
    diff_gen: Arc<AtomicU64>,
    diff_asked: Instant,
    pub diff_x: f32,
    pub longest: usize,
    pub lines: Option<(usize, usize)>,

    pub log: Vec<Commit>,
    pub log_end: bool,
    log_busy: bool,
    log_gen: u64,
    log_head: Option<String>,
    pub log_view: Option<Vec<usize>>,
    pub log_cursor: usize,
    detail_gen: u64,
    pub detail: Option<Detail>,

    pub branches: Vec<Branch>,
    pub overlay: Overlay,
    pub ov_rows: Vec<OverlayRow>,
    pub ov_cursor: usize,

    pub amend: bool,
    pub busy: Option<&'static str>,
    pub toast: Option<Toast>,
    pub after: Option<After>,

    pub hits: Vec<(R, Hit)>,
    pub hover: Hit,
    pub pressed: Hit,
    pub drag: Drag,
    pub scroll: [Scroll; 5],
    pub focus_diff: bool,
    pub edits: [HWND; 4],
    pub edit_rects: [Option<R>; 4],
    pub focused: Option<usize>,
    pub maximized: bool,
    pub active: bool,
}

pub fn text_of(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h);
        if n == 0 {
            return String::new();
        }
        let mut b = vec![0u16; n as usize + 1];
        let n = GetWindowTextW(h, &mut b);
        String::from_utf16_lossy(&b[..n as usize]).replace("\r\n", "\n")
    }
}

impl App {
    pub fn new(hwnd: HWND, g: Gfx, settings: Settings, edits: [HWND; 4]) -> App {
        App {
            hwnd,
            g: Some(g),
            settings,
            git: Git::locate(),
            repo: None,
            opening: None,
            session: 0,
            watcher: None,
            status: Status::default(),
            loaded: false,
            remotes: 0,
            stash: None,
            status_busy: false,
            status_again: false,
            status_cost: Duration::ZERO,
            status_at: Instant::now(),
            prefilled: false,
            tab: Tab::Changes,
            rows: Vec::new(),
            cursor: 0,
            anchor: 0,
            selected: BTreeSet::new(),
            diff: None,
            shown: None,
            wanted: None,
            diff_gen: Arc::new(AtomicU64::new(0)),
            diff_asked: Instant::now(),
            diff_x: 0.0,
            longest: 0,
            lines: None,
            log: Vec::new(),
            log_end: false,
            log_busy: false,
            log_gen: 0,
            log_head: None,
            log_view: None,
            log_cursor: 0,
            detail_gen: 0,
            detail: None,
            branches: Vec::new(),
            overlay: Overlay::None,
            ov_rows: Vec::new(),
            ov_cursor: 0,
            amend: false,
            busy: None,
            toast: None,
            after: None,
            hits: Vec::new(),
            hover: Hit::None,
            pressed: Hit::None,
            drag: Drag::None,
            scroll: [Scroll::default(); 5],
            focus_diff: false,
            edits,
            edit_rects: [None; 4],
            focused: None,
            maximized: false,
            active: true,
        }
    }

    pub fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Runs `job` on a background thread and delivers its message to the window.
    fn spawn(&self, job: impl FnOnce() -> Msg + Send + 'static) {
        let hwnd = self.hwnd.0 as usize;
        std::thread::spawn(move || {
            let m = Box::into_raw(Box::new(job()));
            unsafe {
                if PostMessageW(Some(HWND(hwnd as *mut _)), WM_RESULT, WPARAM(0), LPARAM(m as isize)).is_err() {
                    drop(Box::from_raw(m)); // the window is gone
                }
            }
        });
    }

    fn timer(&self, id: usize, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd), id, ms, None);
        }
    }

    // ------------------------------------------------------------ repository

    pub fn open(&mut self, path: PathBuf) {
        let rx = begin_open(path.clone());
        self.await_open(path, rx);
    }

    pub fn await_open(&mut self, path: PathBuf, rx: Receiver<Result<Opened>>) {
        self.close_overlay();
        self.opening = Some(path.clone());
        self.timer(TIMER_ANIM, 33);
        self.spawn(move || {
            let res = rx.recv().unwrap_or(Err(Error::Cancelled));
            Msg::Opened(path, res)
        });
        self.redraw();
    }

    fn opened(&mut self, path: PathBuf, res: Result<Opened>) {
        if self.opening.as_ref() != Some(&path) {
            return;
        }
        self.opening = None;
        let o = match res {
            Ok(o) => o,
            Err(e) => {
                if matches!(e, Error::NotARepo(_)) || !path.is_dir() {
                    self.settings.forget(&path);
                }
                return self.error(e.to_string());
            }
        };
        self.session += 1;
        self.settings.remember(&o.repo.root);
        self.settings.save();
        let hwnd = self.hwnd.0 as usize;
        self.watcher = Watcher::new(&o.repo.root, move || unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_FILES, WPARAM(0), LPARAM(0));
        });
        self.repo = Some(Arc::new(o.repo));
        self.remotes = 0;
        self.status = Status::default();
        self.loaded = false;
        self.status_busy = false;
        self.stash = None;
        self.prefilled = false;
        self.rows.clear();
        self.selected.clear();
        self.cursor = 0;
        self.show_diff(None);
        self.log.clear();
        self.log_view = None;
        self.log_end = false;
        self.log_busy = false;
        self.log_gen += 1;
        self.log_head = None;
        self.detail = None;
        self.branches.clear();
        self.amend = false;
        self.toast = None;
        self.scroll = Default::default();
        self.set_text(E_SUMMARY, "");
        self.set_text(E_BODY, "");
        self.set_text(E_SEARCH, "");
        self.status_busy = true;
        self.status_again = false;
        let (session, fresh) = (self.session, o.fresh);
        self.spawn(move || {
            let (cost, res) = fresh.recv().unwrap_or((Duration::ZERO, Err(Error::Cancelled)));
            Msg::Status(session, cost, res)
        });
        if self.tab == Tab::History {
            self.load_log(true);
        }
    }

    pub fn refresh(&mut self) {
        let Some(repo) = self.repo.clone() else { return };
        if self.status_busy {
            self.status_again = true;
            return;
        }
        self.status_busy = true;
        self.status_again = false;
        self.timer(TIMER_ANIM, 33);
        let session = self.session;
        self.spawn(move || {
            let (cost, res) = read_fresh(&repo);
            Msg::Status(session, cost, res)
        });
    }

    /// Something changed on disk. Waits for a pause, and leaves a slow repository more time
    /// between scans so a running build does not keep Git busy.
    pub fn files_changed(&self) {
        let rest = (self.status_cost * 8).max(Duration::from_millis(300));
        let wait = rest.saturating_sub(self.status_at.elapsed()).max(Duration::from_millis(250));
        self.timer(TIMER_FILES, wait.as_millis() as u32);
    }

    fn got_status(&mut self, cost: Duration, res: Result<Fresh>) {
        self.status_busy = false;
        self.status_cost = cost;
        self.status_at = Instant::now();
        match res {
            Ok(f) => {
                if f.status != self.status || !self.loaded {
                    self.apply_status(f.status);
                }
                self.stash = f.stash;
                self.remotes = f.remotes;
                self.loaded = true;
                if self.status.in_progress.is_none() {
                    self.prefilled = false;
                } else if let (false, Some(m)) = (self.prefilled, f.message) {
                    self.prefilled = true;
                    if self.text(E_SUMMARY).is_empty() && self.text(E_BODY).is_empty() {
                        self.set_message(&m);
                    }
                }
                if self.log_head != self.status.head {
                    self.log_head = self.status.head.clone();
                    if self.tab == Tab::History {
                        self.load_log(true);
                    } else {
                        self.log.clear(); // reloaded when the tab opens
                        self.log_end = false;
                    }
                }
                // Same status does not mean same content, so the open diff is read again.
                if self.tab == Tab::Changes {
                    self.select_current(true);
                }
            }
            Err(e) => self.error(e.to_string()),
        }
        self.title();
        if self.status_again {
            self.refresh();
        }
        self.redraw();
    }

    fn title(&self) {
        let t = match &self.repo {
            Some(r) if self.loaded => {
                let n = self.status.files.len();
                format!("{} · {} ({}) - BloodGit", r.name(), self.status.head_label(), plural(n, "change"))
            }
            Some(r) => format!("{} - BloodGit", r.name()),
            None => "BloodGit".into(),
        };
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(t));
        }
    }

    fn apply_status(&mut self, s: Status) {
        // Keep the selection on the same files, not on the same positions.
        let key = |st: &Status, row: &Row| match *row {
            Row::File { index, staged } => Some((st.files[index].path.clone(), staged)),
            _ => None,
        };
        let old: HashSet<_> = self.selected.iter().filter_map(|&i| key(&self.status, self.rows.get(i)?)).collect();
        let old_cursor = self.rows.get(self.cursor).and_then(|x| key(&self.status, x));

        let mut rows = Vec::with_capacity(s.files.len() + 2);
        for staged in [true, false] {
            let count = if staged { s.staged() } else { s.unstaged() };
            if count == 0 {
                continue;
            }
            rows.push(Row::Section { staged, count });
            for (index, f) in s.files.iter().enumerate() {
                if if staged { f.staged() } else { f.unstaged() } {
                    rows.push(Row::File { index, staged });
                }
            }
        }
        self.selected.clear();
        let mut cursor = None;
        if !old.is_empty() {
            for (i, row) in rows.iter().enumerate() {
                let Some(k) = key(&s, row) else { continue };
                if old.contains(&k) {
                    self.selected.insert(i);
                }
                if old_cursor.as_ref() == Some(&k) {
                    cursor = Some(i);
                }
            }
        }
        self.status = s;
        self.rows = rows;
        self.cursor = cursor.unwrap_or_else(|| {
            // The file moved away: settle on whatever took its place.
            let at = self.cursor.min(self.rows.len().saturating_sub(1));
            let is_file = |i: &usize| matches!(self.rows[*i], Row::File { .. });
            (at..self.rows.len()).find(is_file).or_else(|| (0..at).rev().find(is_file)).unwrap_or(0)
        });
        if !self.selected.contains(&self.cursor) {
            self.selected.clear();
            if !self.rows.is_empty() {
                self.selected.insert(self.cursor);
            }
            self.anchor = self.cursor;
        }
    }

    // ------------------------------------------------------------ selection and diffs

    pub fn selected_files(&self) -> Vec<(FileEntry, bool)> {
        self.selected
            .iter()
            .filter_map(|&i| match *self.rows.get(i)? {
                Row::File { index, staged } => Some((self.status.files[index].clone(), staged)),
                _ => None,
            })
            .collect()
    }

    fn select_current(&mut self, reload: bool) {
        let key = match self.rows.get(self.cursor) {
            Some(&Row::File { index, staged }) => {
                Some(DiffKey::Work { entry: self.status.files[index].clone(), staged })
            }
            _ => None,
        };
        if reload || key != self.wanted {
            self.show_diff(key);
        }
    }

    fn show_diff(&mut self, key: Option<DiffKey>) {
        let gen = self.diff_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.wanted = key.clone();
        let (Some(key), Some(repo)) = (key, self.repo.clone()) else {
            self.diff = None;
            self.shown = None;
            self.lines = None;
            return self.redraw();
        };
        self.diff_asked = Instant::now();
        self.timer(TIMER_ANIM, 33);
        let latest = self.diff_gen.clone();
        self.spawn(move || {
            // A newer selection stops this read, so holding an arrow key stays smooth.
            let stale = || latest.load(Ordering::SeqCst) != gen;
            let res = if stale() {
                Err(Error::Cancelled)
            } else {
                match &key {
                    DiffKey::Work { entry, staged } => repo.file_diff(entry, *staged, &stale),
                    DiffKey::Commit { commit, file } => repo.commit_diff(commit, file, &stale),
                }
            };
            Msg::Diff(gen, key, res)
        });
        self.redraw();
    }

    fn got_diff(&mut self, gen: u64, key: DiffKey, res: Result<Diff>) {
        if gen != self.diff_gen.load(Ordering::SeqCst) {
            return;
        }
        let d = match res {
            Ok(d) => d,
            Err(Error::Cancelled) => return,
            Err(e) => Diff::note(e.to_string()),
        };
        let same = self.shown.as_ref().is_some_and(|s| s.same_place(&key));
        let unchanged = same && self.diff.as_ref().is_some_and(|o| o.raw() == d.raw() && o.note == d.note);
        self.shown = Some(key);
        if unchanged {
            return self.redraw(); // keeps the line selection
        }
        if !same {
            self.scroll[Pane::Diff as usize].y = 0.0;
            self.diff_x = 0.0;
        }
        self.lines = None;
        self.longest = (0..d.lines.len()).map(|i| d.bytes(i).len()).max().unwrap_or(0).min(MAX_CHARS);
        self.diff = Some(Arc::new(d));
        self.redraw();
    }

    pub fn move_cursor(&mut self, to: usize, extend: bool, toggle: bool) {
        if !matches!(self.rows.get(to), Some(Row::File { .. })) {
            return;
        }
        if extend {
            let (a, b) = (self.anchor.min(to), self.anchor.max(to));
            self.selected = (a..=b).filter(|&i| matches!(self.rows[i], Row::File { .. })).collect();
        } else if toggle {
            if !self.selected.remove(&to) {
                self.selected.insert(to);
            }
            if self.selected.is_empty() {
                self.selected.insert(to);
            }
            self.anchor = to;
        } else {
            self.selected = BTreeSet::from([to]);
            self.anchor = to;
        }
        self.cursor = to;
        self.scroll[Pane::Changes as usize].reveal(to as f32 * ROW, ROW);
        self.select_current(false);
        self.redraw();
    }

    // ------------------------------------------------------------ history

    pub fn load_log(&mut self, reset: bool) {
        let Some(repo) = self.repo.clone() else { return };
        if self.log_busy && !reset {
            return;
        }
        self.log_busy = true;
        self.log_gen += 1;
        let gen = self.log_gen;
        let (skip, count) =
            if reset { (0, self.log.len().clamp(LOG_FIRST, LOG_PAGE)) } else { (self.log.len(), LOG_PAGE) };
        self.spawn(move || Msg::Log(gen, skip, repo.log(None, skip, count)));
    }

    fn got_log(&mut self, gen: u64, skip: usize, res: Result<Vec<Commit>>) {
        if gen != self.log_gen {
            return;
        }
        self.log_busy = false;
        let page = match res {
            Ok(p) => p,
            Err(e) => return self.error(e.to_string()),
        };
        let keep = self.detail.as_ref().map(|d| d.commit.hash.clone());
        if skip == 0 {
            self.log_end = page.len() < LOG_FIRST;
            self.log = page;
        } else {
            self.log_end = page.len() < LOG_PAGE;
            self.log.extend(page);
        }
        self.filter_log();
        if skip == 0 {
            let at = keep.and_then(|h| (0..self.log_len()).find(|&i| self.log_at(i).is_some_and(|c| c.hash == h)));
            self.pick_commit(at.unwrap_or(0));
        }
        self.redraw();
    }

    pub fn log_len(&self) -> usize {
        self.log_view.as_ref().map_or(self.log.len(), Vec::len)
    }

    pub fn log_at(&self, i: usize) -> Option<&Commit> {
        match &self.log_view {
            Some(v) => self.log.get(*v.get(i)?),
            None => self.log.get(i),
        }
    }

    pub fn filter_log(&mut self) {
        let q = self.text(E_SEARCH).trim().to_lowercase();
        self.log_view = (!q.is_empty()).then(|| {
            let hit = |c: &Commit| {
                c.subject.to_lowercase().contains(&q) || c.author.to_lowercase().contains(&q) || c.hash.starts_with(&q)
            };
            (0..self.log.len()).filter(|&i| hit(&self.log[i])).collect()
        });
        self.redraw();
    }

    /// Called while painting the list: fetches older commits before the user reaches the end.
    pub fn want_more_log(&mut self, last_visible: usize) {
        let cap = if self.log_view.is_some() { LOG_FILTER_CAP } else { usize::MAX };
        if !self.log_end
            && !self.log_busy
            && !self.log.is_empty()
            && self.log.len() < cap
            && last_visible + 100 > self.log_len()
        {
            self.load_log(false);
        }
    }

    pub fn pick_commit(&mut self, i: usize) {
        let Some(c) = self.log_at(i).cloned() else {
            if self.log_len() == 0 {
                self.detail = None;
                self.show_diff(None);
            }
            return;
        };
        self.log_cursor = i;
        self.scroll[Pane::Log as usize].reveal(i as f32 * LOG_ROW, LOG_ROW);
        if self.detail.as_ref().is_some_and(|d| d.commit.hash == c.hash) {
            return self.redraw();
        }
        let Some(repo) = self.repo.clone() else { return };
        self.detail_gen += 1;
        let gen = self.detail_gen;
        self.spawn(move || {
            let res = std::thread::scope(|s| {
                let files = s.spawn(|| repo.commit_files(&c));
                let message = repo.message(&c.hash)?;
                Ok((message, files.join().unwrap_or(Err(Error::Cancelled))?))
            });
            Msg::Detail(gen, c, res)
        });
        self.redraw();
    }

    fn got_detail(&mut self, gen: u64, commit: Commit, res: Result<(String, Vec<CommitFile>)>) {
        if gen != self.detail_gen || self.tab != Tab::History {
            return;
        }
        match res {
            Ok((m, files)) => {
                let body = m.split_once('\n').map_or("", |(_, b)| b).trim().to_string();
                self.detail = Some(Detail { commit, body, files, cursor: 0, open: false });
                self.scroll[Pane::Files as usize].y = 0.0;
                self.pick_file(0);
            }
            Err(e) => self.error(e.to_string()),
        }
        self.redraw();
    }

    pub fn pick_file(&mut self, i: usize) {
        let Some(d) = &mut self.detail else { return };
        let Some(file) = d.files.get(i).cloned() else { return self.show_diff(None) };
        d.cursor = i;
        let key = DiffKey::Commit { commit: d.commit.clone(), file };
        self.scroll[Pane::Files as usize].reveal(i as f32 * ROW, ROW);
        self.show_diff(Some(key));
    }

    // ------------------------------------------------------------ changing the repository

    /// Runs one repository-changing job at a time.
    fn run(&mut self, label: &'static str, job: impl FnOnce(&Repo) -> Result<Out> + Send + 'static) {
        self.run_switch(label, None, job)
    }

    /// `target` is the branch being switched to, so a refusal can offer to stash first.
    fn run_switch(
        &mut self,
        label: &'static str,
        target: Option<String>,
        job: impl FnOnce(&Repo) -> Result<Out> + Send + 'static,
    ) {
        let Some(repo) = self.repo.clone() else { return };
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label);
        self.toast = None;
        self.timer(TIMER_ANIM, 33);
        let session = self.session;
        self.spawn(move || Msg::Done(session, target, job(&repo)));
        self.redraw();
    }

    fn done(&mut self, session: u64, target: Option<String>, res: Result<Out>) {
        self.busy = None;
        if session != self.session {
            return self.redraw();
        }
        match res {
            Ok(Out::Quiet) => {}
            Ok(Out::Text(t)) => self.info(t),
            Ok(Out::Switched(b)) => {
                self.info(format!("Now on {b}"));
                self.amend = false;
            }
            Ok(Out::Committed(c)) => {
                self.set_text(E_SUMMARY, "");
                self.set_text(E_BODY, "");
                self.amend = false;
                self.info(format!("Committed {}", c.short()));
            }
            Ok(Out::Discarded(d)) => {
                let t = format!("Discarded changes to {}", plural(d.files.len(), "file"));
                self.toast =
                    Some(Toast { text: t, error: false, icon: DONE, action: Some(("Undo", Undo::Discard(d))) });
                self.timer(TIMER_TOAST, 15_000);
            }
            Ok(Out::AmendReady(m)) => {
                self.amend = true;
                if self.text(E_SUMMARY).is_empty() && self.text(E_BODY).is_empty() {
                    self.set_message(&m);
                }
            }
            Err(Error::WouldOverwrite(m)) if target.is_some() => {
                let name = target.unwrap();
                let from = self.status.head_label();
                let files: Vec<&str> = m.lines().filter(|l| l.starts_with('\t')).map(str::trim).collect();
                let mut list = files.iter().take(5).copied().collect::<Vec<_>>().join("\n");
                if files.len() > 5 {
                    list += &format!("\nand {} more", files.len() - 5);
                }
                self.show_overlay(Overlay::Confirm {
                    title: format!("Put changes aside and switch to {name}?"),
                    text: format!(
                        "These files have uncommitted changes that {name} would overwrite:\n\n{list}\n\nBloodGit can stash all changes on {from}. Restore them from the Changes tab when you return."
                    ),
                    button: "Stash and switch",
                    then: Pending::StashAndSwitch(name),
                });
            }
            Err(e) => self.error(e.to_string()),
        }
        self.refresh();
        self.log_head = None; // refs may have moved even when HEAD did not
        self.redraw();
    }

    fn stage(&mut self, files: Vec<(FileEntry, bool)>) {
        // A mixed selection stages first: that is what "do something with these" means.
        let staging = files.iter().any(|f| !f.1);
        let mut paths = Vec::new();
        for (f, staged) in files {
            if staged != staging {
                paths.extend(if staging { None } else { f.orig });
                paths.push(f.path);
            }
        }
        if paths.is_empty() {
            return;
        }
        if staging {
            self.run("Staging", move |r| r.stage(&paths).map(|_| Out::Quiet));
        } else {
            self.run("Unstaging", move |r| r.unstage(&paths).map(|_| Out::Quiet));
        }
    }

    pub fn toggle_row(&mut self, i: usize) {
        let Some(&Row::File { index, staged }) = self.rows.get(i) else { return };
        // A click on a selected row's button acts on the whole selection of that section.
        let files = if self.selected.contains(&i) && self.selected.len() > 1 {
            self.selected_files().into_iter().filter(|f| f.1 == staged).collect()
        } else {
            vec![(self.status.files[index].clone(), staged)]
        };
        self.stage(files);
    }

    fn apply(&mut self, a: usize, b: usize) {
        let (Some(d), Some(DiffKey::Work { staged, .. })) = (self.diff.clone(), self.shown.clone()) else { return };
        if !d.partial {
            return;
        }
        let label = if staged { "Unstaging" } else { "Staging" };
        self.run(label, move |r| r.apply_lines(&d, staged, |i| (a..=b).contains(&i)).map(|_| Out::Quiet));
    }

    pub fn apply_hunk(&mut self, h: usize) {
        if let Some(h) = self.diff.as_ref().and_then(|d| d.hunks.get(h).copied()) {
            self.apply(h.start, h.end - 1);
        }
    }

    /// How many added or removed lines are selected in a diff that supports partial staging.
    pub fn stageable_lines(&self) -> usize {
        let (Some(d), Some((a, b)), Some(DiffKey::Work { .. })) = (&self.diff, self.lines, &self.shown) else {
            return 0;
        };
        if !d.partial {
            return 0;
        }
        d.lines[a..=b.min(d.lines.len() - 1)].iter().filter(|l| matches!(l.kind, LineKind::Add | LineKind::Del)).count()
    }

    /// What the commit button will do, and whether it can.
    pub fn commit_plan(&self) -> (String, bool) {
        let s = &self.status;
        let (staged, changed) = (s.staged(), s.unstaged());
        let to = s.head_label();
        let named = !self.text(E_SUMMARY).trim().is_empty();
        if s.conflicts() > 0 {
            (format!("Resolve {} first", plural(s.conflicts(), "conflict")), false)
        } else if self.amend {
            ("Amend last commit".into(), named)
        } else if staged > 0 {
            (format!("Commit {} to {to}", plural(staged, "file")), named)
        } else if s.in_progress == Some("merge") {
            ("Commit merge".into(), named)
        } else if changed > 0 {
            (format!("Stage all and commit {}", plural(changed, "file")), named)
        } else {
            ("Nothing to commit".into(), false)
        }
    }

    fn commit(&mut self) {
        let (_, ok) = self.commit_plan();
        if !ok {
            if self.text(E_SUMMARY).trim().is_empty() {
                self.focus_edit(E_SUMMARY);
            }
            return;
        }
        let (head, body) = (self.text(E_SUMMARY), self.text(E_BODY));
        let msg = if body.trim().is_empty() { head } else { format!("{}\n\n{}", head.trim_end(), body.trim_end()) };
        let amend = self.amend;
        let all = !amend && self.status.staged() == 0 && self.status.in_progress != Some("merge");
        self.run("Committing", move |r| {
            if all {
                r.stage_all()?;
            }
            r.commit(&msg, amend).map(Out::Committed)
        });
    }

    fn toggle_amend(&mut self) {
        if self.amend {
            self.amend = false;
            return self.redraw();
        }
        self.run("Checking the last commit", |r| {
            r.check_amend()?;
            r.message("HEAD").map(Out::AmendReady)
        });
    }

    fn ask_discard(&mut self) {
        let files: Vec<FileEntry> = self.selected_files().into_iter().filter(|f| !f.1).map(|f| f.0).collect();
        if files.is_empty() {
            self.info("Select unstaged files to discard. Staged files can be unstaged first.".into());
            if let Some(t) = &mut self.toast {
                t.icon = '\u{E946}';
            }
            return;
        }
        let mut names = files.iter().take(6).map(|f| f.path.as_str()).collect::<Vec<_>>().join("\n");
        if files.len() > 6 {
            names += &format!("\nand {} more", files.len() - 6);
        }
        self.show_overlay(Overlay::Confirm {
            title: format!("Discard changes to {}?", plural(files.len(), "file")),
            text: format!("{names}\n\nA copy is kept in .git\\bloodgit\\discarded, and you can undo right after."),
            button: "Discard",
            then: Pending::Discard(files),
        });
    }

    fn confirm(&mut self) {
        let Overlay::Confirm { then, .. } = std::mem::replace(&mut self.overlay, Overlay::None) else { return };
        self.close_overlay();
        match then {
            Pending::Discard(files) => self.run("Discarding", move |r| r.discard(&files).map(Out::Discarded)),
            Pending::StashAndSwitch(b) => {
                self.run("Switching", move |r| r.stash_and_switch(&b).map(Out::Switched));
            }
        }
    }

    // ------------------------------------------------------------ overlays

    pub fn show_overlay(&mut self, o: Overlay) {
        let picker = matches!(o, Overlay::Repos | Overlay::Branches);
        self.overlay = o;
        self.ov_cursor = 0;
        self.scroll[Pane::Overlay as usize].y = 0.0;
        self.set_text(E_OVERLAY, "");
        self.fill_overlay();
        if picker {
            self.focus_edit(E_OVERLAY);
        } else {
            unsafe {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
        self.redraw();
    }

    pub fn close_overlay(&mut self) {
        self.overlay = Overlay::None;
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
        }
        self.redraw();
    }

    pub fn fill_overlay(&mut self) {
        let raw = self.text(E_OVERLAY);
        let q = raw.trim().to_lowercase();
        let mut v = Vec::new();
        match self.overlay {
            Overlay::Repos => {
                for p in &self.settings.recent {
                    if q.is_empty() || p.to_string_lossy().to_lowercase().contains(&q) {
                        v.push(OverlayRow::Repo(p.clone()));
                    }
                }
                v.push(OverlayRow::OpenFolder);
            }
            Overlay::Branches => {
                for remote in [false, true] {
                    for (i, b) in self.branches.iter().enumerate() {
                        if b.remote == remote && (q.is_empty() || b.name.to_lowercase().contains(&q)) {
                            v.push(OverlayRow::Branch(i));
                        }
                    }
                }
                let name = raw.trim().replace(' ', "-");
                if !name.is_empty() && !self.branches.iter().any(|b| !b.remote && b.name == name) {
                    v.push(OverlayRow::Create(name));
                }
            }
            _ => {}
        }
        self.ov_rows = v;
        self.ov_cursor = self.ov_cursor.min(self.ov_rows.len().saturating_sub(1));
        self.redraw();
    }

    pub fn pick_overlay(&mut self, i: usize) {
        let Some(row) = self.ov_rows.get(i).cloned() else { return };
        self.close_overlay();
        match row {
            OverlayRow::OpenFolder => self.after = Some(After::PickFolder),
            OverlayRow::Repo(p) => self.open(p),
            OverlayRow::Create(n) => {
                self.run("Creating branch", move |r| r.create_branch(&n).map(|_| Out::Switched(n)))
            }
            OverlayRow::Branch(b) => {
                let b = self.branches[b].clone();
                if !b.current {
                    let name = b.name.clone();
                    self.run_switch("Switching", Some(b.name), move |r| r.switch(&name).map(Out::Switched));
                }
            }
        }
    }

    // ------------------------------------------------------------ messages

    pub fn info(&mut self, text: String) {
        self.toast = Some(Toast { text, error: false, icon: DONE, action: None });
        self.timer(TIMER_TOAST, 4000);
        self.redraw();
    }

    /// Errors stay until dismissed.
    pub fn error(&mut self, text: String) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TOAST);
        }
        self.toast = Some(Toast { text, error: true, icon: '\u{E783}', action: None });
        self.redraw();
    }

    pub fn on_msg(&mut self, m: Msg) {
        match m {
            Msg::Opened(p, res) => self.opened(p, res),
            Msg::Status(s, cost, res) if s == self.session => self.got_status(cost, res),
            Msg::Diff(gen, key, res) => self.got_diff(gen, key, res),
            Msg::Log(gen, skip, res) => self.got_log(gen, skip, res),
            Msg::Detail(gen, c, res) => self.got_detail(gen, c, res),
            Msg::Branches(s, res) if s == self.session => match res {
                Ok(b) => {
                    self.branches = b;
                    if matches!(self.overlay, Overlay::Branches) {
                        self.fill_overlay();
                    }
                }
                Err(e) => self.error(e.to_string()),
            },
            Msg::Done(s, target, res) => self.done(s, target, res),
            _ => {}
        }
        self.redraw();
    }

    /// The diff on screen belongs to a file that is no longer the selected one.
    fn diff_pending(&self) -> bool {
        match (&self.wanted, &self.shown) {
            (Some(w), Some(s)) => !w.same_place(s),
            (w, _) => w.is_some(),
        }
    }

    /// Quick loads swap in place; slow ones must not leave the wrong file's diff on show.
    pub fn diff_late(&self) -> bool {
        self.diff_pending() && self.diff_asked.elapsed() > Duration::from_millis(150)
    }

    pub fn working(&self) -> bool {
        self.diff_late() || self.busy.is_some() || self.opening.is_some() || (self.status_busy && !self.loaded)
    }

    pub fn on_timer(&mut self, id: usize) {
        unsafe {
            match id {
                TIMER_FILES => {
                    let _ = KillTimer(Some(self.hwnd), id);
                    if !IsIconic(self.hwnd).as_bool() {
                        self.refresh();
                    }
                }
                TIMER_ANIM => {
                    if !self.working() && !self.diff_pending() {
                        let _ = KillTimer(Some(self.hwnd), id);
                    }
                    self.redraw();
                }
                _ => {
                    let _ = KillTimer(Some(self.hwnd), id);
                    if self.toast.as_ref().is_some_and(|t| !t.error) {
                        self.toast = None;
                        self.redraw();
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ text fields

    pub fn text(&self, i: usize) -> String {
        text_of(self.edits[i])
    }

    fn set_text(&self, i: usize, t: &str) {
        unsafe {
            let _ = SetWindowTextW(self.edits[i], &HSTRING::from(t.replace('\n', "\r\n")));
        }
    }

    fn set_message(&self, m: &str) {
        let (head, body) = m.split_once('\n').unwrap_or((m, ""));
        self.set_text(E_SUMMARY, head);
        self.set_text(E_BODY, body.trim());
    }

    pub fn focus_edit(&mut self, i: usize) {
        self.focused = Some(i);
        unsafe {
            let _ = ShowWindow(self.edits[i], SW_SHOWNA);
            let _ = SetFocus(Some(self.edits[i]));
            SendMessageW(self.edits[i], 0x00B1, Some(WPARAM(0)), Some(LPARAM(-1)));
            // EM_SETSEL: all
        }
        self.redraw();
    }

    /// An EDIT control reported a change (`focus` None) or gained/lost the keyboard.
    pub fn on_edit(&mut self, i: usize, focus: Option<bool>) {
        match focus {
            Some(true) => self.focused = Some(i),
            Some(false) if self.focused == Some(i) => self.focused = None,
            None if i == E_SEARCH => {
                self.filter_log();
                self.scroll[Pane::Log as usize].y = 0.0;
            }
            None if i == E_OVERLAY => {
                self.ov_cursor = 0;
                self.fill_overlay();
            }
            _ => {}
        }
        self.redraw();
    }

    // ------------------------------------------------------------ commands

    pub fn set_tab(&mut self, t: Tab) {
        if self.tab == t || self.repo.is_none() {
            return;
        }
        self.tab = t;
        self.focus_diff = false;
        self.diff = None;
        self.shown = None;
        match t {
            Tab::Changes => self.select_current(true),
            Tab::History => {
                self.show_diff(None);
                self.detail = None;
                if self.log.is_empty() {
                    self.load_log(true);
                } else {
                    self.pick_commit(self.log_cursor.min(self.log_len().saturating_sub(1)));
                }
            }
        }
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
        }
        self.redraw();
    }

    pub fn command(&mut self, c: u16) {
        // A question on screen gets answered before anything else runs.
        if matches!(self.overlay, Overlay::Confirm { .. }) && !matches!(c, cmd::CONFIRM | cmd::CANCEL) {
            return;
        }
        match c {
            cmd::OPEN => self.after = Some(After::PickFolder),
            cmd::REFRESH => self.refresh(),
            cmd::CHANGES => self.set_tab(Tab::Changes),
            cmd::HISTORY => self.set_tab(Tab::History),
            cmd::REPOS => self.show_overlay(Overlay::Repos),
            cmd::BRANCHES => {
                let Some(repo) = self.repo.clone() else { return };
                self.show_overlay(Overlay::Branches);
                let s = self.session;
                self.spawn(move || Msg::Branches(s, repo.branches()));
            }
            cmd::COMMIT if self.tab == Tab::Changes => self.commit(),
            cmd::STAGE_ALL => self.run("Staging", |r| r.stage_all().map(|_| Out::Quiet)),
            cmd::UNSTAGE_ALL => self.run("Unstaging", |r| r.unstage_all().map(|_| Out::Quiet)),
            cmd::TOGGLE if self.tab == Tab::Changes => self.stage(self.selected_files()),
            cmd::STAGE_LINES if self.stageable_lines() > 0 => {
                if let Some((a, b)) = self.lines {
                    self.apply(a, b);
                }
            }
            cmd::DISCARD if self.tab == Tab::Changes => self.ask_discard(),
            cmd::FETCH => self.run("Fetching", |r| r.fetch().map(|_| Out::Text("Fetched".into()))),
            cmd::PULL => self.run("Pulling", |r| r.pull().map(|_| Out::Text("Up to date with the upstream".into()))),
            cmd::PUSH => self.run("Pushing", |r| r.push().map(|to| Out::Text(format!("Pushed to {to}")))),
            cmd::HELP => self.show_overlay(Overlay::Help),
            cmd::COPY => self.copy_lines(),
            cmd::TOAST_ACTION => {
                if let Some(Toast { action: Some((_, Undo::Discard(d))), .. }) = self.toast.take() {
                    self.run("Restoring", move |r| r.undo_discard(&d).map(|_| Out::Text("Changes restored".into())));
                }
                self.redraw();
            }
            cmd::CONFIRM => self.confirm(),
            cmd::CANCEL => self.close_overlay(),
            cmd::AMEND => self.toggle_amend(),
            cmd::RESTORE_STASH => {
                if let Some(s) = self.stash.clone() {
                    self.run("Restoring", move |r| {
                        r.restore_stash(s.index).map(|_| Out::Text("Stashed changes restored".into()))
                    });
                }
            }
            cmd::SELECT_ALL if self.tab == Tab::Changes => {
                // Everything in the cursor's section.
                if let Some(&Row::File { staged, .. }) = self.rows.get(self.cursor) {
                    let same = |row: &Row| matches!(row, Row::File { staged: s, .. } if *s == staged);
                    self.selected = (0..self.rows.len()).filter(|&i| same(&self.rows[i])).collect();
                    self.redraw();
                }
            }
            cmd::EXPLORER => self.reveal(),
            cmd::TERMINAL => {
                if let (Some(r), Some(sh)) = (&self.repo, std::env::var_os("COMSPEC")) {
                    if std::process::Command::new(sh).current_dir(&r.root).spawn_console().is_err() {
                        self.error("Could not open a terminal.".into());
                    }
                }
            }
            cmd::COPY_PATH => {
                if let Some(k) = &self.wanted {
                    self.clip(k.path());
                }
            }
            cmd::COPY_HASH => {
                if let Some(d) = &self.detail {
                    self.clip(&d.commit.hash);
                    self.info("Commit hash copied".into());
                }
            }
            cmd::COPY_MESSAGE => {
                if let Some(d) = &self.detail {
                    self.clip(format!("{}\n\n{}", d.commit.subject, d.body).trim_end());
                }
            }
            cmd::THEME_SYSTEM | cmd::THEME_DARK | cmd::THEME_LIGHT => {
                self.settings.theme = match c {
                    cmd::THEME_DARK => "dark",
                    cmd::THEME_LIGHT => "light",
                    _ => "system",
                }
                .into();
                self.settings.save();
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_SETTINGCHANGE, WPARAM(0), LPARAM(0));
                }
            }
            _ => {}
        }
    }

    fn reveal(&self) {
        let Some(repo) = &self.repo else { return };
        let mut arg = std::ffi::OsString::new();
        let file = self.wanted.as_ref().map(|k| repo.path_of(k.path())).filter(|p| p.exists());
        if file.is_some() {
            arg.push("/select,");
        }
        arg.push("\"");
        arg.push(file.as_deref().unwrap_or(&repo.root));
        arg.push("\"");
        if let Some(win) = std::env::var_os("SystemRoot") {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new(Path::new(&win).join("explorer.exe")).raw_arg(arg).spawn();
        }
    }

    fn copy_lines(&self) {
        let (Some(d), Some((a, b))) = (&self.diff, self.lines) else {
            if self.tab == Tab::History {
                self.copy_short();
            }
            return;
        };
        let t: Vec<String> = (a..=b.min(d.lines.len().saturating_sub(1)))
            .filter(|&i| !matches!(d.lines[i].kind, LineKind::Hunk | LineKind::NoEol))
            .map(|i| d.text(i).into_owned())
            .collect();
        self.clip(&t.join("\r\n"));
    }

    fn copy_short(&self) {
        if let Some(d) = &self.detail {
            self.clip(&d.commit.hash);
        }
    }

    fn clip(&self, t: &str) {
        use windows::Win32::System::{DataExchange::*, Memory::*};
        let v: Vec<u16> = t.encode_utf16().chain([0]).collect();
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_err() {
                return;
            }
            let _ = EmptyClipboard();
            if let Ok(m) = GlobalAlloc(GMEM_MOVEABLE, v.len() * 2) {
                let p = GlobalLock(m).cast::<u16>();
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(v.as_ptr(), p, v.len());
                    let _ = GlobalUnlock(m);
                    if SetClipboardData(13, Some(HANDLE(m.0))).is_err() {
                        let _ = GlobalFree(Some(m));
                    }
                }
            }
            let _ = CloseClipboard();
        }
    }

    // ------------------------------------------------------------ keyboard

    /// Handles a key press. Returns false to let the focused EDIT control have it.
    pub fn key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> bool {
        let edit = self.focused;
        if ctrl {
            let c = match vk {
                VK_O => cmd::OPEN,
                VK_1 => cmd::CHANGES,
                VK_2 => cmd::HISTORY,
                VK_R => cmd::REPOS,
                VK_B => cmd::BRANCHES,
                VK_RETURN => cmd::COMMIT,
                VK_S if shift => cmd::UNSTAGE_ALL,
                VK_S => cmd::STAGE_ALL,
                VK_P if shift => cmd::PULL,
                VK_P => cmd::PUSH,
                VK_T if shift => cmd::FETCH,
                VK_G => {
                    self.set_tab(Tab::Changes);
                    self.focus_edit(E_SUMMARY);
                    return true;
                }
                VK_F => {
                    self.set_tab(Tab::History);
                    self.focus_edit(E_SEARCH);
                    return true;
                }
                VK_C if edit.is_none() => cmd::COPY,
                VK_A if edit.is_none() => cmd::SELECT_ALL,
                _ => return false,
            };
            self.command(c);
            return true;
        }
        match vk {
            VK_F5 => {
                self.command(cmd::REFRESH);
                return true;
            }
            VK_F1 => {
                self.command(cmd::HELP);
                return true;
            }
            VK_ESCAPE => {
                if !matches!(self.overlay, Overlay::None) {
                    self.close_overlay();
                } else if edit.is_some() {
                    unsafe {
                        let _ = SetFocus(Some(self.hwnd));
                    }
                } else if self.lines.take().is_none() {
                    self.toast = None;
                }
                self.redraw();
                return true;
            }
            _ => {}
        }
        match self.overlay {
            Overlay::Confirm { .. } => {
                if vk == VK_RETURN {
                    self.confirm();
                }
                return true;
            }
            Overlay::Repos | Overlay::Branches => {
                let n = self.ov_rows.len();
                match vk {
                    VK_DOWN if n > 0 => self.ov_cursor = (self.ov_cursor + 1) % n,
                    VK_UP if n > 0 => self.ov_cursor = (self.ov_cursor + n - 1) % n,
                    VK_RETURN => self.pick_overlay(self.ov_cursor),
                    VK_TAB => {}
                    _ => return false,
                }
                self.scroll[Pane::Overlay as usize].reveal(self.ov_cursor as f32 * OV_ROW, OV_ROW);
                self.redraw();
                return true;
            }
            Overlay::Help => return true,
            Overlay::None => {}
        }
        if vk == VK_TAB {
            self.next_field(shift);
            return true;
        }
        if let Some(i) = edit {
            if i == E_SUMMARY && vk == VK_RETURN {
                self.focus_edit(E_BODY);
                return true;
            }
            return false;
        }
        if self.repo.is_none() {
            return false;
        }
        let page = |s: &Scroll, h: f32| ((s.area.h / h) as usize).saturating_sub(1).max(1);
        if self.focus_diff {
            let s = &mut self.scroll[Pane::Diff as usize];
            let h = s.area.h - LINE;
            match vk {
                VK_DOWN => s.y += LINE * 2.0,
                VK_UP => s.y -= LINE * 2.0,
                VK_NEXT | VK_SPACE => s.y += h,
                VK_PRIOR => s.y -= h,
                VK_HOME => s.y = 0.0,
                VK_END => s.y = s.content,
                VK_LEFT => self.diff_x = (self.diff_x - 40.0).max(0.0),
                VK_RIGHT => self.diff_x += 40.0,
                VK_RETURN => self.command(cmd::STAGE_LINES),
                _ => return false,
            }
            self.redraw();
            return true;
        }
        if self.tab == Tab::History {
            let n = self.log_len();
            let p = page(&self.scroll[Pane::Log as usize], LOG_ROW);
            let to = match vk {
                VK_DOWN => self.log_cursor + 1,
                VK_UP => self.log_cursor.saturating_sub(1),
                VK_NEXT => self.log_cursor + p,
                VK_PRIOR => self.log_cursor.saturating_sub(p),
                VK_HOME => 0,
                VK_END => n,
                VK_LEFT | VK_RIGHT => {
                    if let Some(d) = &self.detail {
                        let to = if vk == VK_RIGHT { d.cursor + 1 } else { d.cursor.saturating_sub(1) };
                        if to < d.files.len() {
                            self.pick_file(to);
                        }
                    }
                    return true;
                }
                _ => return false,
            };
            self.pick_commit(to.min(n.saturating_sub(1)));
            return true;
        }
        let n = self.rows.len();
        if n == 0 {
            return false;
        }
        let p = page(&self.scroll[Pane::Changes as usize], ROW);
        let is_file = |i: &usize| matches!(self.rows.get(*i), Some(Row::File { .. }));
        let down = |from: usize| (from.min(n - 1)..n).find(is_file).or_else(|| (0..n).rev().find(is_file));
        let up = |from: usize| (0..=from.min(n - 1)).rev().find(is_file).or_else(|| (0..n).find(is_file));
        let to = match vk {
            VK_DOWN => down(self.cursor + 1),
            VK_UP => up(self.cursor.saturating_sub(1)),
            VK_NEXT => down(self.cursor + p),
            VK_PRIOR => up(self.cursor.saturating_sub(p)),
            VK_HOME => down(0),
            VK_END => up(n - 1),
            VK_SPACE | VK_RETURN => {
                self.command(cmd::TOGGLE);
                return true;
            }
            VK_DELETE => {
                self.command(cmd::DISCARD);
                return true;
            }
            _ => return false,
        };
        if let Some(to) = to {
            self.move_cursor(to, shift, false);
        }
        true
    }

    /// Tab order: list, diff, then the text fields of the current tab.
    fn next_field(&mut self, back: bool) {
        let fields: &[usize] = if self.tab == Tab::Changes { &[E_SUMMARY, E_BODY] } else { &[E_SEARCH] };
        let n = fields.len() + 2;
        let now = match self.focused {
            Some(i) => fields.iter().position(|f| *f == i).map_or(0, |p| p + 2),
            None => usize::from(self.focus_diff),
        };
        let to = (now + if back { n - 1 } else { 1 }) % n;
        self.focus_diff = to == 1;
        if to >= 2 {
            self.focus_edit(fields[to - 2]);
        } else {
            unsafe {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
        self.redraw();
    }

    // ------------------------------------------------------------ mouse

    pub fn hit(&self, x: f32, y: f32) -> Hit {
        self.hits.iter().rev().find(|(a, _)| a.has(x, y)).map_or(Hit::None, |h| h.1)
    }

    fn line_at(&self, y: f32) -> Option<usize> {
        let n = self.diff.as_ref()?.lines.len();
        let s = &self.scroll[Pane::Diff as usize];
        let i = ((y - s.area.y + s.y) / LINE).max(0.0) as usize;
        (n > 0).then(|| i.min(n - 1))
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        match self.drag {
            Drag::Thumb(p, grab) => {
                let s = &mut self.scroll[p as usize];
                if let Some(t) = s.thumb() {
                    let k = (y - grab - s.area.y) / (s.area.h - t.h);
                    s.y = (k * (s.content - s.area.h)).clamp(0.0, s.content - s.area.h);
                }
                self.redraw();
            }
            Drag::Splitter => {
                self.settings.sidebar = x.clamp(240.0, 640.0);
                self.redraw();
            }
            Drag::Lines(from) => {
                let s = &mut self.scroll[Pane::Diff as usize];
                if y < s.area.y {
                    s.y = (s.y - LINE).max(0.0);
                } else if y > s.area.bottom() {
                    s.y += LINE;
                }
                if let Some(to) = self.line_at(y) {
                    self.lines = Some((from.min(to), from.max(to)));
                }
                self.redraw();
            }
            Drag::None => {
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    self.redraw();
                }
            }
        }
    }

    pub fn mouse_down(&mut self, x: f32, y: f32, ctrl: bool, shift: bool) {
        let h = self.hit(x, y);
        self.pressed = h;
        self.hover = h;
        if !matches!(h, Hit::Field(_) | Hit::OverlayRow(_) | Hit::Inert | Hit::Thumb(Pane::Overlay)) {
            unsafe {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
        match h {
            Hit::Row(i) => {
                self.focus_diff = false;
                self.move_cursor(i, shift, ctrl);
            }
            Hit::LogRow(i) => {
                self.focus_diff = false;
                self.pick_commit(i);
            }
            Hit::FileRow(i) => self.pick_file(i),
            Hit::Field(i) => self.focus_edit(i),
            Hit::Splitter => self.drag = Drag::Splitter,
            Hit::Thumb(p) => {
                if let Some(t) = self.scroll[p as usize].thumb() {
                    self.drag = Drag::Thumb(p, y - t.y);
                }
            }
            Hit::DiffArea => {
                self.focus_diff = true;
                if let Some(i) = self.line_at(y) {
                    match self.lines {
                        Some((a, b)) if shift => self.lines = Some((a.min(i), b.max(i))),
                        Some((a, b)) if a == b && a == i => self.lines = None,
                        _ => {
                            self.lines = Some((i, i));
                            self.drag = Drag::Lines(i);
                        }
                    }
                }
            }
            _ => {}
        }
        self.redraw();
    }

    pub fn mouse_up(&mut self, x: f32, y: f32) {
        if matches!(self.drag, Drag::Splitter) {
            self.settings.save();
        }
        let dragged = !matches!(self.drag, Drag::None);
        self.drag = Drag::None;
        let h = self.hit(x, y);
        let clicked = h == self.pressed && !dragged;
        self.pressed = Hit::None;
        self.hover = h;
        if clicked {
            match h {
                Hit::Command(c) => self.command(c),
                Hit::Tab(t) => self.set_tab(t),
                Hit::RowToggle(i) => self.toggle_row(i),
                Hit::SectionToggle(staged) => self.command(if staged { cmd::UNSTAGE_ALL } else { cmd::STAGE_ALL }),
                Hit::OverlayRow(i) => self.pick_overlay(i),
                Hit::Recent(i) => {
                    if let Some(p) = self.settings.recent.get(i).cloned() {
                        self.open(p);
                    }
                }
                Hit::Hunk(i) => self.apply_hunk(i),
                Hit::ToggleBody => {
                    if let Some(d) = &mut self.detail {
                        d.open = !d.open;
                    }
                }
                Hit::Scrim if !matches!(self.overlay, Overlay::Confirm { .. }) => self.close_overlay(),
                _ => {}
            }
        }
        self.redraw();
    }

    pub fn double_click(&mut self, x: f32, y: f32) {
        if let Hit::Row(i) = self.hit(x, y) {
            self.toggle_row(i);
        }
    }

    pub fn right_click(&mut self, x: f32, y: f32) {
        let h = self.hit(x, y);
        let items: Vec<(u16, &'static str, bool)> = match h {
            Hit::Row(i) => {
                if !self.selected.contains(&i) {
                    self.move_cursor(i, false, false);
                }
                let Some(&Row::File { staged, .. }) = self.rows.get(i) else { return };
                vec![
                    (cmd::TOGGLE, if staged { "Unstage\tSpace" } else { "Stage\tSpace" }, true),
                    (cmd::DISCARD, "Discard changes…\tDel", !staged),
                    (0, "", true),
                    (cmd::COPY_PATH, "Copy path", true),
                    (cmd::EXPLORER, "Show in Explorer", true),
                ]
            }
            Hit::LogRow(i) => {
                self.pick_commit(i);
                vec![(cmd::COPY_HASH, "Copy hash", true), (cmd::COPY_MESSAGE, "Copy message", true)]
            }
            Hit::FileRow(i) => {
                self.pick_file(i);
                vec![(cmd::COPY_PATH, "Copy path", true), (cmd::EXPLORER, "Show in Explorer", true)]
            }
            Hit::DiffArea => {
                let n = self.stageable_lines();
                let staged = matches!(self.shown, Some(DiffKey::Work { staged: true, .. }));
                vec![
                    (
                        cmd::STAGE_LINES,
                        if staged { "Unstage selected lines\tEnter" } else { "Stage selected lines\tEnter" },
                        n > 0,
                    ),
                    (cmd::COPY, "Copy lines\tCtrl+C", self.lines.is_some()),
                ]
            }
            Hit::Command(cmd::FETCH | cmd::PULL | cmd::PUSH) => vec![
                (cmd::FETCH, "Fetch\tCtrl+Shift+T", true),
                (cmd::PULL, "Pull\tCtrl+Shift+P", true),
                (cmd::PUSH, "Push\tCtrl+P", true),
            ],
            Hit::Command(cmd::HELP) => return self.menu(),
            _ => return,
        };
        self.after = Some(After::Menu(items));
    }

    pub fn menu(&mut self) {
        let has = self.repo.is_some();
        self.after = Some(After::Menu(vec![
            (cmd::OPEN, "Open repository…\tCtrl+O", true),
            (cmd::EXPLORER, "Show in Explorer", has),
            (cmd::TERMINAL, "Open terminal here", has),
            (cmd::REFRESH, "Refresh\tF5", has),
            (0, "", true),
            (cmd::THEME_SYSTEM, "Theme: match Windows", true),
            (cmd::THEME_DARK, "Theme: dark", true),
            (cmd::THEME_LIGHT, "Theme: light", true),
            (0, "", true),
            (cmd::HELP, "Keyboard shortcuts\tF1", true),
        ]));
    }

    pub fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32) {
        let order = [Pane::Overlay, Pane::Changes, Pane::Log, Pane::Files, Pane::Diff];
        let open = !matches!(self.overlay, Overlay::None);
        for p in order {
            if open != (p == Pane::Overlay) || !self.scroll[p as usize].area.has(x, y) {
                continue;
            }
            let visible = match p {
                Pane::Overlay | Pane::Diff => true,
                Pane::Changes => self.tab == Tab::Changes,
                Pane::Log | Pane::Files => self.tab == Tab::History,
            };
            if visible {
                self.scroll[p as usize].y -= dy;
                if p == Pane::Diff {
                    self.diff_x = (self.diff_x + dx).max(0.0);
                }
                return self.redraw();
            }
        }
    }
}

/// Longest part of a line that is laid out; minified files have lines of a megabyte.
pub const MAX_CHARS: usize = 2000;

trait SpawnConsole {
    fn spawn_console(&mut self) -> std::io::Result<()>;
}
impl SpawnConsole for std::process::Command {
    fn spawn_console(&mut self) -> std::io::Result<()> {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        self.creation_flags(CREATE_NEW_CONSOLE).spawn().map(drop)
    }
}
