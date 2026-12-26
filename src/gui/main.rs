//! BloodGit for Windows: window creation, messages and native pieces (EDIT controls, menus,
//! the folder picker).
#![windows_subsystem = "windows"]

mod app;
mod gfx;
mod view;
mod watch;

use app::*;
use bloodgit_core::settings::Settings;
use gfx::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}
// EDIT controls ask for colours while the app is borrowed, so these live outside it.
static FIELD_BRUSH: AtomicIsize = AtomicIsize::new(0);
static FIELD_BG: AtomicU32 = AtomicU32::new(0);
static FIELD_FG: AtomicU32 = AtomicU32::new(0);

/// Runs `f` on the app, then anything it deferred that needs its own message loop.
/// Returns None when the app is already in use further up the stack.
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    let (out, after, hwnd) = APP.with(|a| {
        let mut a = a.try_borrow_mut().ok()?;
        let app = a.as_mut()?;
        let out = f(app);
        Some((out, app.after.take(), app.hwnd))
    })?;
    if let Some(after) = after {
        run_after(after, hwnd);
    }
    Some(out)
}

fn run_after(after: After, hwnd: HWND) {
    match after {
        After::PickFolder => {
            if let Some(p) = pick_folder(hwnd) {
                with(|a| a.open(p));
            }
        }
        After::Menu(items) => {
            if let Some(c) = popup(hwnd, &items) {
                with(|a| a.command(c));
            }
        }
    }
}

fn colorref(hex: u32) -> u32 {
    (hex & 0xFF) << 16 | (hex & 0xFF00) | (hex >> 16) & 0xFF
}

fn system_dark() -> bool {
    let mut v = 1u32;
    let mut n = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut v as *mut u32).cast()),
            Some(&mut n),
        );
    }
    v == 0
}

fn theme_for(s: &Settings) -> Theme {
    match s.theme.as_str() {
        "dark" => DARK,
        "light" => LIGHT,
        _ if system_dark() => DARK,
        _ => LIGHT,
    }
}

/// Applies the theme to the parts Windows draws: frame, menus, fields.
fn native_theme(hwnd: HWND, edits: &[HWND; 4], t: &Theme) {
    unsafe {
        let on = BOOL::from(t.dark);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&on as *const BOOL).cast(), 4);
        FIELD_BG.store(colorref(t.field), Ordering::Relaxed);
        FIELD_FG.store(colorref(t.text), Ordering::Relaxed);
        let brush = CreateSolidBrush(COLORREF(colorref(t.field)));
        let old = FIELD_BRUSH.swap(brush.0 as isize, Ordering::Relaxed);
        if old != 0 {
            let _ = DeleteObject(HGDIOBJ(old as *mut _));
        }
        for e in edits {
            let _ = SetWindowTheme(*e, if t.dark { w!("DarkMode_Explorer") } else { w!("Explorer") }, None);
        }
        // SetPreferredAppMode (ordinal 135) gives popup menus the dark look. It is undocumented,
        // so menus simply stay light if a future Windows drops it.
        if let Ok(ux) = GetModuleHandleW(w!("uxtheme.dll")) {
            let get = |n: usize| GetProcAddress(ux, PCSTR(n as *const u8));
            if let Some(f) = get(135) {
                let f: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                f(if t.dark { 2 } else { 3 });
            }
            if let Some(f) = get(136) {
                let f: unsafe extern "system" fn() = std::mem::transmute(f);
                f();
            }
        }
    }
}

fn edit_font(edits: &[HWND; 4], scale: f32) {
    unsafe {
        let f = CreateFontW(
            -(13.0 * scale).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI Variable Text"),
        );
        let old = SendMessageW(edits[0], WM_GETFONT, None, None);
        for e in edits {
            SendMessageW(*e, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
            let _ = SendMessageW(*e, 0x00D3, Some(WPARAM(3)), Some(LPARAM(0))); // EM_SETMARGINS: none
        }
        if old.0 != 0 {
            let _ = DeleteObject(HGDIOBJ(old.0 as *mut _));
        }
    }
}

fn pick_folder(hwnd: HWND) -> Option<PathBuf> {
    unsafe {
        // Nothing else needs COM, and starting it would slow every launch.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        let _ = d.SetTitle(w!("Open a Git repository"));
        d.Show(Some(hwnd)).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0.cast()));
        s.map(PathBuf::from)
    }
}

