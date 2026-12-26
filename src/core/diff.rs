//! Parsing unified diffs of one file, and building partial patches from them.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Add,
    Del,
    Hunk,
    /// "\ No newline at end of file"
    NoEol,
}

/// One displayed line. The text lives in [`Diff::raw`]; keeping only offsets makes a
/// 200,000-line diff cost a few megabytes instead of a few hundred.
#[derive(Debug, Clone, Copy)]
pub struct DiffLine {
    off: u32,
    len: u32,
    /// Line numbers in the old and new file; 0 when absent.
    pub old: u32,
    pub new: u32,
    pub kind: LineKind,
}

#[derive(Debug, Clone, Copy)]
pub struct Hunk {
    /// Index of the `@@` line in [`Diff::lines`]; the body is `start + 1..end`.
    pub start: usize,
    pub end: usize,
    pub old_start: u32,
    pub new_start: u32,
}

#[derive(Debug, Default, Clone)]
pub struct Diff {
    raw: Vec<u8>,
    /// Bytes before the first hunk: "diff --git", modes, renames, ---/+++.
    header_len: usize,
    pub lines: Vec<DiffLine>,
    pub hunks: Vec<Hunk>,
    pub adds: u32,
    pub dels: u32,
    pub binary: bool,
    /// Git was stopped at the size cap; the tail is missing.
    pub truncated: bool,
    /// Shown instead of lines when there is nothing to list (mode change, empty file...).
    pub note: Option<String>,
    /// Hunks can be staged on their own.
    pub partial: bool,
}

