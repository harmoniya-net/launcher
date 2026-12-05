//! The stage characters: each pack's GLB model (from the CMS) wearing the player's
//! skin, animated. Models are downloaded on a background thread and kept on disk;
//! frames are rendered on a background thread, one at a time per slot, and the UI
//! paints the last finished one.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use gpui::{AppContext as _, Context, RenderImage};
use image::{Frame, RgbaImage};

use crate::ui::glb::{DEFAULT_MODEL, Scene, Track};
use crate::ui::model_render::{self, Look, Mips, View};
use crate::ui::skin_render::Model;

/// `LAUNCHER_TEST_MODEL` (a URL or a file path) replaces every pack's model, to try
/// a model before it is in the CMS.
pub fn model_url(pack_url: &str) -> String {
    static OVERRIDE: LazyLock<Option<String>> = LazyLock::new(|| {
        let v = std::env::var("LAUNCHER_TEST_MODEL").ok().filter(|v| !v.is_empty())?;
        let path = std::path::Path::new(&v);
        Some(if path.exists() { path.canonicalize().map_or(v.clone(), |p| p.display().to_string()) } else { v })
    });
    OVERRIDE.as_deref().unwrap_or(pack_url).to_string()
}

/// Gray of the side packs' silhouettes (faces facing up are this, the rest darker).
const SILHOUETTE: f32 = 44.0;

/// Largest model file accepted.
const MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Shown while no skin is saved.
const DEFAULT_SKIN: &[u8] = include_bytes!("../../assets/models/default_skin.png");

static DEFAULT_SCENE: LazyLock<Arc<Scene>> =
    LazyLock::new(|| Arc::new(Scene::parse(DEFAULT_MODEL).expect("built-in model")));

/// What the player wears, as the skin editor has it saved: skin and cape hashes and
/// the arm model. A change means the look is rebuilt.
pub type LookKey = (Option<u64>, Model, Option<u64>);

enum ModelState {
    Loading,
    Ready(Arc<Scene>),
    Failed,
}

/// A finished frame and where the slot is in it (logical pixels; see `model_render::Rendered`).
#[derive(Clone)]
pub struct StageImage {
    pub image: Arc<RenderImage>,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    /// The model it shows.
    url: String,
}

#[derive(Default)]
struct Slot {
    image: Option<StageImage>,
    busy: bool,
    last_t: f32,
    /// The room around the slot the last frame of this model, size and scale had:
    /// it only grows, so the image stays put (see `model_render::render`).
    room: [usize; 4],
    /// What `room` is for: the model (as loaded) and look, by address, and the
    /// size and scale.
    room_for: Option<(usize, usize, u32, u32, u32)>,
    /// What the last frame was rendered for: model url, size, scale, yaw.
    key: Option<(String, u32, u32, u32, u32, u32)>,
}

pub struct Stage {
    models: HashMap<String, ModelState>,
    look: Option<Arc<Look>>,
    look_key: Option<LookKey>,
    look_busy: bool,
    slots: HashMap<String, Slot>,
    retired: Vec<Arc<RenderImage>>,
    /// `model_render::reach` per model, look, size, scale and track (`room_for` and
    /// whether it's `Idle`), so coming back to a pack doesn't work it out again.
    reaches: HashMap<((usize, usize, u32, u32, u32), bool), [usize; 4]>,
}

/// Where the stage frame comes from.
pub struct Shot<'a> {
    pub slot: &'a str,
    /// Model URL; empty for the built-in model.
    pub url: &'a str,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub yaw: f32,
    /// `Idle` for the selected pack, `Inactive` (drawn as a shaded silhouette) for
    /// the ones beside it.
    pub track: Track,
    /// The pack's accent color, for the model's `accent` parts.
    pub color: u32,
    pub t: f32,
    pub fps: f32,
}

impl Stage {
    pub fn new() -> Stage {
        Stage {
            models: HashMap::new(),
            look: None,
            look_key: None,
            look_busy: false,
            slots: HashMap::new(),
            retired: Vec::new(),
            reaches: HashMap::new(),
        }
    }