fn popup(hwnd: HWND, items: &[(u16, &str, bool)]) -> Option<u16> {
    unsafe {
        let m = CreatePopupMenu().ok()?;
        for (id, label, on) in items {
            let kind = match (*id, *on) {
                (0, _) => MF_SEPARATOR,
                (_, true) => MF_STRING,
                _ => MF_STRING | MF_GRAYED,
            };
            let _ = AppendMenuW(m, kind, *id as usize, &HSTRING::from(*label));
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(m);
        (c.0 != 0).then_some(c.0 as u16)
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        if rc.right > 0 && rc.bottom > 0 {
            with(|a| {
                let Some(mut g) = a.g.take() else { return };
                a.maximized = IsZoomed(hwnd).as_bool();
                let s = g.scale;
                if g.frame(rc.right, rc.bottom, |g| a.draw(g, rc.right as f32 / s, rc.bottom as f32 / s)).is_ok() {
                    g.present(dc);
                }
                a.g = Some(g);
                place_edits(a, s);
            });
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

fn place_edits(a: &App, s: f32) {
    for (e, want) in a.edits.iter().zip(&a.edit_rects) {
        unsafe {
            let shown = IsWindowVisible(*e).as_bool();
            let Some(w) = want else {
                if shown {
                    let _ = ShowWindow(*e, SW_HIDE);
                }
                continue;
            };
            let px = |v: f32| (v * s).round() as i32;
            let (x, y, cx, cy) = (px(w.x), px(w.y), px(w.w), px(w.h));
            let mut rc = RECT::default();
            let _ = GetWindowRect(*e, &mut rc);
            let mut p = [POINT { x: rc.left, y: rc.top }];
            MapWindowPoints(None, Some(a.hwnd), &mut p);
            if !shown || (p[0].x, p[0].y, rc.right - rc.left, rc.bottom - rc.top) != (x, y, cx, cy) {
                let _ = SetWindowPos(*e, None, x, y, cx, cy, SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }
}

fn point(l: LPARAM) -> (i32, i32) {
    ((l.0 & 0xFFFF) as i16 as i32, (l.0 >> 16 & 0xFFFF) as i16 as i32)
}

fn held(k: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(k.0 as i32) < 0 }
}

fn dips(hwnd: HWND, x: i32, y: i32) -> (f32, f32) {
    let s = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    (x as f32 / s, y as f32 / s)
}

fn screen_dips(hwnd: HWND, l: LPARAM) -> (f32, f32) {
    let (x, y) = point(l);
    let mut p = POINT { x, y };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
    }
    dips(hwnd, p.x, p.y)
}

/// Thickness of the invisible resize border, which also hangs off-screen when maximised.
fn frame(hwnd: HWND) -> i32 {
    unsafe {
        let d = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d)
    }
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    const DONE: LRESULT = LRESULT(0);
    unsafe {
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => {
                // Keep the standard side and bottom borders; draw the caption ourselves.
                let rects = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                let top = rects.rgrc[0].top;
                DefWindowProcW(hwnd, msg, wp, lp);
                rects.rgrc[0].top = top + if IsZoomed(hwnd).as_bool() { frame(hwnd) } else { 0 };
                return DONE;
            }
            WM_NCHITTEST => {
                let d = DefWindowProcW(hwnd, msg, wp, lp);
                if d.0 != HTCLIENT as isize {
                    return d;
                }
                let (x, y) = screen_dips(hwnd, lp);
                let hit = with(|a| a.hit(x, y)).unwrap_or(Hit::None);
                let code = match hit {
                    Hit::Maximize => HTMAXBUTTON, // lets Windows 11 offer snap layouts
                    Hit::Minimize => HTMINBUTTON,
                    Hit::Close => HTCLOSE,
                    _ if y < 5.0 && !IsZoomed(hwnd).as_bool() => HTTOP,
                    Hit::None | Hit::Scrim if y < view::TITLE_H => HTCAPTION,
                    _ => HTCLIENT,
                };
                return LRESULT(code as isize);
            }
            WM_NCMOUSEMOVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONUP
                if matches!(wp.0 as u32, HTMAXBUTTON | HTMINBUTTON | HTCLOSE) =>
            {
                let (x, y) = screen_dips(hwnd, lp);
                if msg == WM_NCMOUSEMOVE {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut t);
                    with(|a| a.mouse_move(x, y));
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                if msg == WM_NCLBUTTONDOWN {
                    with(|a| a.pressed = a.hit(x, y));
                    return DONE;
                }
                let hit = with(|a| {
                    let h = a.hit(x, y);
                    let same = h == a.pressed;
                    a.pressed = Hit::None;
                    if same {
                        h
                    } else {
                        Hit::None
                    }
                });
                match hit {
                    Some(Hit::Close) => drop(PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))),
                    Some(Hit::Minimize) => {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    Some(Hit::Maximize) => {
                        let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
                    }
                    _ => {}
                }
                return DONE;
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                paint(hwnd);
                return DONE;
            }
            WM_PRINTCLIENT => {
                with(|a| {
                    if let Some(g) = &a.g {
                        g.present(HDC(wp.0 as *mut _));
                    }
                });
                return DONE;
            }
            WM_SIZE => {
                with(|a| a.redraw());
                return DONE;
            }
            WM_GETMINMAXINFO => {
                let s = GetDpiForWindow(hwnd) as f32 / 96.0;
                let m = &mut *(lp.0 as *mut MINMAXINFO);
                m.ptMinTrackSize = POINT { x: (720.0 * s) as i32, y: (480.0 * s) as i32 };
                return DONE;
            }
            WM_DPICHANGED => {
                let rc = &*(lp.0 as *const RECT);
                let s = (wp.0 & 0xFFFF) as f32 / 96.0;
                with(|a| {
                    if let Some(g) = &mut a.g {
                        g.set_scale(s);
                    }
                    edit_font(&a.edits, s);
                });
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return DONE;
            }
            WM_SETTINGCHANGE => {
                with(|a| {
                    let t = theme_for(&a.settings);
                    if let Some(g) = &mut a.g {
                        g.set_theme(t);
                    }
                    native_theme(hwnd, &a.edits, &t);
                    for e in &a.edits {
                        let _ = InvalidateRect(Some(*e), None, true);
                    }
                    a.redraw();
                });
                return DONE;
            }
            WM_ACTIVATE => {
                // Setting focus from inside the app activates the window re-entrantly; handle it after.
                let _ = PostMessageW(Some(hwnd), WM_APP + 4, WPARAM(wp.0 & 0xFFFF), LPARAM(0));
            }
            m if m == WM_APP + 4 => {
                let on = wp.0 != 0;
                with(|a| {
                    if on && !a.active {
                        a.refresh();
                    }
                    a.active = on;
                    a.redraw();
                });
                return DONE;
            }
            WM_CTLCOLOREDIT => {
                let dc = HDC(wp.0 as *mut _);
                SetTextColor(dc, COLORREF(FIELD_FG.load(Ordering::Relaxed)));
                SetBkColor(dc, COLORREF(FIELD_BG.load(Ordering::Relaxed)));
                return LRESULT(FIELD_BRUSH.load(Ordering::Relaxed));
            }
            WM_COMMAND if lp.0 != 0 => {
                // From an EDIT control, often while the app is borrowed: look at it later.
                let _ = PostMessageW(Some(hwnd), WM_APP + 3, wp, LPARAM(0));
                return DONE;
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as u16;
                with(|a| a.command(id));
                return DONE;
            }
            m if m == WM_APP + 3 => {
                let focus = match (wp.0 >> 16) as u32 {
                    EN_CHANGE => None,
                    EN_SETFOCUS => Some(true),
                    EN_KILLFOCUS => Some(false),
                    _ => return DONE,
                };
                with(|a| {
                    let i = wp.0 & 0xFFFF;
                    // Posted late, so trust the present rather than the message.
                    let focus = focus.map(|_| GetFocus() == a.edits[i.min(3)]);
                    a.on_edit(i.min(3), focus);
                });
                return DONE;
            }
            WM_RESULT => {
                let m = *Box::from_raw(lp.0 as *mut Msg);
                with(|a| a.on_msg(m));
                return DONE;
            }
            WM_FILES => {
                with(|a| a.files_changed());
                return DONE;
            }
            WM_TIMER => {
                with(|a| a.on_timer(wp.0));
                return DONE;
            }
            WM_MOUSEMOVE => {
                let (x, y) = point(lp);
                let (x, y) = dips(hwnd, x, y);
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut t);
                with(|a| a.mouse_move(x, y));
                return DONE;
            }
            WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
                with(|a| {
                    if matches!(a.drag, Drag::None) {
                        a.hover = Hit::None;
                        a.redraw();
                    }
                });
                return DONE;
            }
            WM_LBUTTONDOWN => {
                let (x, y) = point(lp);
                let (x, y) = dips(hwnd, x, y);
                SetCapture(hwnd);
                with(|a| a.mouse_down(x, y, held(VK_CONTROL), held(VK_SHIFT)));
                return DONE;
            }
            WM_LBUTTONUP => {
                let (x, y) = point(lp);
                let (x, y) = dips(hwnd, x, y);
                let _ = ReleaseCapture();
                with(|a| {
                    let c = a.pressed;
                    let same = a.hit(x, y) == c;
                    a.mouse_up(x, y);
                    match c {
                        Hit::Command(view::MENU) if same => a.menu(),
                        Hit::Command(view::DISMISS) if same => a.toast = None,
                        _ => {}
                    }
                });
                return DONE;
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = point(lp);
                let (x, y) = dips(hwnd, x, y);
                with(|a| {
                    // Rapid clicks on anything but a file row are just clicks.
                    if matches!(a.hit(x, y), Hit::Row(_)) {
                        a.double_click(x, y);
                    } else {
                        a.mouse_down(x, y, held(VK_CONTROL), held(VK_SHIFT));
                    }
                });
                return DONE;
            }
            WM_CAPTURECHANGED => {
                with(|a| a.drag = Drag::None);
                return DONE;
            }
            WM_RBUTTONUP => {
                let (x, y) = point(lp);
                let (x, y) = dips(hwnd, x, y);
                with(|a| a.right_click(x, y));
                return DONE;
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let (x, y) = screen_dips(hwnd, lp);
                let d = (wp.0 >> 16) as u16 as i16 as f32 / 120.0 * 60.0;
                let (dx, dy) = match (msg == WM_MOUSEHWHEEL, held(VK_SHIFT)) {
                    (true, _) => (d, 0.0),
                    (_, true) => (-d, 0.0),
                    _ => (0.0, d),
                };
                with(|a| a.wheel(x, y, dx, dy));
                return DONE;
            }
            WM_SETCURSOR if lp.0 as u32 & 0xFFFF == HTCLIENT && HWND(wp.0 as *mut _) == hwnd => {
                let c = with(|a| match (a.hover, &a.drag) {
                    (_, Drag::Splitter) | (Hit::Splitter, _) => IDC_SIZEWE,
                    (Hit::Field(_), _) => IDC_IBEAM,
                    _ => IDC_ARROW,
                });
                SetCursor(LoadCursorW(None, c.unwrap_or(IDC_ARROW)).ok());
                return LRESULT(1);
            }
            WM_DROPFILES => {
                let drop = HDROP(wp.0 as *mut _);
                let mut b = [0u16; 1024];
                let n = DragQueryFileW(drop, 0, Some(&mut b)) as usize;
                DragFinish(drop);
                let p = PathBuf::from(String::from_utf16_lossy(&b[..n]));
                let p = if p.is_file() { p.parent().map(PathBuf::from).unwrap_or(p) } else { p };
                with(|a| a.open(p));
                return DONE;
            }
            WM_CLOSE => {
                let mut wpl = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(hwnd, &mut wpl);
                with(|a| {
                    let n = wpl.rcNormalPosition;
                    a.settings.window = Some([n.left, n.top, n.right - n.left, n.bottom - n.top]);
                    a.settings.maximized = IsZoomed(hwnd).as_bool();
                    a.settings.save();
                });
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return DONE;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn main() -> Result<()> {
    // Git starts reading the repository now, while the window is still being made.
    let settings = Settings::load();
    let arg = std::env::args_os().nth(1).map(PathBuf::from);
    let first = arg
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .or_else(|| settings.recent.first().filter(|p| p.is_dir()).cloned())
        .map(|p| (p.clone(), begin_open(p)));
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = |size: i32| {
            LoadImageW(Some(inst), PCWSTR(1 as *const u16), IMAGE_ICON, size, size, LR_SHARED)
                .map(|h| HICON(h.0))
                .unwrap_or_default()
        };
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: inst,
            hIcon: icon(GetSystemMetrics(SM_CXICON)),
            hIconSm: icon(GetSystemMetrics(SM_CXSMICON)),
            lpszClassName: w!("BloodGitWindow"),
            ..Default::default()
        };
        RegisterClassExW(&class);

        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            class.lpszClassName,
            w!("BloodGit"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(inst),
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let mut edits = [HWND::default(); 4];
        for (i, e) in edits.iter_mut().enumerate() {
            let style = if i == E_BODY {
                (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32
            } else {
                ES_AUTOHSCROLL as u32
            };
            *e = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                None,
                WS_CHILD | WINDOW_STYLE(style),
                0,
                0,
                10,
                10,
                Some(hwnd),
                Some(HMENU(i as *mut _)),
                Some(inst),
                None,
            )?;
        }
        for (i, hint) in [(E_SEARCH, w!("Filter by message, author or hash")), (E_OVERLAY, w!("Type to filter"))] {
            // EM_SETCUEBANNER, also while focused
            SendMessageW(edits[i], 0x1501, Some(WPARAM(1)), Some(LPARAM(hint.0 as isize)));
        }
        edit_font(&edits, scale);
        let theme = theme_for(&settings);
        native_theme(hwnd, &edits, &theme);
        // One pixel of real frame keeps the system shadow and rounded corners.
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cyTopHeight: 1, ..Default::default() });

        place_window(hwnd, &settings, scale);
        // The default honours how we were launched, e.g. a shortcut set to start minimised.
        let show = if settings.maximized { SW_SHOWMAXIMIZED } else { SW_SHOWDEFAULT };
        let g = Gfx::new(scale, theme)?;
        APP.with(|a| *a.borrow_mut() = Some(App::new(hwnd, g, settings, edits)));
        if let Some((p, rx)) = first {
            with(|a| a.await_open(p, rx));
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let _ = ShowWindow(hwnd, show);

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            if m.message == WM_KEYDOWN {
                let vk = VIRTUAL_KEY(m.wParam.0 as u16);
                // AltGr arrives as Ctrl+Alt and must keep typing characters.
                let ctrl = held(VK_CONTROL) && !held(VK_MENU);
                if with(|a| a.key(vk, ctrl, held(VK_SHIFT))) == Some(true) {
                    continue;
                }
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        APP.with(|a| drop(a.borrow_mut().take()));
    }
    bloodgit_core::git::stop_starting();
    Ok(())
}

/// Restores the last position if it is still on a screen, else centres a sensible default.
fn place_window(hwnd: HWND, s: &Settings, scale: f32) {
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if let Some([x, y, w, h]) = s.window {
            let rc = RECT { left: x, top: y, right: x + w, bottom: y + h };
            if w > 200 && h > 200 && !MonitorFromRect(&rc, MONITOR_DEFAULTTONULL).is_invalid() {
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                return;
            }
        }
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY), &mut info);
        let a = info.rcWork;
        let w = ((1180.0 * scale) as i32).min(a.right - a.left);
        let h = ((760.0 * scale) as i32).min(a.bottom - a.top);
        let (x, y) = (a.left + (a.right - a.left - w) / 2, a.top + (a.bottom - a.top - h) / 2);
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}
