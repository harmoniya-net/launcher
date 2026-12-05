//! The launcher screen: modpack cards on both sides, the character stage with the
//! play button in the middle, two moving mod ribbons at the bottom, the selected
//! pack's description below the fold, and the skin, options and launch dialogs
//! (`skin.rs`, `options_modal.rs`, `launch.rs`). While signed out the sign-in page
//! (`auth.rs`) takes the place of all that.
//!
//! Everything shown comes from `AppState` (the CMS catalog, the session, the launch
//! flow); this view only keeps what is about drawing it.
//!
//! Every animation is driven from wall-clock time: the view asks for a new frame on
//! each render and computes positions from `Instant`s, the way CSS keyframes would.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, BoxShadow, ClickEvent, Context, ElementId, Entity, FontWeight, Hsla, Image, ImageFormat,
    IntoElement, MouseButton, ParentElement, Pixels, Render, RenderImage, ScrollHandle, SharedString,
    Styled, TextRun, Transformation, Window, WindowControlArea, canvas, div, fill, img, linear_color_stop,
    linear_gradient, point, prelude::*, px, radians, relative, rgb, size, svg,
};

use crate::i18n;
use crate::state::AppState;
use crate::ui::auth;
use crate::ui::blocknote;
use crate::ui::data::{ModKind, Pack};
use crate::ui::launch::LaunchDialog;
use crate::ui::options_modal::{OptionsEditor, Scope};
use crate::ui::render;
use crate::ui::skin::SkinEditor;
use crate::ui::stage::{self, Shot, Stage, StageImage};
use crate::ui::glb::Track;

pub(crate) const SANS: &str = "DejaVu Sans";
pub(crate) const MONO: &str = "DejaVu Sans Mono";
/// Accent while no pack is selected (and the sign-in page).
const DEFAULT_COLOR: u32 = 0x10b981;

const BG: u32 = 0x121216;
const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;
const ZINC_200: u32 = 0xe4e4e7;
const ZINC_300: u32 = 0xd4d4d8;
const ZINC_400: u32 = 0xa1a1aa;
const EMERALD_500: u32 = 0x10b981;

/// Offset of the upper ribbon strip inside the ribbon band, and the gap between the
/// bottom of the play button and that strip (at the window's horizontal center).
const RIBBON_UPPER_TOP: f32 = 60.;
const RIBBON_GAP: f32 = 40.;

pub(crate) fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

pub(crate) fn hexa(c: u32, alpha: f32) -> Hsla {
    hex(c).opacity(alpha)
}

fn f(p: Pixels) -> f32 {
    f32::from(p)
}

/// Blend two colors in RGB space.
fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (gpui::Rgba::from(a), gpui::Rgba::from(b));
    gpui::Rgba {
        r: lerp(a.r, b.r, t),
        g: lerp(a.g, b.g, t),
        b: lerp(a.b, b.b, t),
        a: lerp(a.a, b.a, t),
    }
    .into()
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// CSS `cubic-bezier(x1, y1, x2, y2)` evaluated at progress `x` in 0..=1.
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let b = |a1: f32, a2: f32, u: f32| {
        let v = 1.0 - u;
        3.0 * v * v * u * a1 + 3.0 * v * u * u * a2 + u * u * u
    };
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        if b(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    b(y1, y2, (lo + hi) * 0.5)
}

/// `cubic-bezier(0.22, 1, 0.36, 1)` from the original stylesheet.
pub(crate) fn ease_out_expo(t: f32) -> f32 {
    cubic_bezier(0.22, 1.0, 0.36, 1.0, t)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Next,
    Prev,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    Back,
    Front,
}

#[derive(Clone, Copy)]
struct Particle {
    left: f32,
    size: f32,
    duration: f32,
    delay: f32,
    drift: f32,
    opacity: f32,
}

/// Same seeded generator as the web version, so trajectories match.
fn make_particles(layer: Layer) -> Vec<Particle> {
    let mut seed: i64 = if layer == Layer::Front { 1337 } else { 7331 };
    let mut rand = move || {
        seed = (seed * 16807) % 2147483647;
        (seed - 1) as f32 / 2147483646.0
    };
    let count = if layer == Layer::Front { 18 } else { 8 };
    (0..count)
        .map(|_| {
            let depth = if layer == Layer::Front { 0.45 + rand() * 0.55 } else { rand() * 0.38 };
            let size = 1.5 + depth * 2.8;
            let duration = 9.5 - depth * 4.2 + (rand() - 0.5) * 1.4;
            let left = 0.06 + rand() * 0.88;
            let delay = -rand() * duration;
            let drift = ((rand() - 0.5) * (28.0 + depth * 36.0)).round();
            let opacity = 0.25 + depth * 0.62;
            Particle { left, size, duration, delay, drift, opacity }
        })
        .collect()
}

pub struct Launcher {
    state: Entity<AppState>,
    /// The packs the player can see, in the CMS's order; rebuilt when the catalog
    /// or the permissions change.
    packs: Vec<Rc<Pack>>,
    packs_key: u64,
    /// The signed-in player's data (user, catalog, skin, permissions) was asked for.
    session_loaded: bool,
    selected: usize,
    direction: Direction,
    start: Instant,
    switched_at: Instant,
    /// Seconds the stage's animation stood still in earlier switches (see `stage_time`).
    stage_paused: f32,
    play_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The page below the titlebar scrolls: first screen, then pack details.
    scroll: ScrollHandle,
    hero_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Smooth scroll started by the hint: (start, from y, to y), offsets are negative.
    scroll_anim: Option<(Instant, f32, f32)>,
    /// Scroll-hint hover fade: (hovered, when it changed, level at that moment).
    hint_hover: (bool, Instant, f32),
    labels: HashMap<(String, bool), Rc<Vec<Label>>>,
    warmed: usize,
    layers: Layers,
    logo: Arc<Image>,
    stage: gpui::Entity<Stage>,
    particles_back: Vec<Particle>,
    particles_front: Vec<Particle>,
    skin: Entity<SkinEditor>,
    options: Entity<OptionsEditor>,
    launch: Entity<LaunchDialog>,
    /// The account menu under the titlebar item is open.
    account_menu: bool,
}

