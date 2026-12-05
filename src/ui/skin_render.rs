//! Software-rasterized Minecraft skin renderer.
//!
//! Builds the character out of axis-aligned boxes (head, body, arms, legs, hat
//! overlay, optional cape), rasterizes their faces with a depth buffer to an
//! [`RgbaImage`]. Pure: output depends only on (skin, cape, model, yaw, pitch,
//! t), so the result is easy to cache. UI/animation/drag concerns live in the
//! caller.

use image::RgbaImage;

/// Output image width in pixels (the rasterizer always renders at this size).
pub const WIDTH: u32 = 168;
/// Output image height in pixels.
pub const HEIGHT: u32 = 290;
/// Logical pixels per 1 model unit. Decoupled from `HEIGHT` so the buffer can
/// grow for rotation padding without zooming the character.
const SCALE: f32 = 7.5;
/// SSAA factor on 1× displays, in samples per device pixel along each axis. We
/// rasterize a supersampled buffer and downsample blending just the alpha (interior
/// texels copy directly so they stay crisp; silhouette pixels average their
/// coverage). `2` ≈ 4× MSAA. On 2× and denser displays it is skipped: the device
/// pixels are already small and supersampling there made a frame ~4× slower.
const OVERSAMPLE: f32 = 2.0;
/// Master switch for silhouette anti-aliasing (supersample + alpha feather).
/// Off → a crisp, hard-edged render at the display's native resolution.
const ANTIALIAS: bool = true;

/// Arm width model. "Slim" (Alex) arms are 3px wide; "Classic" (Steve) 4px.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    Classic,
    Slim,
}

#[derive(Clone, Copy)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

impl Vec3 {
    const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
}

fn rotate_y(p: Vec3, s: f32, c: f32) -> Vec3 {
    Vec3::new(c * p.x + s * p.z, p.y, -s * p.x + c * p.z)
}
fn rotate_x(p: Vec3, s: f32, c: f32) -> Vec3 {
    Vec3::new(p.x, c * p.y - s * p.z, s * p.y + c * p.z)
}
fn rotate_z(p: Vec3, s: f32, c: f32) -> Vec3 {
    Vec3::new(c * p.x - s * p.y, s * p.x + c * p.y, p.z)
}

/// One axis-aligned box of the character.
/// `origin` is the box center in model pixels; size + texture origin describe
/// the source rect on the skin.
struct Part {
    origin: Vec3,
    w: f32,
    h: f32,
    d: f32,
    /// Top-left of the texture region for this part, in skin pixel coords.
    u: u32,
    v: u32,
    /// How much to expand the geometry outward per face (0.0 for base layer,
    /// 0.5 for overlays like the hat).
    expand: f32,
    /// Local rotation in radians applied to vertices around the part pivot:
    /// `(pitch, yaw, roll)` — roll around Z, then pitch around X, then yaw
    /// around Y. (Z first so a rolled arm still pitches naturally.)
    rotate: (f32, f32, f32),
    /// Offset of the rotation pivot relative to the geometric centre, in
    /// model units. e.g. `(0, hy, 0)` pivots from the top of the box (used by
    /// the cape so it swings from the neck, not its middle).
    pivot: Vec3,
    /// Depth offset in model units; negative wins. Overlays that share a plane where
    /// they overlap (sleeve over jacket at the shoulder, jacket over trousers at the
    /// waist, the two trouser legs in the middle) would otherwise flicker between
    /// each other pixel by pixel.
    bias: f32,
}

