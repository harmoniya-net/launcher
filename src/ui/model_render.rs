//! Draws a [`Scene`] on the CPU: orthographic, pixel-sharp textures, Minecraft-like
//! flat shading by face direction, anti-aliased silhouette. Pure: the output depends
//! only on the arguments, so it runs on a background thread.
//!
//! Textures keep a chain of halved copies ([`Mips`]): an HD skin (up to 2048px)
//! shown a few hundred pixels tall samples a copy close to screen size instead of
//! skipping most texels, which would shimmer as the model moves.

use std::sync::Arc;

use image::RgbaImage;

use crate::ui::glb::{
    Alpha, DEFAULT_MODEL, Mat4, Projection, Scene, Track, Texture, Variant, invert_affine, transform,
};

/// What the stage frames when a model has no camera: the default player's
/// bounds at rest (see `projector`).
static FRAME: std::sync::LazyLock<([f32; 3], [f32; 3])> =
    std::sync::LazyLock::new(|| Scene::parse(DEFAULT_MODEL).map_or(([-0.5, 0.0, -0.3], [0.5, 2.0, 0.3]), |s| s.bounds));

/// A texture and its halved copies, largest first.
pub struct Mips {
    pub levels: Vec<RgbaImage>,
}

impl Mips {
    pub fn new(base: RgbaImage) -> Mips {
        let mut levels = vec![base];
        loop {
            let last = levels.last().unwrap();
            let (w, h) = (last.width(), last.height());
            if w <= 8 || h <= 8 || w % 2 == 1 || h % 2 == 1 {
                break;
            }
            levels.push(halve(last));
        }
        Mips { levels }
    }

    /// The player's skin: half-height (legacy) skins converted to the square layout,
    /// and the base layer made opaque, as Minecraft does.
    pub fn skin(image: &RgbaImage) -> Mips {
        let square = if image.height() * 2 == image.width() { legacy_to_square(image) } else { image.clone() };
        let mut square = square;
        let s = square.width() / 64;
        // Base-layer regions: head, body + right limbs, left limbs.
        for (x0, y0, x1, y1) in [(0, 0, 32, 16), (0, 16, 64, 32), (16, 48, 48, 64)] {
            for y in y0 * s..y1 * s {
                for x in x0 * s..x1 * s {
                    square.get_pixel_mut(x, y).0[3] = 255;
                }
            }
        }
        Mips::new(square)
    }
}

/// Average 2×2 blocks, weighting color by alpha so see-through texels don't darken edges.
fn halve(src: &RgbaImage) -> RgbaImage {
    let (w, h) = (src.width() / 2, src.height() / 2);
    RgbaImage::from_fn(w, h, |x, y| {
        let mut sum = [0u32; 4];
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let p = src.get_pixel(x * 2 + dx, y * 2 + dy).0;
            let a = p[3] as u32;
            for c in 0..3 {
                sum[c] += p[c] as u32 * a;
            }
            sum[3] += a;
        }
        if sum[3] == 0 {
            return image::Rgba([0, 0, 0, 0]);
        }
        image::Rgba([
            (sum[0] / sum[3]) as u8,
            (sum[1] / sum[3]) as u8,
            (sum[2] / sum[3]) as u8,
            (sum[3] / 4) as u8,
        ])
    })
}

/// A 2:1 skin (any resolution) as a square one: the top half kept, the left arm and
/// leg mirrored from the right ones (Minecraft's own conversion), no second layer
/// except the hat.
pub fn legacy_to_square(src: &RgbaImage) -> RgbaImage {
    let w = src.width();
    let s = w / 64;
    let mut out = RgbaImage::new(w, w);
    image::imageops::replace(&mut out, src, 0, 0);
    // (from x, from y, to x, to y, width, height) in 64-px units, each flipped horizontally.
    const COPIES: [(u32, u32, u32, u32, u32, u32); 12] = [
        (4, 16, 20, 48, 4, 4),
        (8, 16, 24, 48, 4, 4),
        (0, 20, 24, 52, 4, 12),
        (4, 20, 20, 52, 4, 12),
        (8, 20, 16, 52, 4, 12),
        (12, 20, 28, 52, 4, 12),
        (44, 16, 36, 48, 4, 4),
        (48, 16, 40, 48, 4, 4),
        (40, 20, 40, 52, 4, 12),
        (44, 20, 36, 52, 4, 12),
        (48, 20, 32, 52, 4, 12),
        (52, 20, 44, 52, 4, 12),
    ];
    for (fx, fy, tx, ty, cw, ch) in COPIES {
        for y in 0..ch * s {
            for x in 0..cw * s {
                let p = *src.get_pixel(fx * s + x, fy * s + y);
                out.put_pixel(tx * s + (cw * s - 1 - x), ty * s + y, p);
            }
        }
    }
    // Old skins often fill the whole hat area with one opaque color: drop it then.
    let hat_opaque = (0..16 * s).all(|y| (32 * s..64 * s).all(|x| out.get_pixel(x, y).0[3] == 255));
    if hat_opaque {
        for y in 0..16 * s {
            for x in 32 * s..64 * s {
                out.get_pixel_mut(x, y).0[3] = 0;
            }
        }
    }
    out
}

