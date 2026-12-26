//! Drawing: a small rasteriser for rectangles and rounded boxes, with DirectWrite for text.
//!
//! No Direct2D and no GPU, on purpose. Even Direct2D's software targets start WARP, a software
//! GPU that costs about 19 MB and a thread per core. The window is flat colour and text, so
//! filling pixels directly is both smaller and quicker to start. DirectWrite still does the hard
//! part (shaping, font fallback, ClearType); its glyph masks are cached and blended here.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const fn rgb(hex: u32) -> Color {
    Color { r: ((hex >> 16) & 255) as f32, g: ((hex >> 8) & 255) as f32, b: (hex & 255) as f32, a: 1.0 }
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub bg: Color,
    pub panel: Color,
    pub field: u32,
    pub hover: Color,
    pub select: Color,
    pub line: Color,
    pub text: u32,
    pub dim: Color,
    pub faint: Color,
    pub accent: Color,
    pub accent_hot: Color,
    pub add: Color,
    pub add_bg: Color,
    pub add_word: Color,
    pub del: Color,
    pub del_bg: Color,
    pub del_word: Color,
    pub hunk: Color,
    pub hunk_bg: Color,
    pub warn: Color,
    pub info: Color,
    /// Keyword, string, number, comment, type.
    pub tokens: [Color; 5],
}

pub const DARK: Theme = Theme {
    dark: true,
    bg: rgb(0x141216),
    panel: rgb(0x1B191E),
    field: 0x25222A,
    hover: rgb(0x29262D),
    select: rgb(0x3F222A),
    line: rgb(0x2C2931),
    text: 0xECE8EE,
    dim: rgb(0xA49DAA),
    faint: rgb(0x7C7583),
    accent: rgb(0xCF2E44),
    accent_hot: rgb(0xE0405A),
    add: rgb(0x6FCF97),
    add_bg: rgb(0x15271D),
    add_word: rgb(0x22523A),
    del: rgb(0xF08A8F),
    del_bg: rgb(0x2D191D),
    del_word: rgb(0x632A35),
    hunk: rgb(0x9A94C4),
    hunk_bg: rgb(0x1F1D28),
    warn: rgb(0xE3AE55),
    info: rgb(0x7FB4EA),
    tokens: [rgb(0xC99AF0), rgb(0xC3D98B), rgb(0xF2B272), rgb(0x8A8392), rgb(0x82C7E0)],
};

pub const LIGHT: Theme = Theme {
    dark: false,
    bg: rgb(0xFFFFFF),
    panel: rgb(0xF6F4F6),
    field: 0xFFFFFF,
    hover: rgb(0xEAE6EA),
    select: rgb(0xFADDE1),
    line: rgb(0xDFD9DF),
    text: 0x1E1A20,
    dim: rgb(0x5F5863),
    faint: rgb(0x7B7480),
    accent: rgb(0xC4213A),
    accent_hot: rgb(0xD83A52),
    add: rgb(0x1A7F45),
    add_bg: rgb(0xE9F7EE),
    add_word: rgb(0xB4E5C5),
    del: rgb(0xB3263A),
    del_bg: rgb(0xFDEDEF),
    del_word: rgb(0xF8C4CB),
    hunk: rgb(0x5E5887),
    hunk_bg: rgb(0xF2F0F8),
    warn: rgb(0x9A6200),
    info: rgb(0x1C63A8),
    tokens: [rgb(0x8430B8), rgb(0x47730F), rgb(0xA85A00), rgb(0x77707C), rgb(0x0E6E96)],
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}