/// Build the part list for a given arm model.
/// Slim ("Alex"): arms are 3 wide; their inner edge still rests at x=±4
/// so the body silhouette stays consistent.
/// `legacy` skins (64×32) lack dedicated left arm/leg regions, so the left
/// limbs reuse the right ones — visually OK for symmetric skins.
fn parts_for(model: Model, legacy: bool, t: f32) -> Vec<Part> {
    let (arm_w, arm_cx) = match model {
        Model::Slim => (3.0_f32, 5.5_f32),
        Model::Classic => (4.0_f32, 6.0_f32),
    };
    let (l_arm_u, l_arm_v) = if legacy { (40, 16) } else { (32, 48) };
    let (l_leg_u, l_leg_v) = if legacy { (0, 16) } else { (16, 48) };
    // Idle motion: arms swing outward only (never into the body). sin² is
    // smooth, always non-negative, and naturally eases at both ends — the
    // arms rest at the body, drift out, then drift back.
    let arm_sway = (t * 0.45).sin().powi(2) * 0.07; // 0..~4°
    let shoulder_pivot = Vec3::new(0., 6., 0.); // top of arm box (shoulder)
    let mut parts = vec![
        // body
        Part {
            origin: Vec3::new(0., 18., 0.),
            w: 8.,
            h: 12.,
            d: 4.,
            u: 16,
            v: 16,
            expand: 0.0,
            rotate: (0.0, 0.0, 0.0),
            pivot: Vec3::new(0., 0., 0.),
            bias: 0.0,
        },
        // head
        Part {
            origin: Vec3::new(0., 28., 0.),
            w: 8.,
            h: 8.,
            d: 8.,
            u: 0,
            v: 0,
            expand: 0.0,
            rotate: (0.0, 0.0, 0.0),
            pivot: Vec3::new(0., 0., 0.),
            bias: 0.0,
        },
        // right arm (character's right = model -X). Negative roll swings
        // the hand outward (away from body, in -X direction).
        Part {
            origin: Vec3::new(-arm_cx, 18., 0.),
            w: arm_w,
            h: 12.,
            d: 4.,
            u: 40,
            v: 16,
            expand: 0.0,
            rotate: (0.0, 0.0, -arm_sway),
            pivot: shoulder_pivot,
            bias: 0.0,
        },
        // left arm — mirrored roll so both arms swing outward together.
        Part {
            origin: Vec3::new(arm_cx, 18., 0.),
            w: arm_w,
            h: 12.,
            d: 4.,
            u: l_arm_u,
            v: l_arm_v,
            expand: 0.0,
            rotate: (0.0, 0.0, arm_sway),
            pivot: shoulder_pivot,
            bias: 0.0,
        },
        // right leg
        Part {
            origin: Vec3::new(-2., 6., 0.),
            w: 4.,
            h: 12.,
            d: 4.,
            u: 0,
            v: 16,
            expand: 0.0,
            rotate: (0.0, 0.0, 0.0),
            pivot: Vec3::new(0., 0., 0.),
            bias: 0.0,
        },
        // left leg
        Part {
            origin: Vec3::new(2., 6., 0.),
            w: 4.,
            h: 12.,
            d: 4.,
            u: l_leg_u,
            v: l_leg_v,
            expand: 0.0,
            rotate: (0.0, 0.0, 0.0),
            pivot: Vec3::new(0., 0., 0.),
            bias: 0.0,
        },
        // hat (head overlay)
        Part {
            origin: Vec3::new(0., 28., 0.),
            w: 8.,
            h: 8.,
            d: 8.,
            u: 32,
            v: 0,
            expand: 0.5,
            rotate: (0.0, 0.0, 0.0),
            pivot: Vec3::new(0., 0., 0.),
            bias: 0.0,
        },
    ];

    // Second (overlay) layer for the torso and limbs — jacket, sleeves, and
    // trousers. These regions only exist on modern 64×64 skins; legacy 64×32
    // skins don't have them, so skip them there. (The head's hat overlay above
    // exists on both layouts, hence it's unconditional.) Each part mirrors its
    // base limb's geometry exactly — including the idle arm sway — and is
    // expanded 0.5 outward, just like the hat.
    if !legacy {
        parts.extend([
            // jacket (body overlay)
            Part {
                origin: Vec3::new(0., 18., 0.),
                w: 8.,
                h: 12.,
                d: 4.,
                u: 16,
                v: 32,
                expand: 0.5,
                rotate: (0.0, 0.0, 0.0),
                pivot: Vec3::new(0., 0., 0.),
                bias: -0.01,
            },
            // right sleeve (right arm overlay)
            Part {
                origin: Vec3::new(-arm_cx, 18., 0.),
                w: arm_w,
                h: 12.,
                d: 4.,
                u: 40,
                v: 32,
                expand: 0.5,
                rotate: (0.0, 0.0, -arm_sway),
                pivot: shoulder_pivot,
                bias: -0.02,
            },
            // left sleeve (left arm overlay)
            Part {
                origin: Vec3::new(arm_cx, 18., 0.),
                w: arm_w,
                h: 12.,
                d: 4.,
                u: 48,
                v: 48,
                expand: 0.5,
                rotate: (0.0, 0.0, arm_sway),
                pivot: shoulder_pivot,
                bias: -0.02,
            },
            // right trouser (right leg overlay)
            Part {
                origin: Vec3::new(-2., 6., 0.),
                w: 4.,
                h: 12.,
                d: 4.,
                u: 0,
                v: 32,
                expand: 0.5,
                rotate: (0.0, 0.0, 0.0),
                pivot: Vec3::new(0., 0., 0.),
                bias: 0.0,
            },
            // left trouser (left leg overlay)
            Part {
                origin: Vec3::new(2., 6., 0.),
                w: 4.,
                h: 12.,
                d: 4.,
                u: 0,
                v: 48,
                expand: 0.5,
                rotate: (0.0, 0.0, 0.0),
                pivot: Vec3::new(0., 0., 0.),
                bias: -0.005,
            },
        ]);
    }
    parts
}