impl Launcher {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let now = Instant::now();
        cx.observe(&state, |this, _, cx| {
            this.sync(cx);
            cx.notify();
        })
        .detach();
        let mut this = Self {
            state: state.clone(),
            packs: Vec::new(),
            packs_key: 0,
            session_loaded: false,
            selected: 0,
            direction: Direction::Next,
            start: now,
            switched_at: now,
            stage_paused: 0.0,
            play_bounds: Rc::new(Cell::new(Bounds::default())),
            scroll: ScrollHandle::new(),
            hero_bounds: Rc::new(Cell::new(Bounds::default())),
            scroll_anim: None,
            hint_hover: (false, now, 0.0),
            labels: HashMap::new(),
            warmed: 0,
            layers: Layers::default(),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                include_bytes!("../../assets/logo.svg").to_vec(),
            )),
            stage: cx.new(|_| Stage::new()),
            particles_back: make_particles(Layer::Back),
            particles_front: make_particles(Layer::Front),
            skin: cx.new(|cx| SkinEditor::new(state.clone(), DEFAULT_COLOR, cx)),
            options: cx.new(|cx| OptionsEditor::new(state.clone(), cx)),
            launch: cx.new(|cx| LaunchDialog::new(state.clone(), cx)),
            account_menu: false,
        };
        this.sync(cx);
        this
    }

    /// Follow the catalog: rebuild the packs when it (or what the player may see)
    /// changed, and keep the selection on the state's selected pack.
    fn sync(&mut self, cx: &mut Context<Self>) {
        // Signed in (at start or just now): load what the screen shows.
        let signed_in = self.state.read(cx).session.signed_in();
        if signed_in != self.session_loaded {
            self.session_loaded = signed_in;
            if signed_in {
                let state = self.state.clone();
                cx.defer(move |cx| {
                    state.update(cx, |s, cx| {
                        s.fetch_user(cx);
                        if s.modpacks.is_empty() {
                            s.fetch_modpacks(cx);
                        }
                        s.fetch_skin_profile(cx);
                        s.connect_jus(cx);
                    })
                });
            }
        }
        let state = self.state.read(cx);
        let perms = state.permissions.as_ref();
        // Until permissions load nothing is shown, so no pack flashes in and vanishes.
        let visible: Vec<_> =
            state.modpacks.iter().filter(|m| perms.is_some_and(|p| p.can_view_modpack(&m.id))).collect();
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for m in &visible {
                (&m.id, &m.title, &m.summary, &m.version, &m.description, &m.description_blocks, &m.model, m.maintaining).hash(&mut h);
                (&m.mods, m.color).hash(&mut h);
                m.status.as_ref().map(|s| (s.online, s.max)).hash(&mut h);
            }
            h.finish()
        };
        if key != self.packs_key || self.packs.len() != visible.len() {
            self.packs_key = key;
            self.packs = visible.iter().map(|m| Rc::new(Pack::new(m))).collect();
            // The ribbons' labels are per pack; its mods may have changed.
            self.labels.clear();
        }
        let wanted = state.selection.selected_modpack_id.clone();
        let index = wanted.as_ref().and_then(|id| self.packs.iter().position(|p| &p.id == id));
        match index {
            Some(i) => self.selected = i,
            None if !self.packs.is_empty() => {
                // Nothing (visible) selected yet: the first pack.
                self.selected = 0;
                let id = self.packs[0].id.clone();
                cx.defer({
                    let state = self.state.clone();
                    move |cx| state.update(cx, |s, cx| s.select_modpack(Some(id), cx))
                });
            }
            None => self.selected = 0,
        }
    }

    fn pack(&self) -> Option<Rc<Pack>> {
        self.packs.get(self.selected).cloned()
    }

    fn prev_index(&self) -> usize {
        let n = self.packs.len().max(1);
        (self.selected + n - 1) % n
    }

    fn next_index(&self) -> usize {
        (self.selected + 1) % self.packs.len().max(1)
    }

    fn select(&mut self, target: usize, cx: &mut Context<Self>) {
        if target == self.selected || target >= self.packs.len() {
            return;
        }
        let n = self.packs.len();
        let forward = (target + n - self.selected) % n;
        let backward = (self.selected + n - target) % n;
        self.direction = if forward <= backward { Direction::Next } else { Direction::Prev };
        self.selected = target;
        self.stage_paused += self.switched_at.elapsed().as_secs_f32().min(STAGE_PAUSE);
        self.switched_at = Instant::now();
        let id = self.packs[target].id.clone();
        self.state.update(cx, |s, cx| s.select_modpack(Some(id), cx));
        cx.notify();
    }

    /// What the Play button does (or why it can't) for `pack`.
    fn play_state(&self, pack: &Pack, cx: &App) -> PlayState {
        let state = self.state.read(cx);
        let perms = state.permissions.as_ref();
        if state.is_running(&pack.id) {
            PlayState::Stop
        } else if pack.maintaining && !perms.is_some_and(|p| p.can_bypass_maintenance(&pack.id)) {
            PlayState::Maintenance
        } else if pack.status.is_none() {
            PlayState::Offline
        } else if !perms.is_some_and(|p| p.can_play_modpack(&pack.id)) {
            PlayState::NoAccess
        } else {
            PlayState::Play
        }
    }

    /// A double click on a pack's card: select it and start the game, as Play would.
    /// Nothing more when Play couldn't (maintenance, no access, offline, already running).
    fn select_and_play(&mut self, index: usize, cx: &mut Context<Self>) {
        self.select(index, cx);
        let Some(pack) = self.packs.get(index).cloned() else { return };
        if self.play_state(&pack, cx) == PlayState::Play {
            self.state.update(cx, |s, cx| s.play(cx));
        }
    }

    fn go_prev(&mut self, cx: &mut Context<Self>) {
        let target = self.prev_index();
        self.select(target, cx);
        self.direction = Direction::Prev;
    }

    fn go_next(&mut self, cx: &mut Context<Self>) {
        let target = self.next_index();
        self.select(target, cx);
        self.direction = Direction::Next;
    }

    fn request_backdrop(&mut self, w: f32, h: f32, scale: f32, cx: &mut Context<Self>) {
        let key = (w.round() as u32, h.round() as u32, (scale * 100.0).round() as u32);
        if self.layers.backdrop_busy || self.layers.backdrop.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        self.layers.backdrop_busy = true;
        cx.spawn(async move |this, cx| {
            let image = cx.background_spawn(async move { render::backdrop(w, h, scale) }).await;
            this.update(cx, |view, cx| {
                view.layers.backdrop_busy = false;
                if let Some((_, old)) = view.layers.backdrop.replace((key, image)) {
                    view.layers.retired.push(old);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Ensure strips exist for every pack color (selected first), one job at a time.
    fn request_strips(&mut self, w: f32, scale: f32, cx: &mut Context<Self>) {
        if !render::STRIPS_VISIBLE {
            return;
        }
        let key = (w.round() as u32, (scale * 100.0).round() as u32);
        if self.layers.strips_key != key {
            self.layers.strips_key = key;
            let old: Vec<_> = self.layers.strips.drain().map(|(_, img)| img).collect();
            self.layers.retired.extend(old);
        }
        if self.layers.strips_busy {
            return;
        }
        let selected = self.pack().map_or(DEFAULT_COLOR, |p| p.color);
        let missing = std::iter::once(selected)
            .chain(self.packs.iter().map(|p| p.color))
            .find(|c| !self.layers.strips.contains_key(c));
        let Some(color) = missing else { return };
        self.layers.strips_busy = true;
        cx.spawn(async move |this, cx| {
            let image = cx
                .background_spawn(async move { render::ribbon_strips(&ribbon_geometry(w), color, scale) })
                .await;
            this.update(cx, |view, cx| {
                view.layers.strips_busy = false;
                if view.layers.strips_key == key {
                    view.layers.strips.insert(color, image.clone());
                    view.layers.to_upload.push(image);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Current hover level of the scroll hint, 0 (rest) → 1 (hovered), eased over 180ms.
    fn hint_hover_level(&self) -> f32 {
        let (hovered, since, from) = self.hint_hover;
        let p = ease_out_expo(since.elapsed().as_secs_f32() / 0.18);
        lerp(from, if hovered { 1.0 } else { 0.0 }, p)
    }

    fn set_hint_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.hint_hover.0 != hovered {
            let level = self.hint_hover_level();
            self.hint_hover = (hovered, Instant::now(), level);
            cx.notify();
        }
    }

    /// Ease the page down to the details section.
    fn scroll_to_details(&mut self, cx: &mut Context<Self>) {
        let hero_h = f(self.hero_bounds.get().size.height);
        let max = f(self.scroll.max_offset().height);
        let from = f(self.scroll.offset().y);
        self.scroll_anim = Some((Instant::now(), from, -hero_h.min(max)));
        cx.notify();
    }

    fn labels(&mut self, pack: usize, lower: bool, window: &mut Window) -> Rc<Vec<Label>> {
        let Some(pack) = self.packs.get(pack).cloned() else { return Rc::new(Vec::new()) };
        self.labels
            .entry((pack.id.clone(), lower))
            .or_insert_with(|| Rc::new(make_labels(&pack, lower, window)))
            .clone()
    }
}

fn icon(name: &'static str, size: f32, color: Hsla) -> gpui::Svg {
    svg().path(format!("icons/{name}.svg")).size(px(size)).flex_none().text_color(color)
}

fn icon_button(id: &'static str, name: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(40.))
        .h(px(40.))
        .flex()
        .items_center()
        .justify_center()
        .group(id)
        .cursor_pointer()
        .child(
            // An svg takes its color from its own style, not from the parent's.
            svg()
                .path(format!("icons/{name}.svg"))
                .size(px(24.))
                .text_color(hex(ZINC_400))
                .group_hover(id, |s| s.text_color(hex(WHITE))),
        )
}

/// Each side's own color, the same in every pack: red tech, blue magic (both oklch(0.66 0.19 h),
/// equally strong), gray common.
const TECH: u32 = 0xf05653;
const MAGIC: u32 = 0x3e8fff;

fn mod_icon(kind: ModKind) -> gpui::Svg {
    match kind {
        // Pixel icons (16×16 grids): gear, sparkle, pickaxe.
        ModKind::Tech => icon("mod-tech", ICON, hex(TECH)),
        ModKind::Magic => icon("mod-magic", ICON, hex(MAGIC)),
        ModKind::Misc => icon("mod-common", ICON, hex(ZINC_400)),
    }
}

/// Visual transform of one stage character: a CSS `scale()` about the box center
/// plus a translation, applied by hand since divs cannot be transformed.
struct CharTransform {
    scale: f32,
    dx: f32,
    dy: f32,
    opacity: f32,
}

/// Frames a second the selected pack's character is drawn at (on the CPU, so a cap:
/// its idle animation is slow, and more would keep a core busy for nothing).
const CENTER_FPS: f32 = 30.0;

/// How long the stage's animation stands still after a switch: the slide's length
/// (`charEnterFromRight/Left`).
const STAGE_PAUSE: f32 = 0.38;

struct CharGeometry {
    box_w: f32,
    box_h: f32,
    img_h: f32,
    glow_w: f32,
    glow_opacity: f32,
}

const CENTER_CHAR: CharGeometry =
    CharGeometry { box_w: 224., box_h: 272., img_h: 256., glow_w: 120., glow_opacity: 0.55 };
const SIDE_CHAR: CharGeometry =
    CharGeometry { box_w: 128., box_h: 208., img_h: 176., glow_w: 64., glow_opacity: 0.3 };

fn character(
    id: ElementId,
    color: u32,
    image: Option<StageImage>,
    g: &CharGeometry,
    t: CharTransform,
    dpr: f32,
) -> gpui::Stateful<gpui::Div> {
    let (cx0, cy0) = (g.box_w / 2.0, g.box_h / 2.0);
    let map_y = |y: f32| cy0 + (y - cy0) * t.scale + t.dy;
    let map_x = |x: f32| cx0 + (x - cx0) * t.scale + t.dx;

    // Diffuse light under the feet: only a heavily blurred shadow, no filled shape,
    // so it reads as glow rather than an ellipse.
    let glow_w = g.glow_w * t.scale;
    let glow_h = 10.0 * t.scale;
    let glow = div()
        .absolute()
        .left(px(map_x(cx0) - glow_w / 2.0))
        .top(px(map_y(g.box_h - 14.0) - glow_h / 2.0))
        .w(px(glow_w))
        .h(px(glow_h))
        .rounded_full()
        .shadow(vec![BoxShadow {
            color: hexa(color, g.glow_opacity),
            offset: point(px(0.), px(0.)),
            blur_radius: px(44. * t.scale),
            spread_radius: px(6. * t.scale),
        }]);

    // The render holds all of the model, which may reach past the slot (see
    // `model_render::Rendered`); the slot is the image's bottom `img_h`-tall part of the box.
    // A tenth of a screen pixel off: at a fractional scale the slot can sit exactly
    // on a half pixel (125% puts positions on quarters), and which way that rounds
    // then flips with float error as the image's room changes, so the model would
    // jump a pixel. Off the half, it always rounds the same way.
    let nudge = 0.1 / dpr;
    let body = image.map(|frame| {
        let (w, h) = (frame.width * t.scale, frame.height * t.scale);
        img(frame.image)
            .absolute()
            .left(px(map_x(0.0) - frame.left * t.scale + nudge))
            .top(px(map_y(g.box_h - g.img_h) - frame.top * t.scale + nudge))
            .w(px(w))
            .h(px(h))
    });

    div()
        .id(id)
        .relative()
        .flex_none()
        .w(px(g.box_w))
        .h(px(g.box_h))
        .opacity(t.opacity)
        .child(glow)
        .children(body)
}

/// Opacity curve of `riseSquareParticle` (0 → op @16% → .75op @55% → .25op @85% → 0).
fn particle_opacity(phase: f32, op: f32) -> f32 {
    let keys = [(0.0, 0.0), (0.16, op), (0.55, op * 0.75), (0.85, op * 0.25), (1.0, 0.0)];
    for w in keys.windows(2) {
        let ((p0, v0), (p1, v1)) = (w[0], w[1]);
        if phase <= p1 {
            return lerp(v0, v1, (phase - p0) / (p1 - p0));
        }
    }
    0.0
}

/// Minecraft-like glowing square particles rising around the center character.
/// Positioned relative to the 224px-wide center character box.
fn particles(particles: &[Particle], color: u32, time: f32) -> impl IntoElement {
    const W: f32 = 320.;
    const H: f32 = 288.;
    div()
        .absolute()
        .left(px((CENTER_CHAR.box_w - W) / 2.0))
        .bottom(px(-8.))
        .w(px(W))
        .h(px(H))
        .overflow_hidden()
        .children(particles.iter().map(|p| {
            let phase = ((time - p.delay) / p.duration).rem_euclid(1.0);
            let alpha = particle_opacity(phase, p.opacity);
            div()
                .absolute()
                .left(px(p.left * W + p.drift * phase))
                .top(px(H - p.size - 210.0 * phase))
                .size(px(p.size))
                .bg(hexa(color, alpha))
                .shadow(vec![BoxShadow {
                    color: hexa(color, alpha),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px((p.size * 2.5).round()),
                    spread_radius: px(0.),
                }])
        }))
}

/// Long modpack card with pixel HUD brackets in the corners.
fn modpack_card(
    pack: &Pack,
    index: usize,
    selected: bool,
    time: f32,
    cx: &mut Context<Launcher>,
) -> impl IntoElement {
    let group: SharedString = format!("card-{}", pack.id).into();
    let corner = |top: bool, left: bool| {
        let d = div().absolute().w(px(10.)).h(px(10.)).border_color(hex(pack.color));
        let d = if top { d.top_0().border_t_2() } else { d.bottom_0().border_b_2() };
        let d = if left { d.left_0().border_l_2() } else { d.right_0().border_r_2() };
        if selected { d.opacity(1.0) } else { d.opacity(0.0).group_hover(group.clone(), |s| s.opacity(0.5)) }
    };

    // Online count with a green dot; maintenance and offline in words, dot dimmed.
    let t = i18n::t();
    let (dot, status): (u32, SharedString) = match (&pack.status, pack.maintaining) {
        (_, true) => (0xf59e0b, t.status_maintenance.into()),
        (None, false) => (0x52525b, t.status_offline.into()),
        (Some(s), false) => (EMERALD_500, s.online.to_string().into()),
    };
    let live = pack.status.is_some() && !pack.maintaining;
    // `animate-ping`: 1s, scale 1→2 and fade out during the first 75%.
    let ping = (selected && live).then(|| {
        let p = (time.rem_euclid(1.0) / 0.75).min(1.0);
        let p = cubic_bezier(0.0, 0.0, 0.2, 1.0, p);
        let s = 8.0 * (1.0 + p);
        div()
            .absolute()
            .left(px((8.0 - s) / 2.0))
            .top(px((8.0 - s) / 2.0))
            .size(px(s))
            .rounded_full()
            .bg(hexa(0x34d399, 0.75 * (1.0 - p)))
    });

    div()
        .id(ElementId::Name(group.clone()))
        .group(group.clone())
        .relative()
        .w_full()
        // At least the one-line height; a long summary wraps and the card grows.
        .min_h(px(64.))
        .px_4()
        .py(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .overflow_hidden()
        .cursor_pointer()
        .map(|d| {
            if selected {
                d.bg(hexa(BLACK, 0.5)).hover(|s| s.bg(hexa(BLACK, 0.6)))
            } else {
                d.opacity(0.75).hover(|s| s.bg(hexa(BLACK, 0.35)).opacity(1.0))
            }
        })
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            if event.click_count() >= 2 { this.select_and_play(index, cx) } else { this.select(index, cx) }
        }))
        .child(corner(true, true))
        .child(corner(true, false))
        .child(corner(false, true))
        .child(corner(false, false))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(hex(WHITE))
                                .child(pack.name.clone()),
                        )
                        .when(!pack.version.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(hexa(WHITE, 0.05))
                                    .font_family(MONO)
                                    .text_size(px(10.))
                                    .text_color(hex(ZINC_300))
                                    .child(pack.version.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .mt(px(2.))
                        .text_size(px(11.))
                        .italic()
                        .text_color(hex(ZINC_400))
                        .child(pack.tagline.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .pl_1()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(hex(WHITE))
                .child(
                    div()
                        .relative()
                        .size(px(8.))
                        .children(ping)
                        .child(div().absolute().size_full().rounded_full().bg(hex(dot))),
                )
                .child(div().when(!live, |d| d.text_color(hex(ZINC_400)).font_weight(FontWeight::NORMAL)).child(status)),
        )
}

/// Side of one shimmer cell; matches the 4px frame and bevel thickness.
const CELL: f32 = 4.;

/// What the Play button does and says for the selected pack.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PlayState {
    Play,
    /// The pack's game is running: the button stops it.
    Stop,
    Maintenance,
    Offline,
    NoAccess,
}

impl PlayState {
    fn label(self) -> &'static str {
        let t = i18n::t();
        match self {
            PlayState::Play => t.play,
            PlayState::Stop => t.stop,
            PlayState::Maintenance => t.play_maintenance,
            PlayState::Offline => t.play_offline,
            PlayState::NoAccess => t.play_no_access,
        }
    }
}

/// Colors of the pixel button: outer frame, its bottom shadow, face, the bevel
/// (bottom/right, left, top) and the two shimmer stripes (none when disabled).
struct ButtonPalette {
    frame: u32,
    shadow: u32,
    face: u32,
    bevel_dark: u32,
    bevel_light: u32,
    bevel_top: u32,
    shimmer: Option<(u32, u32)>,
    text: u32,
}

const GREEN: ButtonPalette = ButtonPalette {
    frame: 0x052e16,
    shadow: 0x14532d,
    face: 0x22c55e,
    bevel_dark: 0x15803d,
    bevel_light: 0x4ade80,
    bevel_top: 0x86efac,
    shimmer: Some((0x4ade80, 0x86efac)),
    text: 0x09090b,
};
const RED_BUTTON: ButtonPalette = ButtonPalette {
    frame: 0x450a0a,
    shadow: 0x7f1d1d,
    face: 0xef4444,
    bevel_dark: 0xb91c1c,
    bevel_light: 0xf87171,
    bevel_top: 0xfca5a5,
    shimmer: Some((0xf87171, 0xfca5a5)),
    text: 0x09090b,
};
const GREY: ButtonPalette = ButtonPalette {
    frame: 0x18181b,
    shadow: 0x27272a,
    face: 0x3f3f46,
    bevel_dark: 0x27272a,
    bevel_light: 0x52525b,
    bevel_top: 0x71717a,
    shimmer: None,
    text: 0xa1a1aa,
};

/// The pixel-art "Play" button: a notched dark frame, beveled inner edges and a
/// light band that sweeps across in whole 4px cells, stair-stepped like a pixel diagonal.
fn play_button(
    play: PlayState,
    time: f32,
    bounds_out: Rc<Cell<Bounds<Pixels>>>,
    cx: &mut Context<Launcher>,
) -> impl IntoElement {
    const W: f32 = 256.;
    const H: f32 = 52.;
    let palette = match play {
        PlayState::Play => &GREEN,
        PlayState::Stop => &RED_BUTTON,
        _ => &GREY,
    };
    let enabled = matches!(play, PlayState::Play | PlayState::Stop);
    let frame = |d: gpui::Div, color: u32| d.absolute().bg(hex(color));
    let shimmer_colors = palette.shimmer;

    let shimmer = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let Some((mid, bright)) = shimmer_colors else { return };
            let cols = (W / CELL) as i32; // 64
            let rows = (H / CELL) as i32; // 13
            // The band leans right going up: one cell of shift every two rows (~115deg).
            let lean = |row: i32| (rows - 1 - row) / 2;
            // Eased sweep (slow in, fast across, slow out), quantized to whole cells,
            // then a rest off-screen.
            let (sweep, pause) = (1.3f32, 1.1f32);
            let p = ((time % (sweep + pause)) / sweep).min(1.0);
            let eased = cubic_bezier(0.65, 0.0, 0.35, 1.0, p);
            let (from, to) = (-(rows / 2) - 10, cols + 1);
            let head = lerp(from as f32, to as f32, eased).floor() as i32;
            // Three-cell stripes, like the original gradient: mid, bright, mid.
            let stripes = [(0, mid), (3, bright), (6, mid)];

            let scale = window.scale_factor();
            let snap = |v: f32| (v * scale).round() / scale;
            let (ox, oy) = (snap(f(bounds.origin.x)), snap(f(bounds.origin.y)));
            for row in 0..rows {
                for (start, color) in stripes {
                    let x0 = head + lean(row) + start;
                    for col in x0..x0 + 3 {
                        if col < 0 || col >= cols {
                            continue;
                        }
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(ox + col as f32 * CELL), px(oy + row as f32 * CELL)),
                                size(px(CELL), px(CELL)),
                            ),
                            hex(color),
                        ));
                    }
                }
            }
        },
    )
    .absolute()
    .size_full();

    div()
        .id("play")
        .relative()
        .flex_none()
        .w(px(W))
        .h(px(H))
        .when(enabled, |d| {
            d.cursor_pointer().active(|s| s.top(px(4.))).on_click(cx.listener(move |this, _, _, cx| {
                let Some(pack) = this.pack() else { return };
                let id = pack.id.clone();
                this.state.update(cx, |s, cx| if play == PlayState::Stop { s.stop_game(id, cx) } else { s.play(cx) });
            }))
        })
        .child(canvas(move |b, _, _| bounds_out.set(b), |_, _, _, _| {}).absolute().size_full())
        // Outer pixel frame (corners intentionally left open).
        .child(frame(div().left(px(-4.)).top_0().w(px(4.)).h(px(H)), palette.frame))
        .child(frame(div().right(px(-4.)).top_0().w(px(4.)).h(px(H)), palette.frame))
        .child(frame(div().left_0().top(px(-4.)).w(px(W)).h(px(4.)), palette.frame))
        .child(frame(div().left_0().bottom(px(-4.)).w(px(W)).h(px(4.)), palette.frame))
        .child(frame(div().left_0().bottom(px(-8.)).w(px(W)).h(px(4.)), palette.shadow))
        .child(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .bg(hex(palette.face))
                .child(shimmer)
                // Inner bevel, painted bottom-most first like stacked inset shadows.
                .child(frame(div().left_0().bottom_0().w_full().h(px(4.)), palette.bevel_dark))
                .child(frame(div().right_0().top_0().w(px(4.)).h_full(), palette.bevel_dark))
                .child(frame(div().left_0().top_0().w(px(4.)).h_full(), palette.bevel_light))
                .child(frame(div().left_0().top_0().w_full().h(px(4.)), palette.bevel_top))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .font_family(MONO)
                        .font_weight(FontWeight::BLACK)
                        .text_base()
                        .text_color(hex(palette.text))
                        .when(enabled, |d| {
                            d.child(
                                svg()
                                    .path(if play == PlayState::Stop { "icons/power.svg" } else { "icons/play.svg" })
                                    .size(px(16.))
                                    .text_color(hex(palette.text)),
                            )
                        })
                        .child(play.label().to_uppercase()),
                ),
        )
}

