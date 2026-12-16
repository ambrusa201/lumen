//! Clean dark and light color palettes inspired by modern desktop browsers.
//! Every color uses `rgb(r, g, b)` to guarantee Win32 BGR COLORREF byte order.

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Win32 COLORREF (0x00BBGGRR) -> GDI+ ARGB (0xFFRRGGBB).
pub const fn to_argb(clr: u32) -> u32 {
    let r = clr & 0xFF;
    let g = (clr >> 8) & 0xFF;
    let b = (clr >> 16) & 0xFF;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

/// Linearly blends two COLORREF (BGR) values: `t=0` -> `a`, `t=1` -> `b`.
pub fn blend(a: u32, b: u32, t: f32) -> u32 {
    let ch = |v: u32| (v & 0xff) as f32;
    let mix = |shift: u32| {
        let v = (ch(a >> shift) * (1.0 - t) + ch(b >> shift) * t).round() as u32;
        (v.min(255) & 0xff) << shift
    };
    mix(0) | mix(8) | mix(16)
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub main_bg: u32,
    pub surface: u32,
    pub code_bg: u32,
    pub tabs_bg: u32,
    pub tab_active: u32,
    pub tab_inactive: u32,
    pub tab_hover: u32,
    pub bar_bg: u32,
    pub field_bg: u32,
    pub field_focus: u32,
    pub border: u32,
    pub border_focus: u32,
    pub book_bg: u32,
    pub hover_bg: u32,
    pub text: u32,
    pub dim: u32,
    pub accent: u32,
    pub heading: u32,
    pub icon: u32,
    pub icon_dim: u32,
    pub green: u32,
    pub gold: u32,
    pub find_bg: u32,
    pub select_bg: u32,
    pub danger: u32,
    pub scroll_track: u32,
    pub scroll_thumb: u32,
    pub popup_bg: u32,
}

impl Theme {
    pub const fn dark() -> Self {
        Self {
            dark: true,
            main_bg: rgb(22, 24, 29),
            surface: rgb(32, 35, 43),
            code_bg: rgb(17, 19, 24),
            tabs_bg: rgb(17, 19, 23),
            tab_active: rgb(32, 35, 42),
            tab_inactive: rgb(23, 25, 31),
            tab_hover: rgb(29, 32, 39),
            bar_bg: rgb(32, 35, 42),
            field_bg: rgb(21, 23, 28),
            field_focus: rgb(16, 18, 22),
            border: rgb(52, 56, 66),
            border_focus: rgb(122, 174, 255),
            book_bg: rgb(28, 31, 37),
            hover_bg: rgb(48, 52, 62),
            text: rgb(235, 237, 242),
            dim: rgb(152, 158, 170),
            accent: rgb(122, 174, 255),
            heading: rgb(246, 202, 110),
            icon: rgb(206, 210, 218),
            icon_dim: rgb(90, 95, 105),
            green: rgb(118, 210, 146),
            gold: rgb(246, 194, 107),
            find_bg: rgb(78, 64, 24),
            select_bg: rgb(44, 84, 144),
            danger: rgb(242, 139, 130),
            scroll_track: rgb(24, 26, 31),
            scroll_thumb: rgb(82, 88, 98),
            popup_bg: rgb(36, 39, 48),
        }
    }

    pub const fn light() -> Self {
        Self {
            dark: false,
            main_bg: rgb(250, 251, 254),
            surface: rgb(240, 244, 250),
            code_bg: rgb(235, 239, 246),
            tabs_bg: rgb(222, 229, 240),
            tab_active: rgb(255, 255, 255),
            tab_inactive: rgb(232, 238, 247),
            tab_hover: rgb(243, 246, 252),
            bar_bg: rgb(255, 255, 255),
            field_bg: rgb(238, 242, 249),
            field_focus: rgb(255, 255, 255),
            border: rgb(212, 219, 230),
            border_focus: rgb(26, 115, 232),
            book_bg: rgb(247, 249, 253),
            hover_bg: rgb(228, 235, 246),
            text: rgb(28, 30, 35),
            dim: rgb(95, 100, 108),
            accent: rgb(26, 115, 232),
            heading: rgb(24, 52, 92),
            icon: rgb(66, 70, 76),
            icon_dim: rgb(175, 180, 188),
            green: rgb(24, 128, 56),
            gold: rgb(217, 144, 14),
            find_bg: rgb(255, 238, 153),
            select_bg: rgb(186, 214, 252),
            danger: rgb(217, 48, 37),
            scroll_track: rgb(242, 244, 248),
            scroll_thumb: rgb(180, 186, 196),
            popup_bg: rgb(255, 255, 255),
        }
    }

    pub const fn for_mode(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }
}