/// What the player wears.
#[derive(Clone)]
pub struct Look {
    pub skin: Arc<Mips>,
    pub cape: Option<Arc<Mips>>,
    pub slim: bool,
    /// Draw the skin and cape in this gray (0-255) instead of their colors,
    /// keeping their see-through parts and the face shading: a shaded
    /// silhouette. The model's own textures are drawn as usual.
    pub flat: Option<f32>,
    /// The pack's accent color (`0xrrggbb`), for parts named `accent`.
    pub accent: Option<u32>,
}

/// How the stage looks at a model without a camera of its own (with one, only the
/// size counts).
/// How far past its slot a model may reach, in slot sizes, on each side. A model
/// reaching out (a crystal over the head, wings, a tail) isn't cut or shrunk: the
/// image grows to hold it, up to this, which only bounds the cost of a runaway model.
const MAX_ROOM: usize = 2;

/// A rendered frame, BGRA (what `RenderImage` wants). The image is as big as the
/// model reaches and at least the slot; `left` and `top` say where the slot is in it.
/// Sizes are logical pixels.
pub struct Rendered {
    pub image: RgbaImage,
    /// The room around the slot, in image pixels (left, top, right, bottom): pass it
    /// back as the next frame's `room` so the image keeps its size and place.
    pub room: [usize; 4],
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

pub struct View {
    /// Turn around the vertical axis, radians; 0 shows the model's front.
    pub yaw: f32,
    /// Camera height, radians; positive looks down at the model.
    pub pitch: f32,
    /// The slot's size in logical pixels (the image may be bigger, see `Rendered`)
    /// and the display's scale factor.
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

/// Brightness of a face by the direction it points (model space): Minecraft shades
/// tops brightest, sides less, undersides most.
fn shade(n: [f32; 3]) -> f32 {
    let [x, y, z] = n;
    let up = if y > 0.0 { 1.0 } else { 0.55 };
    let facing = if z < 0.0 { 0.95 } else { 0.75 };
    x * x * 0.8 + y * y * up + z * z * facing
}

/// Render the model `t` seconds into a track. The image holds all of the model,
/// however far it reaches past the slot (up to `MAX_ROOM`), and at least `room`
/// around it (left, top, right, bottom, image pixels). Giving each frame the last
/// one's room keeps the image from changing size and place with every pose: at a
/// fractional display scale its position would then round to a different pixel
/// from frame to frame, and the model would jitter up and down.
pub fn render(scene: &Scene, look: &Look, track: Track, t: f32, view: &View, room: [usize; 4]) -> Rendered {
    let (scale, slot_w, slot_h, ss) = slot_size(view);

    let world = scene.pose(track, t);
    // Triangles are placed in the slot first (buffer pixels from its top-left);
    // the canvas is sized around them after.
    let project = projector(scene, &world, view, (slot_w * ss) as f32, (slot_h * ss) as f32);
    let want = if look.slim { Variant::Slim } else { Variant::Classic };
    let (mut opaque, mut blended) = (Vec::new(), Vec::new());
    for &i in &scene.order {
        let node = &scene.nodes[i];
        if node.variant != Variant::Both && node.variant != want {
            continue;
        }
        let Some(mesh) = node.mesh else { continue };
        let joints = node.skin.map(|s| scene.joint_matrices(s, &world));
        for prim in &scene.meshes[mesh] {
            let material = scene.material(prim.material);
            let texture = match material.texture {
                Texture::None => None,
                Texture::Skin => Some(&*look.skin),
                Texture::Cape => match &look.cape {
                    Some(cape) => Some(&**cape),
                    None => continue,
                },
                Texture::Own(i) => scene.images.get(i),
            };
            let placed = scene.place(i, prim, &world, joints.as_deref());
            let screen: Vec<[f32; 4]> = placed.iter().map(|&p| project(p)).collect();
            for tri in prim.indices.chunks_exact(3) {
                let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
                let [sa, sb, sc] = [screen[a], screen[b], screen[c]];
                // Behind a perspective camera's near plane: left out.
                if sa[3] <= 0.0 || sb[3] <= 0.0 || sc[3] <= 0.0 {
                    continue;
                }
                let xyz = |v: [f32; 4]| [v[0], v[1], v[2]];
                let job = Triangle {
                    p: [xyz(sa), xyz(sb), xyz(sc)],
                    q: [sa[3], sb[3], sc[3]],
                    uv: [prim.uvs[a], prim.uvs[b], prim.uvs[c]],
                    normal: normal(placed[a], placed[b], placed[c]),
                    texture,
                    tint: match (material.accent, look.accent) {
                        (true, Some(c)) => {
                            let [r, g, b] = [c >> 16, c >> 8, c].map(|v| (v & 0xff) as f32 / 255.0);
                            let t = material.color;
                            [t[0] * r, t[1] * g, t[2] * b, t[3]]
                        }
                        _ => material.color,
                    },
                    // Only what the player wears; the model's own textures keep their colors.
                    flat: look.flat.filter(|_| matches!(material.texture, Texture::Skin | Texture::Cape)),
                    alpha: material.alpha,
                    double_sided: material.double_sided,
                };
                if material.alpha == Alpha::Blend { blended.push(job) } else { opaque.push(job) }
            }
        }
    }

    // How far the model reaches past the slot on each side, in output pixels.
    let (mut x0, mut y0, mut x1, mut y1) = (0.0f32, 0.0f32, (slot_w * ss) as f32, (slot_h * ss) as f32);
    for p in opaque.iter().chain(&blended).flat_map(|job| job.p) {
        (x0, x1, y0, y1) = (x0.min(p[0]), x1.max(p[0]), y0.min(p[1]), y1.max(p[1]));
    }
    let room = room_for([x0, y0, x1, y1], slot_w, slot_h, ss, room);
    let [left, top, right, bottom] = room;
    let out_w = slot_w + left + right;
    let out_h = slot_h + top + bottom;
    let (dx, dy) = ((left * ss) as f32, (top * ss) as f32);

    let (bw, bh) = (out_w * ss, out_h * ss);
    let mut color = vec![0u8; bw * bh * 4];
    let mut depth = vec![f32::INFINITY; bw * bh];
    // See-through parts last, farthest first.
    blended.sort_by(|a, b| b.depth().total_cmp(&a.depth()));
    for job in opaque.iter_mut().chain(blended.iter_mut()) {
        for p in &mut job.p {
            p[0] += dx;
            p[1] += dy;
        }
        draw(job, &mut color, &mut depth, bw, bh);
    }

    let mut out = crate::ui::skin_render::downsample_aa(&color, bw, out_w, out_h, ss);
    crate::ui::skin_render::smooth_alpha(&mut out, out_w, out_h);
    for px in out.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Rendered {
        image: RgbaImage::from_raw(out_w as u32, out_h as u32, out).expect("buffer size"),
        room,
        left: left as f32 / scale,
        top: top as f32 / scale,
        width: out_w as f32 / scale,
        height: out_h as f32 / scale,
    }
}

/// The display scale used, the slot's size in image pixels, and the supersampling.
fn slot_size(view: &View) -> (f32, usize, usize, usize) {
    let scale = view.scale.clamp(1.0, 3.0);
    let slot_w = (view.width * scale).round().max(1.0) as usize;
    let slot_h = (view.height * scale).round().max(1.0) as usize;
    // Supersample the silhouette on 1× displays only. It costs 4× the pixels and
    // only smooths the outline (`downsample_aa` keeps one sample's color), which on
    // finer pixels `smooth_alpha` does about as well: at 125% it made a frame ~3.5×
    // slower for no visible difference.
    let ss = if scale < 1.2 { 2 } else { 1 };
    (scale, slot_w, slot_h, ss)
}

/// The room (left, top, right, bottom, image pixels) points spanning `[x0, y0, x1,
/// y1]` need around the slot, at least `min`. Points are buffer pixels from the
/// slot's top-left (`ss` per image pixel).
fn room_for([x0, y0, x1, y1]: [f32; 4], slot_w: usize, slot_h: usize, ss: usize, min: [usize; 4]) -> [usize; 4] {
    // One pixel more for the edge smoothing; none where the model stays inside.
    let need = |over: f32, slot: usize, min: usize| {
        let px = if over > 0.0 { (over / ss as f32).ceil() as usize + 1 } else { 0 };
        px.max(min).min(MAX_ROOM * slot)
    };
    [
        need(-x0, slot_w, min[0]),
        need(-y0, slot_h, min[1]),
        need(x1 - (slot_w * ss) as f32, slot_w, min[2]),
        need(y1 - (slot_h * ss) as f32, slot_h, min[3]),
    ]
}

/// The room the model needs around the slot over its whole track, for `render`'s
/// first frame: the room then never has to grow, so the image keeps its size and
/// place from the start. (Growing moves the slot inside the image; at a fractional
/// display scale that can round to another pixel, and the model would jump while
/// its animation reached new places.) Only positions are worked out, at poses every
/// 1/30 s (at most 120); a pixel more on each side covers the poses between them.
pub fn reach(scene: &Scene, look: &Look, track: Track, view: &View) -> [usize; 4] {
    let (_, slot_w, slot_h, ss) = slot_size(view);
    let (bw, bh) = ((slot_w * ss) as f32, (slot_h * ss) as f32);
    let (length, samples) = match scene.track(track) {
        Some(clip) if !clip.still && clip.length > 0.0 => (clip.length, ((clip.length * 30.0).ceil() as usize).clamp(1, 120)),
        _ => (0.0, 1),
    };
    let want = if look.slim { Variant::Slim } else { Variant::Classic };
    let mut b = [0.0f32, 0.0, bw, bh];
    for i in 0..samples {
        let world = scene.pose(track, length * i as f32 / samples as f32);
        let project = projector(scene, &world, view, bw, bh);
        for &n in &scene.order {
            let node = &scene.nodes[n];
            if node.variant != Variant::Both && node.variant != want {
                continue;
            }
            let Some(mesh) = node.mesh else { continue };
            let joints = node.skin.map(|s| scene.joint_matrices(s, &world));
            for prim in &scene.meshes[mesh] {
                if matches!(scene.material(prim.material).texture, Texture::Cape) && look.cape.is_none() {
                    continue;
                }
                for p in scene.place(n, prim, &world, joints.as_deref()) {
                    let q = project(p);
                    if q[3] > 0.0 {
                        b = [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])];
                    }
                }
            }
        }
    }
    let px = ss as f32;
    room_for([b[0] - px, b[1] - px, b[2] + px, b[3] + px], slot_w, slot_h, ss, [0; 4])
}