const LABEL_H: f32 = 16.;

/// Generated label svgs (rotatable text), served by the app's asset source.
static GENERATED: std::sync::LazyLock<std::sync::RwLock<HashMap<String, &'static [u8]>>> =
    std::sync::LazyLock::new(Default::default);

pub fn generated_asset(path: &str) -> Option<&'static [u8]> {
    GENERATED.read().ok()?.get(path).copied()
}

/// An svg drawing `text` in bold mono 12px; registered once per label and spacing.
fn label_svg(text: &str, width: f32, spacing: f32) -> SharedString {
    let path = format!("gen/label/{spacing}/{text}.svg");
    if generated_asset(&path).is_none() {
        let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{LABEL_H}" viewBox="0 0 {width} {LABEL_H}"><text x="0" y="12.3" font-family="{MONO}" font-size="12" font-weight="700" letter-spacing="{spacing}" fill="#000">{escaped}</text></svg>"##
        );
        let bytes: &'static [u8] = Box::leak(svg.into_bytes().into_boxed_slice());
        if let Ok(mut map) = GENERATED.write() {
            map.insert(path.clone(), bytes);
        }
    }
    path.into()
}


const RIBBON_AREA_H: f32 = 200.;
const STRIP_H: f32 = 34.;
const OVERHANG: f32 = 96.;
const ITEM_MARGIN: f32 = 14.;
const ICON: f32 = 16.;
const GAP: f32 = 10.;
/// Tailwind `tracking-wider` (upper strip) and `tracking-widest` (lower strip) at 12px.
const UPPER_SPACING: f32 = 0.6;
const LOWER_SPACING: f32 = 1.2;