/// One box face: corners bottom-left, bottom-right, top-right, top-left, with their
/// texture coordinates. Under the orthographic camera every face projects to a
/// parallelogram and the texture maps onto it affinely.
struct Face {
    pos: [Vec3; 4],
    uv: [(f32, f32); 4],
}

fn part_faces(p: &Part, tex_scale: f32) -> Vec<Face> {
    let hx = p.w / 2.0 + p.expand;
    let hy = p.h / 2.0 + p.expand;
    let hz = p.d / 2.0 + p.expand;
    let c = p.origin;
    // Geometry stays in 1-unit-per-texel model space; UV coordinates scale by
    // the skin's actual resolution / 64 so HD skins (128, 256, ...) map to the
    // correct texel rectangles.
    let (u, v) = (p.u as f32 * tex_scale, p.v as f32 * tex_scale);
    let (w, h, d) = (p.w * tex_scale, p.h * tex_scale, p.d * tex_scale);

    // Vertices in local space (centred on the part origin), rotated around
    // the part's pivot offset, then translated by the part's world origin.
    let (pitch, yaw, roll) = p.rotate;
    let (ps, pc) = pitch.sin_cos();
    let (ys, yc) = yaw.sin_cos();
    let (rs, rc) = roll.sin_cos();
    let piv = p.pivot;
    let place = |lx: f32, ly: f32, lz: f32| -> Vec3 {
        let r = Vec3::new(lx - piv.x, ly - piv.y, lz - piv.z);
        let r = rotate_z(r, rs, rc);
        let r = rotate_x(r, ps, pc);
        let r = rotate_y(r, ys, yc);
        Vec3::new(c.x + piv.x + r.x, c.y + piv.y + r.y, c.z + piv.z + r.z)
    };
    let v000 = place(-hx, -hy, -hz);
    let v100 = place(hx, -hy, -hz);
    let v010 = place(-hx, hy, -hz);
    let v110 = place(hx, hy, -hz);
    let v001 = place(-hx, -hy, hz);
    let v101 = place(hx, -hy, hz);
    let v011 = place(-hx, hy, hz);
    let v111 = place(hx, hy, hz);

    let mut out = Vec::with_capacity(6);

    // Bias UVs inward by a tiny epsilon — just enough to stop `floor()` from
    // spilling into the next texture region (a transparent reserved area on
    // overlay/slim layouts). A larger bias (e.g. 0.5) would map texel centres
    // to face corners, which compresses the edge texels to half the screen
    // area of the interior texels.
    const E: f32 = 0.001;
    let mut face = |p0: Vec3,
                    p1: Vec3,
                    p2: Vec3,
                    p3: Vec3,
                    u0: f32,
                    v0: f32,
                    u1: f32,
                    v1: f32,
                    v_flip: bool| {
        let (lo_u, hi_u) = (u0.min(u1) + E, u0.max(u1) - E);
        let (lo_v, hi_v) = (v0.min(v1) + E, v0.max(v1) - E);
        // p0=BL of face, p1=BR, p2=TR, p3=TL.
        // Normal case: BL of face ↔ BL of texture region.
        // V-flipped: BL of face ↔ TL of texture region (bottom face per MC).
        let (uv0, uv1, uv2, uv3) = if v_flip {
            ((lo_u, lo_v), (hi_u, lo_v), (hi_u, hi_v), (lo_u, hi_v))
        } else {
            ((lo_u, hi_v), (hi_u, hi_v), (hi_u, lo_v), (lo_u, lo_v))
        };
        out.push(Face { pos: [p0, p1, p2, p3], uv: [uv0, uv1, uv2, uv3] });
    };

    // FRONT (+Z local)
    face(
        v001,
        v101,
        v111,
        v011,
        u + d,
        v + d,
        u + d + w,
        v + d + h,
        false,
    );
    // BACK (-Z local)
    face(
        v100,
        v000,
        v010,
        v110,
        u + 2.0 * d + w,
        v + d,
        u + 2.0 * d + w + w,
        v + d + h,
        false,
    );
    // LEFT (+X local): texture region (u+d+w, v+d) size (d, h)
    face(
        v101,
        v100,
        v110,
        v111,
        u + d + w,
        v + d,
        u + d + w + d,
        v + d + h,
        false,
    );
    // RIGHT (-X local): texture region (u, v+d) size (d, h)
    face(v000, v001, v011, v010, u, v + d, u + d, v + d + h, false);
    // TOP (+Y): texture region (u+d, v) size (w, d)
    face(v011, v111, v110, v010, u + d, v, u + d + w, v + d, false);
    // BOTTOM (-Y): texture region (u+d+w, v) size (w, d), V-flipped per MC convention
    face(
        v000,
        v100,
        v101,
        v001,
        u + d + w,
        v,
        u + d + w + w,
        v + d,
        true,
    );

    out
}