impl Diff {
    pub fn note(text: impl Into<String>) -> Diff {
        Diff { note: Some(text.into()), ..Default::default() }
    }

    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// The line without its +/-/space marker or line ending.
    pub fn text(&self, i: usize) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(self.bytes(i))
    }

    pub fn bytes(&self, i: usize) -> &[u8] {
        let l = &self.lines[i];
        let mut b = &self.raw[l.off as usize..(l.off + l.len) as usize];
        if !matches!(l.kind, LineKind::Hunk | LineKind::NoEol) && !b.is_empty() {
            b = &b[1..];
        }
        while let [rest @ .., b'\n' | b'\r'] = b {
            b = rest;
        }
        b
    }

    fn whole(&self, i: usize) -> &[u8] {
        let l = &self.lines[i];
        &self.raw[l.off as usize..(l.off + l.len) as usize]
    }

    pub fn parse(raw: Vec<u8>, truncated: bool) -> Diff {
        let mut d = Diff { truncated, ..Default::default() };
        let mut pos = 0usize;
        // Lines still expected in the current hunk. Counting is the only safe way to tell a
        // deleted "-- note" (printed as "--- note") from a file header.
        let (mut old_left, mut new_left) = (0u32, 0u32);
        let (mut old_no, mut new_no) = (0u32, 0u32);
        let mut files = 0;
        // Renames, additions and deletions only make sense whole.
        let mut whole_only = false;
        let mut notes: Vec<String> = Vec::new();
        let mut header_len = None;

        while pos < raw.len() {
            let end = raw[pos..].iter().position(|&b| b == b'\n').map_or(raw.len(), |n| pos + n + 1);
            let line = &raw[pos..end];
            let mut push =
                |kind, old, new| d.lines.push(DiffLine { off: pos as u32, len: (end - pos) as u32, old, new, kind });
            if old_left > 0 || new_left > 0 {
                match line[0] {
                    b'+' => {
                        push(LineKind::Add, 0, new_no);
                        d.adds += 1;
                        new_no += 1;
                        new_left = new_left.saturating_sub(1);
                    }
                    b'-' => {
                        push(LineKind::Del, old_no, 0);
                        d.dels += 1;
                        old_no += 1;
                        old_left = old_left.saturating_sub(1);
                    }
                    b'\\' => push(LineKind::NoEol, 0, 0),
                    _ => {
                        push(LineKind::Context, old_no, new_no);
                        old_no += 1;
                        new_no += 1;
                        old_left = old_left.saturating_sub(1);
                        new_left = new_left.saturating_sub(1);
                    }
                }
            } else if line[0] == b'\\' && !d.hunks.is_empty() {
                push(LineKind::NoEol, 0, 0);
            } else if let Some((os, oc, ns, nc)) = parse_hunk_header(line) {
                header_len.get_or_insert(pos);
                push(LineKind::Hunk, 0, 0);
                if let Some(h) = d.hunks.last_mut() {
                    h.end = d.lines.len() - 1;
                }
                d.hunks.push(Hunk { start: d.lines.len() - 1, end: 0, old_start: os, new_start: ns });
                (old_no, old_left, new_no, new_left) = (os, oc, ns, nc);
            } else {
                let t = String::from_utf8_lossy(line);
                let t = t.trim_end();
                if t.starts_with("diff --git ") {
                    files += 1;
                } else if t.starts_with("Binary files ") || t == "GIT binary patch" {
                    d.binary = true;
                } else if let Some(x) = t.strip_prefix("rename from ") {
                    whole_only = true;
                    notes.push(format!("Renamed from {}", unquote(x)));
                } else if let Some(x) = t.strip_prefix("old mode ") {
                    notes.push(format!("Mode changed from {x}"));
                } else if let Some(x) = t.strip_prefix("new mode ") {
                    if let Some(n) = notes.last_mut() {
                        n.push_str(&format!(" to {x}"));
                    }
                } else if t.starts_with("new file mode") {
                    whole_only = true;
                    notes.push("Empty file added".into());
                } else if t.starts_with("deleted file mode") {
                    whole_only = true;
                    notes.push("Empty file deleted".into());
                }
            }
            pos = end;
        }
        let n = d.lines.len();
        if let Some(h) = d.hunks.last_mut() {
            h.end = n;
        }
        d.header_len = header_len.unwrap_or(raw.len());
        d.raw = raw;
        if d.binary {
            d.note = Some("Binary file. No text preview.".into());
        } else if d.lines.is_empty() {
            d.note = Some(if notes.is_empty() { "No differences to show.".into() } else { notes.join("\n") });
        }
        d.partial = files == 1 && !whole_only && !d.binary && !truncated && !d.hunks.is_empty();
        d
    }

    /// Presents a new, untracked file as all-added lines.
    pub fn from_new_file(content: &[u8], truncated: bool) -> Diff {
        if content[..content.len().min(8000)].contains(&0) {
            let mut d = Diff::note("Binary file. No text preview.");
            d.binary = true;
            return d;
        }
        if content.is_empty() {
            return Diff::note("Empty file");
        }
        let count = content.split_inclusive(|&b| b == b'\n').count();
        let mut raw = Vec::with_capacity(content.len() + count + 32);
        raw.extend_from_slice(format!("@@ -0,0 +1,{count} @@\n").as_bytes());
        for l in content.split_inclusive(|&b| b == b'\n') {
            raw.push(b'+');
            raw.extend_from_slice(l);
        }
        if !content.ends_with(b"\n") && !truncated {
            raw.extend_from_slice(b"\n\\ No newline at end of file\n");
        }
        let mut d = Diff::parse(raw, truncated);
        d.partial = false;
        d
    }

    pub fn hunk_of(&self, line: usize) -> Option<usize> {
        self.hunks.iter().position(|h| (h.start..h.end).contains(&line))
    }

    /// Stable short id for a hunk, derived from its content. Unlike a position it stays valid
    /// after another hunk of the same file is staged.
    pub fn hunk_id(&self, i: usize) -> String {
        let fp = |h: &Hunk| {
            let mut x = 0x811c_9dc5u32;
            for l in h.start + 1..h.end {
                for &b in self.whole(l) {
                    x = (x ^ b as u32).wrapping_mul(0x0100_0193);
                }
            }
            x
        };
        let id = fp(&self.hunks[i]);
        let twin = self.hunks[..i].iter().filter(|h| fp(h) == id).count();
        if twin == 0 {
            format!("{id:08x}")
        } else {
            format!("{id:08x}-{}", twin + 1)
        }
    }

    /// Builds a patch holding only the lines for which `keep` is true.
    ///
    /// `reverse` says the patch will be applied with `git apply --reverse` (unstaging), which
    /// decides whether a skipped change reads as already present or not present yet.
    pub fn patch(&self, reverse: bool, keep: impl Fn(usize) -> bool) -> Option<Vec<u8>> {
        if !self.partial {
            return None;
        }
        let mut out = self.raw[..self.header_len].to_vec();
        let mut any = false;
        let mut delta = 0i64;
        for h in &self.hunks {
            let mut body = Vec::new();
            let (mut old, mut new) = (0u32, 0u32);
            let mut changed = false;
            let mut dropped = false;
            for i in h.start + 1..h.end {
                let whole = self.whole(i);
                let kind = self.lines[i].kind;
                // A skipped line that exists on the side being patched becomes context.
                let becomes_context = match kind {
                    LineKind::Add => reverse,
                    LineKind::Del => !reverse,
                    _ => false,
                };
                match kind {
                    LineKind::NoEol => {
                        if !dropped {
                            body.extend_from_slice(whole);
                        }
                        continue;
                    }
                    LineKind::Context | LineKind::Hunk => {
                        body.extend_from_slice(whole);
                        old += 1;
                        new += 1;
                        dropped = false;
                    }
                    LineKind::Add | LineKind::Del if keep(i) => {
                        body.extend_from_slice(whole);
                        if kind == LineKind::Add {
                            new += 1
                        } else {
                            old += 1
                        }
                        changed = true;
                        dropped = false;
                    }
                    _ if becomes_context => {
                        body.push(b' ');
                        body.extend_from_slice(&whole[1..]);
                        old += 1;
                        new += 1;
                        dropped = false;
                    }
                    _ => dropped = true,
                }
            }
            if !changed {
                continue;
            }
            any = true;
            // Only the side being patched has reliable positions; derive the other from it.
            let (os, ns) = if reverse {
                (shift(h.new_start, -delta), h.new_start)
            } else {
                (h.old_start, shift(h.old_start, delta))
            };
            delta += new as i64 - old as i64;
            out.extend_from_slice(format!("@@ -{os},{old} +{ns},{new} @@\n").as_bytes());
            out.extend_from_slice(&body);
        }
        any.then_some(out)
    }
}