fn ribbon_geometry(viewport_w: f32) -> render::Ribbons {
    render::Ribbons {
        width: viewport_w,
        height: RIBBON_AREA_H,
        overhang: OVERHANG,
        strip_h: STRIP_H,
        upper_top: RIBBON_UPPER_TOP,
        lower_top: RIBBON_UPPER_TOP + STRIP_H + 10.0,
        angle: (-2.5f32).to_radians(),
    }
}

/// One marquee entry: category icon plus a pre-rendered, rotatable text svg.
struct Label {
    kind: ModKind,
    text_w: f32,
    svg: SharedString,
}

/// Measure a pack's labels and register their svgs (lower strip runs reversed).
fn make_labels(pack: &Pack, lower: bool, window: &mut Window) -> Vec<Label> {
    let spacing = if lower { LOWER_SPACING } else { UPPER_SPACING };
    let font = gpui::Font { weight: FontWeight::BOLD, ..gpui::font(MONO) };
    let mods: Box<dyn Iterator<Item = &crate::ui::data::Mod>> =
        if lower { Box::new(pack.mods.iter().rev()) } else { Box::new(pack.mods.iter()) };
    mods.map(|m| {
        let label = m.name.to_uppercase();
        let run = TextRun {
            len: label.len(),
            font: font.clone(),
            color: hex(WHITE),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(label.clone().into(), px(12.), &[run], None);
        let text_w = f(shaped.width) + spacing * label.chars().count() as f32;
        let svg = label_svg(&label, text_w, spacing);
        Label { kind: m.kind, text_w, svg }
    })
    .collect()
}

/// How fast the ribbons scroll, px per second (the lower one a little slower).
const UPPER_SPEED: f32 = 45.0;
const LOWER_SPEED: f32 = 40.0;

fn label_w(l: &Label) -> f32 {
    ITEM_MARGIN * 2.0 + ICON + GAP + l.text_w
}

/// Two tilted ribbons listing the selected pack's mods, scrolling in opposite
/// directions. The strip backgrounds are a cached bitmap; labels and icons are svgs
/// rotated about their own centers and placed along the rotated strip, so the whole
/// ribbon turns rigidly like the CSS `rotate()`.
fn mod_ribbons(
    upper: &[Label],
    lower: &[Label],
    strips: Option<Arc<RenderImage>>,
    warm: &[Label],
    time: f32,
    viewport_w: f32,
    top: f32,
) -> impl IntoElement {
    let g = ribbon_geometry(viewport_w);
    let tilt = Transformation::rotate(radians(g.angle));
    let span = viewport_w + OVERHANG * 2.0;
    let cycle_of = |items: &[Label]| items.iter().map(label_w).sum::<f32>().max(1.0);

    let mut children: Vec<AnyElement> = Vec::new();
    let mut place = |items: &[Label], strip_top: f32, offset: f32, upper: bool| {
        let mid = strip_top + STRIP_H / 2.0;
        let cycle = cycle_of(items);
        let copies = (span / cycle).ceil() as usize + 1;
        let text_color = if upper { hex(ZINC_200) } else { hexa(WHITE, 0.9) };
        let mut x = -OVERHANG + offset;
        for _ in 0..copies {
            for it in items {
                let w = label_w(it);
                if x + w > -OVERHANG && x < viewport_w + OVERHANG {
                    let icon_c = g.rotate(x + ITEM_MARGIN + ICON / 2.0, mid);
                    let text_c = g.rotate(x + ITEM_MARGIN + ICON + GAP + it.text_w / 2.0, mid);
                    // gpui rounds an svg's layout origin to whole device pixels, which made
                    // the labels hop along the slope. Keep every svg laid out at the band's
                    // origin and move it with the (sub-pixel) transform instead.
                    let moved = |cx: f32, cy: f32, w: f32, h: f32| {
                        tilt.with_translation(point(px(cx - w / 2.0), px(cy - h / 2.0)))
                    };
                    children.push(
                        mod_icon(it.kind)
                            .absolute()
                            .left_0()
                            .top_0()
                            .with_transformation(moved(icon_c.0, icon_c.1, ICON, ICON))
                            .into_any_element(),
                    );
                    children.push(
                        svg()
                            .path(it.svg.clone())
                            .absolute()
                            .left_0()
                            .top_0()
                            .w(px(it.text_w))
                            .h(px(LABEL_H))
                            .text_color(text_color)
                            .with_transformation(moved(text_c.0, text_c.1, it.text_w, LABEL_H))
                            .into_any_element(),
                    );
                }
                x += w;
            }
        }
    };
    let upper_cycle = cycle_of(upper);
    let lower_cycle = cycle_of(lower);
    // The same speed however many mods a pack lists (a lap takes longer with more).
    place(upper, g.upper_top, -(time * UPPER_SPEED).rem_euclid(upper_cycle), true);
    place(lower, g.lower_top, -lower_cycle + (time * LOWER_SPEED).rem_euclid(lower_cycle), false);

    // Invisible copies of another pack's labels: rasterizes their svgs ahead of time
    // so switching packs doesn't stall on text rendering.
    for it in warm {
        children.push(
            svg()
                .path(it.svg.clone())
                .absolute()
                .left_0()
                .top_0()
                .w(px(it.text_w))
                .h(px(LABEL_H))
                .text_color(hexa(WHITE, 0.0))
                .into_any_element(),
        );
    }

    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(top))
        .h(px(RIBBON_AREA_H))
        .overflow_hidden()
        .when_some(strips, |d, strips| {
            d.child(img(strips).absolute().left_0().top_0().w(px(viewport_w)).h(px(RIBBON_AREA_H)))
        })
        .children(children)
}

