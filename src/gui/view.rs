//! Painting. Each frame lays the window out afresh and records what can be clicked.

use crate::app::*;
use crate::gfx::*;
use bloodgit_core::util::{ago, now, plural};
use bloodgit_core::{diff, highlight, FileEntry, LineKind};
use std::time::{SystemTime, UNIX_EPOCH};

pub const TITLE_H: f32 = 46.0;
pub const CAPTION_W: f32 = 46.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Plain,
    Quiet,
}

fn letter_color(t: &Theme, c: char) -> Color {
    match c {
        'A' | '?' => t.add,
        'D' => t.del,
        'R' | 'C' => t.info,
        _ => t.warn,
    }
}

fn split_path(p: &str) -> (&str, &str) {
    let trimmed = p.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(i) => (&p[..i], &p[i + 1..]),
        None => ("", p),
    }
}

impl App {
    fn hot(&self, h: Hit) -> bool {
        self.hover == h && matches!(self.drag, Drag::None)
    }

    pub fn draw(&mut self, g: &mut Gfx, w: f32, h: f32) {
        self.hits.clear();
        self.edit_rects = [None; 4];
        g.fill(r(0.0, 0.0, w, h), g.t.bg);
        self.title_bar(g, w);
        let body = r(0.0, TITLE_H, w, h - TITLE_H);
        if self.repo.is_none() {
            self.welcome(g, body);
        } else {
            let side = self.settings.sidebar.min(w * 0.6);
            self.sidebar(g, r(0.0, body.y, side, body.h));
            let main = r(side, body.y, w - side, body.h);
            match self.tab {
                Tab::Changes => self.diff_pane(g, main),
                Tab::History => self.commit_pane(g, main),
            }
            g.vline(side, body.y, body.h);
            self.hits.push((r(side - 3.0, body.y, 6.0, body.h), Hit::Splitter));
        }
        g.hline(0.0, TITLE_H, w);
        if self.working() {
            // One moving bar for every kind of work.
            let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() % 1400) as f32;
            let x = (ms / 1400.0) * (w + 240.0) - 240.0;
            g.fill(r(x, TITLE_H - 1.0, 240.0, 2.0), g.t.accent_hot);
        }
        self.toast(g, body);
        self.draw_overlay(g, w, h);
    }

    // ------------------------------------------------------------ pieces

    fn button(&mut self, g: &mut Gfx, a: R, label: &str, hit: Hit, kind: Kind, on: bool) {
        let hot = on && self.hot(hit);
        let (bg, fg) = match kind {
            Kind::Primary if on => (if hot { g.t.accent_hot } else { g.t.accent }, rgb(0xFFFFFF)),
            Kind::Primary => (g.t.hover, g.t.faint),
            Kind::Plain => (g.t.hover, rgb(g.t.text)),
            Kind::Quiet => {
                (if hot { g.t.hover } else { alpha(g.t.hover, 0.0) }, if hot { rgb(g.t.text) } else { g.t.dim })
            }
        };
        g.round(a, 6.0, bg);
        if kind == Kind::Plain {
            g.outline(a, 6.0, if hot { g.t.faint } else { g.t.line });
        }
        let font = if a.h < 26.0 { Font::Small } else { Font::Bold };
        g.text(a.inset(6.0, 0.0), label, font, if on { fg } else { g.t.faint }, Align::Center);
        // A disabled commit button still explains itself by focusing the summary.
        if on || kind == Kind::Primary {
            self.hits.push((a, hit));
        }
    }

    fn scrollbar(&mut self, g: &mut Gfx, p: Pane) {
        if let Some(t) = self.scroll[p as usize].thumb() {
            let held = matches!(self.drag, Drag::Thumb(q, _) if q == p) || self.hot(Hit::Thumb(p));
            let w = if held { 7.0 } else { 4.0 };
            g.round(
                r(t.right() - w - 2.0, t.y + 2.0, w, t.h - 4.0),
                w / 2.0,
                alpha(g.t.faint, if held { 0.9 } else { 0.5 }),
            );
            self.hits.push((t, Hit::Thumb(p)));
        }
    }

    /// A rounded box around a native EDIT control. The control itself only shows while it is
    /// in use; otherwise its text or placeholder is painted, which also lets overlays cover it.
    fn field(&mut self, g: &mut Gfx, i: usize, a: R, hint: &str, multi: bool) {
        let text = self.text(i);
        let focus = self.focused == Some(i);
        g.round(a, 6.0, rgb(g.t.field));
        g.outline(a, 6.0, if focus { g.t.accent } else { g.t.line });
        let pad = if multi { 7.0 } else { (a.h - 19.0) / 2.0 };
        let inner = a.inset(9.0, pad);
        self.hits.push((a, Hit::Field(i)));
        let covered = i != E_OVERLAY && !matches!(self.overlay, Overlay::None);
        if !covered && (focus || !text.is_empty()) {
            self.edit_rects[i] = Some(inner);
        } else {
            let (s, c) = if text.is_empty() { (hint, g.t.faint) } else { (text.as_str(), rgb(g.t.text)) };
            g.text(inner, s, if multi { Font::Body } else { Font::Ui }, c, Align::Left);
        }
    }

    fn title_bar(&mut self, g: &mut Gfx, w: f32) {
        g.fill(r(0.0, 0.0, w, TITLE_H), g.t.panel);
        g.logo(14.0, 12.0, 22.0);
        let mut x = 44.0;
        let limit = w - 3.0 * CAPTION_W - 60.0;
        let chip = |app: &mut App, g: &mut Gfx, x: &mut f32, glyph: Option<char>, label: &str, bold: bool, c: u16| {
            let f = if bold { Font::Bold } else { Font::Ui };
            let lead = if glyph.is_some() { 24.0 } else { 8.0 };
            let tw = g.measure(label, f).ceil().min(260.0).min(limit - *x - lead - 26.0);
            if tw < 20.0 {
                return;
            }
            let a = r(*x, 8.0, lead + tw + 26.0, 30.0);
            let open = matches!((&app.overlay, c), (Overlay::Repos, cmd::REPOS) | (Overlay::Branches, cmd::BRANCHES));
            if open || app.hot(Hit::Command(c)) {
                g.round(a, 6.0, g.t.hover);
            }
            if let Some(i) = glyph {
                g.icon(r(a.x + 4.0, a.y, 18.0, a.h), i, g.t.dim);
            }
            g.text(r(a.x + lead, a.y, tw + 2.0, a.h), label, f, rgb(g.t.text), Align::Left);
            g.text(r(a.right() - 22.0, a.y, 16.0, a.h), "\u{E70D}", Font::IconSmall, g.t.faint, Align::Center);
            app.hits.push((a, Hit::Command(c)));
            *x = a.right() + 4.0;
        };
        if let Some(repo) = self.repo.clone() {
            chip(self, g, &mut x, None, &repo.name(), true, cmd::REPOS);
            if self.loaded {
                let head = self.status.head_label();
                chip(self, g, &mut x, Some('\u{EA3C}'), &head, false, cmd::BRANCHES);
                self.sync_button(g, &mut x, limit);
            }
            if let Some(b) = self.busy {
                g.text(
                    r(x + 6.0, 8.0, (limit - x).max(0.0), 30.0),
                    &format!("{b}…"),
                    Font::Small,
                    g.t.dim,
                    Align::Left,
                );
            }
        } else if let Some(p) = &self.opening {
            let t = format!("Opening {}…", p.display());
            g.text(r(x, 8.0, limit - x, 30.0), &t, Font::Ui, g.t.dim, Align::Left);
        } else {
            g.text(r(x + 4.0, 8.0, 200.0, 30.0), "BloodGit", Font::Bold, rgb(g.t.text), Align::Left);
        }

        let more = r(w - 3.0 * CAPTION_W - 44.0, 8.0, 34.0, 30.0);
        if self.hot(Hit::Command(MENU)) {
            g.round(more, 6.0, g.t.hover);
        }
        g.icon(more, '\u{E712}', g.t.dim);
        self.hits.push((more, Hit::Command(MENU)));

        let zoom = if self.maximized { '\u{E923}' } else { '\u{E922}' };
        for (i, (glyph, hit)) in
            [('\u{E921}', Hit::Minimize), (zoom, Hit::Maximize), ('\u{E8BB}', Hit::Close)].into_iter().enumerate()
        {
            let a = r(w - (3 - i) as f32 * CAPTION_W, 0.0, CAPTION_W, 32.0);
            let hot = self.hot(hit);
            if hot {
                g.fill(a, if hit == Hit::Close { rgb(0xC42B1C) } else { g.t.hover });
            }
            let c = if hot && hit == Hit::Close {
                rgb(0xFFFFFF)
            } else if self.active {
                rgb(g.t.text)
            } else {
                g.t.faint
            };
            g.text(a, glyph.encode_utf8(&mut [0; 4]), Font::IconSmall, c, Align::Center);
            self.hits.push((a, hit));
        }
    }

    /// Offers the one remote action that makes sense now. Right-click lists all three.
    fn sync_button(&mut self, g: &mut Gfx, x: &mut f32, limit: f32) {
        if self.remotes == 0 || self.status.branch.is_none() || self.status.head.is_none() {
            return;
        }
        let s = &self.status;
        let (glyph, label, c) = if s.upstream.is_none() {
            ('\u{E898}', "Publish branch".to_string(), cmd::PUSH)
        } else if s.behind > 0 {
            ('\u{E896}', format!("Pull {}", s.behind), cmd::PULL)
        } else if s.ahead > 0 {
            ('\u{E898}', format!("Push {}", s.ahead), cmd::PUSH)
        } else {
            ('\u{E895}', "Fetch".to_string(), cmd::FETCH)
        };
        let tw = g.measure(&label, Font::Ui).ceil();
        let a = r(*x + 4.0, 8.0, tw + 42.0, 30.0);
        if a.right() > limit {
            return;
        }
        let hot = self.hot(Hit::Command(c));
        g.outline(a, 6.0, if hot { g.t.faint } else { g.t.line });
        g.icon(r(a.x + 6.0, a.y, 20.0, a.h), glyph, if c == cmd::FETCH { g.t.dim } else { g.t.accent_hot });
        g.text(r(a.x + 30.0, a.y, tw + 4.0, a.h), &label, Font::Ui, rgb(g.t.text), Align::Left);
        self.hits.push((a, Hit::Command(c)));
        *x = a.right() + 4.0;
    }

    fn sidebar(&mut self, g: &mut Gfx, a: R) {
        g.fill(a, g.t.panel);
        let n = self.status.files.len();
        let tabs = [
            (
                Tab::Changes,
                if n > 0 { format!("Changes  {}", bloodgit_core::util::thousands(n)) } else { "Changes".into() },
            ),
            (Tab::History, "History".to_string()),
        ];
        let tw = a.w / 2.0;
        for (i, (t, label)) in tabs.into_iter().enumerate() {
            let b = r(a.x + i as f32 * tw, a.y, tw, 38.0);
            let on = self.tab == t;
            let c = if on || self.hot(Hit::Tab(t)) { rgb(g.t.text) } else { g.t.dim };
            g.text(b, &label, if on { Font::Bold } else { Font::Ui }, c, Align::Center);
            if on {
                g.round(r(b.x + tw / 2.0 - 22.0, b.bottom() - 3.0, 44.0, 3.0), 1.5, g.t.accent);
            }
            self.hits.push((b, Hit::Tab(t)));
        }
        g.hline(a.x, a.y + 38.0, a.w);
        let rest = r(a.x, a.y + 39.0, a.w, a.h - 39.0);
        match self.tab {
            Tab::Changes => {
                let foot = self.commit_box(g, rest);
                self.file_list(g, r(rest.x, rest.y, rest.w, rest.h - foot));
            }
            Tab::History => self.log_list(g, rest),
        }
    }

    fn file_list(&mut self, g: &mut Gfx, a: R) {
        let n = self.rows.len();
        self.scroll[Pane::Changes as usize].layout(a, n as f32 * ROW + 8.0);
        if n == 0 {
            if self.loaded {
                let mid = a.y + a.h * 0.4;
                g.icon(r(a.x, mid - 34.0, a.w, 24.0), '\u{E73E}', g.t.add);
                g.text(r(a.x, mid - 8.0, a.w, 22.0), "Working tree clean", Font::Bold, rgb(g.t.text), Align::Center);
                g.text(
                    r(a.x, mid + 14.0, a.w, 20.0),
                    "Edits show up here as you save.",
                    Font::Small,
                    g.t.dim,
                    Align::Center,
                );
            }
            return;
        }
        g.clip(a);
        let top = self.scroll[Pane::Changes as usize].y;
        let first = (top / ROW) as usize;
        for i in first..n.min(first + (a.h / ROW) as usize + 2) {
            let b = r(a.x, a.y + i as f32 * ROW - top, a.w, ROW);
            match self.rows[i] {
                Row::Section { staged, count } => {
                    let t = if staged { "Staged" } else { "Changes" };
                    g.text(
                        r(b.x + 14.0, b.y + 2.0, b.w - 110.0, ROW),
                        &format!("{t}  {}", bloodgit_core::util::thousands(count)),
                        Font::Small,
                        g.t.dim,
                        Align::Left,
                    );
                    let label = if staged { "Unstage all" } else { "Stage all" };
                    let bw = g.measure(label, Font::Small).ceil() + 14.0;
                    self.button(
                        g,
                        r(b.right() - bw - 8.0, b.y + 4.0, bw, 21.0),
                        label,
                        Hit::SectionToggle(staged),
                        Kind::Quiet,
                        self.busy.is_none(),
                    );
                }
                Row::File { index, staged } => {
                    self.hits.push((b, Hit::Row(i)));
                    let tog = r(b.right() - 36.0, b.y, 28.0, ROW);
                    let over = self.hot(Hit::Row(i)) || self.hot(Hit::RowToggle(i));
                    let sel = self.selected.contains(&i);
                    if sel || over {
                        g.round(b.inset(6.0, 1.0), 5.0, if sel { g.t.select } else { g.t.hover });
                    }
                    let f = &self.status.files[index];
                    file_name(g, r(b.x, b.y, b.w - 30.0, b.h), f, staged);
                    let c = if self.hot(Hit::RowToggle(i)) {
                        rgb(g.t.text)
                    } else if over || sel {
                        g.t.dim
                    } else {
                        g.t.faint
                    };
                    g.text(tog, if staged { "\u{E738}" } else { "\u{E710}" }, Font::IconSmall, c, Align::Center);
                    self.hits.push((tog, Hit::RowToggle(i)));
                }
            }
        }
        g.unclip();
        self.scrollbar(g, Pane::Changes);
    }

    /// Draws the commit form from the bottom up and returns its height.
    fn commit_box(&mut self, g: &mut Gfx, a: R) -> f32 {
        let mut banners: Vec<(String, Option<(&str, u16)>)> = Vec::new();
        if let Some(op) = self.status.in_progress {
            let n = self.status.conflicts();
            banners.push(match (n, op) {
                (0, "merge") => ("Merge ready. Commit to finish it.".into(), None),
                (0, _) => (format!("Unfinished {op}. Continue it in a terminal."), Some(("Terminal", cmd::TERMINAL))),
                _ => (format!("Unfinished {op}: fix {}, then stage.", plural(n, "file")), None),
            });
        }
        if self.stash.is_some() && self.status.in_progress.is_none() {
            banners.push(("Changes were put aside on this branch.".into(), Some(("Restore", cmd::RESTORE_STASH))));
        }
        let height = 192.0 + banners.len() as f32 * 34.0;
        let top = a.bottom() - height;
        g.hline(a.x, top, a.w);
        let mut y = top;
        for (text, action) in banners {
            g.fill(r(a.x, y, a.w, 34.0), alpha(g.t.warn, 0.13));
            let right = if action.is_some() { 84.0 } else { 0.0 };
            g.text(r(a.x + 12.0, y, a.w - 20.0 - right, 34.0), &text, Font::Small, rgb(g.t.text), Align::Left);
            if let Some((label, c)) = action {
                self.button(
                    g,
                    r(a.right() - 82.0, y + 6.0, 72.0, 22.0),
                    label,
                    Hit::Command(c),
                    Kind::Plain,
                    self.busy.is_none(),
                );
            }
            y += 34.0;
        }
        let (x, w) = (a.x + 12.0, a.w - 24.0);
        self.field(g, E_SUMMARY, r(x, y + 12.0, w, 32.0), "Summary", false);
        self.field(g, E_BODY, r(x, y + 50.0, w, 62.0), "Description (optional)", true);

        let check = r(x + 2.0, y + 121.0, 16.0, 16.0);
        let can = self.status.head.is_some();
        if self.amend {
            g.round(check, 4.0, g.t.accent);
            g.text(check, "\u{E73E}", Font::IconSmall, rgb(0xFFFFFF), Align::Center);
        } else {
            g.outline(check, 4.0, g.t.faint);
        }
        g.text(
            r(x + 26.0, y + 119.0, 160.0, 20.0),
            "Amend last commit",
            Font::Small,
            if can { g.t.dim } else { g.t.faint },
            Align::Left,
        );
        if can {
            self.hits.push((r(x, y + 117.0, 170.0, 24.0), Hit::Command(cmd::AMEND)));
        }
        let len = self.text(E_SUMMARY).chars().count();
        if len > 50 {
            let c = if len > 72 { g.t.warn } else { g.t.faint };
            g.text(r(x + w - 60.0, y + 119.0, 58.0, 20.0), &format!("{len}/72"), Font::Small, c, Align::Right);
        }
        let (label, ok) = self.commit_plan();
        self.button(
            g,
            r(x, y + 146.0, w, 34.0),
            &label,
            Hit::Command(cmd::COMMIT),
            Kind::Primary,
            ok && self.busy.is_none(),
        );
        height
    }

    fn log_list(&mut self, g: &mut Gfx, a: R) {
        self.field(g, E_SEARCH, r(a.x + 12.0, a.y + 9.0, a.w - 24.0, 30.0), "Filter by message, author or hash", false);
        let a = r(a.x, a.y + 46.0, a.w, a.h - 46.0);
        let n = self.log_len();
        self.scroll[Pane::Log as usize].layout(a, n as f32 * LOG_ROW + 8.0);
        let top = self.scroll[Pane::Log as usize].y;
        let first = (top / LOG_ROW) as usize;
        let last = n.min(first + (a.h / LOG_ROW) as usize + 2);
        self.want_more_log(last);
        if n == 0 && self.log_end {
            let t = if self.log.is_empty() { "No commits yet" } else { "No matching commits" };
            g.text(r(a.x, a.y + 40.0, a.w, 24.0), t, Font::Ui, g.t.dim, Align::Center);
            return;
        }
        let now = now();
        g.clip(a);
        for i in first..last {
            let b = r(a.x, a.y + i as f32 * LOG_ROW - top, a.w, LOG_ROW);
            let (sel, over) = (i == self.log_cursor, self.hot(Hit::LogRow(i)));
            if sel || over {
                g.round(b.inset(6.0, 1.0), 5.0, if sel { g.t.select } else { g.t.hover });
            }
            let Some(c) = self.log_at(i) else { break };
            let x = b.x + 16.0;
            let w = b.w - 30.0;
            g.text(r(x, b.y + 5.0, w, 20.0), &c.subject, Font::Ui, rgb(g.t.text), Align::Left);
            let right = pills(g, &c.refs, b.right() - 14.0, b.y + 26.0, w * 0.6);
            let meta = format!("{} · {}", c.author, ago(c.time, now));
            g.text(r(x, b.y + 25.0, right - x - 6.0, 18.0), &meta, Font::Small, g.t.dim, Align::Left);
            self.hits.push((b, Hit::LogRow(i)));
        }
        g.unclip();
        self.scrollbar(g, Pane::Log);
    }

    fn commit_pane(&mut self, g: &mut Gfx, a: R) {
        let Some(d) = &self.detail else { return };
        let (c, body, open, count) = (d.commit.clone(), d.body.clone(), d.open, d.files.len());
        let x = a.x + 20.0;
        let w = a.w - 40.0;
        g.text(r(x, a.y + 12.0, w, 28.0), &c.subject, Font::Title, rgb(g.t.text), Align::Left);
        let hash = r(x - 6.0, a.y + 42.0, g.measure(c.short(), Font::Mono) + 30.0, 22.0);
        if self.hot(Hit::Command(cmd::COPY_HASH)) {
            g.round(hash, 5.0, g.t.hover);
        }
        g.text(r(x, hash.y, hash.w, hash.h), c.short(), Font::Mono, g.t.info, Align::Left);
        g.text(r(hash.right() - 22.0, hash.y, 16.0, hash.h), "\u{E8C8}", Font::IconSmall, g.t.faint, Align::Center);
        self.hits.push((hash, Hit::Command(cmd::COPY_HASH)));
        let merge = if c.parents.len() > 1 { "  ·  merge, shown against its first parent" } else { "" };
        let meta = format!("{}  ·  {}{merge}", c.author, local_date(c.time));
        g.text(
            r(hash.right() + 6.0, hash.y, a.right() - hash.right() - 20.0, hash.h),
            &meta,
            Font::Ui,
            g.t.dim,
            Align::Left,
        );
        let mut y = a.y + 72.0;
        if !body.is_empty() {
            let full = g.size_of(&body, Font::Body, w).1;
            let h = full.min(if open { a.h * 0.45 } else { 54.0 });
            let b = r(x, y, w, h);
            g.text(b, &body, Font::Body, g.t.dim, Align::Left);
            y += h + 4.0;
            if full > 54.0 {
                let t = if open { "Show less" } else { "Show full message" };
                self.button(g, r(x - 6.0, y, 124.0, 22.0), t, Hit::ToggleBody, Kind::Quiet, true);
                y += 24.0;
            }
            y += 8.0;
        }
        g.hline(a.x, y, a.w);
        let side = (a.w * 0.32).clamp(150.0, 280.0);
        let list = r(a.x, y + 1.0, side, a.bottom() - y - 1.0);
        g.text(r(x, list.y + 4.0, side - 20.0, ROW), &plural(count, "file"), Font::Small, g.t.dim, Align::Left);
        let list = r(list.x, list.y + ROW + 4.0, list.w, list.h - ROW - 4.0);
        self.scroll[Pane::Files as usize].layout(list, count as f32 * ROW + 8.0);
        let top = self.scroll[Pane::Files as usize].y;
        let first = (top / ROW) as usize;
        g.clip(list);
        for i in first..count.min(first + (list.h / ROW) as usize + 2) {
            let b = r(list.x, list.y + i as f32 * ROW - top, list.w, ROW);
            let Some(d) = &self.detail else { break };
            let (sel, over) = (i == d.cursor, self.hot(Hit::FileRow(i)));
            if sel || over {
                g.round(b.inset(6.0, 1.0), 5.0, if sel { g.t.select } else { g.t.hover });
            }
            let f = &d.files[i];
            path_row(g, b, &f.path, f.letter);
            self.hits.push((b, Hit::FileRow(i)));
        }
        g.unclip();
        self.scrollbar(g, Pane::Files);
        self.diff_pane(g, r(a.x + side, y, a.w - side, a.bottom() - y));
        g.vline(a.x + side, y, a.bottom() - y);
    }

    fn diff_pane(&mut self, g: &mut Gfx, a: R) {
        if self.diff_late() {
            g.text(r(a.x, a.y + a.h * 0.38, a.w, 24.0), "Loading…", Font::Ui, g.t.faint, Align::Center);
            return;
        }
        let (Some(key), Some(d)) = (self.shown.clone(), self.diff.clone()) else {
            if self.tab == Tab::Changes && self.loaded && self.rows.is_empty() {
                g.logo(a.x + a.w / 2.0 - 26.0, a.y + a.h * 0.38 - 30.0, 52.0);
                let y = a.y + a.h * 0.38 + 34.0;
                g.text(r(a.x, y, a.w, 28.0), "Nothing to review", Font::Title, rgb(g.t.text), Align::Center);
                g.text(
                    r(a.x, y + 30.0, a.w, 22.0),
                    "Ctrl+2 history     Ctrl+B branches     Ctrl+R repositories     F1 all shortcuts",
                    Font::Small,
                    g.t.dim,
                    Align::Center,
                );
            }
            return;
        };
        // Header: file name on the left, actions on the right.
        let head = r(a.x, a.y, a.w, 44.0);
        let mut right = head.right() - 12.0;
        if let DiffKey::Work { entry, staged } = &key {
            let free = self.busy.is_none();
            let mut put = |app: &mut App, g: &mut Gfx, label: &str, c: u16, k: Kind| {
                let w = g.measure(label, Font::Bold).ceil() + 26.0;
                right -= w;
                app.button(g, r(right, head.y + 8.0, w, 28.0), label, Hit::Command(c), k, free);
                right -= 6.0;
            };
            let verb = if *staged { "Unstage" } else { "Stage" };
            let n = self.stageable_lines();
            if n > 0 {
                put(self, g, &format!("{verb} {}", plural(n, "line")), cmd::STAGE_LINES, Kind::Primary);
            } else {
                let label = match self.selected.len() {
                    0 | 1 if entry.conflict => "Mark resolved".to_string(),
                    0 | 1 => format!("{verb} file"),
                    m => format!("{verb} {m} files"),
                };
                put(self, g, &label, cmd::TOGGLE, Kind::Plain);
            }
            if !staged && !entry.conflict {
                put(self, g, "Discard", cmd::DISCARD, Kind::Quiet);
            }
        }
        let (dir, name) = split_path(key.path());
        let mut x = head.x + 18.0;
        let stats = [(d.adds, '+', g.t.add), (d.dels, '−', g.t.del)];
        let stat_w: f32 =
            stats.iter().filter(|s| s.0 > 0).map(|s| g.measure(&format!("{}{}", s.1, s.0), Font::Mono) + 10.0).sum();
        let room = (right - x - stat_w - 10.0).max(40.0);
        let nw = g.measure(name, Font::Bold).ceil().min(room);
        g.text(r(x, head.y, nw + 1.0, head.h), name, Font::Bold, rgb(g.t.text), Align::Left);
        x += nw + 8.0;
        let dw = g.measure(dir, Font::Small).ceil().min((room - nw - 8.0).max(0.0));
        g.text(r(x, head.y, dw + 1.0, head.h), dir, Font::Small, g.t.dim, Align::Left);
        x += if dw > 0.0 { dw + 12.0 } else { 4.0 };
        for (n, sign, c) in stats {
            if n > 0 {
                let s = format!("{sign}{n}");
                let w = g.measure(&s, Font::Mono);
                g.text(r(x, head.y, w + 2.0, head.h), &s, Font::Mono, c, Align::Left);
                x += w + 10.0;
            }
        }
        g.hline(a.x, head.bottom(), a.w);
        let area = r(a.x, head.bottom() + 1.0, a.w, a.h - head.h - 1.0);
        if self.focus_diff && self.focused.is_none() {
            g.fill(r(area.x, area.y - 1.0, area.w, 1.0), alpha(g.t.accent, 0.8));
        }
        if let Some(note) = &d.note {
            self.scroll[Pane::Diff as usize].layout(area, 0.0);
            let h = g.size_of(note, Font::Body, area.w - 80.0).1;
            g.text(
                r(area.x + 40.0, area.y + area.h * 0.38, area.w - 80.0, h + 4.0),
                note,
                Font::Body,
                g.t.dim,
                Align::Center,
            );
            return;
        }
        self.diff_lines(g, area, &key, &d);
    }

    fn diff_lines(&mut self, g: &mut Gfx, a: R, key: &DiffKey, d: &diff::Diff) {
        let n = d.lines.len();
        let extra = if d.truncated { 40.0 } else { 12.0 };
        self.scroll[Pane::Diff as usize].layout(a, n as f32 * LINE + extra);
        let last_no = d.lines.iter().rev().find(|l| l.old.max(l.new) > 0).map_or(1, |l| l.old.max(l.new));
        let digits = (last_no.ilog10() + 1).max(3) as f32;
        let nw = digits * g.advance + 14.0;
        let gutter = nw * 2.0 + 22.0;
        let text_x = a.x + gutter;
        let widest = self.longest as f32 * g.advance + 60.0;
        self.diff_x = self.diff_x.clamp(0.0, (widest - (a.w - gutter)).max(0.0));
        let lang = highlight::lang_for(key.path());
        let staged = matches!(key, DiffKey::Work { staged: true, .. });
        self.hits.push((a, Hit::DiffArea));

        g.clip(a);
        let top = self.scroll[Pane::Diff as usize].y;
        let first = (top / LINE) as usize;
        for i in first..n.min(first + (a.h / LINE) as usize + 2) {
            let l = d.lines[i];
            let b = r(a.x, g.snap(a.y + i as f32 * LINE - top), a.w, LINE);
            let (bg, fg, sign) = match l.kind {
                LineKind::Add => (Some(g.t.add_bg), g.t.add, "+"),
                LineKind::Del => (Some(g.t.del_bg), g.t.del, "−"),
                LineKind::Hunk => (Some(g.t.hunk_bg), g.t.hunk, ""),
                _ => (None, g.t.faint, ""),
            };
            if let Some(c) = bg {
                g.fill(b, c);
            }
            if self.lines.is_some_and(|(x, y)| (x..=y).contains(&i)) {
                g.fill(b, alpha(g.t.info, 0.2));
            }
            if l.kind == LineKind::Hunk {
                g.text(r(a.x + 14.0, b.y, a.w - 130.0, LINE), &d.text(i), Font::Mono, g.t.hunk, Align::Left);
                if d.partial {
                    if let Some(h) = d.hunk_of(i) {
                        let label = if staged { "Unstage hunk" } else { "Stage hunk" };
                        self.button(
                            g,
                            r(a.right() - 108.0, b.y, 92.0, LINE),
                            label,
                            Hit::Hunk(h),
                            Kind::Quiet,
                            self.busy.is_none(),
                        );
                    }
                }
                continue;
            }
            for (k, no) in [l.old, l.new].into_iter().enumerate() {
                if no > 0 {
                    let c = if bg.is_some() { alpha(fg, 0.75) } else { g.t.faint };
                    g.text(r(a.x + k as f32 * nw, b.y, nw - 4.0, LINE), &no.to_string(), Font::Mono, c, Align::Right);
                }
            }
            g.text(r(a.x + nw * 2.0, b.y, 20.0, LINE), sign, Font::Mono, fg, Align::Center);
            g.clip(r(text_x, b.y, a.right() - text_x, LINE));
            let full = d.text(i);
            let s = cut(&full, MAX_CHARS);
            if l.kind == LineKind::NoEol {
                g.code(text_x, b.y, LINE, "No newline at end of file", g.t.faint, Vec::new(), None);
            } else {
                let mut spans = Vec::new();
                if let Some(lang) = &lang {
                    highlight::tokens(lang, s, |x, y, t| spans.push((x, y, t as usize)));
                }
                let mark = counterpart(d, i).and_then(|j| {
                    let other = d.text(j);
                    let ((x0, x1), _) = diff::changed_span(s, cut(&other, MAX_CHARS))?;
                    Some((x0, x1, if l.kind == LineKind::Add { g.t.add_word } else { g.t.del_word }))
                });
                g.code(text_x - self.diff_x, b.y, LINE, s, rgb(g.t.text), spans, mark);
            }
            g.unclip();
        }
        if d.truncated {
            let y = a.y + n as f32 * LINE - top;
            g.text(
                r(a.x, y, a.w, 36.0),
                "This diff is too large to show in full.",
                Font::Small,
                g.t.warn,
                Align::Center,
            );
        }
        g.unclip();
        self.scrollbar(g, Pane::Diff);
    }

    fn welcome(&mut self, g: &mut Gfx, a: R) {
        let w = 460.0f32.min(a.w - 40.0);
        let x = a.x + (a.w - w) / 2.0;
        let n = self.settings.recent.len().min(((a.h - 330.0) / 44.0).max(0.0) as usize).min(7);
        let mut y = a.y + ((a.h - 250.0 - n as f32 * 44.0) * 0.42).max(16.0);
        g.logo(a.x + a.w / 2.0 - 34.0, y, 68.0);
        y += 82.0;
        g.text(r(x, y, w, 32.0), "Open a repository", Font::Title, rgb(g.t.text), Align::Center);
        y += 32.0;
        let hint = match &self.git {
            Ok(_) => "Choose a folder, or drop one on this window.".to_string(),
            Err(e) => e.to_string(),
        };
        let hint_color = if self.git.is_ok() { g.t.dim } else { g.t.warn };
        let hh = g.size_of(&hint, Font::Body, w).1;
        g.text(r(x, y, w, hh + 4.0), &hint, Font::Body, hint_color, Align::Center);
        y += hh + 18.0;
        self.button(
            g,
            r(a.x + a.w / 2.0 - 90.0, y, 180.0, 36.0),
            "Open folder…",
            Hit::Command(cmd::OPEN),
            Kind::Primary,
            self.git.is_ok(),
        );
        y += 62.0;
        if n > 0 {
            g.text(r(x + 12.0, y, w, 22.0), "Recent", Font::Small, g.t.dim, Align::Left);
            y += 24.0;
        }
        for i in 0..n {
            let b = r(x, y, w, 42.0);
            if self.hot(Hit::Recent(i)) {
                g.round(b, 6.0, g.t.hover);
            }
            repo_row(g, b, &self.settings.recent[i]);
            self.hits.push((b, Hit::Recent(i)));
            y += 44.0;
        }
    }

    fn toast(&mut self, g: &mut Gfx, a: R) {
        let Some(t) = &self.toast else { return };
        let (text, error, icon, action) = (t.text.clone(), t.error, t.icon, t.action.as_ref().map(|x| x.0));
        let max = (a.w - 60.0).min(620.0);
        let extra = if action.is_some() { 70.0 } else { 0.0 };
        let (tw, th) = g.size_of(&text, Font::Body, max - 80.0 - extra);
        let th = th.min(a.h * 0.5);
        let (w, h) = (tw.ceil() + 80.0 + extra, th.ceil() + 24.0);
        let b = r(a.x + (a.w - w) / 2.0, a.bottom() - h - 22.0, w, h);
        g.round(r(b.x - 1.0, b.y + 3.0, b.w + 2.0, b.h), 10.0, alpha(rgb(0), 0.25));
        g.round(b, 9.0, if g.t.dark { rgb(0x322E38) } else { rgb(0xFFFFFF) });
        g.outline(b, 9.0, if error { g.t.del } else { g.t.line });
        self.hits.push((b, Hit::Inert));
        let c = if error { g.t.del } else { g.t.add };
        g.icon(r(b.x + 8.0, b.y + 10.0, 26.0, 22.0), icon, c);
        g.text(r(b.x + 40.0, b.y + 12.0, tw.ceil() + 2.0, th + 2.0), &text, Font::Body, rgb(g.t.text), Align::Left);
        if let Some(label) = action {
            self.button(
                g,
                r(b.right() - 104.0, b.y + (h - 26.0) / 2.0, 62.0, 26.0),
                label,
                Hit::Command(cmd::TOAST_ACTION),
                Kind::Plain,
                self.busy.is_none(),
            );
        }
        let x = r(b.right() - 34.0, b.y + 8.0, 26.0, 26.0);
        g.text(
            x,
            "\u{E711}",
            Font::IconSmall,
            if self.hot(Hit::Command(DISMISS)) { rgb(g.t.text) } else { g.t.faint },
            Align::Center,
        );
        self.hits.push((x, Hit::Command(DISMISS)));
    }

    // ------------------------------------------------------------ overlays

    fn draw_overlay(&mut self, g: &mut Gfx, w: f32, h: f32) {
        if matches!(self.overlay, Overlay::None) {
            self.scroll[Pane::Overlay as usize].area = R::default();
            return;
        }
        let picker = matches!(self.overlay, Overlay::Repos | Overlay::Branches);
        // The window can still be moved and closed while a panel is open.
        let shade = r(0.0, TITLE_H, w, h - TITLE_H);
        g.fill(shade, alpha(rgb(0), if picker { 0.18 } else { 0.45 }));
        self.hits.retain(|(a, x)| a.y < TITLE_H && matches!(x, Hit::Minimize | Hit::Maximize | Hit::Close));
        self.hits.push((shade, Hit::Scrim));
        let panel = |app: &mut App, g: &mut Gfx, b: R| {
            for i in 0..4 {
                let k = i as f32 * 3.0;
                g.round(r(b.x - k, b.y - k + 6.0, b.w + 2.0 * k, b.h + 2.0 * k), 10.0 + k, alpha(rgb(0), 0.07));
            }
            g.round(b, 9.0, g.t.panel);
            g.outline(b, 9.0, g.t.line);
            app.hits.push((b, Hit::Inert));
        };
        if picker {
            let repos = matches!(self.overlay, Overlay::Repos);
            let c = if repos { cmd::REPOS } else { cmd::BRANCHES };
            let x = if repos {
                44.0
            } else {
                44.0 + self.repo.as_ref().map_or(0.0, |r| g.measure(&r.name(), Font::Bold).min(260.0) + 38.0)
            };
            let _ = c;
            let pw = 400.0f32.min(w - 24.0);
            let content = self.ov_rows.len() as f32 * OV_ROW;
            let ph = (content + 62.0).clamp(140.0, (h - TITLE_H - 40.0).clamp(140.0, 520.0));
            let b = r(x.min(w - pw - 12.0), TITLE_H + 2.0, pw, ph);
            panel(self, g, b);
            let hint = if repos { "Find a repository" } else { "Find a branch, or name a new one" };
            self.field(g, E_OVERLAY, r(b.x + 10.0, b.y + 10.0, b.w - 20.0, 32.0), hint, false);
            let list = r(b.x + 4.0, b.y + 50.0, b.w - 8.0, b.h - 56.0);
            self.scroll[Pane::Overlay as usize].layout(list, content);
            let top = self.scroll[Pane::Overlay as usize].y;
            let now = now();
            let first = (top / OV_ROW) as usize;
            g.clip(list);
            for i in first..self.ov_rows.len().min(first + (list.h / OV_ROW) as usize + 2) {
                let q = r(list.x, list.y + i as f32 * OV_ROW - top, list.w, OV_ROW);
                if i == self.ov_cursor || self.hot(Hit::OverlayRow(i)) {
                    g.round(q.inset(4.0, 1.0), 5.0, if i == self.ov_cursor { g.t.select } else { g.t.hover });
                }
                let icon = r(q.x + 8.0, q.y, 24.0, q.h);
                let text = r(q.x + 38.0, q.y, q.w - 50.0, q.h);
                match &self.ov_rows[i] {
                    OverlayRow::OpenFolder => {
                        g.icon(icon, '\u{E8E5}', g.t.dim);
                        g.text(text, "Open another folder…", Font::Ui, rgb(g.t.text), Align::Left);
                    }
                    OverlayRow::Repo(p) => repo_row(g, q, p),
                    OverlayRow::Create(n) => {
                        g.icon(icon, '\u{E710}', g.t.accent_hot);
                        g.text(text, &format!("Create branch {n}"), Font::Bold, rgb(g.t.text), Align::Left);
                    }
                    OverlayRow::Branch(k) => {
                        let br = &self.branches[*k];
                        let (gl, c) = match (br.current, br.remote) {
                            (true, _) => ('\u{E73E}', g.t.accent_hot),
                            (_, true) => ('\u{E753}', g.t.faint),
                            _ => ('\u{EA3C}', g.t.dim),
                        };
                        g.icon(icon, gl, c);
                        let when = ago(br.time, now);
                        let ww = g.measure(&when, Font::Small).ceil() + 4.0;
                        g.text(
                            r(text.x, text.y, text.w - ww - 8.0, text.h),
                            &br.name,
                            if br.current { Font::Bold } else { Font::Ui },
                            rgb(g.t.text),
                            Align::Left,
                        );
                        g.text(r(text.right() - ww, text.y, ww, text.h), &when, Font::Small, g.t.dim, Align::Right);
                    }
                }
                self.hits.push((q, Hit::OverlayRow(i)));
            }
            g.unclip();
            self.scrollbar(g, Pane::Overlay);
            return;
        }
        if let Overlay::Confirm { title, text, button, .. } = &self.overlay {
            let (title, text, button) = (title.clone(), text.clone(), *button);
            let pw = 480.0f32.min(w - 40.0);
            let head = g.size_of(&title, Font::Title, 1.0e5).0;
            let th = g.size_of(&text, Font::Body, pw - 48.0).1.min(h * 0.5);
            let b = r((w - pw) / 2.0, ((h - th - 140.0) * 0.4).max(TITLE_H + 8.0), pw, th + 128.0);
            panel(self, g, b);
            let _ = head;
            g.text(r(b.x + 24.0, b.y + 16.0, pw - 48.0, 32.0), &title, Font::Title, rgb(g.t.text), Align::Left);
            g.text(r(b.x + 24.0, b.y + 56.0, pw - 48.0, th + 4.0), &text, Font::Body, g.t.dim, Align::Left);
            let bw = g.measure(button, Font::Bold).ceil() + 36.0;
            let y = b.bottom() - 50.0;
            self.button(
                g,
                r(b.right() - 24.0 - bw, y, bw, 32.0),
                button,
                Hit::Command(cmd::CONFIRM),
                Kind::Primary,
                true,
            );
            self.button(
                g,
                r(b.right() - 32.0 - bw - 86.0, y, 86.0, 32.0),
                "Cancel",
                Hit::Command(cmd::CANCEL),
                Kind::Plain,
                true,
            );
            return;
        }
        const KEYS: [(&str, &str); 18] = [
            ("Ctrl+O", "Open a folder"),
            ("Ctrl+R", "Switch repository"),
            ("Ctrl+B", "Switch or create branch"),
            ("Ctrl+1 / Ctrl+2", "Changes / History"),
            ("Space", "Stage or unstage selection"),
            ("Ctrl+S", "Stage all"),
            ("Ctrl+Shift+S", "Unstage all"),
            ("Delete", "Discard (with undo)"),
            ("Ctrl+G", "Write a commit message"),
            ("Ctrl+Enter", "Commit"),
            ("Ctrl+F", "Filter history"),
            ("Tab", "Move between list, diff, fields"),
            ("Enter", "Stage selected lines (in diff)"),
            ("Ctrl+C", "Copy lines or commit hash"),
            ("Ctrl+Shift+T", "Fetch"),
            ("Ctrl+Shift+P", "Pull (fast-forward only)"),
            ("Ctrl+P", "Push (never forced)"),
            ("F5", "Refresh"),
        ];
        let pw = 640.0f32.min(w - 24.0);
        let b = r((w - pw) / 2.0, ((h - 330.0) * 0.4).max(TITLE_H + 6.0), pw, 330.0);
        panel(self, g, b);
        g.text(
            r(b.x + 24.0, b.y + 14.0, pw - 48.0, 32.0),
            "Keyboard shortcuts",
            Font::Title,
            rgb(g.t.text),
            Align::Left,
        );
        let col = (pw - 48.0) / 2.0;
        for (i, (k, what)) in KEYS.iter().enumerate() {
            let q = r(b.x + 24.0 + (i / 9) as f32 * col, b.y + 58.0 + (i % 9) as f32 * 28.0, col, 26.0);
            g.text(r(q.x, q.y, 104.0, q.h), k, Font::Small, g.t.accent_hot, Align::Left);
            g.text(r(q.x + 106.0, q.y, q.w - 112.0, q.h), what, Font::Small, rgb(g.t.text), Align::Left);
        }
    }
}

