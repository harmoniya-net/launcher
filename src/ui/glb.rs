//! Stage character models: GLB files from the CMS, loaded once and posed per frame.
//!
//! Rules a model follows (see README, "Stage character models"):
//! - Parts whose texture (or material, or image) is named `skin` wear the player's
//!   skin; `cape` wears the player's cape and is hidden without one. Their UVs use the
//!   standard 64×64 skin layout, so any skin resolution fits.
//! - Parts whose material (or texture, or image) is named `accent` are tinted with
//!   the pack's accent color: their texture (or plain white without one) is
//!   multiplied by it, so paint them in grays.
//! - A node whose name (or an ancestor's) ends in `_slim` / `_classic` is shown only
//!   for that arm model.
//! - The animation named `idle` (or ending in `idle`, like Blockbench's
//!   `animation.player.idle`) loops on the selected pack; without one, the first
//!   animation does. `inactive` (or ending in it) is what the packs on either
//!   side show, usually a still pose (one key); without it they play `idle` too.
//! - The model faces −Z (Blockbench's front), its right side on +X.
//! - A camera in the file (the first one in the scene) is what the stage looks
//!   through: its place, angle and zoom (orthographic `ymag` or perspective `yfov`),
//!   animated with the rest if its node is. Without one the stage frames the
//!   default player's box (feet at the origin, on the bottom edge, turned a
//!   little), so a model is shown as built: a standard player always looks the
//!   same size; past the room the stage leaves around the box
//!   (`model_render::canvas`) it is cut.
//!
//! Supported: meshes, node hierarchies, node animation (translation, rotation, scale;
//! step, linear and cubic-spline keys), skinned meshes and a camera. Ignored: PBR
//! lighting, morph targets, lights.

use std::collections::HashMap;

use anyhow::{Context as _, bail};
use gltf::animation::util::ReadOutputs;
use gltf::animation::{Interpolation, Property};

use crate::ui::model_render::Mips;

/// A model with more triangles than this is refused (it would render too slowly).
pub const MAX_TRIANGLES: usize = 20_000;
/// Largest embedded texture side.
pub const MAX_TEXTURE: u32 = 4096;

pub type Mat4 = [f32; 16];

pub const IDENTITY: Mat4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

/// Column-major product `a · b`.
pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    out
}

/// Inverse of a transform made of translation, rotation and scale (no projection).
pub fn invert_affine(m: &Mat4) -> Option<Mat4> {
    let a = |r: usize, c: usize| m[c * 4 + r];
    let det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1)) - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0));
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    // Rows of the inverse 3×3 (adjugate / det).
    let i = [
        [
            (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1)) * inv,
            (a(0, 2) * a(2, 1) - a(0, 1) * a(2, 2)) * inv,
            (a(0, 1) * a(1, 2) - a(0, 2) * a(1, 1)) * inv,
        ],
        [
            (a(1, 2) * a(2, 0) - a(1, 0) * a(2, 2)) * inv,
            (a(0, 0) * a(2, 2) - a(0, 2) * a(2, 0)) * inv,
            (a(0, 2) * a(1, 0) - a(0, 0) * a(1, 2)) * inv,
        ],
        [
            (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0)) * inv,
            (a(0, 1) * a(2, 0) - a(0, 0) * a(2, 1)) * inv,
            (a(0, 0) * a(1, 1) - a(0, 1) * a(1, 0)) * inv,
        ],
    ];
    let t = [a(0, 3), a(1, 3), a(2, 3)];
    let mut out = IDENTITY;
    for r in 0..3 {
        for c in 0..3 {
            out[c * 4 + r] = i[r][c];
        }
        out[12 + r] = -(i[r][0] * t[0] + i[r][1] * t[1] + i[r][2] * t[2]);
    }
    Some(out)
}