/// Static layers rasterized on background threads. While a new one is being drawn
/// (e.g. during a resize) the previous image keeps being shown; replaced images are
/// released from the GPU atlas on the next frame.
#[derive(Default)]
struct Layers {
    backdrop: Option<((u32, u32, u32), Arc<RenderImage>)>,
    backdrop_busy: bool,
    /// Ribbon strips per pack color, all for `strips_key` (width, scale).
    strips_key: (u32, u32),
    strips: HashMap<u32, Arc<RenderImage>>,
    strips_busy: bool,
    /// Finished images to paint once invisibly so their GPU upload happens early.
    to_upload: Vec<Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Continuous animations (particles, marquee, shimmer, ping).
        window.request_animation_frame();

        let time = self.start.elapsed().as_secs_f32();
        let since_switch = self.switched_at.elapsed().as_secs_f32();
        let viewport_w = f(window.viewport_size().width);
        let signed_in = self.state.read(cx).session.signed_in();
        if !signed_in {
            self.account_menu = false;
        }
        let pack = self.pack();
        let color = pack.as_ref().map_or(DEFAULT_COLOR, |p| p.color);
        self.skin.update(cx, |skin, _| skin.color = color);
        self.options.update(cx, |options, _| {
            options.color = color;
            options.pack = pack.as_ref().map(|p| (p.id.clone(), p.bundle_url.clone()));
        });
        self.launch.update(cx, |launch, _| {
            launch.color = color;
            launch.title = pack.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        });