/// Model point -> screen x, y (buffer pixels), depth (larger is farther) and
/// 1/depth for perspective-correct texturing (1 without perspective; ≤ 0 means
/// behind the camera).
fn projector<'a>(scene: &Scene, world: &[Mat4], view: &View, bw: f32, bh: f32) -> Box<dyn Fn([f32; 3]) -> [f32; 4] + 'a> {
    // `bw` × `bh` is the slot (buffer pixels); points past it go in the room around.
    let (slot_w, slot_h) = (bw, bh);
    let (cx, cy) = (bw / 2.0, bh / 2.0);
    // The file's camera: its world transform, inverted, takes points into its
    // space (looking along −Z, +Y up); its viewport is the slot (and what it sees
    // past it shows in the room around).
    if let Some(camera) = &scene.camera {
        if let Some(to_camera) = world.get(camera.node).and_then(invert_affine) {
            return match camera.projection {
                Projection::Orthographic { ymag } => {
                    let s = slot_h / (2.0 * ymag);
                    Box::new(move |p| {
                        let q = transform(&to_camera, p);
                        [cx + q[0] * s, cy - q[1] * s, -q[2], 1.0]
                    })
                }
                Projection::Perspective { yfov, znear } => {
                    let f = slot_h / 2.0 / (yfov / 2.0).tan();
                    Box::new(move |p| {
                        let q = transform(&to_camera, p);
                        let d = -q[2];
                        if d < znear {
                            return [0.0, 0.0, 0.0, -1.0];
                        }
                        [cx + q[0] / d * f, cy - q[1] / d * f, d, 1.0 / d]
                    })
                }
            };
        }
    }

    // No camera: turn the model by yaw, tilt by pitch; it looks along +Z at the
    // model's front (−Z), so screen x is −x (the model's right shows on the left).
    let (ys, yc) = view.yaw.sin_cos();
    let (ps, pc) = view.pitch.sin_cos();
    let rotate = move |p: [f32; 3]| -> [f32; 3] {
        let (x, z) = (yc * p[0] + ys * p[2], -ys * p[0] + yc * p[2]);
        let (y, z) = (pc * p[1] + ps * z, -ps * p[1] + pc * z);
        [-x, y, z]
    };
    // Always the same frame, the default player's box at rest: its feet (the
    // origin) on the bottom edge, centered. A model is shown as built in it, at
    // the same scale, so whatever it adds around the player (a crystal over the
    // head, a raised sword) doesn't shrink the player; it goes in the room
    // around the slot, which the image grows to hold.
    let (lo, hi) = *FRAME;
    let (mut top, mut bottom, mut half) = (f32::MIN, f32::MAX, 0.0f32);
    for i in 0..8 {
        let corner = [
            if i & 1 == 0 { lo[0] } else { hi[0] },
            if i & 2 == 0 { lo[1] } else { hi[1] },
            if i & 4 == 0 { lo[2] } else { hi[2] },
        ];
        let p = rotate(corner);
        top = top.max(p[1]);
        bottom = bottom.min(p[1]);
        half = half.max(p[0].abs());
    }
    let margin = 0.03;
    let fit_h = slot_h * (1.0 - 2.0 * margin) / (top - bottom).max(1e-3);
    let fit_w = slot_w * (1.0 - 2.0 * margin) / (2.0 * half).max(1e-3);
    let px_per_unit = fit_h.min(fit_w);
    let base_y = bh - slot_h * margin;
    Box::new(move |p| {
        let q = rotate(p);
        [cx + q[0] * px_per_unit, base_y - (q[1] - bottom) * px_per_unit, q[2], 1.0]
    })
}