pub fn transform(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

fn trs(t: [f32; 3], r: [f32; 4], s: [f32; 3]) -> Mat4 {
    let [x, y, z, w] = r;
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz, wx, wy, wz) = (x * y, x * z, y * z, w * x, w * y, w * z);
    [
        (1. - 2. * (yy + zz)) * s[0],
        2. * (xy + wz) * s[0],
        2. * (xz - wy) * s[0],
        0.,
        2. * (xy - wz) * s[1],
        (1. - 2. * (xx + zz)) * s[1],
        2. * (yz + wx) * s[1],
        0.,
        2. * (xz + wy) * s[2],
        2. * (yz - wx) * s[2],
        (1. - 2. * (xx + yy)) * s[2],
        0.,
        t[0],
        t[1],
        t[2],
        1.,
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variant {
    Both,
    Classic,
    Slim,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Texture {
    None,
    Skin,
    Cape,
    /// Index into [`Scene::images`].
    Own(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Alpha {
    Opaque,
    Mask(f32),
    Blend,
}

pub struct Material {
    pub texture: Texture,
    pub color: [f32; 4],
    /// Named `accent` (the material, its texture or image): tinted with the
    /// pack's accent color.
    pub accent: bool,
    pub alpha: Alpha,
    pub double_sided: bool,
}

impl Material {
    const DEFAULT: Material =
        Material { texture: Texture::None, color: [1.0; 4], accent: false, alpha: Alpha::Opaque, double_sided: false };
}

pub struct Primitive {
    pub material: Option<usize>,
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Skinned meshes: four joints (into the node's skin) and weights per vertex.
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
}

pub struct Node {
    pub parent: Option<usize>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
    pub variant: Variant,
}

pub struct Skin {
    pub joints: Vec<usize>,
    pub inverse_bind: Vec<Mat4>,
}

#[derive(Clone, Copy)]
enum Path {
    Translation,
    Rotation,
    Scale,
}

struct Channel {
    node: usize,
    path: Path,
    interpolation: Interpolation,
    times: Vec<f32>,
    /// One value per key; cubic splines store (in-tangent, value, out-tangent).
    values: Vec<[f32; 4]>,
}

/// The file's camera: its node (the view is that node's world transform; it looks
/// along its −Z with +Y up) and how it projects.
pub struct Camera {
    pub node: usize,
    pub projection: Projection,
}

pub enum Projection {
    /// Half the view's height in model units.
    Orthographic { ymag: f32 },
    /// Vertical field of view (radians) and the near plane.
    Perspective { yfov: f32, znear: f32 },
}

pub struct Clip {
    pub length: f32,
    /// Every key of every channel holds the same value: one pose.
    pub still: bool,
    channels: Vec<Channel>,
}

/// Which of a scene's animations to play.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    Idle,
    Inactive,
}

pub struct Scene {
    pub nodes: Vec<Node>,
    /// Node indices with every parent before its children.
    pub order: Vec<usize>,
    pub meshes: Vec<Vec<Primitive>>,
    pub materials: Vec<Material>,
    pub images: Vec<Mips>,
    pub skins: Vec<Skin>,
    pub idle: Option<Clip>,
    pub inactive: Option<Clip>,
    pub camera: Option<Camera>,
    /// Bounds of the model at rest (both arm models); the default model's are
    /// the stage's frame.
    pub bounds: ([f32; 3], [f32; 3]),
}

fn named(name: Option<&str>, want: &str) -> bool {
    name.is_some_and(|n| {
        let n = n.to_ascii_lowercase();
        let n = n.rsplit_once('.').map_or(n.as_str(), |(stem, ext)| if ext.len() <= 4 { stem } else { n.as_str() });
        n == want
    })
}

fn variant_of(name: Option<&str>) -> Variant {
    let n = name.unwrap_or_default().to_ascii_lowercase();
    if n.ends_with("_slim") {
        Variant::Slim
    } else if n.ends_with("_classic") {
        Variant::Classic
    } else {
        Variant::Both
    }
}

impl Scene {
    pub fn parse(bytes: &[u8]) -> anyhow::Result<Scene> {
        let gltf = gltf::Gltf::from_slice(bytes).context("not a GLB file")?;
        let blob = gltf.blob.as_deref();
        let get = |buffer: gltf::Buffer| match buffer.source() {
            gltf::buffer::Source::Bin => blob,
            gltf::buffer::Source::Uri(_) => None,
        };
        let doc = &gltf.document;

        // Embedded images that a texture of our own uses (skin / cape ones are replaced).
        let mut images = Vec::new();
        let mut image_index = HashMap::new();
        let mut texture_of = |texture: gltf::Texture, material_name: Option<&str>| -> anyhow::Result<Texture> {
            let image = texture.source();
            for (want, kind) in [("skin", Texture::Skin), ("cape", Texture::Cape)] {
                if named(texture.name(), want) || named(material_name, want) || named(image.name(), want) {
                    return Ok(kind);
                }
            }
            if let Some(&i) = image_index.get(&image.index()) {
                return Ok(Texture::Own(i));
            }
            let gltf::image::Source::View { view, .. } = image.source() else {
                bail!("external textures are not supported");
            };
            let data = get(view.buffer()).context("texture data missing")?;
            let data = data.get(view.offset()..view.offset() + view.length()).context("damaged texture")?;
            let decoded = image::load_from_memory(data).context("could not read a texture")?.to_rgba8();
            if decoded.width() > MAX_TEXTURE || decoded.height() > MAX_TEXTURE {
                bail!("texture larger than {MAX_TEXTURE}px");
            }
            images.push(Mips::new(decoded));
            image_index.insert(image.index(), images.len() - 1);
            Ok(Texture::Own(images.len() - 1))
        };

        let mut materials = Vec::new();
        for m in doc.materials() {
            let pbr = m.pbr_metallic_roughness();
            let texture = match pbr.base_color_texture() {
                Some(info) => texture_of(info.texture(), m.name())?,
                None if named(m.name(), "skin") => Texture::Skin,
                None if named(m.name(), "cape") => Texture::Cape,
                None => Texture::None,
            };
            let alpha = match m.alpha_mode() {
                gltf::material::AlphaMode::Opaque => Alpha::Opaque,
                gltf::material::AlphaMode::Mask => Alpha::Mask(m.alpha_cutoff().unwrap_or(0.5)),
                gltf::material::AlphaMode::Blend => Alpha::Blend,
            };
            let accent = named(m.name(), "accent")
                || pbr.base_color_texture().is_some_and(|info| {
                    named(info.texture().name(), "accent") || named(info.texture().source().name(), "accent")
                });
            materials.push(Material {
                texture,
                color: pbr.base_color_factor(),
                accent,
                alpha,
                double_sided: m.double_sided(),
            });
        }

        let mut triangles = 0;
        let mut meshes = Vec::new();
        for mesh in doc.meshes() {
            let mut prims = Vec::new();
            for p in mesh.primitives() {
                if p.mode() != gltf::mesh::Mode::Triangles {
                    continue;
                }
                let reader = p.reader(get);
                let Some(positions) = reader.read_positions() else { continue };
                let positions: Vec<[f32; 3]> = positions.collect();
                let uvs: Vec<[f32; 2]> = match reader.read_tex_coords(0) {
                    Some(uv) => uv.into_f32().collect(),
                    None => vec![[0.0; 2]; positions.len()],
                };
                let indices: Vec<u32> = match reader.read_indices() {
                    Some(i) => i.into_u32().collect(),
                    None => (0..positions.len() as u32).collect(),
                };
                if uvs.len() != positions.len() || indices.iter().any(|&i| i as usize >= positions.len()) {
                    bail!("damaged mesh");
                }
                let joints: Vec<[u16; 4]> = reader.read_joints(0).map(|j| j.into_u16().collect()).unwrap_or_default();
                let weights: Vec<[f32; 4]> =
                    reader.read_weights(0).map(|w| w.into_f32().collect()).unwrap_or_default();
                let skinned = joints.len() == positions.len() && weights.len() == positions.len();
                triangles += indices.len() / 3;
                prims.push(Primitive {
                    material: p.material().index(),
                    positions,
                    uvs,
                    indices,
                    joints: if skinned { joints } else { Vec::new() },
                    weights: if skinned { weights } else { Vec::new() },
                });
            }
            meshes.push(prims);
        }
        if triangles > MAX_TRIANGLES {
            bail!("too many triangles: {triangles} (at most {MAX_TRIANGLES})");
        }

        let mut nodes: Vec<Node> = doc
            .nodes()
            .map(|n| {
                let (translation, rotation, scale) = n.transform().decomposed();
                Node {
                    parent: None,
                    translation,
                    rotation,
                    scale,
                    mesh: n.mesh().map(|m| m.index()),
                    skin: n.skin().map(|s| s.index()),
                    variant: variant_of(n.name()),
                }
            })
            .collect();
        for n in doc.nodes() {
            for child in n.children() {
                nodes[child.index()].parent = Some(n.index());
            }
        }
        // Parents first; only nodes of the shown scene.
        let roots: Vec<usize> = match doc.default_scene().or_else(|| doc.scenes().next()) {
            Some(scene) => scene.nodes().map(|n| n.index()).collect(),
            None => (0..nodes.len()).filter(|&i| nodes[i].parent.is_none()).collect(),
        };
        let mut order = Vec::new();
        let mut stack: Vec<usize> = roots.into_iter().rev().collect();
        let children: Vec<Vec<usize>> = doc.nodes().map(|n| n.children().map(|c| c.index()).collect()).collect();
        while let Some(i) = stack.pop() {
            if order.contains(&i) {
                bail!("node cycle");
            }
            order.push(i);
            stack.extend(children[i].iter().rev());
        }
        // A suffix on a group applies to everything under it.
        for &i in &order {
            if nodes[i].variant == Variant::Both {
                if let Some(p) = nodes[i].parent {
                    nodes[i].variant = nodes[p].variant;
                }
            }
        }

        let skins = doc
            .skins()
            .map(|s| {
                let joints: Vec<usize> = s.joints().map(|j| j.index()).collect();
                let inverse_bind = s
                    .reader(get)
                    .read_inverse_bind_matrices()
                    .map(|m| m.map(|c| std::array::from_fn(|i| c[i / 4][i % 4])).collect())
                    .unwrap_or_else(|| vec![IDENTITY; joints.len()]);
                Skin { joints, inverse_bind }
            })
            .collect();

        let ends = |a: &gltf::Animation, suffix: &str| a.name().is_some_and(|n| n.to_ascii_lowercase().ends_with(suffix));
        let idle_anim = doc
            .animations()
            .find(|a| ends(a, "idle"))
            .or_else(|| doc.animations().find(|a| !ends(a, "inactive")));
        let inactive_anim = doc.animations().find(|a| ends(a, "inactive"));
        let load = |a: gltf::Animation| {
            let mut channels = Vec::new();
            let mut length = 0.0f32;
            for ch in a.channels() {
                let path = match ch.target().property() {
                    Property::Translation => Path::Translation,
                    Property::Rotation => Path::Rotation,
                    Property::Scale => Path::Scale,
                    Property::MorphTargetWeights => continue,
                };
                let reader = ch.reader(get);
                let (Some(times), Some(outputs)) = (reader.read_inputs(), reader.read_outputs()) else { continue };
                let times: Vec<f32> = times.collect();
                let values: Vec<[f32; 4]> = match outputs {
                    ReadOutputs::Translations(v) | ReadOutputs::Scales(v) => v.map(|[x, y, z]| [x, y, z, 0.0]).collect(),
                    ReadOutputs::Rotations(v) => v.into_f32().collect(),
                    ReadOutputs::MorphTargetWeights(_) => continue,
                };
                let interpolation = ch.sampler().interpolation();
                let per_key = if interpolation == Interpolation::CubicSpline { 3 } else { 1 };
                if times.is_empty() || values.len() != times.len() * per_key {
                    continue;
                }
                length = length.max(*times.last().unwrap());
                channels.push(Channel { node: ch.target().node().index(), path, interpolation, times, values });
            }
            let still = channels.iter().all(|c| {
                let first = c.values.first().copied().unwrap_or_default();
                c.values.iter().all(|v| v.iter().zip(first).all(|(a, b)| (a - b).abs() < 1e-5))
            });
            Clip { length, still, channels }
        };
        let idle = idle_anim.map(load);
        let inactive = inactive_anim.map(load);

        let camera = order.iter().find_map(|&i| {
            let camera = doc.nodes().nth(i)?.camera()?;
            let projection = match camera.projection() {
                gltf::camera::Projection::Orthographic(o) => Projection::Orthographic { ymag: o.ymag().abs() },
                gltf::camera::Projection::Perspective(p) => {
                    Projection::Perspective { yfov: p.yfov(), znear: p.znear().max(1e-4) }
                }
            };
            let usable = match projection {
                Projection::Orthographic { ymag } => ymag > 0.0,
                Projection::Perspective { yfov, .. } => yfov > 0.0 && yfov < std::f32::consts::PI,
            };
            usable.then_some(Camera { node: i, projection })
        });

        let mut scene =
            Scene {
            nodes,
            order,
            meshes,
            materials,
            images,
            skins,
            idle,
            inactive,
            camera,
            bounds: ([0.0; 3], [0.0; 3]),
        };
        scene.bounds = scene.rest_bounds();
        Ok(scene)
    }

    pub fn material(&self, index: Option<usize>) -> &Material {
        index.and_then(|i| self.materials.get(i)).unwrap_or(&Material::DEFAULT)
    }

    /// A track's clip (`inactive` falls back to `idle`).
    pub fn track(&self, track: Track) -> Option<&Clip> {
        match track {
            Track::Idle => self.idle.as_ref(),
            Track::Inactive => self.inactive.as_ref().or(self.idle.as_ref()),
        }
    }

    /// Whether a track never changes (no clip, or a single pose), so one frame
    /// of it is enough.
    pub fn is_still(&self, track: Track) -> bool {
        self.track(track).is_none_or(|c| c.still)
    }

    /// Local (translation, rotation, scale) of every node `t` seconds into a
    /// looping track.
    fn locals(&self, track: Track, t: f32) -> Vec<([f32; 3], [f32; 4], [f32; 3])> {
        let mut local: Vec<_> = self.nodes.iter().map(|n| (n.translation, n.rotation, n.scale)).collect();
        if let Some(clip) = self.track(track) {
            let t = if clip.length > 0.0 { t.rem_euclid(clip.length) } else { 0.0 };
            for ch in &clip.channels {
                let v = sample(ch, t);
                let l = &mut local[ch.node];
                match ch.path {
                    Path::Translation => l.0 = [v[0], v[1], v[2]],
                    Path::Rotation => l.1 = normalize(v),
                    Path::Scale => l.2 = [v[0], v[1], v[2]],
                }
            }
        }
        local
    }

    /// World matrix of every node `t` seconds into a track.
    pub fn pose(&self, track: Track, t: f32) -> Vec<Mat4> {
        let local = self.locals(track, t);
        let mut world = vec![IDENTITY; self.nodes.len()];
        for &i in &self.order {
            let (t, r, s) = local[i];
            let m = trs(t, r, s);
            world[i] = match self.nodes[i].parent {
                Some(p) => mul(&world[p], &m),
                None => m,
            };
        }
        world
    }

    /// Joint matrices of a skin for a pose: `world(joint) · inverse_bind`.
    pub fn joint_matrices(&self, skin: usize, world: &[Mat4]) -> Vec<Mat4> {
        let s = &self.skins[skin];
        s.joints.iter().zip(&s.inverse_bind).map(|(&j, ibm)| mul(&world[j], ibm)).collect()
    }

    /// Positions of a primitive in model space for a pose.
    pub fn place(&self, node: usize, prim: &Primitive, world: &[Mat4], joints: Option<&[Mat4]>) -> Vec<[f32; 3]> {
        match joints {
            Some(joints) if !prim.joints.is_empty() => prim
                .positions
                .iter()
                .zip(prim.joints.iter().zip(&prim.weights))
                .map(|(&p, (j, w))| {
                    let mut out = [0.0; 3];
                    for k in 0..4 {
                        if w[k] == 0.0 {
                            continue;
                        }
                        let Some(m) = joints.get(j[k] as usize) else { continue };
                        let q = transform(m, p);
                        for a in 0..3 {
                            out[a] += q[a] * w[k];
                        }
                    }
                    out
                })
                .collect(),
            _ => prim.positions.iter().map(|&p| transform(&world[node], p)).collect(),
        }
    }

    fn rest_bounds(&self) -> ([f32; 3], [f32; 3]) {
        let world = self.pose_rest();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for &i in &self.order {
            let Some(mesh) = self.nodes[i].mesh else { continue };
            let joints = self.nodes[i].skin.map(|s| self.joint_matrices(s, &world));
            for prim in &self.meshes[mesh] {
                for p in self.place(i, prim, &world, joints.as_deref()) {
                    for a in 0..3 {
                        lo[a] = lo[a].min(p[a]);
                        hi[a] = hi[a].max(p[a]);
                    }
                }
            }
        }
        if lo[0] > hi[0] { ([0.0; 3], [0.0; 3]) } else { (lo, hi) }
    }

    fn pose_rest(&self) -> Vec<Mat4> {
        let mut world = vec![IDENTITY; self.nodes.len()];
        for &i in &self.order {
            let n = &self.nodes[i];
            let m = trs(n.translation, n.rotation, n.scale);
            world[i] = match n.parent {
                Some(p) => mul(&world[p], &m),
                None => m,
            };
        }
        world
    }
}

fn normalize(q: [f32; 4]) -> [f32; 4] {
    let len = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if len > 0.0 { q.map(|v| v / len) } else { [0.0, 0.0, 0.0, 1.0] }
}

fn sample(ch: &Channel, t: f32) -> [f32; 4] {
    let cubic = ch.interpolation == Interpolation::CubicSpline;
    let value = |k: usize| if cubic { ch.values[k * 3 + 1] } else { ch.values[k] };
    let n = ch.times.len();
    if t <= ch.times[0] {
        return value(0);
    }
    if t >= ch.times[n - 1] {
        return value(n - 1);
    }
    let k = ch.times.partition_point(|&x| x <= t) - 1;
    let (t0, t1) = (ch.times[k], ch.times[k + 1]);
    let dt = t1 - t0;
    let s = if dt > 0.0 { (t - t0) / dt } else { 0.0 };
    let rotation = matches!(ch.path, Path::Rotation);
    match ch.interpolation {
        Interpolation::Step => value(k),
        Interpolation::Linear if rotation => slerp(value(k), value(k + 1), s),
        Interpolation::Linear => lerp4(value(k), value(k + 1), s),
        Interpolation::CubicSpline => {
            let (p0, m0) = (ch.values[k * 3 + 1], ch.values[k * 3 + 2]);
            let (p1, m1) = (ch.values[(k + 1) * 3 + 1], ch.values[(k + 1) * 3]);
            let (s2, s3) = (s * s, s * s * s);
            let (h00, h10, h01, h11) = (2. * s3 - 3. * s2 + 1., s3 - 2. * s2 + s, -2. * s3 + 3. * s2, s3 - s2);
            std::array::from_fn(|i| h00 * p0[i] + h10 * dt * m0[i] + h01 * p1[i] + h11 * dt * m1[i])
        }
    }
}

fn lerp4(a: [f32; 4], b: [f32; 4], s: f32) -> [f32; 4] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * s)
}

fn slerp(a: [f32; 4], mut b: [f32; 4], s: f32) -> [f32; 4] {
    let mut dot: f32 = (0..4).map(|i| a[i] * b[i]).sum();
    if dot < 0.0 {
        b = b.map(|v| -v);
        dot = -dot;
    }
    if dot > 0.9995 {
        return normalize(lerp4(a, b, s));
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let (wa, wb) = (((1.0 - s) * theta).sin() / theta.sin(), (s * theta).sin() / theta.sin());
    std::array::from_fn(|i| a[i] * wa + b[i] * wb)
}

/// The built-in model, used when a pack has none or its model fails to load.
pub const DEFAULT_MODEL: &[u8] = include_bytes!("../../assets/models/player.glb");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_model_follows_the_rules() {
        let scene = Scene::parse(DEFAULT_MODEL).unwrap();
        assert!(scene.materials.iter().any(|m| m.texture == Texture::Skin));
        // Everything wears the player's skin (the sword with its own texture is gone).
        assert!(scene.materials.iter().all(|m| m.texture == Texture::Skin));
        assert!(scene.nodes.iter().any(|n| n.variant == Variant::Slim));
        assert!(scene.nodes.iter().any(|n| n.variant == Variant::Classic));
        assert!(scene.idle.as_ref().is_some_and(|c| c.length > 1.0));
        assert!(scene.is_still(Track::Inactive) && !scene.is_still(Track::Idle));
        // A Minecraft player is 32 px = 2 units tall; at rest the feet are at y=0.
        let (lo, hi) = scene.bounds;
        assert!(lo[1].abs() < 0.05 && (hi[1] - 2.0).abs() < 0.1, "{lo:?} {hi:?}");
    }
}