impl R {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inset(&self, dx: f32, dy: f32) -> R {
        r(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Font {
    Ui,
    Bold,
    Small,
    Title,
    Mono,
    Icon,
    IconSmall,
    /// Wrapping body text, top aligned.
    Body,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub const MONO_SIZE: f32 = 12.5;

/// Glyph coverage for one run: three bytes (red, green, blue) per pixel, placed relative to
/// the text origin.
struct Mask {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    data: Vec<u8>,
}

/// A laid-out string. Sizes are in device-independent pixels.
struct Shaped {
    w: f32,
    h: f32,
    masks: Vec<Mask>,
    /// Pixel columns coloured differently: (from, to, token).
    spans: Vec<(i32, i32, usize)>,
    mark: Option<(f32, f32)>,
    bytes: usize,
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct Key {
    font: u8,
    align: u8,
    /// Width in pixels it was wrapped or trimmed to; 0 for unlimited.
    width: u32,
    spans: Vec<(usize, usize, usize)>,
    mark: Option<(usize, usize)>,
    text: Box<str>,
}

/// Receives glyph runs from DirectWrite and turns them into masks.
#[implement(IDWriteTextRenderer)]
struct Collector {
    dw: IDWriteFactory,
    scale: f32,
    masks: Rc<RefCell<Vec<Mask>>>,
}

impl IDWritePixelSnapping_Impl for Collector_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const core::ffi::c_void) -> Result<BOOL> {
        Ok(FALSE)
    }
    fn GetCurrentTransform(&self, _: *const core::ffi::c_void, m: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { *m = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const core::ffi::c_void) -> Result<f32> {
        Ok(self.scale)
    }
}

impl IDWriteTextRenderer_Impl for Collector_Impl {
    fn DrawGlyphRun(
        &self,
        _: *const core::ffi::c_void,
        x: f32,
        y: f32,
        mode: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        unsafe {
            let a = self.dw.CreateGlyphRunAnalysis(
                run,
                self.scale,
                None,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                mode,
                x,
                y,
            )?;
            let b = a.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1)?;
            let (w, h) = (b.right - b.left, b.bottom - b.top);
            if w > 0 && h > 0 {
                let mut data = vec![0u8; (w * h * 3) as usize];
                a.CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &b, &mut data)?;
                self.masks.borrow_mut().push(Mask { x: b.left, y: b.top, w, h, data });
            }
        }
        Ok(())
    }
    fn DrawUnderline(
        &self,
        _: *const core::ffi::c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_UNDERLINE,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(
        &self,
        _: *const core::ffi::c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_STRIKETHROUGH,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawInlineObject(
        &self,
        _: *const core::ffi::c_void,
        x: f32,
        y: f32,
        obj: Ref<IDWriteInlineObject>,
        side: BOOL,
        rtl: BOOL,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        // The ellipsis of trimmed text.
        let me: IDWriteTextRenderer = self.to_interface();
        unsafe { obj.ok()?.Draw(None, &me, x, y, side.as_bool(), rtl.as_bool(), None) }
    }
}

#[derive(Clone, Copy)]
struct Px {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

pub struct Gfx {
    dw: IDWriteFactory,
    fonts: Vec<IDWriteTextFormat>,
    pub advance: f32,
    dc: HDC,
    bmp: HBITMAP,
    bits: *mut u32,
    size: (i32, i32),
    clips: Vec<Px>,
    pub scale: f32,
    pub t: Theme,
    cache: HashMap<Key, (u32, Rc<Shaped>)>,
    cached: usize,
    now: u32,
    /// Blend each colour channel separately, and whether the panel is BGR.
    subpixel: bool,
    bgr: bool,
    logos: Vec<(i32, Vec<u32>)>,
}

/// Text masks kept between frames; a full screen of code needs about 1.5 MB.
const CACHE_BYTES: usize = 3 * 1024 * 1024;

fn family(dw: &IDWriteFactory, names: &[&str]) -> HSTRING {
    unsafe {
        let mut c = None;
        if dw.GetSystemFontCollection(&mut c, false).is_ok() {
            if let Some(c) = c {
                for n in names {
                    let (mut i, mut found) = (0, BOOL(0));
                    if c.FindFamilyName(&HSTRING::from(*n), &mut i, &mut found).is_ok() && found.as_bool() {
                        return HSTRING::from(*n);
                    }
                }
            }
        }
        HSTRING::from(names[names.len() - 1])
    }
}

fn setting(what: SYSTEM_PARAMETERS_INFO_ACTION) -> u32 {
    let mut v = 0u32;
    unsafe {
        let _ =
            SystemParametersInfoW(what, 0, Some((&mut v as *mut u32).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    v
}

impl Gfx {
    pub fn new(scale: f32, t: Theme) -> Result<Gfx> {
        unsafe {
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let ui = family(&dw, &["Segoe UI Variable Text", "Segoe UI"]);
            let head = family(&dw, &["Segoe UI Variable Display", "Segoe UI"]);
            let mono = family(&dw, &["Cascadia Mono", "Consolas"]);
            let icon = family(&dw, &["Segoe Fluent Icons", "Segoe MDL2 Assets"]);
            let make =
                |name: &HSTRING, size: f32, weight: DWRITE_FONT_WEIGHT, wrap: bool| -> Result<IDWriteTextFormat> {
                    let f = dw.CreateTextFormat(
                        name,
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("en-us"),
                    )?;
                    if wrap {
                        f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                    } else {
                        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    }
                    Ok(f)
                };
            let (reg, semi) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            let fonts = vec![
                make(&ui, 13.0, reg, false)?,
                make(&ui, 13.0, semi, false)?,
                make(&ui, 11.5, reg, false)?,
                make(&head, 19.0, semi, false)?,
                make(&mono, MONO_SIZE, reg, false)?,
                make(&icon, 14.0, reg, false)?,
                make(&icon, 10.0, reg, false)?,
                make(&ui, 13.0, reg, true)?,
            ];
            for f in [&fonts[0], &fonts[1], &fonts[2], &fonts[3], &fonts[7]] {
                let sign = dw.CreateEllipsisTrimmingSign(f)?;
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                f.SetTrimming(&trim, &sign)?;
            }
            let mut g = Gfx {
                dw,
                fonts,
                advance: 7.0,
                dc: CreateCompatibleDC(None),
                bmp: HBITMAP::default(),
                bits: std::ptr::null_mut(),
                size: (0, 0),
                clips: Vec::new(),
                scale,
                t,
                cache: HashMap::new(),
                cached: 0,
                now: 0,
                subpixel: setting(SPI_GETFONTSMOOTHINGTYPE) == FE_FONTSMOOTHINGCLEARTYPE,
                bgr: setting(SPI_GETFONTSMOOTHINGORIENTATION) == FE_FONTSMOOTHINGORIENTATIONBGR,
                logos: Vec::new(),
            };
            g.advance = g.measure("0000000000", Font::Mono) / 10.0;
            g.fonts[Font::Mono as usize].SetIncrementalTabStop(g.advance * 4.0)?;
            Ok(g)
        }
    }

    pub fn set_theme(&mut self, t: Theme) {
        self.t = t;
        self.logos.clear();
    }

    pub fn set_scale(&mut self, s: f32) {
        self.scale = s;
        self.cache.clear();
        self.cached = 0;
        self.logos.clear();
    }

    /// Draws one frame of `w` x `h` pixels into the back buffer.
    pub fn frame(&mut self, w: i32, h: i32, draw: impl FnOnce(&mut Gfx)) -> Result<()> {
        if self.size != (w, h) {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top row first
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            unsafe {
                let mut bits = std::ptr::null_mut();
                let bmp = CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
                SelectObject(self.dc, bmp.into());
                if !self.bmp.is_invalid() {
                    let _ = DeleteObject(self.bmp.into());
                }
                self.bmp = bmp;
                self.bits = bits.cast();
            }
            self.size = (w, h);
        }
        self.now = self.now.wrapping_add(1);
        self.clips.clear();
        self.clips.push(Px { l: 0, t: 0, r: w, b: h });
        draw(self);
        if self.cached > CACHE_BYTES {
            let now = self.now;
            self.cache.retain(|_, (used, _)| *used == now);
            self.cached = self.cache.values().map(|(_, s)| s.bytes).sum();
        }
        Ok(())
    }

    pub fn present(&self, to: HDC) {
        unsafe {
            let _ = BitBlt(to, 0, 0, self.size.0, self.size.1, Some(self.dc), 0, 0, SRCCOPY);
        }
    }

    // ------------------------------------------------------------ pixels

    /// The pixels of row `y` from `l` to `r`, which must already be clipped to the bitmap.
    fn row(&mut self, y: i32, l: i32, r: i32) -> &mut [u32] {
        let (w, h) = self.size;
        debug_assert!(y >= 0 && y < h && l >= 0 && l <= r && r <= w);
        // SAFETY: the bitmap holds w * h pixels, every caller clips first, and &mut self makes
        // this the only reference. GDI is done with the bitmap between frames.
        unsafe { std::slice::from_raw_parts_mut(self.bits.add((y * w + l) as usize), (r - l) as usize) }
    }

    fn clipped(&self, p: Px) -> Px {
        let c = self.clips[self.clips.len() - 1];
        let (l, t) = (p.l.max(c.l), p.t.max(c.t));
        Px { l, t, r: p.r.min(c.r).max(l), b: p.b.min(c.b).max(t) }
    }

    fn px(&self, a: R) -> Px {
        let f = |v: f32| (v * self.scale).round() as i32;
        Px { l: f(a.x), t: f(a.y), r: f(a.right()), b: f(a.bottom()) }
    }

    /// Rounds to a device pixel so rows of a list meet exactly.
    pub fn snap(&self, v: f32) -> f32 {
        (v * self.scale).round() / self.scale
    }

    pub fn fill(&mut self, a: R, c: Color) {
        let p = self.clipped(self.px(a));
        for y in p.t..p.b {
            span(self.row(y, p.l, p.r), c);
        }
    }

    pub fn round(&mut self, a: R, rad: f32, c: Color) {
        self.rounded(a, rad, c, None)
    }

    pub fn outline(&mut self, a: R, rad: f32, c: Color) {
        self.rounded(a, rad, c, Some(self.scale.round().max(1.0)))
    }

    /// Fills a rounded box, or strokes its inside edge. Edge pixels are weighted by their
    /// distance to the true outline.
    fn rounded(&mut self, a: R, rad: f32, c: Color, stroke: Option<f32>) {
        let p = self.px(a);
        let (hw, hh) = ((p.r - p.l) as f32 / 2.0, (p.b - p.t) as f32 / 2.0);
        let rad = (rad * self.scale).min(hw).min(hh).max(0.0);
        let (cx, cy) = (p.l as f32 + hw, p.t as f32 + hh);
        let q = self.clipped(p);
        let edge = rad.ceil().max(stroke.unwrap_or(0.0)) as i32 + 1;
        for y in q.t..q.b {
            let near_end = y < p.t + edge || y >= p.b - edge;
            let qy = ((y as f32 + 0.5 - cy).abs() - (hh - rad)).max(-rad);
            let row = self.row(y, q.l, q.r);
            let mut x = q.l;
            while x < q.r {
                // Between the corners every pixel is the same: all in, or all inside the stroke.
                let (from, to) = (p.l + edge, p.r - edge);
                if !near_end && x == from.max(q.l) && to > x {
                    let to = to.min(q.r);
                    if stroke.is_none() {
                        span(&mut row[(x - q.l) as usize..(to - q.l) as usize], c);
                    }
                    x = to;
                    continue;
                }
                let qx = (x as f32 + 0.5 - cx).abs() - (hw - rad);
                let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;
                let mut k = (0.5 - d).clamp(0.0, 1.0);
                if let Some(s) = stroke {
                    k -= (0.5 - d - s).clamp(0.0, 1.0);
                }
                if k > 0.0 {
                    let o = &mut row[(x - q.l) as usize];
                    *o = mix(*o, c, [k * c.a; 3]);
                }
                x += 1;
            }
        }
    }

    pub fn hline(&mut self, x: f32, y: f32, w: f32) {
        self.fill(r(x, self.snap(y), w, 1.0 / self.scale), self.t.line);
    }

    pub fn vline(&mut self, x: f32, y: f32, h: f32) {
        self.fill(r(self.snap(x), y, 1.0 / self.scale, h), self.t.line);
    }

    pub fn clip(&mut self, a: R) {
        let p = self.clipped(self.px(a));
        self.clips.push(p);
    }

    pub fn unclip(&mut self) {
        self.clips.pop();
    }

    // ------------------------------------------------------------ text

    fn shape(&mut self, key: Key) -> Rc<Shaped> {
        let now = self.now;
        if let Some((used, s)) = self.cache.get_mut(&key) {
            *used = now;
            return s.clone();
        }
        let s = Rc::new(self.shape_new(&key).unwrap_or(Shaped {
            w: 0.0,
            h: 0.0,
            masks: Vec::new(),
            spans: Vec::new(),
            mark: None,
            bytes: 0,
        }));
        self.cached += s.bytes;
        self.cache.insert(key, (now, s.clone()));
        s
    }

    fn shape_new(&self, key: &Key) -> Result<Shaped> {
        let text: Vec<u16> = key.text.encode_utf16().collect();
        let width = if key.width == 0 { 1.0e5 } else { key.width as f32 / self.scale };
        let masks = Rc::new(RefCell::new(Vec::new()));
        let mut m = DWRITE_TEXT_METRICS::default();
        let ascii = key.text.is_ascii();
        let pos = |b: usize| if ascii { b as u32 } else { key.text[..b].encode_utf16().count() as u32 };
        unsafe {
            let l = self.dw.CreateTextLayout(&text, &self.fonts[key.font as usize], width, 1.0e5)?;
            l.SetTextAlignment(match key.align {
                1 => DWRITE_TEXT_ALIGNMENT_CENTER,
                2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            })?;
            l.GetMetrics(&mut m)?;
            let sink: IDWriteTextRenderer =
                Collector { dw: self.dw.clone(), scale: self.scale, masks: masks.clone() }.into();
            l.Draw(None, &sink, 0.0, 0.0)?;
            let at = |b: usize| {
                let (mut x, mut y, mut t) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
                let _ = l.HitTestTextPosition(pos(b), false, &mut x, &mut y, &mut t);
                x
            };
            let col = |b: usize| (at(b) * self.scale).round() as i32;
            let spans = key.spans.iter().map(|&(a, b, t)| (col(a), col(b), t)).collect();
            let mark = key.mark.map(|(a, b)| (at(a), at(b)));
            drop(sink);
            let masks = masks.take();
            let bytes = key.text.len() + 200 + masks.iter().map(|m| m.data.len()).sum::<usize>();
            Ok(Shaped { w: m.widthIncludingTrailingWhitespace, h: m.height, masks, spans, mark, bytes })
        }
    }

    fn plain(s: &str, f: Font, align: u8, width: u32) -> Key {
        let mut n = s.len().min(8000);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        Key { font: f as u8, align, width, spans: Vec::new(), mark: None, text: s[..n].into() }
    }

    /// Blends glyphs with their origin at a whole pixel, so equal text always looks equal.
    fn glyphs(&mut self, s: &Shaped, x: f32, y: f32, base: Color) {
        let (ox, oy) = ((x * self.scale).round() as i32, (y * self.scale).round() as i32);
        let (subpixel, bgr, tokens) = (self.subpixel, self.bgr, self.t.tokens);
        for m in &s.masks {
            let q = self.clipped(Px { l: ox + m.x, t: oy + m.y, r: ox + m.x + m.w, b: oy + m.y + m.h });
            for y in q.t..q.b {
                let line = ((y - oy - m.y) * m.w) as usize * 3;
                let skip = (q.l - ox - m.x) as usize * 3;
                let cover = &m.data[line + skip..];
                for (i, (o, k)) in self.row(y, q.l, q.r).iter_mut().zip(cover.chunks_exact(3)).enumerate() {
                    if k[0] | k[1] | k[2] == 0 {
                        continue;
                    }
                    let mut c = base;
                    if !s.spans.is_empty() {
                        let x = q.l + i as i32 - ox;
                        if let Some(t) = s.spans.iter().find(|t| x >= t.0 && x < t.1) {
                            c = tokens[t.2];
                        }
                    }
                    let k = match (subpixel, bgr) {
                        (false, _) => [(k[0] as f32 + k[1] as f32 + k[2] as f32) / 3.0; 3],
                        (_, true) => [k[2] as f32, k[1] as f32, k[0] as f32],
                        _ => [k[0] as f32, k[1] as f32, k[2] as f32],
                    };
                    // Blending in sRGB thins light text on dark, so lift the middle of the curve there.
                    let lift = if c.r + c.g + c.b > 384.0 { 0.3 } else { 0.12 };
                    let k = k.map(|k| {
                        let k = k / 255.0;
                        (k + lift * k * (1.0 - k)) * c.a
                    });
                    *o = mix(*o, c, k);
                }
            }
        }
    }

    pub fn text(&mut self, a: R, s: &str, f: Font, c: Color, align: Align) {
        if a.w <= 0.0 || s.is_empty() {
            return;
        }
        let room = (a.w * self.scale) as u32;
        if f == Font::Body {
            let s = self.shape(Self::plain(s, f, align as u8, room.max(1)));
            self.clip(a);
            self.glyphs(&s, a.x, a.y, c);
            return self.unclip();
        }
        let mut t = self.shape(Self::plain(s, f, 0, 0));
        if t.w > a.w + 0.5 {
            t = self.shape(Self::plain(s, f, 0, room.max(1)));
        }
        let x = match align {
            Align::Left => a.x,
            Align::Center => a.x + (a.w - t.w) / 2.0,
            Align::Right => a.right() - t.w,
        };
        self.clip(a);
        self.glyphs(&t, x, a.y + (a.h - t.h) / 2.0, c);
        self.unclip();
    }

    pub fn icon(&mut self, a: R, glyph: char, c: Color) {
        self.text(a, glyph.encode_utf8(&mut [0; 4]), Font::Icon, c, Align::Center);
    }

    pub fn measure(&mut self, s: &str, f: Font) -> f32 {
        self.shape(Self::plain(s, f, 0, 0)).w
    }

    pub fn size_of(&mut self, s: &str, f: Font, w: f32) -> (f32, f32) {
        let t = self.shape(Self::plain(s, f, 0, ((w * self.scale) as u32).max(1)));
        (t.w, t.h)
    }

    /// Draws a line of code. `spans` are (start, end, token index) in bytes; `mark` is a byte
    /// range to emphasise with a background.
    #[allow(clippy::too_many_arguments)]
    pub fn code(
        &mut self,
        x: f32,
        y: f32,
        h: f32,
        s: &str,
        base: Color,
        spans: Vec<(usize, usize, usize)>,
        mark: Option<(usize, usize, Color)>,
    ) {
        if s.is_empty() {
            return;
        }
        let mark = mark.filter(|m| m.0 < m.1);
        let t = self.shape(Key {
            font: Font::Mono as u8,
            align: 0,
            width: 0,
            spans,
            mark: mark.map(|m| (m.0, m.1)),
            text: s.into(),
        });
        if let (Some((x0, x1)), Some((_, _, c))) = (t.mark, mark) {
            self.round(r(x + x0, y + 1.0, x1 - x0, h - 2.0), 3.0, c);
        }
        self.glyphs(&t, x, y + (h - t.h) / 2.0, base);
    }

    /// The BloodGit mark: a drop carrying a branch. Drawn once per size, then copied.
    pub fn logo(&mut self, x: f32, y: f32, s: f32) {
        let n = (s * self.scale).round() as i32;
        let (ox, oy) = ((x * self.scale).round() as i32, (y * self.scale).round() as i32);
        let accent = self.t.accent;
        let i = self.logos.iter().position(|l| l.0 == n).unwrap_or_else(|| {
            self.logos.push((n, logo_mask(n)));
            self.logos.len() - 1
        });
        let art = std::mem::take(&mut self.logos[i].1);
        let q = self.clipped(Px { l: ox, t: oy, r: ox + n, b: oy + n });
        for y in q.t..q.b {
            let from = ((y - oy) * n + q.l - ox) as usize;
            for (o, a) in self.row(y, q.l, q.r).iter_mut().zip(&art[from..]) {
                // Low half: how much of the pixel is drop; high half: how much is branch.
                let (drop, branch) = ((a & 0xFFFF) as f32 / 256.0, (a >> 16) as f32 / 256.0);
                *o = mix(*o, accent, [drop; 3]);
                *o = mix(*o, rgb(0xFFFFFF), [branch; 3]);
            }
        }
        self.logos[i].1 = art;
    }
}

fn mix(dst: u32, c: Color, k: [f32; 3]) -> u32 {
    let ch = |shift: u32, s: f32, k: f32| {
        let d = ((dst >> shift) & 255) as f32;
        ((d + (s - d) * k + 0.5) as u32) << shift
    };
    ch(16, c.r, k[0]) | ch(8, c.g, k[1]) | ch(0, c.b, k[2])
}

fn span(row: &mut [u32], c: Color) {
    if c.a >= 1.0 {
        row.fill(mix(0, c, [1.0; 3]));
    } else if c.a > 0.0 {
        // Neighbouring pixels are nearly always equal, so remember the last answer.
        let mut last = (0, mix(0, c, [c.a; 3]));
        for p in row {
            if *p != last.0 {
                last = (*p, mix(*p, c, [c.a; 3]));
            }
            *p = last.1;
        }
    }
}

/// Coverage of the drop (low 16 bits) and the branch on it (high 16 bits), 0..=256 per pixel.
/// `tools/make_icon.py` draws the application icon from the same shape.
fn logo_mask(n: i32) -> Vec<u32> {
    let curves = [
        [(0.5, 0.0), (0.62, 0.2), (0.9, 0.42), (0.9, 0.62)],
        [(0.9, 0.62), (0.9, 0.84), (0.72, 1.0), (0.5, 1.0)],
        [(0.5, 1.0), (0.28, 1.0), (0.1, 0.84), (0.1, 0.62)],
        [(0.1, 0.62), (0.1, 0.42), (0.38, 0.2), (0.5, 0.0f32)],
    ];
    let mut poly = Vec::new();
    for c in curves {
        for i in 0..16 {
            let t = i as f32 / 16.0;
            let u = 1.0 - t;
            let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            poly.push(c.iter().zip(k).fold((0.0, 0.0), |a, (p, k)| (a.0 + p.0 * k, a.1 + p.1 * k)));
        }
    }
    let inside = |x: f32, y: f32| {
        let mut c = false;
        for i in 0..poly.len() {
            let ((x1, y1), (x2, y2)) = (poly[i], poly[(i + 1) % poly.len()]);
            if (y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1 {
                c = !c;
            }
        }
        c
    };
    let near = |x: f32, y: f32, a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (x - a.0 - t * dx).hypot(y - a.1 - t * dy) < 0.038
    };
    let branch = |x: f32, y: f32| {
        near(x, y, (0.39, 0.46), (0.39, 0.8))
            || near(x, y, (0.39, 0.7), (0.63, 0.54))
            || [(0.39, 0.44), (0.39, 0.8), (0.64, 0.53)].iter().any(|c| (x - c.0).hypot(y - c.1) < 0.085)
    };
    let mut out = Vec::with_capacity((n * n) as usize);
    for py in 0..n {
        for px in 0..n {
            let (mut a, mut b) = (0, 0);
            for s in 0..16 {
                let x = (px as f32 + (s % 4) as f32 / 4.0 + 0.125) / n as f32;
                let y = (py as f32 + (s / 4) as f32 / 4.0 + 0.125) / n as f32;
                if inside(x, y) {
                    a += 16;
                    b += if branch(x, y) { 16 } else { 0 };
                }
            }
            out.push(a | b << 16);
        }
    }
    out
}

impl Drop for Gfx {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp.into());
            }
        }
    }
}