fn normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len > 0.0 { n.map(|v| v / len) } else { [0.0, 1.0, 0.0] }
}

struct Triangle<'a> {
    /// Screen x, y (buffer pixels) and depth (larger is farther).
    p: [[f32; 3]; 3],
    /// 1/depth per corner under a perspective camera (1 otherwise): texture
    /// coordinates and depth are interpolated through it so they don't swim.
    q: [f32; 3],
    uv: [[f32; 2]; 3],
    /// Face direction in model space, for shading.
    normal: [f32; 3],
    texture: Option<&'a Mips>,
    tint: [f32; 4],
    flat: Option<f32>,
    alpha: Alpha,
    double_sided: bool,
}

impl Triangle<'_> {
    fn depth(&self) -> f32 {
        (self.p[0][2] + self.p[1][2] + self.p[2][2]) / 3.0
    }
}

/// Faces that sit in the same plane (two overlapping trouser legs) keep whichever
/// was drawn first instead of flickering pixel by pixel.
const DEPTH_EPS: f32 = 1e-4;

fn draw(tri: &Triangle, color: &mut [u8], depth: &mut [f32], bw: usize, bh: usize) {
    let [a, b, c] = tri.p;
    // Signed area; the projection mirrors x, so front faces come out clockwise (< 0).
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-6 || (area > 0.0 && !tri.double_sided) {
        return;
    }
    let min_x = a[0].min(b[0]).min(c[0]).floor().max(0.0) as usize;
    let max_x = (a[0].max(b[0]).max(c[0]).ceil() as usize).min(bw.saturating_sub(1));
    let min_y = a[1].min(b[1]).min(c[1]).floor().max(0.0) as usize;
    let max_y = (a[1].max(b[1]).max(c[1]).ceil() as usize).min(bh.saturating_sub(1));
    if a[0].max(b[0]).max(c[0]) < 0.0 || a[1].max(b[1]).max(c[1]) < 0.0 || min_x > max_x || min_y > max_y {
        return;
    }

    // Texture copy closest to screen size: texels per pixel, from areas.
    let (sampled, lw, lh) = match tri.texture {
        Some(mips) => {
            let base = &mips.levels[0];
            let [u0, u1, u2] = tri.uv;
            let uv_area = ((u1[0] - u0[0]) * (u2[1] - u0[1]) - (u1[1] - u0[1]) * (u2[0] - u0[0])).abs()
                * base.width() as f32
                * base.height() as f32;
            let ratio = (uv_area / area.abs()).sqrt();
            let level = if ratio > 1.0 { (ratio.log2().floor() as usize).min(mips.levels.len() - 1) } else { 0 };
            let img = &mips.levels[level];
            (Some(img), img.width() as f32, img.height() as f32)
        }
        None => (None, 1.0, 1.0),
    };
    // Keep samples inside this face's texture rectangle: UVs on texel boundaries
    // would otherwise pick the neighbouring (often see-through) texel at the edges.
    let (mut ulo, mut uhi, mut vlo, mut vhi) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for uv in tri.uv {
        ulo = ulo.min(uv[0] * lw);
        uhi = uhi.max(uv[0] * lw);
        vlo = vlo.min(uv[1] * lh);
        vhi = vhi.max(uv[1] * lh);
    }
    let (ulo, uhi) = (ulo + 0.01, (uhi - 0.01).max(ulo + 0.01));
    let (vlo, vhi) = (vlo + 0.01, (vhi - 0.01).max(vlo + 0.01));

    let light = shade(tri.normal);
    let tint = tri.tint;
    let inv = 1.0 / area;
    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        // Each barycentric weight is linear along the row (`base + slope·px`), so the
        // pixels where all three are ≥ 0 make one run. Only that run is visited (a
        // pixel wider on each side for rounding; the test below stays exact), not the
        // whole bounding box, most of which a thin or slanted triangle doesn't cover.
        let w0_base = (b[0] * (c[1] - py) - (b[1] - py) * c[0]) * inv;
        let w1_base = (c[0] * (a[1] - py) - (c[1] - py) * a[0]) * inv;
        let (w0_slope, w1_slope) = ((b[1] - c[1]) * inv, (c[1] - a[1]) * inv);
        let (mut lo, mut hi) = (min_x as f32, max_x as f32 + 1.0);
        let mut empty = false;
        for (base, slope) in [(w0_base, w0_slope), (w1_base, w1_slope), (1.0 - w0_base - w1_base, -(w0_slope + w1_slope))] {
            if slope.abs() < 1e-9 {
                empty |= base < -1e-4;
            } else if slope > 0.0 {
                lo = lo.max(-base / slope);
            } else {
                hi = hi.min(-base / slope);
            }
        }
        if empty || lo > hi + 1.0 {
            continue;
        }
        // Pixel x's center is at x + 0.5.
        let x_lo = ((lo - 0.5).floor() - 1.0).max(min_x as f32) as usize;
        let x_hi = ((hi - 0.5).ceil() + 1.0).clamp(0.0, max_x as f32) as usize;
        for x in x_lo..=x_hi {
            let px = x as f32 + 0.5;
            let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) * inv;
            let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) * inv;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let (w0, w1, w2) = {
                let [q0, q1, q2] = tri.q;
                let sum = w0 * q0 + w1 * q1 + w2 * q2;
                (w0 * q0 / sum, w1 * q1 / sum, w2 * q2 / sum)
            };
            let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
            let i = y * bw + x;
            if z >= depth[i] - DEPTH_EPS {
                continue;
            }
            let mut texel = [255u8; 4];
            if let Some(img) = sampled {
                let u = ((w0 * tri.uv[0][0] + w1 * tri.uv[1][0] + w2 * tri.uv[2][0]) * lw).clamp(ulo, uhi);
                let v = ((w0 * tri.uv[0][1] + w1 * tri.uv[1][1] + w2 * tri.uv[2][1]) * lh).clamp(vlo, vhi);
                let (tx, ty) = ((u as u32).min(img.width() - 1), (v as u32).min(img.height() - 1));
                texel = img.get_pixel(tx, ty).0;
            }
            let alpha = texel[3] as f32 / 255.0 * tint[3];
            let rgb = |c: usize| match tri.flat {
                // Shading made stronger: with one color, it's all that shows the shape.
                Some(gray) => (gray * light * light * light).clamp(0.0, 255.0),
                None => (texel[c] as f32 * tint[c] * light).clamp(0.0, 255.0),
            };
            let o = i * 4;
            match tri.alpha {
                Alpha::Opaque => {
                    color[o..o + 4].copy_from_slice(&[rgb(0) as u8, rgb(1) as u8, rgb(2) as u8, 255]);
                    depth[i] = z;
                }
                Alpha::Mask(cutoff) => {
                    if alpha < cutoff {
                        continue;
                    }
                    color[o..o + 4].copy_from_slice(&[rgb(0) as u8, rgb(1) as u8, rgb(2) as u8, 255]);
                    depth[i] = z;
                }
                Alpha::Blend => {
                    if alpha <= 0.0 {
                        continue;
                    }
                    let da = color[o + 3] as f32 / 255.0;
                    let oa = alpha + da * (1.0 - alpha);
                    for ch in 0..3 {
                        let d = color[o + ch] as f32;
                        color[o + ch] = ((rgb(ch) * alpha + d * da * (1.0 - alpha)) / oa) as u8;
                    }
                    color[o + 3] = (oa * 255.0) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::glb::DEFAULT_MODEL;

    /// The built-in model with `camera` added on a new root node at `translation`,
    /// rotated by `rotation` (xyzw).
    fn with_camera(camera: serde_json::Value, translation: [f32; 3], rotation: [f32; 4]) -> Vec<u8> {
        let json_len = u32::from_le_bytes(DEFAULT_MODEL[12..16].try_into().unwrap()) as usize;
        let mut doc: serde_json::Value = serde_json::from_slice(&DEFAULT_MODEL[20..20 + json_len]).unwrap();
        let rest = &DEFAULT_MODEL[20 + json_len..];
        let nodes = doc["nodes"].as_array_mut().unwrap();
        nodes.push(serde_json::json!({"camera": 0, "translation": translation, "rotation": rotation}));
        let index = nodes.len() - 1;
        doc["cameras"] = serde_json::json!([camera]);
        let scene = doc["scene"].as_u64().unwrap_or(0) as usize;
        doc["scenes"][scene]["nodes"].as_array_mut().unwrap().push(index.into());
        let mut json = serde_json::to_vec(&doc).unwrap();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&((20 + json.len() + rest.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&json);
        out.extend_from_slice(rest);
        out
    }

    fn look() -> Look {
        let skin = image::load_from_memory(include_bytes!("../../assets/models/default_skin.png")).unwrap().to_rgba8();
        Look { skin: Arc::new(Mips::skin(&skin)), cape: None, slim: false, flat: None, accent: None }
    }

    /// Frames of a model at any time in its animation (here, times between the
    /// ones `reach` samples) fit in the room `reach` gives, so the image never grows
    /// and moves the model (the jitter at fractional display scales).
    fn assert_reach_holds(scene: &Scene, look: &Look, name: &str) {
        let length = scene.track(Track::Idle).map_or(1.0, |c| c.length.max(0.1));
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            let view = View { yaw: 0.3, pitch: 0.12, width: 224.0, height: 256.0, scale };
            let room = reach(scene, look, Track::Idle, &view);
            for i in 0..97 {
                let t = length * (i as f32 + 0.37) / 97.0;
                let got = render(scene, look, Track::Idle, t, &view, room).room;
                assert_eq!(got, room, "{name} at {scale}x, t = {t}: the room grew");
            }
        }
    }

    #[test]
    fn reach_covers_the_whole_animation() {
        let scene = Scene::parse(DEFAULT_MODEL).unwrap();
        assert!(!scene.is_still(Track::Idle));
        assert_reach_holds(&scene, &look(), "built-in model");
    }

    /// `STAGE_BENCH=<dir of .glb files> cargo test --release stage_bench -- --ignored --nocapture`:
    /// how long a center frame of each model takes at 100%, 125% and 200%.
    #[test]
    #[ignore]
    fn stage_bench() {
        let dir = std::env::var("STAGE_BENCH").expect("STAGE_BENCH");
        let look = look();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let Ok(scene) = Scene::parse(&std::fs::read(&path).unwrap()) else { continue };
            if std::env::var("STAGE_BENCH_REACH").is_ok() {
                assert_reach_holds(&scene, &look, &path.display().to_string());
            }
            let mut line = format!("{:>24}", path.file_name().unwrap().to_string_lossy());
            for scale in [1.0f32, 1.25, 2.0] {
                let view = View { yaw: 0.3, pitch: 0.12, width: 224.0, height: 256.0, scale };
                let mut room = [0; 4];
                let n = 30;
                let start = std::time::Instant::now();
                for i in 0..n {
                    room = render(&scene, &look, Track::Idle, i as f32 / 30.0, &view, room).room;
                }
                line += &format!("  {scale}x {:5.1} ms", start.elapsed().as_secs_f64() * 1000.0 / n as f64);
            }
            let start = std::time::Instant::now();
            let view = View { yaw: 0.3, pitch: 0.12, width: 224.0, height: 256.0, scale: 1.25 };
            reach(&scene, &look, Track::Idle, &view);
            line += &format!("  reach {:5.1} ms", start.elapsed().as_secs_f64() * 1000.0);
            println!("{line}");
        }
    }

    /// Opaque pixels and the box they cover.
    fn coverage(img: &RgbaImage) -> (usize, [u32; 4]) {
        let (mut n, mut b) = (0, [u32::MAX, u32::MAX, 0, 0]);
        for (x, y, p) in img.enumerate_pixels() {
            if p[3] > 128 {
                n += 1;
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        }
        (n, b)
    }

    #[test]
    fn renders_through_the_files_camera() {
        let view = View { yaw: 0.0, pitch: 0.0, width: 200.0, height: 300.0, scale: 1.0 };
        let plain = Scene::parse(DEFAULT_MODEL).unwrap();
        assert!(plain.camera.is_none());
        let (lo, hi) = plain.bounds;
        let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
        let height = hi[1] - lo[1];
        // In front of the model (it faces −Z), turned around to look back at it.
        let turn = [0.0, 1.0, 0.0, 0.0];
        let front = [mid[0], mid[1], lo[2] - height * 2.0];

        let ortho = Scene::parse(&with_camera(
            serde_json::json!({"type": "orthographic", "orthographic": {"xmag": height, "ymag": height, "znear": 0.01, "zfar": 100.0}}),
            front,
            turn,
        ))
        .unwrap();
        assert!(ortho.camera.is_some());
        let shot = render(&ortho, &look(), Track::Idle, 0.0, &view, [0; 4]);
        let img = &shot.image;
        let (n, b) = coverage(img);
        // ymag = the model's height: it fills half the view's height, centered.
        assert!(n > 500, "{n} pixels");
        let (h, cy) = ((b[3] - b[1]) as f32, (b[1] + b[3]) as f32 / 2.0);
        assert!((h - 150.0).abs() < 12.0, "height {h}");
        // Centered in the slot, wherever the slot is in the image.
        assert!((cy - (shot.top + 150.0)).abs() < 12.0, "center {cy}");

        let persp = Scene::parse(&with_camera(
            serde_json::json!({"type": "perspective", "perspective": {"yfov": 0.8, "znear": 0.01}}),
            front,
            turn,
        ))
        .unwrap();
        let img2 = render(&persp, &look(), Track::Idle, 0.0, &view, [0; 4]).image;
        assert!(coverage(&img2).0 > 500);

        if let Ok(dir) = std::env::var("RENDER_OUT") {
            let rgba = |img: &RgbaImage| {
                let mut img = img.clone();
                img.pixels_mut().for_each(|p| p.0.swap(0, 2));
                img
            };
            rgba(img).save(format!("{dir}/camera-ortho.png")).unwrap();
            rgba(&img2).save(format!("{dir}/camera-persp.png")).unwrap();
            rgba(&render(&plain, &look(), Track::Idle, 0.0, &View { yaw: 0.3, pitch: 0.12, ..view }, [0; 4]).image).save(format!("{dir}/no-camera.png")).unwrap();
        }
    }

    #[test]
    fn accent_parts_take_the_packs_color() {
        let mut scene = Scene::parse(DEFAULT_MODEL).unwrap();
        // Every part an untextured `accent` one.
        for m in &mut scene.materials {
            m.texture = Texture::None;
            m.accent = true;
        }
        let view = View { yaw: 0.3, pitch: 0.12, width: 100.0, height: 150.0, scale: 1.0 };
        let average = |look: &Look| {
            let img = render(&scene, look, Track::Idle, 0.0, &view, [0; 4]).image;
            let (mut sum, mut n) = ([0f32; 3], 0f32);
            for p in img.pixels().filter(|p| p[3] == 255) {
                // BGRA
                sum = [sum[0] + p[2] as f32, sum[1] + p[1] as f32, sum[2] + p[0] as f32];
                n += 1.0;
            }
            assert!(n > 100.0);
            sum.map(|v| v / n)
        };
        let [r, g, b] = average(&Look { accent: Some(0x2050e0), ..look() });
        assert!(b > r * 2.0 && b > g * 1.5, "blue accent: {r} {g} {b}");
        // Without an accent (or flat, a silhouette) they stay as they are: white.
        let [r, g, b] = average(&look());
        assert!((r - b).abs() < 2.0 && (r - g).abs() < 2.0 && r > 100.0, "no accent: {r} {g} {b}");
        let [r, _, b] = average(&Look { accent: Some(0xe02020), flat: Some(44.0), ..look() });
        assert!(r > b * 2.0, "the silhouette keeps accent parts colored: {r} {b}");
    }
}
