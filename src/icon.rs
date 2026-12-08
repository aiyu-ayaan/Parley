//! App icons drawn with cairo (already pulled in by GTK): the logo, and the logo with
//! an account badge so every account window gets its own dock/taskbar icon.
use cairo::{Context, Format, ImageSurface};
use std::{
    f64::consts::{PI, TAU},
    path::Path,
};

const GREEN: (f64, f64, f64) = (0.145, 0.827, 0.400); // #25D366
const DARK: (f64, f64, f64) = (0.043, 0.078, 0.102); // #0B141A

pub struct Badge {
    pub color: (f64, f64, f64),
    pub letter: char,
}

fn draw_logo(cr: &Context, s: f64) {
    // Same geometry as assets/parley.svg (256 grid): the P's bowl is a speech bubble,
    // its stem the bubble's tail.
    let u = s / 256.0;
    cr.set_source_rgb(GREEN.0, GREEN.1, GREEN.2);
    cr.arc(129.0 * u, 106.0 * u, 82.0 * u, PI, PI + 300f64.to_radians());
    cr.line_to(47.0 * u, 228.0 * u);
    cr.close_path();
    cr.fill().ok();
    // Counter painted white, so the bubble reads on dark docks and trays too.
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.arc(137.0 * u, 106.0 * u, 34.0 * u, 0.0, TAU);
    cr.fill().ok();
}

fn draw_badge(cr: &Context, s: f64, badge: &Badge) {
    let (bx, by, br) = (0.75 * s, 0.75 * s, 0.24 * s);
    cr.set_source_rgb(DARK.0, DARK.1, DARK.2);
    cr.arc(bx, by, br + 0.04 * s, 0.0, TAU);
    cr.fill().ok();
    let (r, g, b) = badge.color;
    cr.set_source_rgb(r, g, b);
    cr.arc(bx, by, br, 0.0, TAU);
    cr.fill().ok();

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(0.30 * s);
    let text = badge.letter.to_string();
    if let Ok(ext) = cr.text_extents(&text) {
        cr.move_to(
            bx - ext.width() / 2.0 - ext.x_bearing(),
            by - ext.height() / 2.0 - ext.y_bearing(),
        );
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.show_text(&text).ok();
    }
}

/// Small red dot, top right: unread messages (tray icon).
fn draw_unread_dot(cr: &Context, s: f64) {
    cr.set_source_rgb(DARK.0, DARK.1, DARK.2);
    cr.arc(0.80 * s, 0.20 * s, 0.19 * s, 0.0, TAU);
    cr.fill().ok();
    cr.set_source_rgb(0.937, 0.267, 0.267);
    cr.arc(0.80 * s, 0.20 * s, 0.15 * s, 0.0, TAU);
    cr.fill().ok();
}

pub fn render(size: i32, badge: Option<&Badge>, unread: bool) -> ImageSurface {
    let surface = ImageSurface::create(Format::ARgb32, size, size).expect("cairo surface");
    {
        let cr = Context::new(&surface).expect("cairo context");
        let s = size as f64;
        draw_logo(&cr, s);
        if let Some(b) = badge {
            draw_badge(&cr, s, b);
        }
        if unread {
            draw_unread_dot(&cr, s);
        }
    }
    surface
}

/// Straight RGBA bytes, as tao and tray-icon want them.
pub fn rgba(size: i32, badge: Option<&Badge>, unread: bool) -> Vec<u8> {
    let mut surface = render(size, badge, unread);
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().expect("surface data");
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size as usize {
        for px in data[y * stride..y * stride + size as usize * 4].chunks_exact(4) {
            // cairo ARGB32 is native-endian u32 with premultiplied alpha.
            let v = u32::from_ne_bytes([px[0], px[1], px[2], px[3]]);
            let a = (v >> 24) & 0xff;
            let un = |c: u32| {
                if a == 0 {
                    0
                } else {
                    ((c * 255 + a / 2) / a).min(255) as u8
                }
            };
            out.extend_from_slice(&[
                un((v >> 16) & 0xff),
                un((v >> 8) & 0xff),
                un(v & 0xff),
                a as u8,
            ]);
        }
    }
    out
}

pub fn write_png(path: &Path, size: i32, badge: Option<&Badge>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::File::create(path)?;
    render(size, badge, false)
        .write_to_png(&mut f)
        .map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_is_unpremultiplied_and_sized() {
        let px = rgba(
            64,
            Some(&Badge {
                color: (1.0, 0.0, 0.0),
                letter: 'T',
            }),
            false,
        );
        assert_eq!(px.len(), 64 * 64 * 4);
        // Top of the bowl, above the counter: solid green.
        let i = (8 * 64 + 32) * 4;
        assert_eq!(px[i + 3], 255);
        assert!(px[i + 1] > 200 && px[i] < 60);
        // Corner is transparent.
        assert_eq!(px[3], 0);
    }
}