fn shift(n: u32, by: i64) -> u32 {
    (n as i64 + by).max(0) as u32
}

/// Parses `@@ -a,b +c,d @@`. Combined (`@@@`) headers are not matched.
fn parse_hunk_header(line: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix(b"@@ -")?;
    let rest = &rest[..rest.windows(3).position(|w| w == b" @@")?];
    let s = std::str::from_utf8(rest).ok()?;
    let (a, b) = s.split_once(" +")?;
    let pair = |p: &str| -> Option<(u32, u32)> {
        match p.split_once(',') {
            Some((x, y)) => Some((x.parse().ok()?, y.parse().ok()?)),
            None => Some((p.parse().ok()?, 1)),
        }
    };
    let (os, oc) = pair(a)?;
    let (ns, nc) = pair(b)?;
    Some((os, oc, ns, nc))
}

/// Undoes Git's C-style quoting of unusual paths.
pub fn unquote(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return s.to_string();
    };
    let b = inner.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        if c.is_ascii_digit() && i + 3 < b.len() {
            let oct = |k: usize| (b[k].wrapping_sub(b'0')) as u32;
            out.push((oct(i + 1) * 64 + oct(i + 2) * 8 + oct(i + 3)) as u8);
            i += 4;
            continue;
        }
        out.push(match c {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            other => other,
        });
        i += 2;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Byte ranges that differ between a removed line and the line that replaced it.
pub fn changed_span(a: &str, b: &str) -> Option<((usize, usize), (usize, usize))> {
    let pre: usize = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum();
    let post: usize =
        a[pre..].chars().rev().zip(b[pre..].chars().rev()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum();
    // Highlighting most of a line says nothing; require some shared text.
    let shared = a[..pre].trim().len() + a[a.len() - post..].trim().len();
    if shared * 3 < a.trim().len().max(b.trim().len()) {
        return None;
    }
    Some(((pre, a.len() - post), (pre, b.len() - post)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &str = "diff --git a/f b/f\nindex 1..2 100644\n--- a/f\n+++ b/f\n@@ -1,3 +1,4 @@ fn x\n a\n--- b\n+++ B\n+new\n c\n@@ -10 +11,2 @@\n-z\n+z1\n+z2\n\\ No newline at end of file\n";

    #[test]
    fn counts_lines_that_look_like_headers() {
        let d = Diff::parse(D.into(), false);
        assert_eq!((d.adds, d.dels, d.hunks.len()), (4, 2, 2));
        assert_eq!(d.text(2), "-- b");
        assert_eq!(d.text(3), "++ B");
        assert_eq!((d.lines[5].old, d.lines[5].new), (3, 4));
        assert!(d.partial);
    }

    #[test]
    fn partial_patches() {
        let d = Diff::parse(D.into(), false);
        let only = |r: bool, k: usize| String::from_utf8(d.patch(r, |i| i == k).unwrap()).unwrap();
        // Staging "+new" alone keeps the old line and drops the other addition.
        assert!(only(false, 4).ends_with("@@ -1,3 +1,4 @@\n a\n -- b\n+new\n c\n"));
        // Unstaging "+new" alone keeps the staged replacement as context.
        assert!(only(true, 4).ends_with("@@ -1,3 +1,4 @@\n a\n ++ B\n+new\n c\n"));
        assert!(d.patch(false, |_| false).is_none());
    }

    #[test]
    fn hunk_ids_do_not_depend_on_position() {
        let d = Diff::parse(D.into(), false);
        let moved = D.replace("@@ -10 +11,2 @@", "@@ -90 +95,2 @@ ctx");
        assert_eq!(d.hunk_id(1), Diff::parse(moved.into(), false).hunk_id(1));
        assert_ne!(d.hunk_id(0), d.hunk_id(1));
    }

    #[test]
    fn new_file_and_binary() {
        let d = Diff::from_new_file(b"a\nb", false);
        assert_eq!((d.adds, d.lines.len(), d.partial), (2, 4, false));
        assert_eq!(d.text(2), "b");
        assert!(Diff::from_new_file(b"\0\x01", false).binary);
        assert!(Diff::from_new_file(b"", false).note.is_some());
    }

    #[test]
    fn spans_and_quotes() {
        assert_eq!(changed_span("let a = 1;", "let a = 22;"), Some(((8, 9), (8, 10))));
        assert_eq!(changed_span("alpha", "omega!"), None);
        assert!(changed_span("é1 same", "é2 same").is_some());
        assert_eq!(unquote("\"a\\303\\251\\tb\""), "aé\tb");
    }

    #[test]
    fn garbage_does_not_panic() {
        for s in ["", "\n\n", "@@ -1 +1 @@", "@@ -x +y @@\n", "@@ -1,9 +1,9 @@\n+", "\\ x\n"] {
            Diff::parse(s.as_bytes().to_vec(), false);
        }
    }
}