        // Static layers: rasterized in the background per window size / pack color.
        let viewport = window.viewport_size();
        let (vw, vh) = (f(viewport.width), f(viewport.height));
        let scale = window.scale_factor();
        self.request_backdrop(vw, vh, scale, cx);
        for old in self.layers.retired.drain(..) {
            window.drop_image(old).ok();
        }
        let backdrop_img = self.layers.backdrop.as_ref().map(|(_, img)| img.clone());

        let page = match (&pack, signed_in) {
            (_, false) => div()
                .absolute()
                .top(px(NAV_H))
                .left_0()
                .right_0()
                .bottom_0()
                .child(auth::page(&self.state, cx))
                .into_any_element(),
            (None, true) => {
                let state = self.state.read(cx);
                let status = if let Some(e) = &state.modpacks_error {
                    Loading::Failed(i18n::catalog_error(e).into())
                } else if state.modpacks_loading || state.permissions.is_none() || state.modpacks.is_empty() {
                    Loading::Busy
                } else {
                    Loading::Empty
                };
                div()
                    .absolute()
                    .top(px(NAV_H))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(loading_page(self.logo.clone(), status, time, cx))
                    .into_any_element()
            }
            (Some(pack), true) => self.screen(pack.clone(), time, since_switch, viewport_w, vh, window, cx),
        };

        let root = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(hex(BG))
            .font_family(SANS)
            .text_color(hex(WHITE))
            .line_height(relative(1.4))
            // The backdrop stays put while the page scrolls over it.
            .when_some(backdrop_img, |d, image| d.child(img(image).absolute().left_0().top_0().w(px(vw)).h(px(vh))))
            .child(page)
            .child(div().absolute().top(px(NAV_H)).left_0().right_0().bottom_0().child(self.skin.clone()))
            .child(div().absolute().top(px(NAV_H)).left_0().right_0().bottom_0().child(self.options.clone()))
            .child(div().absolute().top(px(NAV_H)).left_0().right_0().bottom_0().child(self.launch.clone()))
            .children(self.account_menu.then(|| self.account_menu(cx)))
            .child(navbar(self.logo.clone(), signed_in, self.account_menu, cx));
        root
    }
}

impl Launcher {
    /// The signed-in screen for the selected pack: stage, cards, ribbons and the
    /// details below.
    #[allow(clippy::too_many_arguments)]
    fn screen(
        &mut self,
        pack: Rc<Pack>,
        time: f32,
        since_switch: f32,
        viewport_w: f32,
        vh: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected;
        let (prev, next) = (self.prev_index(), self.next_index());
        let play = self.play_bounds.get();

        // charEnterFromRight/Left: 0.38s, from translateX(±46) translateY(-14) scale(.76) opacity .35.
        let p = ease_out_expo(since_switch / 0.38);
        let from_x = if self.direction == Direction::Next { 46.0 } else { -46.0 };
        let center_t = CharTransform {
            scale: lerp(0.76, 1.0, p),
            dx: from_x * (1.0 - p),
            dy: -14.0 * (1.0 - p),
            opacity: lerp(0.35, 1.0, p),
        };
        // charSideEnter: 0.35s, scale .68 → .75, translateY -20 → -16, opacity .7 → 1 (× the .45 rest opacity).
        let ps = ease_out_expo(since_switch / 0.35);
        let side_t = || CharTransform {
            scale: lerp(0.68, 0.75, ps),
            dx: 0.0,
            dy: lerp(-20.0, -16.0, ps),
            opacity: lerp(0.7, 1.0, ps) * 0.45,
        };

        // Stage characters: the pack's model in the player's skin, all at the same
        // angle; the selected one plays `idle`, the others `inactive`. Rendered in the background; the last frame is shown.
        let dpr = window.scale_factor();
        // The models stand still while the stage switches (rendering their new frames
        // then made the slide stutter), and go on from the same pose after.
        let stage_time = time - self.stage_paused - since_switch.min(STAGE_PAUSE);
        let look_key = self.skin.read(cx).look_key();
        if self.stage.read(cx).wants_look(look_key) {
            let (skin, cape) = self.skin.read(cx).look();
            self.stage.update(cx, |stage, cx| stage.set_look(look_key, skin, cape, cx));
        }
        let packs = self.packs.clone();
        let url = |idx: usize| stage::model_url(&packs[idx].model_url);
        let (prev_url, center_url, next_url) = (url(prev), url(selected), url(next));
        let (prev_img, center_img, next_img) = self.stage.update(cx, |stage, cx| {
            const YAW: f32 = 0.3;
            let shot = |slot: &'static str, g: &CharGeometry, yaw: f32, fps: f32| Shot {
                track: if slot == "center" { Track::Idle } else { Track::Inactive },
                slot,
                url: "",
                width: g.box_w,
                height: g.img_h,
                scale: dpr,
                yaw,
                color: 0,
                t: stage_time,
                fps,
            };
            (
                stage.frame(Shot { url: &prev_url, color: packs[prev].color, ..shot("prev", &SIDE_CHAR, YAW, 30.0) }, cx),
                stage.frame(
                    Shot { url: &center_url, color: packs[selected].color, ..shot("center", &CENTER_CHAR, YAW, CENTER_FPS) },
                    cx,
                ),
                stage.frame(Shot { url: &next_url, color: packs[next].color, ..shot("next", &SIDE_CHAR, YAW, 30.0) }, cx),
            )
        });
        for old in self.stage.update(cx, |stage, _| stage.take_retired()) {
            window.drop_image(old).ok();
        }

