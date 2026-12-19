//! Skin modal: skin / cape files, arm model, save and reset, drag-to-rotate 3D
//! preview, as a dialog over the main screen.
//!
//! The preview is a software rasterizer (`skin_render`), run on a background thread
//! one frame at a time; the UI paints the last finished frame. The current skin and
//! cape are the account's (bifrost, `AppState::skin_profile`); "save" uploads the
//! changes and adds them to a local history (`skin_history`), shown on the left
//! (with a skins / capes switch) so they can be reused.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, DispatchPhase, FocusHandle, FontWeight, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, PathPromptOptions, Pixels, Point, Render,
    RenderImage, SharedString, Styled, Task, Window, div, img, prelude::*, px, svg,
};
use image::{Frame, RgbaImage};

use gpui::Entity;
use harmoniya_api::services::yggdrasil::{self, SkinModel};

use crate::i18n;
use crate::state::AppState;
use crate::ui::modal::{self, Fade};
use crate::ui::skin_history::{self, Kind, Stored};
use crate::ui::skin_render::{self, Model};
use crate::ui::{MONO, hex, hexa};

const PANEL_W: f32 = 1000.;
const PANEL_H: f32 = 580.;
const PREVIEW_W: f32 = 340.;
/// Saved skins on the left and the form on the right share what the preview leaves.
const SIDE_W: f32 = (PANEL_W - PREVIEW_W) / 2.;
const HISTORY_W: f32 = SIDE_W;
/// History tile, three per row (16px side padding, 8px gaps): the character at
/// 64×110 (the render's 168×290 scaled down).
const TILE_W: f32 = (SIDE_W - 32. - 16.) / 3.;
const THUMB_W: f32 = 64.;
const THUMB_H: f32 = 110.;
/// Cape tile image: the 10×16 cape face at 5px per texel.
const CAPE_W: f32 = 50.;
const CAPE_H: f32 = 80.;
const ZINC_400: u32 = 0xa1a1aa;
const ZINC_500: u32 = 0x71717a;
const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;
const RED: u32 = 0xef4444;
const GREEN: u32 = 0x10b981;

/// Rendered frame size in logical px (the rasterizer's fixed output).
const VIEW_W: f32 = skin_render::WIDTH as f32;
const VIEW_H: f32 = skin_render::HEIGHT as f32;
const DRAG_YAW_PER_PX: f32 = 0.01;
const DRAG_PITCH_PER_PX: f32 = 0.006;
const PITCH_LIMIT: f32 = 0.6;
/// After a drag the model keeps spinning and slows down: velocity is multiplied by
/// e^(-FRICTION·s), so it loses ~95% of its speed in about 0.75s.
const FRICTION: f32 = 4.0;
/// A release this long after the last mouse move means the cursor was held still.
const RELEASE_STILL_S: f32 = 0.08;
/// A frame rasterizes in ~3ms at 2× scale, so the preview keeps up with the display.
const IDLE_FPS: f32 = 60.0;
/// Largest accepted texture side: HD skins and capes, or the classic 64px.
const MAX_SIDE_HD: u32 = 2048;
const MAX_SIDE: u32 = 64;

#[derive(Clone)]
struct Texture {
    name: String,
    hash: u64,
    bytes: Arc<Vec<u8>>,
    image: RgbaImage,
}

/// A previously saved skin or cape: its texture, arm model (skins) and a small static render.
struct HistoryEntry {
    texture: Texture,
    model: Model,
    thumb: Option<Arc<RenderImage>>,
}


pub struct SkinEditor {
    state: Entity<AppState>,
    /// Accent: the selected pack's color.
    pub color: u32,
    /// The account's skin profile the saved textures were loaded from.
    loaded_profile: Option<(Option<String>, Option<String>, SkinModel)>,
    /// An upload or reset is running.
    saving: bool,
    focus: FocusHandle,
    visible: Fade,

    saved_skin: Option<Texture>,
    saved_cape: Option<Texture>,
    saved_model: Model,
    pending_skin: Option<Texture>,
    pending_cape: Option<Texture>,
    pending_model: Option<Model>,
    /// Message under the save button: (text, Some(ok) / None for neutral).
    status: Option<(SharedString, Option<bool>)>,
    history_scroll: modal::ScrollShades,
    /// Saved skins and capes, newest first, and which list the left column shows.
    skins: Vec<HistoryEntry>,
    capes: Vec<HistoryEntry>,
    tab: Kind,