/// Cape geometry: 10×16×1 box mounted just behind the upper body.
/// Rotated 180° on Y so the cape sheet's front region (the exterior) ends up
/// on the face that points away from the body, plus a small forward pitch so
/// the bottom hangs slightly outward — the natural worn pose.
fn cape_part(t: f32) -> Part {
    // Subtle cape sway at a different cadence than the arms so they don't
    // look synchronised.
    let cape_sway = (t * 0.8 + 0.6).sin() * 0.06;
    Part {
        // Origin places the cape's pivot (top of geometry, at y = origin + hy)
        // right against the back of the upper body.
        origin: Vec3::new(0., 16., -2.2),
        w: 10.,
        h: 16.,
        d: 1.,
        u: 0,
        v: 0,
        expand: 0.0,
        rotate: (-0.15 + cape_sway, std::f32::consts::PI, 0.0),
        pivot: Vec3::new(0., 8., 0.),
        bias: 0.0,
    }
}


/// Rasterize the character to an `RgbaImage`. `t` is the idle-animation clock in
/// seconds; `yaw`/`pitch` are the view rotation in radians. `scale` is the
/// display's device-pixel ratio: output is [`WIDTH`]×[`HEIGHT`] *times* `scale`,
/// so the viewer can paint it 1:1 (no upscaling → no chunky pixels on HiDPI).
/// Pass `1.0` for logical-size output.
///
/// Each face is filled span by span: for every row the range of x where the face's
/// parallelogram coordinates (s, t) stay in 0..=1 is solved directly, so no pixel
/// outside a face is visited, and texture and depth step linearly along the row.
pub fn rasterize(
    skin: &RgbaImage,
    cape: Option<&RgbaImage>,
    model: Model,
    yaw: f32,
    pitch: f32,
    t: f32,
    scale: f32,
) -> RgbaImage {
    let scale = scale.clamp(1.0, 3.0);
    let out_w = (WIDTH as f32 * scale).round().max(1.0) as u32;
    let out_h = (HEIGHT as f32 * scale).round().max(1.0) as u32;
    // Supersample the silhouette at OVERSAMPLE× on 1× displays. At 2× and up the
    // device pixels are already half a logical pixel, so one sample plus the alpha
    // feather below is enough, and it costs a quarter of the work.
    let ss: u32 = if ANTIALIAS && scale < 2.0 { OVERSAMPLE.round().max(1.0) as u32 } else { 1 };

    let bw = (out_w * ss) as usize;
    let bh = (out_h * ss) as usize;
    let mut color = vec![0u8; bw * bh * 4];
    let mut depth = vec![f32::INFINITY; bw * bh];

    let (ys, yc) = yaw.sin_cos();
    let (ps, pc) = pitch.sin_cos();
    let render_scale = SCALE * scale * ss as f32;
    let (cx, cy) = (bw as f32 * 0.5, bh as f32 * 0.5);
    let project = |p: Vec3| -> (f32, f32, f32) {
        let q = Vec3::new(p.x, p.y - 16.0, p.z);
        let q = rotate_y(q, ys, yc);
        let q = rotate_x(q, ps, pc);
        // Camera looks toward -Z; negate so smaller depth = closer.
        (cx + q.x * render_scale, cy - q.y * render_scale, -q.z)
    };

    let mut draw = |part: &Part, texture: &RgbaImage| {
        let tex_scale = texture.width() as f32 / 64.0;
        let (sw, sh) = (texture.width() as i32, texture.height() as i32);
        let tex = texture.as_raw();
        for face in part_faces(part, tex_scale) {
            let a = project(face.pos[0]);
            let b = project(face.pos[1]);
            let c = project(face.pos[2]);
            let d = project(face.pos[3]);
            // Parallelogram edges: s runs a→b, t runs a→d.
            let (e1x, e1y) = (b.0 - a.0, b.1 - a.1);
            let (e2x, e2y) = (d.0 - a.0, d.1 - a.1);
            let den = e1x * e2y - e1y * e2x;
            // Back faces (and edge-on ones) wind the other way after the Y flip.
            if den >= 0.0 {
                continue;
            }
            let inv = 1.0 / den;
            let (dsdx, dtdx) = (e2y * inv, -e1y * inv);
            let (u0, v0) = face.uv[0];
            let (du_s, dv_s) = (face.uv[1].0 - u0, face.uv[1].1 - v0);
            let (du_t, dv_t) = (face.uv[3].0 - u0, face.uv[3].1 - v0);
            let (dz_s, dz_t) = (b.2 - a.2, d.2 - a.2);
            let z0 = a.2 + part.bias;

            let xs = [a.0, b.0, c.0, d.0];
            let ys_ = [a.1, b.1, c.1, d.1];
            let min_x = xs.iter().fold(f32::MAX, |m, v| m.min(*v)).floor().max(0.0) as i32;
            let max_x = xs.iter().fold(f32::MIN, |m, v| m.max(*v)).ceil().min(bw as f32 - 1.0) as i32;
            let min_y = ys_.iter().fold(f32::MAX, |m, v| m.min(*v)).floor().max(0.0) as i32;
            let max_y = ys_.iter().fold(f32::MIN, |m, v| m.max(*v)).ceil().min(bh as f32 - 1.0) as i32;
            if min_x > max_x || min_y > max_y {
                continue;
            }

            for y in min_y..=max_y {
                let py = y as f32 + 0.5 - a.1;
                // s and t at the center of pixel x = 0 of this row.
                let qx = 0.5 - a.0;
                let s0 = (qx * e2y - py * e2x) * inv;
                let t0 = (e1x * py - e1y * qx) * inv;
                let (mut lo, mut hi) = (min_x as f32, max_x as f32);
                if !clip_span(s0, dsdx, &mut lo, &mut hi) || !clip_span(t0, dtdx, &mut lo, &mut hi) {
                    continue;
                }
                let (x0, x1) = (lo.ceil() as i32, hi.floor() as i32);
                let row = y as usize * bw;
                for x in x0..=x1 {
                    let xf = x as f32;
                    let s = (s0 + dsdx * xf).clamp(0.0, 1.0);
                    let t = (t0 + dtdx * xf).clamp(0.0, 1.0);
                    let z = z0 + s * dz_s + t * dz_t;
                    let idx = row + x as usize;
                    if z >= depth[idx] {
                        continue;
                    }
                    let tu = u0 + s * du_s + t * du_t;
                    let tv = v0 + s * dv_s + t * dv_t;
                    let ix = (tu.floor() as i32).clamp(0, sw - 1);
                    let iy = (tv.floor() as i32).clamp(0, sh - 1);
                    let ti = (iy * sw + ix) as usize * 4;
                    let texel = &tex[ti..ti + 4];
                    if texel[3] < 8 {
                        continue;
                    }
                    depth[idx] = z;
                    color[idx * 4..idx * 4 + 4].copy_from_slice(texel);
                }
            }
        }
    };

    let legacy = skin.height() * 2 == skin.width();
    for part in &parts_for(model, legacy, t) {
        draw(part, skin);
    }
    if let Some(cape_tex) = cape {
        draw(&cape_part(t), cape_tex);
    }

    let mut out = downsample_aa(&color, bw, out_w as usize, out_h as usize, ss as usize);
    if ANTIALIAS {
        smooth_alpha(&mut out, out_w as usize, out_h as usize);
    }
    RgbaImage::from_raw(out_w, out_h, out).expect("buffer size")
}