        let side = |idx: usize, slot: &'static str, cx: &mut Context<Self>| {
            let target = &packs[idx];
            character(
                ElementId::Name(format!("{slot}-{}", target.id).into()),
                target.color,
                if slot == "prev" { prev_img.clone() } else { next_img.clone() },
                &SIDE_CHAR,
                side_t(),
                dpr,
            )
            .cursor_pointer()
            .hover(|s| s.opacity(0.8))
            .on_click(cx.listener(move |this, _, _, cx| {
                if slot == "prev" { this.go_prev(cx) } else { this.go_next(cx) }
            }))
        };

        let stage = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .gap_4()
            .child(side(prev, "prev", cx))
            // The center character's place in the row; it is drawn below, after both sides.
            .child(div().flex_none().w(px(CENTER_CHAR.box_w)).h(px(CENTER_CHAR.box_h)))
            .child(side(next, "next", cx))
            // Drawn last so the center model, whose render reaches past its slot, covers the
            // half-transparent side models instead of showing through under the right one.
            // The row is symmetric, so centering in the stage puts it on its spacer.
            .child(
                div().absolute().inset_0().flex().items_center().justify_center().child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(particles(&self.particles_back, pack.color, time))
                        .child(character(
                            ElementId::Name(format!("center-{}", pack.id).into()),
                            pack.color,
                            center_img,
                            &CENTER_CHAR,
                            center_t,
                            dpr,
                        ))
                        .child(particles(&self.particles_front, pack.color, time)),
                ),
            );

        // titleFadeUp: 0.28s ease-out, from 6px below and transparent.
        let tp = cubic_bezier(0.0, 0.0, 0.58, 1.0, since_switch / 0.28);
        let title_row = div()
            .flex()
            .items_center()
            .gap_5()
            .mb_4()
            .child(icon_button("prev-pack", "chevron-left").on_click(cx.listener(|this, _, _, cx| this.go_prev(cx))))
            .child(
                div()
                    .w(px(256.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .top(px(6.0 * (1.0 - tp)))
                            .opacity(tp)
                            .truncate()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .child(pack.name.clone()),
                    ),
            )
            .child(icon_button("next-pack", "chevron-right").on_click(cx.listener(|this, _, _, cx| this.go_next(cx))));

        let play_state = self.play_state(&pack, cx);
        let action_row = div()
            .flex()
            .items_center()
            .gap_5()
            .child(icon_button("customize", "shirt-pixel").on_click(cx.listener(|this, _, window, cx| {
                this.skin.update(cx, |skin, cx| skin.open(window, cx));
            })))
            .child(play_button(play_state, time, self.play_bounds.clone(), cx))
            .child(icon_button("settings", "sliders-pixel").on_click(cx.listener(|this, _, window, cx| {
                this.options.update(cx, |options, cx| options.open(Scope::Pack, window, cx));
            })));

        // Cards: the first half on the left, the rest on the right; a long list scrolls.
        let column = |id: &'static str, range: std::ops::Range<usize>, cx: &mut Context<Self>, this: &Self| {
            div()
                .id(id)
                .w(px(288.))
                .flex_none()
                .max_h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(range.map(|i| modpack_card(&this.packs[i], i, i == this.selected, time, cx).into_any_element()))
        };
        let half = self.packs.len().div_ceil(2);

        let main = div()
            .relative()
            .w_full()
            .max_w(px(1152.))
            .h_full()
            .flex()
            .flex_row()
            .items_start()
            .justify_between()
            .gap_8()
            .child(column("cards-left", 0..half, cx, self))
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .py_4()
                    .child(stage)
                    .child(title_row)
                    .child(action_row),
            )
            .child(column("cards-right", half..self.packs.len(), cx, self));

        let scale = window.scale_factor();
        self.request_strips(viewport_w, scale, cx);
        let strips_img = self.layers.strips.get(&pack.color).cloned();
        let upload = self.layers.to_upload.pop();
        let upper = self.labels(self.selected, false, window);
        let lower = self.labels(self.selected, true, window);
        // Warm one pack/strip per frame until every label svg has been rasterized.
        let warm = if self.warmed < self.packs.len() * 2 {
            let (idx, is_lower) = (self.warmed / 2, self.warmed % 2 == 1);
            self.warmed += 1;
            self.labels(idx, is_lower, window)
        } else {
            Rc::new(Vec::new())
        };

        // Smooth scroll requested by the hint.
        if let Some((start, from, to)) = self.scroll_anim {
            let p = (start.elapsed().as_secs_f32() / 0.6).min(1.0);
            let y = lerp(from, to, cubic_bezier(0.65, 0.0, 0.35, 1.0, p));
            self.scroll.set_offset(point(px(0.), px(y)));
            if p >= 1.0 {
                self.scroll_anim = None;
            }
        }
        let scroll_y = -f(self.scroll.offset().y);

        // First screen: exactly the visible page height, so the details stay below the fold.
        let hero = self.hero_bounds.get();
        let hero_bounds = self.hero_bounds.clone();
        let hero_el = div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(vh - NAV_H))
            .child(canvas(move |b, _, _| hero_bounds.set(b), |_, _, _, _| {}).absolute().size_full())
            // No ribbons for a pack without a mod list.
            .when(play.size.height > px(0.) && hero.size.height > px(0.) && !upper.is_empty(), |d| {
                // Both measured last frame (in window space); we redraw every frame and
                // they scroll together, so the difference is stable.
                let top = f(play.bottom()) - f(hero.top()) + RIBBON_GAP - RIBBON_UPPER_TOP;
                d.child(mod_ribbons(&upper, &lower, strips_img, &warm, time, viewport_w, top))
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .p_8()
                    .pb(px(120.))
                    .child(main),
            )
            .child(scroll_hint(time, scroll_y, pack.color, self.hint_hover_level(), cx));

        div()
            .id("page")
            .absolute()
            .top(px(NAV_H))
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .when_some(upload, |d, image| d.child(img(image).absolute().size(px(1.)).opacity(0.)))
            .child(hero_el)
            .child(details(&pack))
            .into_any_element()
    }
}

/// What the screen waits for while there are no packs to show.
enum Loading {
    /// Catalog or permissions still coming.
    Busy,
    /// The catalog didn't load: why, and a retry.
    Failed(SharedString),
    /// Loaded, but there is nothing the player can see.
    Empty,
}

/// Shown until the catalog is in: the logo, a pixel bar with a block of cells
/// running across it, and what's going on (or what went wrong, with a retry).
fn loading_page(logo: Arc<Image>, status: Loading, time: f32, cx: &mut Context<Launcher>) -> impl IntoElement {
    const CELLS: i32 = 16;
    const CELL: f32 = 8.;
    const RUN: i32 = 4;
    let t = i18n::t();
    // The block steps one cell at a time (pixel motion), enters and leaves the ends.
    let head = ((time * 14.0) as i32).rem_euclid(CELLS + RUN) - RUN;
    let (busy, failed) = (matches!(status, Loading::Busy), matches!(status, Loading::Failed(_)));
    let bar = div().flex().gap(px(2.)).children((0..CELLS).map(move |i| {
        let color = if failed {
            hexa(0xef4444, 0.5)
        } else if busy && i >= head && i < head + RUN {
            hex(EMERALD_500)
        } else {
            hexa(WHITE, 0.08)
        };
        div().size(px(CELL)).bg(color)
    }));
    let note: SharedString = match &status {
        Loading::Busy => t.loading.into(),
        Loading::Failed(e) => e.clone(),
        Loading::Empty => t.no_modpacks.into(),
    };
    let retry = failed.then(|| {
        div()
            .id("catalog-retry")
            .mt_2()
            .h(px(32.))
            .px_4()
            .flex()
            .items_center()
            .bg(hexa(WHITE, 0.06))
            .text_sm()
            .text_color(hex(WHITE))
            .cursor_pointer()
            .hover(|s| s.bg(hexa(WHITE, 0.1)))
            .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.reload_modpacks(cx))))
            .child(t.retry)
    });
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_5()
        .child(img(logo).size(px(40.)).flex_none())
        .child(bar)
        .child(
            div()
                .max_w(px(420.))
                .text_center()
                .font_family(MONO)
                .text_size(px(12.))
                .text_color(hex(ZINC_400))
                .child(note),
        )
        .children(retry)
}

/// Mouse outline under the marquee with a wheel that keeps sliding down, in the pack
/// color: says "scroll". Fades out as the page scrolls; clicking it scrolls to the
/// details.
fn scroll_hint(time: f32, scroll_y: f32, color: u32, hover: f32, cx: &mut Context<Launcher>) -> impl IntoElement {
    const W: f32 = 22.;
    const H: f32 = 34.;
    const WHEEL_W: f32 = 4.;
    const WHEEL_H: f32 = 10.;
    const WHEEL_TOP: f32 = 6.;
    let fade = (1.0 - scroll_y / 120.0).clamp(0.0, 1.0);
    // The wheel stays put; a bright gradient band flows down through it on a loop.
    let p = (time % 1.4) / 1.4;
    let band_top = lerp(-WHEEL_H, WHEEL_H, p);
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(6.))
        .h(px(44.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .id("scroll-hint")
                .relative()
                .w(px(W))
                .h(px(H))
                .rounded(px(7.))
                .border_2()
                .border_color(mix(hexa(ZINC_400, 0.8), hex(ZINC_300), hover))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_hint_hover(*hovered, cx)))
                .opacity(fade)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.scroll_to_details(cx)))
                .child(
                    div()
                        .absolute()
                        // Inside the 2px border.
                        .left(px((W - 4.0 - WHEEL_W) / 2.0))
                        .top(px(WHEEL_TOP - 2.0))
                        .w(px(WHEEL_W))
                        .h(px(WHEEL_H))
                        .overflow_hidden()
                        .bg(hexa(color, 0.5))
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(band_top))
                                .w_full()
                                .h(px(WHEEL_H))
                                .bg(linear_gradient(
                                    180.,
                                    linear_color_stop(hexa(color, 0.0), 0.),
                                    linear_color_stop(hex(color), 1.),
                                )),
                        ),
                ),
        )
}