    /// Images replaced since the last call, for `Window::drop_image`.
    pub fn take_retired(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.retired)
    }

    /// Whether the saved skin, cape or arm model changed since the look was built.
    pub fn wants_look(&self, key: LookKey) -> bool {
        self.look_key != Some(key) && !self.look_busy
    }

    /// Rebuild the look (skin conversion and halved copies) in the background.
    pub fn set_look(&mut self, key: LookKey, skin: Option<RgbaImage>, cape: Option<RgbaImage>, cx: &mut Context<Self>) {
        self.look_busy = true;
        cx.spawn(async move |this, cx| {
            let look = cx
                .background_spawn(async move {
                    let skin = skin.unwrap_or_else(|| image::load_from_memory(DEFAULT_SKIN).unwrap().to_rgba8());
                    Look {
                        skin: Arc::new(Mips::skin(&skin)),
                        cape: cape.map(|c| Arc::new(Mips::new(c))),
                        slim: key.1 == Model::Slim,
                        flat: None,
                        accent: None,
                    }
                })
                .await;
            this.update(cx, |this, _| {
                this.look = Some(Arc::new(look));
                this.look_key = Some(key);
                this.look_busy = false;
                this.reaches.clear();
                // Redraw every slot with the new look.
                for slot in this.slots.values_mut() {
                    slot.key = None;
                }
            })
            .ok();
        })
        .detach();
    }

    /// The last finished frame for a slot, starting the next one when due.
    pub fn frame(&mut self, shot: Shot, cx: &mut Context<Self>) -> Option<StageImage> {
        let scene = self.scene(shot.url, cx);
        let look = self.look.clone()?;
        let slot = self.slots.entry(shot.slot.to_string()).or_default();
        let key = (
            shot.url.to_string(),
            shot.width.to_bits(),
            shot.height.to_bits(),
            shot.scale.to_bits(),
            shot.yaw.to_bits(),
            shot.color,
        );
        // A still pose is drawn once (again only when the model, look or size changes).
        let moving = !scene.is_still(shot.track) && (shot.t - slot.last_t).abs() >= 1.0 / shot.fps;
        let due = slot.key.as_ref() != Some(&key) || moving;
        if due && !slot.busy {
            slot.busy = true;
            slot.last_t = shot.t;
            slot.key = Some(key);
            let view = View { yaw: shot.yaw, pitch: 0.12, width: shot.width, height: shot.height, scale: shot.scale };
            let (track, t, color, name) = (shot.track, shot.t, shot.color, shot.slot.to_string());
            let url = shot.url.to_string();
            let room_for = Some((
                Arc::as_ptr(&scene) as usize,
                Arc::as_ptr(&look) as usize,
                shot.width.to_bits(),
                shot.height.to_bits(),
                shot.scale.to_bits(),
            ));
            // A new model (also the downloaded one replacing the built-in stand-in),
            // look, size or scale: its room is worked out for the whole animation
            // before the first frame (see `model_render::reach`).
            let reach_key = room_for.map(|k| (k, track == Track::Idle));
            let mut fresh = slot.room_for != room_for;
            if fresh {
                slot.room_for = room_for;
                slot.room = [0; 4];
                if let Some(known) = reach_key.and_then(|k| self.reaches.get(&k)) {
                    slot.room = *known;
                    fresh = false;
                }
            }
            let room = slot.room;
            cx.spawn(async move |this, cx| {
                let frame = cx
                    .background_spawn(async move {
                        // The packs beside the selected one stand as shaded silhouettes
                        // (their `accent` parts keep the pack's color).
                        let flat = (track == Track::Inactive).then_some(SILHOUETTE);
                        let look = Arc::new(Look { flat, accent: Some(color), ..Look::clone(&look) });
                        let room = if fresh { model_render::reach(&scene, &look, track, &view) } else { room };
                        model_render::render(&scene, &look, track, t, &view, room)
                    })
                    .await;
                this.update(cx, |this, _| {
                    let image = StageImage {
                        image: Arc::new(RenderImage::new(vec![Frame::new(frame.image)])),
                        left: frame.left,
                        top: frame.top,
                        width: frame.width,
                        height: frame.height,
                        url,
                    };
                    if let Some(slot) = this.slots.get_mut(&name) {
                        slot.busy = false;
                        if slot.room_for == room_for {
                            slot.room = frame.room;
                            if let (true, Some(k)) = (fresh, reach_key) {
                                this.reaches.insert(k, frame.room);
                            }
                        }
                        if let Some(old) = slot.image.replace(image) {
                            this.retired.push(old.image);
                        }
                    }
                })
                .ok();
            })
            .detach();
        }
        // Another model's frame (the pack before a switch) isn't shown in the meantime:
        // the slot stays empty until its own is drawn.
        slot.image.clone().filter(|image| image.url == shot.url)
    }

    /// The model at `url`, starting its download on first ask; the built-in model
    /// meanwhile and if it fails.
    fn scene(&mut self, url: &str, cx: &mut Context<Self>) -> Arc<Scene> {
        if url.is_empty() {
            return DEFAULT_SCENE.clone();
        }
        match self.models.get(url) {
            Some(ModelState::Ready(scene)) => return scene.clone(),
            Some(_) => return DEFAULT_SCENE.clone(),
            None => {}
        }
        self.models.insert(url.to_string(), ModelState::Loading);
        let url = url.to_string();
        cx.spawn(async move |this, cx| {
            // The cached copy first (instant), then the server's, if it differs.
            let cached = cx.background_spawn({
                let url = url.clone();
                async move { cache_path(&url).and_then(|p| std::fs::read(p).ok()) }
            });
            let cached = cached.await;
            if let Some(bytes) = &cached {
                let bytes = bytes.clone();
                if let Ok(scene) = cx.background_spawn(async move { Scene::parse(&bytes) }).await {
                    this.update(cx, |this, _| this.ready(&url, scene)).ok();
                }
            }
            let fresh = cx.background_spawn({
                let url = url.clone();
                async move {
                    let bytes = fetch(&url)?;
                    let scene = Scene::parse(&bytes)?;
                    Ok::<_, anyhow::Error>((bytes, scene))
                }
            });
            match fresh.await {
                Ok((bytes, scene)) => {
                    if cached.as_ref() != Some(&bytes) {
                        if let Some(path) = cache_path(&url) {
                            let _ = std::fs::create_dir_all(path.parent().unwrap());
                            let _ = std::fs::write(path, &bytes);
                        }
                        this.update(cx, |this, _| this.ready(&url, scene)).ok();
                    }
                }
                Err(e) => {
                    tracing::warn!("failed to load stage model {url}: {e:#}");
                    if cached.is_none() {
                        this.update(cx, |this, _| {
                            this.models.insert(url.clone(), ModelState::Failed);
                        })
                        .ok();
                    }
                }
            }
        })
        .detach();
        DEFAULT_SCENE.clone()
    }

    fn ready(&mut self, url: &str, scene: Scene) {
        self.models.insert(url.to_string(), ModelState::Ready(Arc::new(scene)));
        for slot in self.slots.values_mut() {
            if slot.key.as_ref().is_some_and(|k| k.0 == url) {
                slot.key = None;
            }
        }
    }
}

fn cache_path(url: &str) -> Option<PathBuf> {
    Some(crate::ui::paths::data_dir()?.join("models").join(format!("{:016x}.glb", crate::ui::skin_history::hash(url.as_bytes()))))
}

/// http(s) URL or a local path (for testing).
fn fetch(url: &str) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if url.starts_with("http://") || url.starts_with("https://") {
        bytes = harmoniya_api::http::get_bytes_blocking(url, MAX_BYTES)?;
    } else {
        let path = url.strip_prefix("file://").unwrap_or(url);
        std::fs::File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    }
    if bytes.len() as u64 > MAX_BYTES {
        anyhow::bail!("larger than {} MB", MAX_BYTES / 1024 / 1024);
    }
    Ok(bytes)
}