/// Narrow `[lo, hi]` to the x where `v + dv·x` is within 0..=1 (with a hair of
/// slack so neighbouring faces meet without cracks). False when nothing is left.
fn clip_span(v: f32, dv: f32, lo: &mut f32, hi: &mut f32) -> bool {
    const SLACK: f32 = 1e-4;
    if dv.abs() < 1e-12 {
        return (-SLACK..=1.0 + SLACK).contains(&v);
    }
    let (x0, x1) = ((-SLACK - v) / dv, (1.0 + SLACK - v) / dv);
    *lo = lo.max(x0.min(x1));
    *hi = hi.min(x0.max(x1));
    *lo <= *hi
}

/// 3×3 box blur on the alpha channel. Cheap silhouette feathering: the opaque
/// interior stays opaque, pixels next to the silhouette pick up partial alpha.
/// Colours are untouched, so texel boundaries inside the model don't blur.
pub(crate) fn smooth_alpha(buf: &mut [u8], w: usize, h: usize) {
    if w < 3 || h < 3 {
        return;
    }
    // Separable: horizontal 3-sums first, then 3 rows of those.
    let mut row_sums = vec![0u16; w * h];
    for y in 0..h {
        let r = y * w;
        for x in 1..w - 1 {
            let a = |x: usize| buf[(r + x) * 4 + 3] as u16;
            row_sums[r + x] = a(x - 1) + a(x) + a(x + 1);
        }
    }
    for y in 1..h - 1 {
        let (r0, r1, r2) = ((y - 1) * w, y * w, (y + 1) * w);
        for x in 1..w - 1 {
            let sum = row_sums[r0 + x] + row_sums[r1 + x] + row_sums[r2 + x];
            buf[(r1 + x) * 4 + 3] = (sum / 9) as u8;
        }
    }
}

