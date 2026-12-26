//! Portable settings: a small text file beside the executable, or in %LOCALAPPDATA%\BloodGit
//! when that folder is read-only.

use std::path::PathBuf;

const NAME: &str = "bloodgit-settings.txt";
const MAX_RECENT: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Most recently opened first.
    pub recent: Vec<PathBuf>,
    /// x, y, width, height in pixels.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    /// Sidebar width in device-independent pixels.
    pub sidebar: f32,
    /// "system", "dark" or "light".
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { recent: Vec::new(), window: None, maximized: false, sidebar: 320.0, theme: "system".into() }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "recent" if s.recent.len() < MAX_RECENT => s.recent.push(PathBuf::from(v)),
                "window" => {
                    let n: Vec<i32> = v.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                    s.window = n.try_into().ok();
                }
                "maximized" => s.maximized = v.trim() == "true",
                "sidebar" => {
                    if let Ok(w) = v.trim().parse::<f32>() {
                        if w.is_finite() {
                            s.sidebar = w.clamp(240.0, 640.0);
                        }
                    }
                }
                "theme" if matches!(v.trim(), "dark" | "light") => s.theme = v.trim().into(),
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let mut t = format!("maximized={}\nsidebar={}\ntheme={}\n", self.maximized, self.sidebar, self.theme);
        if let Some([x, y, w, h]) = self.window {
            t.push_str(&format!("window={x},{y},{w},{h}\n"));
        }
        for r in &self.recent {
            t.push_str(&format!("recent={}\n", r.display()));
        }
        t
    }

    pub fn remember(&mut self, path: &std::path::Path) {
        self.forget(path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(MAX_RECENT);
    }

    pub fn forget(&mut self, path: &std::path::Path) {
        let key = |p: &std::path::Path| p.to_string_lossy().to_lowercase();
        self.recent.retain(|p| key(p) != key(path));
    }

    fn candidates() -> Vec<PathBuf> {
        if let Some(d) = std::env::var_os("BLOODGIT_SETTINGS_DIR") {
            return vec![PathBuf::from(d).join(NAME)];
        }
        let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(NAME)));
        let local = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("BloodGit").join(NAME));
        exe.into_iter().chain(local).collect()
    }

    pub fn load() -> Settings {
        Self::candidates()
            .iter()
            .find_map(|p| std::fs::read_to_string(p).ok())
            .map_or_else(Settings::default, |t| Settings::parse(&t))
    }

    /// Losing settings is never worth interrupting the user, so failures are ignored.
    pub fn save(&self) {
        for p in Self::candidates() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, self.to_text()).is_ok() && std::fs::rename(&tmp, &p).is_ok() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn round_trip_and_recents() {
        let mut s = Settings { window: Some([1, -2, 3, 4]), theme: "light".into(), ..Default::default() };
        s.remember(Path::new("C:\\a=b"));
        s.remember(Path::new("C:\\c"));
        s.remember(Path::new("c:\\A=B"));
        assert_eq!(s.recent, [Path::new("c:\\A=B"), Path::new("C:\\c")]);
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert_eq!(Settings::parse("window=1,2\nsidebar=NaN\nx\ntheme=zzz"), Settings::default());
    }
}
