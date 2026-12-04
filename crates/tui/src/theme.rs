//! Color themes and the dynamic accent taken from album art.

use ratatui::style::Color;
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub accent: Color,
    pub accent2: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub warn: Color,
    pub err: Color,
    pub sel_bg: Color,
    pub sel_bg_dim: Color,
    /// Text drawn on top of `accent` (buttons).
    pub on_accent: Color,
}

pub struct Theme {
    pub name: &'static str,
    pub pal: Palette,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb(r, g, b)
}

pub const THEMES: &[Theme] = &[
    Theme {
        name: "soloplay",
        pal: Palette {
            accent: rgb(180, 140, 255),
            accent2: rgb(120, 220, 200),
            text: rgb(225, 225, 240),
            dim: rgb(120, 120, 145),
            faint: rgb(70, 70, 90),
            warn: rgb(255, 190, 90),
            err: rgb(255, 110, 120),
            sel_bg: rgb(48, 40, 78),
            sel_bg_dim: rgb(34, 32, 48),
            on_accent: rgb(16, 14, 24),
        },
    },
    Theme {
        name: "catppuccin",
        pal: Palette {
            accent: rgb(203, 166, 247),
            accent2: rgb(148, 226, 213),
            text: rgb(205, 214, 244),
            dim: rgb(127, 132, 156),
            faint: rgb(69, 71, 90),
            warn: rgb(249, 226, 175),
            err: rgb(243, 139, 168),
            sel_bg: rgb(69, 71, 90),
            sel_bg_dim: rgb(49, 50, 68),
            on_accent: rgb(30, 30, 46),
        },
    },
    Theme {
        name: "dracula",
        pal: Palette {
            accent: rgb(255, 121, 198),
            accent2: rgb(139, 233, 253),
            text: rgb(248, 248, 242),
            dim: rgb(130, 140, 180),
            faint: rgb(68, 71, 90),
            warn: rgb(241, 250, 140),
            err: rgb(255, 85, 85),
            sel_bg: rgb(68, 71, 90),
            sel_bg_dim: rgb(48, 50, 64),
            on_accent: rgb(40, 42, 54),
        },
    },
    Theme {
        name: "gruvbox",
        pal: Palette {
            accent: rgb(250, 189, 47),
            accent2: rgb(142, 192, 124),
            text: rgb(235, 219, 178),
            dim: rgb(168, 153, 132),
            faint: rgb(80, 73, 69),
            warn: rgb(254, 128, 25),
            err: rgb(251, 73, 52),
            sel_bg: rgb(80, 73, 69),
            sel_bg_dim: rgb(60, 56, 54),
            on_accent: rgb(40, 40, 40),
        },
    },
    Theme {
        name: "nord",
        pal: Palette {
            accent: rgb(136, 192, 208),
            accent2: rgb(163, 190, 140),
            text: rgb(229, 233, 240),
            dim: rgb(129, 140, 160),
            faint: rgb(67, 76, 94),
            warn: rgb(235, 203, 139),
            err: rgb(191, 97, 106),
            sel_bg: rgb(67, 76, 94),
            sel_bg_dim: rgb(59, 66, 82),
            on_accent: rgb(46, 52, 64),
        },
    },
    Theme {
        name: "tokyo-night",
        pal: Palette {
            accent: rgb(122, 162, 247),
            accent2: rgb(158, 206, 106),
            text: rgb(192, 202, 245),
            dim: rgb(115, 122, 162),
            faint: rgb(59, 66, 97),
            warn: rgb(224, 175, 104),
            err: rgb(247, 118, 142),
            sel_bg: rgb(41, 46, 66),
            sel_bg_dim: rgb(30, 32, 48),
            on_accent: rgb(26, 27, 38),
        },
    },
];

thread_local! {
    static PAL: Cell<Palette> = const { Cell::new(THEMES[0].pal) };
}

/// The active palette (UI thread).
pub fn p() -> Palette {
    PAL.with(Cell::get)
}

pub fn set(pal: Palette) {
    PAL.with(|c| c.set(pal));
}

pub fn by_name(name: &str) -> usize {
    THEMES.iter().position(|t| t.name.eq_ignore_ascii_case(name)).unwrap_or(0)
}

// ------------------------------------------------------------ dynamic accent

/// Pick a vivid, readable accent from album art: the most common saturated
/// hue, then forced into a lightness range that reads well on dark terminals.
pub fn accent_from_image(img: &image::DynamicImage) -> Option<(Color, Color)> {
    let small = img.thumbnail(48, 48).to_rgb8();
    // 24 hue buckets, weighted by saturation * value.
    let mut buckets = [(0f32, 0f32, 0f32, 0f32); 24]; // weight, sum h, s, v
    for px in small.pixels() {
        let (h, s, v) = rgb_to_hsv(px[0], px[1], px[2]);
        if s < 0.25 || v < 0.2 {
            continue;
        }
        let w = s * v;
        let b = &mut buckets[((h / 15.0) as usize).min(23)];
        b.0 += w;
        b.1 += h * w;
        b.2 += s * w;
        b.3 += v * w;
    }
    let (i, best) = buckets.iter().enumerate().max_by(|a, b| a.1.0.total_cmp(&b.1.0))?;
    let total: f32 = buckets.iter().map(|b| b.0).sum();
    // Mostly gray art: keep the theme's accent.
    if best.0 < 6.0 || best.0 / total.max(1.0) < 0.08 {
        return None;
    }
    let _ = i;
    let h = best.1 / best.0;
    let s = (best.2 / best.0).clamp(0.45, 0.85);
    let accent = hsv_to_color(h, s, 0.95);
    let accent2 = hsv_to_color((h + 150.0) % 360.0, (s * 0.6).max(0.35), 0.85);
    Some((accent, accent2))
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn hsv_to_color(h: f32, s: f32, v: f32) -> Color {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color::Rgb(to(r), to(g), to(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_red_from_red_art_and_none_from_gray() {
        let red = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(64, 64, image::Rgb([200, 30, 40])));
        let (a, _) = accent_from_image(&red).unwrap();
        let Color::Rgb(r, g, b) = a else { panic!() };
        assert!(r > 200 && g < 120 && b < 120, "{a:?}");
        let gray = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(64, 64, image::Rgb([120, 120, 120])));
        assert!(accent_from_image(&gray).is_none());
    }
}