/// Box-downsample from `ss×` resolution, blending only alpha. Colour comes from
/// the first covered sample so internal texel boundaries stay crisp; only the
/// silhouette gets anti-aliased. With `ss == 1` this is a straight copy.
pub(crate) fn downsample_aa(src: &[u8], src_w: usize, out_w: usize, out_h: usize, ss: usize) -> Vec<u8> {
    if ss == 1 {
        return src.to_vec();
    }
    let mut out = vec![0u8; out_w * out_h * 4];
    let n = (ss * ss) as u32;
    for y in 0..out_h {
        for x in 0..out_w {
            let mut alpha_sum = 0u32;
            let mut rgb: Option<[u8; 3]> = None;
            for dy in 0..ss {
                let row = (y * ss + dy) * src_w;
                for dx in 0..ss {
                    let i = (row + x * ss + dx) * 4;
                    let p = &src[i..i + 4];
                    alpha_sum += p[3] as u32;
                    if rgb.is_none() && p[3] > 0 {
                        rgb = Some([p[0], p[1], p[2]]);
                    }
                }
            }
            if let Some([r, g, b]) = rgb {
                let o = (y * out_w + x) * 4;
                out[o..o + 4].copy_from_slice(&[r, g, b, (alpha_sum / n) as u8]);
            }
        }
    }
    out
}

#[cfg(test)]
mod bench {
    /// `SKIN_BENCH=path/to/skin.png cargo test --profile fast time_rasterize -- --nocapture`
    #[test]
    fn time_rasterize() {
        let Ok(path) = std::env::var("SKIN_BENCH") else { return };
        let skin = image::open(path).unwrap().to_rgba8();
        for scale in [1.0, 2.0] {
            let n = 30;
            let start = std::time::Instant::now();
            for i in 0..n {
                std::hint::black_box(super::rasterize(&skin, Some(&skin), super::Model::Classic, i as f32 * 0.1, 0.1, i as f32, scale));
            }
            eprintln!("scale {scale}: {:.2} ms/frame", start.elapsed().as_secs_f64() * 1000.0 / n as f64);
        }
    }
}


