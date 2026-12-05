//! Static layers rasterized once on the CPU (tiny-skia) and shown as images.
//!
//! gpui re-rasterizes vector paths every frame over their whole bounding box, which
//! made the floor grid and the ribbon strips cost most of each frame. These layers
//! only change with the window size (or the selected pack's color), so they are drawn
//! here once and cached as `RenderImage`s.

use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, Point, Rect,
    Shader, SpreadMode, Stroke, Transform,
};

pub const BG: (u8, u8, u8) = (0x12, 0x12, 0x16);

fn bg(alpha: f32) -> Color {
    Color::from_rgba8(BG.0, BG.1, BG.2, (alpha * 255.0).round() as u8)
}

fn white(alpha: f32) -> Color {
    Color::from_rgba(1.0, 1.0, 1.0, alpha).unwrap()
}

fn solid(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color);
    p.anti_alias = true;
    p
}

fn shader_paint(shader: Shader<'static>) -> Paint<'static> {
    Paint { shader, anti_alias: true, ..Paint::default() }
}

/// Convert a premultiplied tiny-skia pixmap into a gpui image (straight-alpha BGRA).
fn to_render_image(pixmap: Pixmap) -> Arc<RenderImage> {
    let (w, h) = (pixmap.width(), pixmap.height());
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for px in pixmap.pixels() {
        let c = px.demultiply();
        data.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
    }
    let buffer = RgbaImage::from_raw(w, h, data).expect("pixmap size");
    Arc::new(RenderImage::new(vec![Frame::new(buffer)]))
}

/// Dot matrix, perspective floor grid, wireframe voxels, light rays and the radial
/// vignette. `w`/`h` are logical pixels; drawn at `scale` device pixels per logical.
pub fn backdrop(w: f32, h: f32, scale: f32) -> Arc<RenderImage> {
    let (pw, ph) = (((w * scale).ceil() as u32).max(1), ((h * scale).ceil() as u32).max(1));
    let mut pm = Pixmap::new(pw, ph).expect("pixmap");
    let t = Transform::from_scale(scale, scale);
    pm.fill(bg(1.0));

    // Dot matrix: radial-gradient(#fff 1px, transparent 1px) on a 24px tile, 4% opacity.
    let dot = solid(white(0.04));
    let mut y = 11.0;
    while y < h {
        let mut x = 11.0;
        while x < w {
            pm.fill_rect(Rect::from_xywh(x, y, 2.0, 2.0).unwrap(), &dot, t, None);
            x += 24.0;
        }
        y += 24.0;
    }

    // Floor grid: 64px tiles on a plane 220% wide, perspective(260px) rotateX(74deg)
    // about its top-center, inside a band from y=295 that is 520px tall.
    let (band_top, band_h) = (295.0f32, 520.0f32);
    {
        let (persp, a) = (260.0f32, 74.0f32.to_radians());
        let (sn, cs) = (a.sin(), a.cos());
        let ox = w / 2.0;
        let project = |u: f32, y: f32| {
            let s = persp / (persp - y * sn);
            (ox + u * s, band_top + y * cs * s)
        };
        let screen_max = band_h + 40.0;
        let y_max = screen_max * persp / (cs * persp + screen_max * sn);
        let line = solid(white(0.08 * 0.75));
        let clip = Rect::from_xywh(0.0, band_top, w, band_h).unwrap();
        let mut mask = tiny_skia::Mask::new(pw, ph).unwrap();
        mask.fill_path(&PathBuilder::from_rect(clip), FillRule::Winding, true, t);
        let mut quad = |u0: f32, u1: f32, y0: f32, y1: f32| {
            let mut pb = PathBuilder::new();
            let p = [project(u0, y0), project(u1, y0), project(u1, y1), project(u0, y1)];
            pb.move_to(p[0].0, p[0].1);
            for q in &p[1..] {
                pb.line_to(q.0, q.1);
            }
            pb.close();
            if let Some(path) = pb.finish() {
                pm.fill_path(&path, &line, FillRule::Winding, t, Some(&mask));
            }
        };
        let (left, right) = (-1.1 * w, 1.1 * w);
        let mut u = left;
        while u <= right {
            quad(u, u + 1.0, 0.0, y_max);
            u += 64.0;
        }
        let mut y = 0.0;
        while y < y_max {
            quad(left, right, y, (y + 1.0).min(y_max));
            y += 64.0;
        }
    }

    // Wireframe voxels.
    let stroke = Stroke { width: 1.0, ..Stroke::default() };
    for (x, y, s, op) in [
        (w * 0.14, 112.0, 40.0, 0.30),
        (w * 0.22, 192.0, 20.0, 0.25),
        (w * 0.85 - 48.0, 128.0, 48.0, 0.30),
        (w * 0.77 - 24.0, 224.0, 24.0, 0.25),
    ] {
        let rect = Rect::from_xywh(x + 0.5, y + 0.5, s - 1.0, s - 1.0).unwrap();
        pm.stroke_path(&PathBuilder::from_rect(rect), &solid(white(0.15 * op)), &stroke, t, None);
    }

    // Vertical light rays (transparent → white → transparent).
    for (x, top, len, alpha) in [
        (w / 2.0, 0.0, 288.0, 0.4 * 0.15),
        (w / 2.0 - 130.0, 32.0, 224.0, 0.35 * 0.10),
        (w / 2.0 + 130.0, 32.0, 224.0, 0.35 * 0.10),
    ] {
        let ray = LinearGradient::new(
            Point::from_xy(0.0, top),
            Point::from_xy(0.0, top + len),
            vec![
                GradientStop::new(0.0, white(0.0)),
                GradientStop::new(0.5, white(alpha)),
                GradientStop::new(1.0, white(0.0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap();
        pm.fill_rect(Rect::from_xywh(x, top, 1.0, len).unwrap(), &shader_paint(ray), t, None);
    }


    fade_to_bg(&mut pm, w, h, scale, band_top, band_h);
    to_render_image(pm)
}

/// The grid band fade (`from-bg via-transparent to-bg/90`) and the vignette
/// (`radial-gradient(circle, transparent 35%, bg 95%)`), applied per pixel in float.
///
/// Blending toward the background color in 8 bits leaves visible one-level rings on
/// the near-black background; here pure background pixels stay exactly background and
/// lighter pixels (dots, grid, rays) are darkened with a little dither.
fn fade_to_bg(pm: &mut Pixmap, w: f32, h: f32, scale: f32, band_top: f32, band_h: f32) {
    let (pw, ph) = (pm.width() as usize, pm.height() as usize);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let radius = (w * w + h * h).sqrt() / 2.0;
    let bgc = [BG.0 as f32, BG.1 as f32, BG.2 as f32];
    let data = pm.data_mut();
    for py in 0..ph {
        let y = (py as f32 + 0.5) / scale;
        let band = (y - band_top) / band_h;
        let fade = if (0.0..=1.0).contains(&band) {
            if band < 0.5 { 1.0 - band * 2.0 } else { (band - 0.5) * 2.0 * 0.9 }
        } else {
            0.0
        };
        for px in 0..pw {
            let i = (py * pw + px) * 4;
            let rgb = [data[i] as f32, data[i + 1] as f32, data[i + 2] as f32];
            if rgb == bgc {
                continue;
            }
            let x = (px as f32 + 0.5) / scale;
            let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / radius;
            let vignette = ((d - 0.35) / 0.6).clamp(0.0, 1.0);
            // keep = share of the original color left after both overlays.
            let keep = (1.0 - fade) * (1.0 - vignette);
            // Cheap per-pixel dither in [-0.5, 0.5).
            let n = ((px as u32).wrapping_mul(0x9e37_79b1) ^ (py as u32).wrapping_mul(0x85eb_ca77)) >> 24;
            let dither = n as f32 / 256.0 - 0.5;
            for c in 0..3 {
                let v = bgc[c] + (rgb[c] - bgc[c]) * keep + dither;
                data[i + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Whether the ribbon strips are drawn at all, and whether they get top/bottom borders.
pub const STRIPS_VISIBLE: bool = false;
pub const STRIP_BORDERS: bool = false;

/// Geometry of the two tilted ribbon strips inside their band.
pub struct Ribbons {
    pub width: f32,
    pub height: f32,
    pub overhang: f32,
    pub strip_h: f32,
    pub upper_top: f32,
    pub lower_top: f32,
    pub angle: f32,
}

impl Ribbons {
    pub fn pivot(&self) -> (f32, f32) {
        (self.width / 2.0, (self.upper_top + self.lower_top + self.strip_h) / 2.0)
    }

    /// Rotate a point of the untilted band about the pivot.
    pub fn rotate(&self, x: f32, y: f32) -> (f32, f32) {
        let (px, py) = self.pivot();
        let (dx, dy) = (x - px, y - py);
        let (s, c) = self.angle.sin_cos();
        (px + dx * c - dy * s, py + dx * s + dy * c)
    }
}

/// Strip backgrounds and their top/bottom borders: upper black/55, lower in the
/// pack color at 0x22 alpha.
pub fn ribbon_strips(g: &Ribbons, color: u32, scale: f32) -> Arc<RenderImage> {
    let (pw, ph) = (((g.width * scale).ceil() as u32).max(1), ((g.height * scale).ceil() as u32).max(1));
    let mut pm = Pixmap::new(pw, ph).expect("pixmap");
    let t = Transform::from_scale(scale, scale);
    let (r, gr, b) = ((color >> 16) as u8, (color >> 8) as u8, color as u8);
    let (x0, x1) = (-g.overhang, g.width + g.overhang);
    let border = solid(white(0.1));
    let stroke = Stroke { width: 1.0, ..Stroke::default() };
    for (top, fill) in [
        (g.upper_top, Color::from_rgba8(0, 0, 0, 140)),
        (g.lower_top, Color::from_rgba8(r, gr, b, 0x22)),
    ] {
        let bottom = top + g.strip_h;
        let mut pb = PathBuilder::new();
        let p = [g.rotate(x0, top), g.rotate(x1, top), g.rotate(x1, bottom), g.rotate(x0, bottom)];
        pb.move_to(p[0].0, p[0].1);
        for q in &p[1..] {
            pb.line_to(q.0, q.1);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            pm.fill_path(&path, &solid(fill), FillRule::Winding, t, None);
        }
        for y in [top + 0.5, bottom - 0.5].into_iter().filter(|_| STRIP_BORDERS) {
            let mut pb = PathBuilder::new();
            let (a, c) = (g.rotate(x0, y), g.rotate(x1, y));
            pb.move_to(a.0, a.1);
            pb.line_to(c.0, c.1);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &border, &stroke, t, None);
            }
        }
    }
    to_render_image(pm)
}

#[cfg(test)]
mod tests {
    /// Writes the backdrop as raw BGRA to $BACKDROP_DUMP for visual inspection.
    #[test]
    fn dump_backdrop() {
        let Ok(path) = std::env::var("BACKDROP_DUMP") else { return };
        let img = super::backdrop(1440.0, 900.0, 2.0);
        std::fs::write(path, img.as_bytes(0).unwrap()).unwrap();
    }
}
