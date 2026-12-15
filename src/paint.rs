//! Small retained GDI back buffer. Geometry is expressed in 96-dpi logical pixels.
use crate::{config::Config, native};
use windows_sys::{
    Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*},
    core::w,
};
use yuoclip::media::Frame;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect(pub i32, pub i32, pub i32, pub i32);
impl Rect {
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.0 && y >= self.1 && x < self.2 && y < self.3
    }
    pub fn pad(self, x: i32, y: i32) -> Self {
        Self(self.0 + x, self.1 + y, self.2 - x, self.3 - y)
    }
    pub fn width(self) -> i32 {
        self.2 - self.0
    }
    pub fn height(self) -> i32 {
        self.3 - self.1
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scale(pub i32);
impl Scale {
    pub fn px(self, dip: i32) -> i32 {
        ((dip as f64 * self.0 as f64) / 96.).round() as i32
    }
    pub fn dip(self, px: i32) -> i32 {
        ((px as f64 * 96.) / self.0 as f64).round() as i32
    }
    pub fn rect(self, r: Rect) -> RECT {
        RECT {
            left: self.px(r.0),
            top: self.px(r.1),
            right: self.px(r.2),
            bottom: self.px(r.3),
        }
    }
}
// Colors are written as RGB here, converted at the GDI boundary only.
pub fn win(c: u32) -> u32 {
    c.swap_bytes() >> 8
}
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let f = |bit: u32| {
        let ca = ((a >> bit) & 255) as f32;
        let cb = ((b >> bit) & 255) as f32;
        (ca + (cb - ca) * t.clamp(0., 1.)).round() as u32
    };
    (f(16) << 16) | (f(8) << 8) | f(0)
}
#[derive(Copy, Clone)]
pub struct Colors {
    pub dark: bool,
    pub bg: u32,
    pub panel: u32,
    pub fg: u32,
    pub muted: u32,
    pub dim: u32,
    pub line: u32,
    pub hover: u32,
    pub selected: u32,
    pub nav: u32,
    pub accent: u32,
    pub edit: u32,
    pub green: u32,
}
impl Colors {
    pub fn new(c: &Config) -> Self {
        let dark = c.theme == 2 || (c.theme == 0 && native::dark_system());
        let accent = if dark {
            [0x64c4ff, 0xb69bff, 0x53dbbf, 0xff9bba, 0xfdb76f]
        } else {
            [0x005fb8, 0x7247bf, 0x007868, 0xab1651, 0xb44703]
        }[c.accent];
        if dark {
            Self {
                dark,
                bg: 0x202020,
                panel: 0x272727,
                fg: 0xf7f7f7,
                muted: 0xc9c9c9,
                dim: 0x898989,
                line: 0x3e3e3e,
                hover: 0x333333,
                selected: 0x3d3d3d,
                nav: 0x313131,
                accent,
                edit: 0x2f2f2f,
                green: 0x72c870,
            }
        } else {
            Self {
                dark,
                bg: 0xf3f3f3,
                panel: 0xffffff,
                fg: 0x1b1b1b,
                muted: 0x575757,
                dim: 0x999999,
                line: 0xe7e7e7,
                hover: 0xf5f5f5,
                selected: 0xe6f0f9,
                nav: 0xe8e8e8,
                accent,
                edit: 0xfafafa,
                green: 0x107e2f,
            }
        }
    }
    pub fn on_accent(self) -> u32 {
        if self.dark { 0x141414 } else { 0xffffff }
    }
}
#[derive(Clone, Copy)]
pub enum Face {
    Regular,
    Small,
    Bold,
    Heading,
    Icon,
    Tiny,
    Hero,
}
pub struct Fonts([HFONT; 7]);
impl Fonts {
    pub fn new(s: Scale) -> Self {
        Self(
            [
                (14, 400, false),
                (12, 400, false),
                (14, 600, false),
                (17, 600, false),
                (16, 400, true),
                (11, 400, true),
                (32, 400, true),
            ]
            .map(|(n, b, i)| unsafe {
                CreateFontW(
                    -s.px(n),
                    0,
                    0,
                    0,
                    b,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    CLEARTYPE_QUALITY as u32,
                    0,
                    if i {
                        w!("Segoe Fluent Icons")
                    } else {
                        w!("Microsoft YaHei UI")
                    },
                )
            }),
        )
    }
    pub fn regular(&self) -> HFONT {
        self.0[0]
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for f in self.0 {
                DeleteObject(f);
            }
        }
    }
}