/// View-only commands, handled in `main.rs`.
pub const MENU: u16 = 1;
pub const DISMISS: u16 = 2;

/// Date and time in the user's time zone, with the daylight-saving rules of that date.
fn local_date(ts: i64) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = ((ts + 11_644_473_600).max(0) as u64).saturating_mul(10_000_000);
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut t) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut t).is_err()
        {
            return bloodgit_core::util::date(ts);
        }
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
}

fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut n = max;
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

/// The removed line an added line replaces, or the reverse, when a block swaps like for like.
fn counterpart(d: &diff::Diff, i: usize) -> Option<usize> {
    const REACH: usize = 100;
    let kind = d.lines[i].kind;
    if !matches!(kind, LineKind::Add | LineKind::Del) {
        return None;
    }
    let is = |j: usize, k: LineKind| d.lines.get(j).is_some_and(|l| l.kind == k);
    let mut dels = i;
    for k in [kind, LineKind::Del] {
        while dels > 0 && i - dels < REACH && is(dels - 1, k) {
            dels -= 1;
        }
    }
    let count = |from: usize, k: LineKind| (from..from + 2 * REACH).take_while(|&j| is(j, k)).count();
    let nd = count(dels, LineKind::Del);
    let na = count(dels + nd, LineKind::Add);
    if nd == 0 || nd != na || i < dels || i >= dels + nd + na {
        return None;
    }
    Some(if kind == LineKind::Del { i + nd } else { i - nd })
}