    yaw: f32,
    pitch: f32,
    drag: Option<(Point<Pixels>, f32, f32)>,
    /// Rotation speed in rad/s (yaw, pitch), measured while dragging and decayed after.
    velocity: (f32, f32),
    /// Last drag sample (when, yaw, pitch), to measure the velocity.
    last_move: Option<(Instant, f32, f32)>,
    /// When the inertia was last applied.
    last_tick: Instant,
    rendered: Option<Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    inflight: Option<Task<()>>,
    dirty: bool,
    start: Instant,
    last_t: f32,
    last_scale: f32,
}

impl SkinEditor {
    pub fn new(state: Entity<AppState>, color: u32, cx: &mut Context<Self>) -> Self {
        let now = Instant::now();
        cx.observe(&state, |this, _, cx| this.sync_profile(cx)).detach();
        cx.spawn(async move |this, cx| {
            let (skins, capes) = cx
                .background_spawn(async move { (load_history(Kind::Skin), load_history(Kind::Cape)) })
                .await;
            this.update(cx, |this, cx| {
                this.skins = skins;
                this.capes = capes;
                this.dirty = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
        let mut this = Self {
            state,
            color,
            loaded_profile: None,
            saving: false,
            focus: cx.focus_handle(),
            visible: Fade::new(),
            saved_skin: None,
            saved_cape: None,
            saved_model: Model::Classic,
            pending_skin: None,
            pending_cape: None,
            pending_model: None,
            status: None,
            history_scroll: modal::ScrollShades::new(),
            skins: Vec::new(),
            capes: Vec::new(),
            tab: Kind::Skin,
            yaw: 0.0,
            pitch: 0.0,
            drag: None,
            velocity: (0.0, 0.0),
            last_move: None,
            last_tick: now,
            rendered: None,
            retired: Vec::new(),
            inflight: None,
            dirty: true,
            start: now,
            last_t: 0.0,
            last_scale: 1.0,
        };
        this.sync_profile(cx);
        this
    }

    /// Load the account's skin and cape when its profile changes (and drop them on
    /// sign-out).
    fn sync_profile(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let profile = match (&state.skin_profile, state.session.signed_in()) {
            (Some(p), true) => Some((p.skin_url.clone(), p.cape_url.clone(), p.skin_model)),
            _ => None,
        };
        if profile == self.loaded_profile {
            return;
        }
        self.loaded_profile = profile.clone();
        let Some((skin_url, cape_url, model)) = profile else {
            self.saved_skin = None;
            self.saved_cape = None;
            self.saved_model = Model::Classic;
            self.dirty = true;
            cx.notify();
            return;
        };
        let wanted = self.loaded_profile.clone();
        cx.spawn(async move |this, cx| {
            let (skin, cape) = cx
                .background_spawn(async move {
                    let get = |url: Option<String>, name: &str| {
                        let bytes = harmoniya_api::http::get_bytes_blocking(&url?, 16 * 1024 * 1024)
                            .map_err(|e| tracing::warn!("failed to download the account's {name}: {e:#}"))
                            .ok()?;
                        texture(name.to_string(), bytes).ok()
                    };
                    (get(skin_url, "skin"), get(cape_url, "cape"))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.loaded_profile != wanted {
                    return;
                }
                this.saved_skin = skin;
                this.saved_cape = cape;
                this.saved_model = from_skin_model(model);
                this.dirty = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.visible.set(true);
        window.focus(&self.focus);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.visible.set(false);
        self.drag = None;
        cx.notify();
    }

    fn model(&self) -> Model {
        self.pending_model.unwrap_or(self.saved_model)
    }

    fn skin(&self) -> Option<&Texture> {
        self.pending_skin.as_ref().or(self.saved_skin.as_ref())
    }

    fn cape(&self) -> Option<&Texture> {
        self.pending_cape.as_ref().or(self.saved_cape.as_ref())
    }

    /// What the stage characters wear: the saved skin, cape and arm model, as hashes.
    pub fn look_key(&self) -> crate::ui::stage::LookKey {
        (self.saved_skin.as_ref().map(|s| s.hash), self.saved_model, self.saved_cape.as_ref().map(|c| c.hash))
    }

    /// The saved skin and cape images (clones; read only when [`Self::look_key`] changes).
    pub fn look(&self) -> (Option<RgbaImage>, Option<RgbaImage>) {
        (self.saved_skin.as_ref().map(|s| s.image.clone()), self.saved_cape.as_ref().map(|c| c.image.clone()))
    }

    fn has_changes(&self) -> bool {
        self.pending_skin.is_some()
            || self.pending_cape.is_some()
            || self.pending_model.is_some_and(|m| m != self.saved_model)
    }

    fn set_model(&mut self, model: Model, cx: &mut Context<Self>) {
        self.pending_model = Some(model);
        self.dirty = true;
        cx.notify();
    }

    /// Whether the player may upload this kind, and the largest side allowed. While
    /// permissions load, uploading counts as allowed (the server checks anyway).
    fn allowed(&self, kind: Kind, cx: &App) -> (bool, u32) {
        let perms = self.state.read(cx).permissions.clone();
        let (can, hd) = match (kind, perms.as_ref()) {
            (_, None) => (true, true),
            (Kind::Skin, Some(p)) => (p.can_upload_skin(), p.can_upload_skin_hd()),
            (Kind::Cape, Some(p)) => (p.can_upload_cape(), p.can_upload_cape_hd()),
        };
        (can, if hd { MAX_SIDE_HD } else { MAX_SIDE })
    }

    fn pick(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let (can, max_side) = self.allowed(kind, cx);
        if !can || self.saving {
            if !can {
                self.status = Some((i18n::t().no_upload_permission.into(), Some(false)));
                cx.notify();
            }
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(picked))) = paths.await else { return };
            let Some(path) = picked.into_iter().next() else { return };
            let loaded = cx.background_spawn(async move { load_texture(path, kind, max_side) }).await;
            this.update(cx, |this, cx| {
                match loaded {
                    Ok(texture) => {
                        match kind {
                            Kind::Skin => this.pending_skin = Some(texture),
                            Kind::Cape => this.pending_cape = Some(texture),
                        }
                        this.status = None;
                        this.dirty = true;
                    }
                    Err(message) => this.status = Some((message.into(), Some(false))),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Upload what changed: a new skin (or the same one with another arm model) and
    /// a new cape; then the account's profile is read again.
    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.has_changes() || self.saving {
            return;
        }
        let model = self.model();
        let skin = match (&self.pending_skin, self.pending_model.is_some_and(|m| m != self.saved_model)) {
            (Some(skin), _) => Some(skin.clone()),
            // Only the arm model changed: the server takes it with the skin.
            (None, true) => self.saved_skin.clone(),
            (None, false) => None,
        };
        let cape = self.pending_cape.clone();
        let store = self.state.read(cx).session.clone();
        self.saving = true;
        self.status = Some((i18n::t().saving.into(), None));
        cx.notify();
        let (up_skin, up_cape) = (skin.clone(), cape.clone());
        cx.spawn(async move |this, cx| {
            let result: anyhow::Result<()> = harmoniya_api::http::on_tokio(async move {
                let token = store.token()?;
                if let Some(skin) = up_skin {
                    let name = if skin.name.is_empty() { "skin.png".into() } else { skin.name.clone() };
                    yggdrasil::upload_skin(&token, skin.bytes.to_vec(), name, to_skin_model(model)).await?;
                }
                if let Some(cape) = up_cape {
                    let name = if cape.name.is_empty() { "cape.png".into() } else { cape.name.clone() };
                    yggdrasil::upload_cape(&token, cape.bytes.to_vec(), name).await?;
                }
                Ok(())
            })
            .await;
            this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(()) => {
                        if let Some(skin) = skin {
                            this.saved_skin = Some(skin.clone());
                            this.remember(Kind::Skin, skin, model, cx);
                        }
                        if let Some(cape) = cape {
                            this.saved_cape = Some(cape.clone());
                            this.remember(Kind::Cape, cape, Model::Classic, cx);
                        }
                        this.saved_model = model;
                        this.pending_skin = None;
                        this.pending_cape = None;
                        this.pending_model = None;
                        this.status = Some((i18n::t().saved.into(), Some(true)));
                        this.state.update(cx, |s, cx| s.fetch_skin_profile(cx));
                    }
                    Err(e) => this.status = Some((format!("{e:#}").into(), Some(false))),
                }
                this.dirty = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn list(&self, kind: Kind) -> &Vec<HistoryEntry> {
        match kind {
            Kind::Skin => &self.skins,
            Kind::Cape => &self.capes,
        }
    }

    fn list_mut(&mut self, kind: Kind) -> &mut Vec<HistoryEntry> {
        match kind {
            Kind::Skin => &mut self.skins,
            Kind::Cape => &mut self.capes,
        }
    }

    /// Put the texture at the top of its history (once) and write it to disk.
    fn remember(&mut self, kind: Kind, texture: Texture, model: Model, cx: &mut Context<Self>) {
        let list = self.list_mut(kind);
        let thumb = match list.iter().position(|e| e.texture.hash == texture.hash) {
            Some(i) => list.remove(i).thumb,
            None => None,
        };
        let needs_thumb = thumb.is_none();
        let hash = texture.hash;
        let bytes = texture.bytes.clone();
        let image = texture.image.clone();
        list.insert(0, HistoryEntry { texture, model, thumb });
        let index = self.index(kind);
        cx.background_spawn(async move {
            if let Err(e) =
                skin_history::store(kind, hash, &bytes).and_then(|_| skin_history::write_index(kind, &index))
            {
                tracing::warn!("failed to save skin history: {e}");
            }
        })
        .detach();
        if needs_thumb {
            cx.spawn(async move |this, cx| {
                let thumb = cx.background_spawn(async move { thumbnail(kind, &image, model) }).await;
                this.update(cx, |this, cx| {
                    if let Some(entry) = this.list_mut(kind).iter_mut().find(|e| e.texture.hash == hash) {
                        entry.thumb = Some(thumb);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn index(&self, kind: Kind) -> Vec<Stored> {
        self.list(kind)
            .iter()
            .map(|e| Stored { hash: e.texture.hash, model: e.model, name: e.texture.name.clone() })
            .collect()
    }

    /// Preview a skin or cape from the history; saving makes it current.
    fn use_history(&mut self, kind: Kind, hash: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.list(kind).iter().find(|e| e.texture.hash == hash) else { return };
        let texture = entry.texture.clone();
        let model = entry.model;
        match kind {
            Kind::Skin => {
                let is_saved = self.saved_skin.as_ref().is_some_and(|s| s.hash == hash);
                self.pending_skin = (!is_saved).then_some(texture);
                self.pending_model = Some(model);
            }
            Kind::Cape => {
                let is_saved = self.saved_cape.as_ref().is_some_and(|c| c.hash == hash);
                self.pending_cape = (!is_saved).then_some(texture);
            }
        }
        self.status = None;
        self.dirty = true;
        cx.notify();
    }

    fn forget(&mut self, kind: Kind, hash: u64, cx: &mut Context<Self>) {
        let list = self.list_mut(kind);
        let Some(i) = list.iter().position(|e| e.texture.hash == hash) else { return };
        let entry = list.remove(i);
        self.retired.extend(entry.thumb);
        let index = self.index(kind);
        cx.background_spawn(async move {
            skin_history::remove(kind, hash);
            skin_history::write_index(kind, &index).ok();
        })
        .detach();
        cx.notify();
    }

    /// Take the account's skin or cape off (back to the default look).
    fn reset(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let store = self.state.read(cx).session.clone();
        self.saving = true;
        self.status = Some((i18n::t().resetting.into(), None));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result: anyhow::Result<()> = harmoniya_api::http::on_tokio(async move {
                let token = store.token()?;
                match kind {
                    Kind::Skin => yggdrasil::reset_skin(&token).await?,
                    Kind::Cape => yggdrasil::reset_cape(&token).await?,
                }
                Ok(())
            })
            .await;
            this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(()) => {
                        match kind {
                            Kind::Skin => {
                                this.saved_skin = None;
                                this.pending_skin = None;
                                this.pending_model = None;
                                this.saved_model = Model::Classic;
                            }
                            Kind::Cape => {
                                this.saved_cape = None;
                                this.pending_cape = None;
                            }
                        }
                        this.status = Some((i18n::t().reset_done.into(), Some(true)));
                        this.state.update(cx, |s, cx| s.fetch_skin_profile(cx));
                    }
                    Err(e) => this.status = Some((format!("{e:#}").into(), Some(false))),
                }
                this.dirty = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Start a background rasterization if the frame is stale and none is running.
    fn maybe_render(&mut self, t: f32, scale: f32, cx: &mut Context<Self>) {
        if self.inflight.is_some() {
            return;
        }
        let stale = self.dirty
            || self.rendered.is_none()
            || (t - self.last_t).abs() >= 0.5 / IDLE_FPS
            || scale != self.last_scale;
        if !stale {
            return;
        }
        let Some(skin) = self.skin().map(|s| s.image.clone()) else {
            if let Some(old) = self.rendered.take() {
                self.retired.push(old);
            }
            return;
        };
        let cape = self.cape().map(|c| c.image.clone());
        let (model, yaw, pitch) = (self.model(), self.yaw, self.pitch);
        self.dirty = false;
        self.last_t = t;
        self.last_scale = scale;
        self.inflight = Some(cx.spawn(async move |this, cx| {
            let frame = cx
                .background_spawn(async move {
                    let mut buf = skin_render::rasterize(&skin, cape.as_ref(), model, yaw, pitch, t, scale);
                    // RenderImage wants BGRA.
                    for px in buf.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                    buf
                })
                .await;
            this.update(cx, |this, _| {
                let image = Arc::new(RenderImage::new(vec![Frame::new(frame)]));
                if let Some(old) = this.rendered.replace(image) {
                    this.retired.push(old);
                }
                this.inflight = None;
            })
            .ok();
        }));
    }

    /// While dragging, follow the mouse at the window level so the rotation keeps
    /// tracking outside the preview.
    fn track_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_none() {
            return;
        }
        let this = cx.entity();
        window.on_mouse_event({
            let this = this.clone();
            move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                this.update(cx, |v, cx| {
                    let Some((start, yaw, pitch)) = v.drag else { return };
                    if e.pressed_button != Some(MouseButton::Left) {
                        v.drag = None;
                        return;
                    }
                    let (dx, dy) = (f32::from(e.position.x - start.x), f32::from(e.position.y - start.y));
                    v.yaw = yaw + dx * DRAG_YAW_PER_PX;
                    v.pitch = (pitch + dy * DRAG_PITCH_PER_PX).clamp(-PITCH_LIMIT, PITCH_LIMIT);
                    v.sample_velocity();
                    v.dirty = true;
                    cx.notify();
                });
            }
        });
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                this.update(cx, |v, cx| {
                    v.drag = None;
                    // Let go after holding still: no fling.
                    if v.last_move.is_none_or(|(at, _, _)| at.elapsed().as_secs_f32() > RELEASE_STILL_S) {
                        v.velocity = (0.0, 0.0);
                    }
                    v.last_move = None;
                    v.last_tick = Instant::now();
                    cx.notify();
                });
            }
        });
    }

    /// Smoothed rotation speed from consecutive drag samples.
    fn sample_velocity(&mut self) {
        let now = Instant::now();
        if let Some((at, yaw, pitch)) = self.last_move {
            let dt = (now - at).as_secs_f32();
            if dt > 1e-3 {
                let sample = ((self.yaw - yaw) / dt, (self.pitch - pitch) / dt);
                // Lean on the newest samples, but don't let one jittery event dominate.
                let k = (dt / 0.05).min(1.0);
                self.velocity.0 += (sample.0 - self.velocity.0) * k;
                self.velocity.1 += (sample.1 - self.velocity.1) * k;
            }
        }
        self.last_move = Some((now, self.yaw, self.pitch));
    }

    /// Keep spinning after a drag, slowing down with friction.
    fn apply_inertia(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        if self.drag.is_some() || self.velocity == (0.0, 0.0) {
            return;
        }
        self.yaw += self.velocity.0 * dt;
        let pitch = self.pitch + self.velocity.1 * dt;
        self.pitch = pitch.clamp(-PITCH_LIMIT, PITCH_LIMIT);
        if self.pitch != pitch {
            self.velocity.1 = 0.0;
        }
        let decay = (-FRICTION * dt).exp();
        self.velocity = (self.velocity.0 * decay, self.velocity.1 * decay);
        if self.velocity.0.abs() < 0.02 && self.velocity.1.abs() < 0.02 {
            self.velocity = (0.0, 0.0);
        }
        self.dirty = true;
    }
}

/// Read and decode a picked image, rejecting ones over the size limit.
fn load_texture(path: PathBuf, kind: Kind, max_side: u32) -> Result<Texture, String> {
    let t = i18n::t();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let texture = texture(name, bytes)?;
    let (w, h) = texture.image.dimensions();
    if w > max_side || h > max_side {
        return Err(match kind {
            Kind::Skin => i18n::max_skin_size(max_side),
            Kind::Cape => i18n::max_cape_size(max_side),
        });
    }
    // Skins: square, or half as tall as wide (old skins without the second layer).
    if kind == Kind::Skin && (w < 64 || w % 64 != 0 || (h != w && h * 2 != w)) {
        return Err(t.skin_shape.to_string());
    }
    Ok(texture)
}

/// Decode a skin or cape PNG.
fn texture(name: String, bytes: Vec<u8>) -> Result<Texture, String> {
    let image = image::load_from_memory(&bytes).map_err(|_| i18n::t().image_unreadable.to_string())?;
    Ok(Texture { name, hash: skin_history::hash(&bytes), bytes: Arc::new(bytes), image: image.to_rgba8() })
}

fn from_skin_model(model: SkinModel) -> Model {
    match model {
        SkinModel::Slim => Model::Slim,
        _ => Model::Classic,
    }
}

fn to_skin_model(model: Model) -> SkinModel {
    match model {
        Model::Slim => SkinModel::Slim,
        Model::Classic => SkinModel::Classic,
    }
}

/// Read every saved skin or cape back and render its thumbnail. Missing or broken
/// files are skipped.
fn load_history(kind: Kind) -> Vec<HistoryEntry> {
    skin_history::load_index(kind)
        .into_iter()
        .filter_map(|stored| {
            let bytes = std::fs::read(skin_history::file(kind, stored.hash)?).ok()?;
            let image = image::load_from_memory(&bytes).ok()?.to_rgba8();
            let thumb = thumbnail(kind, &image, stored.model);
            Some(HistoryEntry {
                texture: Texture { name: stored.name, hash: stored.hash, bytes: Arc::new(bytes), image },
                model: stored.model,
                thumb: Some(thumb),
            })
        })
        .collect()
}

/// History tile image: a still three-quarter render of a skin, or the outer face of
/// a cape (its 10×16 back panel at (1, 1) in 64-wide texture units), enlarged with
/// nearest-neighbour so the pixels stay sharp.
fn thumbnail(kind: Kind, texture: &RgbaImage, model: Model) -> Arc<RenderImage> {
    let mut buf = match kind {
        Kind::Skin => skin_render::rasterize(texture, None, model, 0.5, 0.0, 0.0, 1.0),
        Kind::Cape => {
            let unit = (texture.width() / 64).max(1);
            let face = image::imageops::crop_imm(texture, unit, unit, 10 * unit, 16 * unit).to_image();
            let (w, h) = ((CAPE_W * 2.) as u32, (CAPE_H * 2.) as u32);
            image::imageops::resize(&face, w, h, image::imageops::FilterType::Nearest)
        }
    };
    for px in buf.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(buf)]))
}

/// Keep the end of a long file name visible: "long-filename.png" → "…name.png".
fn truncate_start(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let kept: String = s.chars().skip(count - (max_chars - 1)).collect();
    format!("…{kept}")
}

/// One word of the "скіни / плащі" switch: white when chosen, dim otherwise. Color
/// only, no bold, so switching doesn't change the word widths.
fn tab_button(
    id: &'static str,
    label: &'static str,
    active: bool,
    kind: Kind,
    cx: &mut Context<SkinEditor>,
) -> impl IntoElement {
    div()
        .id(id)
        .map(|d| {
            if active {
                d.text_color(hex(WHITE))
            } else {
                d.text_color(hex(ZINC_500))
                    .cursor_pointer()
                    .hover(|s| s.text_color(hex(ZINC_400)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = kind;
                        cx.notify();
                    }))
            }
        })
        .child(label)
}

fn field_label(text: &'static str) -> impl IntoElement {
    div().text_size(px(11.)).font_weight(FontWeight::BOLD).text_color(hex(ZINC_500)).child(text)
}

impl Render for SkinEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.retired.drain(..) {
            window.drop_image(old).ok();
        }
        if self.visible.hidden() {
            return div().into_any_element();
        }
        let shown = self.visible.shown();
        window.request_animation_frame();
        let t = self.start.elapsed().as_secs_f32();
        self.apply_inertia();
        self.maybe_render(t, window.scale_factor(), cx);
        self.track_drag(window, cx);

        let color = self.color;
        let accent = hex(color);
        let model = self.model();
        let has_changes = self.has_changes();

        let file_field = |id: &'static str, label: &'static str, name: Option<&str>, kind: Kind, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(field_label(label))
                .child(
                    // The whole field opens the picker; hovering it lights up the icon block.
                    div()
                        .id(id)
                        .group(id)
                        .flex()
                        .items_center()
                        .h(px(36.))
                        .bg(hexa(BLACK, 0.35))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.pick(kind, cx)))
                        .child(
                            div()
                                .flex_none()
                                .h_full()
                                .w(px(36.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(hexa(WHITE, 0.06))
                                .group_hover(id, |s| s.bg(hexa(WHITE, 0.1)))
                                .child(
                                    svg()
                                        .path("icons/file.svg")
                                        .size(px(16.))
                                        .text_color(hex(ZINC_400))
                                        .group_hover(id, |s| s.text_color(hex(WHITE))),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px_3()
                                .truncate()
                                .text_size(px(13.))
                                .text_color(hex(if name.is_some() { WHITE } else { ZINC_500 }))
                                .child(name.map_or(i18n::t().no_file.to_string(), |n| truncate_start(n, 28))),
                        ),
                )
        };

        // Square, pixel-style radio.
        let radio = |id: &'static str, label: &'static str, value: Model, cx: &mut Context<Self>| {
            let selected = model == value;
            div()
                .id(id)
                .group(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_model(value, cx)))
                .child(
                    div()
                        .size(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_2()
                        .border_color(if selected { accent } else { hexa(WHITE, 0.2) })
                        .when(!selected, |d| d.group_hover(id, |s| s.border_color(hexa(WHITE, 0.4))))
                        .when(selected, |d| d.child(div().size(px(6.)).bg(accent))),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(hex(if selected { WHITE } else { ZINC_400 }))
                        .child(label),
                )
        };

        let reset_link = |id: &'static str, label: &'static str, enabled: bool, kind: Kind, cx: &mut Context<Self>| {
            div()
                .id(id)
                .text_xs()
                .text_color(hex(ZINC_500))
                .map(|d| {
                    if enabled {
                        d.cursor_pointer()
                            .hover(|s| s.text_color(hex(RED)))
                            .on_click(cx.listener(move |this, _, _, cx| this.reset(kind, cx)))
                    } else {
                        d.opacity(0.4)
                    }
                })
                .child(label)
        };

        let preview = div()
            .id("skin-preview")
            .relative()
            .flex_none()
            .w(px(PREVIEW_W))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(hexa(BLACK, 0.3))
            .border_r_1()
            .border_color(hexa(WHITE, 0.06))
            .cursor(gpui::CursorStyle::OpenHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.drag = Some((e.position, this.yaw, this.pitch));
                    // Grabbing stops any spin.
                    this.velocity = (0.0, 0.0);
                    this.last_move = Some((Instant::now(), this.yaw, this.pitch));
                    cx.notify();
                }),
            )
            // Soft pool of the accent color behind the character.
            .child(
                div()
                    .absolute()
                    .left(px((PREVIEW_W - 180.) / 2.))
                    .top(px((PANEL_H - 260.) / 2.))
                    .w(px(180.))
                    .h(px(260.))
                    .rounded_full()
                    .shadow(vec![gpui::BoxShadow {
                        color: hexa(color, 0.18),
                        offset: gpui::point(px(0.), px(0.)),
                        blur_radius: px(90.),
                        spread_radius: px(0.),
                    }]),
            )
            .child(match (&self.rendered, self.skin().is_some()) {
                (Some(image), true) => img(image.clone()).w(px(VIEW_W)).h(px(VIEW_H)).into_any_element(),
                (_, true) => div().w(px(VIEW_W)).h(px(VIEW_H)).into_any_element(),
                (_, false) => div()
                    .w(px(VIEW_W))
                    .h(px(VIEW_H))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(svg().path("icons/shirt-pixel.svg").size(px(48.)).text_color(hexa(WHITE, 0.12)))
                    .child(div().text_xs().text_color(hex(ZINC_500)).child(i18n::t().no_skin))
                    .into_any_element(),
            })
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(hex(ZINC_500))
                    .child(i18n::t().drag_to_rotate),
            );

        let tab = self.tab;
        let current = match tab {
            Kind::Skin => self.skin().map(|s| s.hash),
            Kind::Cape => self.cape().map(|c| c.hash),
        };
        let (thumb_w, thumb_h) = match tab {
            Kind::Skin => (THUMB_W, THUMB_H),
            Kind::Cape => (CAPE_W, CAPE_H),
        };
        let tiles: Vec<_> = self
            .list(tab)
            .iter()
            .map(|entry| {
                let hash = entry.texture.hash;
                let prefix = if tab == Kind::Skin { "skin" } else { "cape" };
                let group: SharedString = format!("{prefix}-{hash:016x}").into();
                let selected = current == Some(hash);
                div()
                    .id(gpui::ElementId::Name(group.clone()))
                    .group(group.clone())
                    .relative()
                    .w(px(TILE_W))
                    .pt(px(10.))
                    .pb(px(8.))
                    .px(px(6.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .bg(hexa(BLACK, 0.25))
                    .border_1()
                    .border_color(if selected { accent } else { hexa(WHITE, 0.06) })
                    .cursor_pointer()
                    .when(!selected, |d| d.hover(|s| s.border_color(hexa(WHITE, 0.18)).bg(hexa(BLACK, 0.35))))
                    .on_click(cx.listener(move |this, _, _, cx| this.use_history(tab, hash, cx)))
                    // Same box for both kinds so the grid keeps one row height.
                    .child(
                        div()
                            .w(px(THUMB_W))
                            .h(px(THUMB_H))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(entry.thumb.clone(), |d, thumb| {
                                d.child(img(thumb).w(px(thumb_w)).h(px(thumb_h)))
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_center()
                            .text_size(px(10.))
                            .text_color(hex(if selected { WHITE } else { ZINC_500 }))
                            .child(entry.texture.name.clone()),
                    )
                    // Remove from the history; shows on hover.
                    .child(
                        div()
                            .id(gpui::ElementId::Name(format!("forget-{prefix}-{hash:016x}").into()))
                            .absolute()
                            .top(px(2.))
                            .right(px(2.))
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(0.)
                            .group_hover(group.clone(), |s| s.opacity(1.))
                            .hover(|s| s.bg(hexa(RED, 0.2)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.forget(tab, hash, cx);
                            }))
                            .child(svg().path("icons/x.svg").size(px(12.)).text_color(hex(ZINC_400))),
                    )
            })
            .collect();
        let history_shades = self.history_scroll.render();
        let history = div()
            .flex_none()
            .w(px(HISTORY_W))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(hexa(WHITE, 0.06))
            .child(
                div()
                    .px_4()
                    .pt(px(20.))
                    .pb_3()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_sm()
                    .child(div().text_color(hex(ZINC_400)).child(i18n::t().history_saved))
                    .child(tab_button("tab-skins", i18n::t().history_skins, tab == Kind::Skin, Kind::Skin, cx))
                    .child(div().font_family(MONO).text_base().text_color(hex(ZINC_500)).child("/"))
                    .child(tab_button("tab-capes", i18n::t().history_capes, tab == Kind::Cape, Kind::Cape, cx)),
            )
            .child(div().relative().flex_1().min_h_0().child(
                div()
                    .id("skin-history")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.history_scroll.handle)
                    .px_4()
                    .pb_4()
                    .map(|d| {
                        if tiles.is_empty() {
                            d.child(
                                div()
                                    .pt_2()
                                    .text_xs()
                                    .text_color(hex(ZINC_500))
                                    .child(match tab {
                                        Kind::Skin => i18n::t().history_skins_empty,
                                        Kind::Cape => i18n::t().history_capes_empty,
                                    }),
                            )
                        } else {
                            d.child(div().flex().flex_wrap().gap(px(8.)).children(tiles))
                        }
                    }),
            ).children(history_shades));

        let save = div()
            .id("skin-save")
            .flex_none()
            .h(px(36.))
            .px_6()
            .flex()
            .items_center()
            .bg(accent)
            .text_color(hex(0x0c0c0f))
            .text_sm()
            .font_weight(FontWeight::BOLD)
            .map(|d| {
                if has_changes && !self.saving {
                    d.cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                } else {
                    d.opacity(0.35)
                }
            })
            .child(i18n::t().save);

        // Takes what the button leaves of the row and wraps there: a long message
        // (a permission or server error) would otherwise run out of the panel.
        let status = self.status.clone().map(|(text, ok)| {
            div()
                .flex_1()
                .min_w_0()
                .line_clamp(3)
                .text_ellipsis()
                .text_size(px(13.))
                .text_color(match ok {
                    Some(true) => hex(GREEN),
                    Some(false) => hex(RED),
                    None => hex(ZINC_400),
                })
                .child(text)
        });

        let close = modal::close_button("skin-close").on_click(cx.listener(|this, _, _, cx| this.close(cx)));

        let form = div()
            .flex_none()
            .w(px(SIDE_W))
            .min_w_0()
            .p(px(32.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(file_field("pick-skin", i18n::t().skin_file, self.skin().map(|s| s.name.as_str()), Kind::Skin, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(field_label(i18n::t().arm_model))
                    .child(
                        div()
                            .flex()
                            .gap_6()
                            .child(radio("model-classic", i18n::t().model_classic, Model::Classic, cx))
                            .child(radio("model-slim", i18n::t().model_slim, Model::Slim, cx)),
                    ),
            )
            .child(file_field("pick-cape", i18n::t().cape_file, self.cape().map(|c| c.name.as_str()), Kind::Cape, cx))
            .child(div().flex_1())
            .child(div().flex().items_center().gap_4().child(save).children(status))
            .child(
                div()
                    .flex()
                    .gap(px(18.))
                    .child(reset_link("reset-skin", i18n::t().reset_skin, self.saved_skin.is_some(), Kind::Skin, cx))
                    .child(reset_link("reset-cape", i18n::t().reset_cape, self.saved_cape.is_some(), Kind::Cape, cx)),
            );

        let panel = modal::panel("skin-panel", PANEL_W, PANEL_H, shown, accent)
            .child(history)
            .child(preview)
            .child(form)
            .child(close);

        modal::backdrop("skin-modal", &self.focus, shown)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    this.close(cx);
                }
            }))
            .when(self.visible.is_open(), |d| {
                d.on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            })
            .child(div().opacity(shown).child(panel))
            .into_any_element()
    }
}