#[derive(Default)]
pub struct Buffer {
    pub(crate) image: HBITMAP,
    size: (i32, i32),
}
impl Drop for Buffer {
    fn drop(&mut self) {
        if !self.image.is_null() {
            unsafe {
                DeleteObject(self.image);
            }
        }
    }
}
impl Buffer {
    pub fn begin(
        &mut self,
        target: HDC,
        width: i32,
        height: i32,
        s: Scale,
        fonts: &Fonts,
    ) -> Option<Canvas> {
        unsafe {
            if width <= 0 || height <= 0 {
                return None;
            }
            if self.size != (width, height) {
                let image = CreateCompatibleBitmap(target, width, height);
                if image.is_null() {
                    return None;
                }
                *self = Self {
                    image,
                    size: (width, height),
                };
            }
            let dc = CreateCompatibleDC(target);
            if dc.is_null() {
                return None;
            }
            let old = SelectObject(dc, self.image);
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(NULL_PEN));
            SetBkMode(dc, TRANSPARENT as _);
            Some(Canvas {
                dc,
                old,
                target,
                width,
                height,
                s,
                fonts: fonts.0,
            })
        }
    }
}
pub struct Canvas {
    dc: HDC,
    old: HGDIOBJ,
    target: HDC,
    width: i32,
    height: i32,
    s: Scale,
    fonts: [HFONT; 7],
}
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            BitBlt(
                self.target,
                0,
                0,
                self.width,
                self.height,
                self.dc,
                0,
                0,
                SRCCOPY,
            );
            SelectObject(self.dc, self.old);
            DeleteDC(self.dc);
        }
    }
}
impl Canvas {
    pub fn clip(&self, area: Rect) {
        unsafe {
            let r = self.s.rect(area);
            SaveDC(self.dc);
            IntersectClipRect(self.dc, r.left, r.top, r.right, r.bottom);
        }
    }
    pub fn restore(&self) {
        unsafe {
            RestoreDC(self.dc, -1);
        }
    }
    pub fn fill(&self, area: Rect, color: u32, radius: i32) {
        unsafe {
            if area.width() <= 0 || area.height() <= 0 {
                return;
            }
            let r = self.s.rect(area);
            SetDCBrushColor(self.dc, win(color));
            if radius <= 0 {
                FillRect(self.dc, &r, GetStockObject(DC_BRUSH));
            } else {
                let d = self.s.px(radius * 2);
                RoundRect(self.dc, r.left, r.top, r.right + 1, r.bottom + 1, d, d);
            }
        }
    }
    pub fn line(&self, area: Rect, color: u32) {
        unsafe {
            let mut r = self.s.rect(area);
            if area.width() == 1 {
                r.right = r.left + 1;
            }
            if area.height() == 1 {
                r.bottom = r.top + 1;
            }
            SetDCBrushColor(self.dc, win(color));
            FillRect(self.dc, &r, GetStockObject(DC_BRUSH));
        }
    }
    pub fn text(&self, r: Rect, s: &str, face: Face, color: u32, align: u32) {
        self.draw_text(r, s, face, color, DT_SINGLELINE | DT_VCENTER | align);
    }
    pub fn paragraph(&self, r: Rect, s: &str, face: Face, color: u32) {
        self.draw_text(r, s, face, color, DT_WORDBREAK | DT_EDITCONTROL);
    }
    fn draw_text(&self, r: Rect, s: &str, face: Face, color: u32, flags: u32) {
        unsafe {
            if r.width() < 2 || s.is_empty() {
                return;
            }
            let mut rect = self.s.rect(r);
            let string: Vec<_> = s.encode_utf16().take(1024).collect();
            SelectObject(self.dc, self.fonts[face as usize]);
            SetTextColor(self.dc, win(color));
            DrawTextW(
                self.dc,
                string.as_ptr(),
                string.len() as i32,
                &mut rect,
                DT_NOPREFIX | DT_END_ELLIPSIS | flags,
            );
        }
    }
    pub fn icon(&self, r: Rect, glyph: u16, color: u32) {
        self.symbol(r, glyph, color, Face::Icon);
    }
    pub fn symbol(&self, r: Rect, glyph: u16, color: u32, face: Face) {
        unsafe {
            let mut rect = self.s.rect(r);
            SelectObject(self.dc, self.fonts[face as usize]);
            SetTextColor(self.dc, win(color));
            DrawTextW(
                self.dc,
                &glyph,
                1,
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
            );
        }
    }
    pub fn logo(&self) {
        unsafe {
            let size = self.s.px(19);
            DrawIconEx(
                self.dc,
                self.s.px(15),
                self.s.px(14),
                native::icon(size),
                size,
                size,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
        }
    }
    pub fn picture(&self, r: Rect, frame: &Frame) {
        self.bitmap(r, frame, None);
    }
    pub fn thumbnail(&self, r: Rect, frame: &Frame, scaled: &mut Buffer) {
        unsafe {
            let a = self.s.rect(r);
            let corner = self.s.px(10);
            let region =
                CreateRoundRectRgn(a.left, a.top, a.right + 1, a.bottom + 1, corner, corner);
            SaveDC(self.dc);
            ExtSelectClipRgn(self.dc, region, RGN_AND);
            DeleteObject(region);
            self.bitmap(r, frame, Some(scaled));
            self.restore();
        }
    }
    fn bitmap(&self, r: Rect, frame: &Frame, scaled: Option<&mut Buffer>) {
        unsafe {
            let area = self.s.rect(r);
            let (w, h) = (frame.width as i32, frame.height as i32);
            if w <= 0 || h <= 0 || frame.bgra.len() < w as usize * h as usize * 4 {
                return;
            }
            // Scale lengths independently of scroll position. At 150% DPI the
            // difference between rounded endpoints otherwise changes every DIP.
            let (rw, rh) = (self.s.px(r.width()), self.s.px(r.height()));
            let fit = (rw as f32 / w as f32).min(rh as f32 / h as f32);
            let fit = if scaled.is_some() { fit } else { fit.min(1.0) };
            let (dw, dh) = (
                ((w as f32 * fit).round() as i32).max(1),
                ((h as f32 * fit).round() as i32).max(1),
            );
            let (x, y) = (area.left + (rw - dw) / 2, area.top + (rh - dh) / 2);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let draw = |dc, x, y| {
                SetStretchBltMode(dc, HALFTONE);
                SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut());
                StretchDIBits(
                    dc,
                    x,
                    y,
                    dw,
                    dh,
                    0,
                    0,
                    w,
                    h,
                    frame.bgra.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                ) > 0
            };
            // Reuse the filtered pixels while a picture remains on screen.
            if let Some(cache) = scaled {
                let dc = CreateCompatibleDC(self.dc);
                if !dc.is_null() {
                    let resize = cache.size != (dw, dh);
                    if resize {
                        *cache = Buffer {
                            image: CreateCompatibleBitmap(self.dc, dw, dh),
                            size: (dw, dh),
                        };
                    }
                    let old = SelectObject(dc, cache.image);
                    let ok = !old.is_null()
                        && (!resize || draw(dc, 0, 0))
                        && BitBlt(self.dc, x, y, dw, dh, dc, 0, 0, SRCCOPY) != 0;
                    SelectObject(dc, old);
                    DeleteDC(dc);
                    if ok {
                        return;
                    }
                    *cache = Buffer::default();
                }
            }
            draw(self.dc, x, y);
        }
    }
}