fn path_row(g: &mut Gfx, b: R, path: &str, letter: char) {
    let c = letter_color(&g.t, letter);
    let mark = if letter == '?' { "U".to_string() } else { letter.to_string() };
    g.text(r(b.x + 12.0, b.y, 18.0, b.h), &mark, Font::Bold, c, Align::Center);
    let (dir, name) = split_path(path);
    let x = b.x + 36.0;
    let room = b.right() - x - 12.0;
    let nw = g.measure(name, Font::Ui).ceil().min(room);
    g.text(r(x, b.y, nw + 1.0, b.h), name, Font::Ui, rgb(g.t.text), Align::Left);
    if room - nw > 30.0 {
        g.text(r(x + nw + 7.0, b.y, room - nw - 7.0, b.h), dir, Font::Small, g.t.faint, Align::Left);
    }
}

fn file_name(g: &mut Gfx, b: R, f: &FileEntry, staged: bool) {
    path_row(g, b, &f.path, f.letter(staged));
}

fn repo_row(g: &mut Gfx, b: R, p: &std::path::Path) {
    let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
    g.icon(r(b.x + 8.0, b.y, 24.0, b.h), '\u{E8B7}', g.t.dim);
    let w = b.w - 50.0;
    g.text(r(b.x + 38.0, b.y + 3.0, w, 19.0), &name, Font::Bold, rgb(g.t.text), Align::Left);
    g.text(r(b.x + 38.0, b.y + 20.0, w, 16.0), &p.to_string_lossy(), Font::Small, g.t.dim, Align::Left);
}

/// Draws branch and tag labels right-aligned and returns where they start.
fn pills(g: &mut Gfx, refs: &[String], right: f32, y: f32, max: f32) -> f32 {
    let mut x = right;
    for s in refs.iter().take(3) {
        let (name, c) = match (s.strip_prefix("HEAD -> "), s.strip_prefix("tag: ")) {
            (Some(n), _) => (n, g.t.accent_hot),
            (_, Some(n)) => (n, g.t.warn),
            _ => (s.as_str(), g.t.info),
        };
        let w = (g.measure(name, Font::Small).ceil() + 12.0).min(130.0);
        if right - (x - w) > max {
            break;
        }
        let b = r(x - w, y, w, 17.0);
        g.round(b, 4.0, alpha(c, 0.16));
        g.text(b.inset(5.0, 0.0), name, Font::Small, c, Align::Center);
        x -= w + 4.0;
    }
    x
}