/// Details of the selected pack, below the first screen: only its description (a
/// BlockNote document).
fn details(pack: &Pack) -> impl IntoElement {
    const CONTENT_W: f32 = 720.;
    div()
        .flex_none()
        .w_full()
        .flex()
        .justify_center()
        .px_8()
        .pt(px(40.))
        .pb(px(64.))
        .bg(hexa(BG, 0.92))
        .border_t_1()
        .border_color(hexa(WHITE, 0.06))
        // A centered reading column.
        .child(
            div()
                .w_full()
                .max_w(px(CONTENT_W))
                .child(blocknote::render(
                    &blocknote::parse_cached(&pack.description, pack.description_is_markdown),
                    pack.color,
                    &pack.id,
                )),
        )
}

const NAV_H: f32 = 40.;
/// Titlebar background, darker than the page.
const TOPBAR_BG: u32 = 0x0e0e11;

/// Room left of the titlebar items for macOS's own window buttons (traffic lights).
const MAC_BUTTONS_W: f32 = if cfg!(target_os = "macos") { 72. } else { 0. };

/// Thin top bar that doubles as the window's titlebar: logo and name on a near-black
/// strip, dragging it moves the window, right-click opens the system window menu, and
/// minimize / close sit on the right (no maximize: the window has a fixed size). On
/// macOS the system's own buttons stay, on the left.
fn navbar(logo: Arc<Image>, signed_in: bool, menu_open: bool, cx: &mut Context<Launcher>) -> impl IntoElement {
    let control = |id: &'static str, icon_name: &'static str, hover_bg: Hsla, area: WindowControlArea| {
        div()
            .id(id)
            .group(id)
            .w(px(44.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            // Windows: the system handles presses on its caption buttons.
            .window_control_area(area)
            // Don't let a press on a button start a window drag.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                svg()
                    .path(format!("icons/{icon_name}.svg"))
                    .size(px(16.))
                    .text_color(hex(ZINC_400))
                    .group_hover(id, |s| s.text_color(hex(WHITE))),
            )
    };
    let t = i18n::t();

    div()
        .id("titlebar")
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(NAV_H))
        .pl(px(16. + MAC_BUTTONS_W))
        .flex()
        .items_center()
        .gap(px(6.))
        .bg(hex(TOPBAR_BG))
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
        .on_mouse_down(MouseButton::Right, |e, window, _| window.show_window_menu(e.position))
        // Logo + name centered on the whole bar; no handlers, so dragging over it
        // still moves the window.
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(img(logo).size(px(14.)).flex_none())
                .child(div().text_sm().text_color(hex(WHITE)).child("Harmoniya")),
        )
        .when(signed_in, |d| {
            d.child(
                bar_item("account", "user", Some(t.account))
                    .when(menu_open, |d| d.bg(hexa(WHITE, 0.06)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.account_menu = !this.account_menu;
                        cx.notify();
                    })),
            )
        })
        .child(bar_item("app-settings", "settings", Some(t.settings)).on_click(cx.listener(
            |this, _, window, cx| {
                this.account_menu = false;
                this.options.update(cx, |options, cx| options.open(Scope::Launcher, window, cx))
            },
        )))
        .child(div().flex_1())
        .when(!cfg!(target_os = "macos"), |d| {
            d.child(
                control("minimize", "minus", hexa(WHITE, 0.08), WindowControlArea::Min)
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(
                control("close", "x", hex(0xdc2626), WindowControlArea::Close)
                    .on_click(|_, window, cx| crate::close_main_window(window, cx)),
            )
        })
}

impl Launcher {
    /// The account menu under its titlebar item: who is signed in, the skin dialog
    /// and signing out. A press outside closes it.
    fn account_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = i18n::t();
        let state = self.state.read(cx);
        let name = state.user.as_ref().map(|u| u.username.clone()).unwrap_or_default();
        let rank = state.permissions.as_ref().and_then(|p| p.rank(state.selection.selected_modpack_id.as_deref()));
        let head = state
            .skin_profile
            .as_ref()
            .and_then(|p| p.skin_url.as_ref())
            .and_then(|url| state.head_cache.get(url).cloned());
        // `danger`: red text and icon (log out), brighter on hover.
        let item = |id: &'static str, icon_name: &'static str, label: &'static str, danger: bool| {
            let (text, icon, hover) =
                if danger { (0xf87171, 0xf87171, 0xfca5a5) } else { (ZINC_300, ZINC_400, WHITE) };
            div()
                .id(id)
                .group(id)
                .h(px(34.))
                .px_3()
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(13.))
                .text_color(hex(text))
                .cursor_pointer()
                .hover(move |s| s.bg(hexa(WHITE, 0.06)).text_color(hex(hover)))
                .child(
                    svg()
                        .path(format!("icons/{icon_name}.svg"))
                        .size(px(14.))
                        .text_color(hex(icon))
                        .group_hover(id, move |s| s.text_color(hex(hover))),
                )
                .child(label)
        };
        let menu = div()
            .id("account-menu")
            .absolute()
            .top(px(NAV_H + 4.))
            .left(px(12. + MAC_BUTTONS_W))
            .w(px(220.))
            .flex()
            .flex_col()
            .py_1()
            .bg(hex(crate::ui::modal::PANEL_BG))
            .shadow(vec![BoxShadow {
                color: hexa(BLACK, 0.5),
                offset: point(px(0.), px(8.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_3()
                    .py_2()
                    .mb_1()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(hexa(WHITE, 0.06))
                    .child(match head {
                        Some(head) => img(head).size(px(28.)).flex_none().into_any_element(),
                        None => div().size(px(28.)).flex_none().bg(hexa(WHITE, 0.08)).into_any_element(),
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().truncate().text_sm().font_weight(FontWeight::BOLD).child(name))
                            .when_some(rank, |d, (text, color)| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(color.map_or(hex(ZINC_400), hex))
                                        .child(text),
                                )
                            }),
                    ),
            )
            .child(item("menu-skin", "shirt", t.skin, false).on_click(cx.listener(|this, _, window, cx| {
                this.account_menu = false;
                this.skin.update(cx, |skin, cx| skin.open(window, cx));
            })))
            .child(item("menu-logout", "log-out", t.nav_logout, true).on_click(cx.listener(|this, _, _, cx| {
                this.account_menu = false;
                this.state.update(cx, |s, cx| s.logout(cx));
            })));
        // Full-window catcher under the menu: a press anywhere else closes it, and
        // nothing behind it hovers or scrolls while the menu is open.
        div()
            .id("account-menu-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.account_menu = false;
                    cx.notify();
                }),
            )
            .child(menu)
            .into_any_element()
    }
}

/// Titlebar entry after the name: small icon + lowercase label, no action yet.
fn bar_item(id: &'static str, icon_name: &'static str, label: Option<&'static str>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .group(id)
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(hexa(WHITE, 0.06)))
        // Don't let a press on the item start a window drag.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            svg()
                .path(format!("icons/{icon_name}.svg"))
                .size(px(12.))
                .text_color(hex(ZINC_400))
                .group_hover(id, |s| s.text_color(hex(WHITE))),
        )
        .when_some(label, |d, label| {
            d.child(
                div()
                    .text_xs()
                    .text_color(hex(ZINC_400))
                    .group_hover(id, |s| s.text_color(hex(WHITE)))
                    .child(label),
            )
        })
}
