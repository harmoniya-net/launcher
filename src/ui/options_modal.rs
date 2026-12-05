//! Options dialog, in two modes sharing one form:
//! - modpack options (slider, select, text, file, directory, and features that
//!   switch options of their own), from the selected pack's bundle head, opened
//!   from the sliders button by Play;
//! - launcher settings (install folder, hide to tray, language, update), opened
//!   from the settings item in the titlebar.
//!
//! Every change is saved right away (into `AppState::settings`).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, DispatchPhase, Entity, FocusHandle, Hsla, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathPromptOptions,
    Pixels, Render, SharedString, Styled, Window, canvas, div, prelude::*, px, relative, svg,
};

use crate::i18n::{self, Lang};
use crate::state::{AppState, ManualUpdate};
use crate::ui::modal::{self, Fade};
use crate::ui::pack_options::{self, Opt, PackOptions, fmt_num};
use crate::ui::{MONO, ease_out_expo, hex, hexa};

const PANEL_W: f32 = 620.;
const PANEL_H: f32 = 580.;
const ZINC_300: u32 = 0xd4d4d8;
const ZINC_400: u32 = 0xa1a1aa;
const ZINC_500: u32 = 0x71717a;
const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;
/// Slider fill / thumb glide after a click on the track.
const SLIDER_GLIDE_S: f32 = 0.14;
const TOGGLE_S: f32 = 0.15;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The selected modpack's options.
    Pack,
    /// The launcher's own settings.
    Launcher,
}

/// A slider being dragged: its track geometry in window space and value mapping,
/// frozen at mouse-down so the cursor can roam anywhere while dragging.
#[derive(Clone)]
struct SliderDrag {
    name: SharedString,
    left: f32,
    width: f32,
    min: f64,
    max: f64,
    step: f64,
}

pub struct OptionsEditor {
    state: Entity<AppState>,
    /// Accent, set by the launcher every frame.
    pub color: u32,
    /// The selected pack: (id, bundle url), set by the launcher every frame.
    pub pack: Option<(String, String)>,
    scope: Scope,
    focus: FocusHandle,
    visible: Fade,
    text_focus: HashMap<SharedString, FocusHandle>,
    slider_geo: HashMap<SharedString, Rc<Cell<(f32, f32)>>>,
    slider_drag: Option<SliderDrag>,
    /// Per slider: (from, to, start) fractions of the shown glide.
    slider_tween: HashMap<SharedString, (f32, f32, Instant)>,
    /// Per feature: when its switch last flipped, for the knob slide.
    toggled_at: HashMap<SharedString, Instant>,
    /// The select whose dropdown is open.
    open_select: Option<SharedString>,
    scroll: modal::ScrollShades,
}

impl OptionsEditor {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self {
            state,
            color: 0x10b981,
            pack: None,
            scope: Scope::Pack,
            focus: cx.focus_handle(),
            visible: Fade::new(),
            text_focus: HashMap::new(),
            slider_geo: HashMap::new(),
            slider_drag: None,
            slider_tween: HashMap::new(),
            toggled_at: HashMap::new(),
            open_select: None,
            scroll: modal::ScrollShades::new(),
        }
    }

    pub fn open(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        // Switching mode while closed starts fresh; reopening keeps scroll etc.
        if self.scope != scope {
            self.scope = scope;
            self.open_select = None;
            self.scroll.handle.set_offset(gpui::point(px(0.), px(0.)));
        }
        if scope == Scope::Pack {
            // The form is the bundle's head: (re)read it, the last one shows meanwhile.
            if let Some((_, url)) = self.pack.clone() {
                self.state.update(cx, |s, cx| s.load_bundle_head(url, cx));
            }
        }
        self.visible.set(true);
        window.focus(&self.focus);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.visible.set(false);
        self.slider_drag = None;
        self.open_select = None;
        cx.notify();
    }

    /// The current choices for the shown options.
    fn options(&self, cx: &App) -> PackOptions {
        let state = self.state.read(cx);
        match self.scope {
            Scope::Pack => self
                .pack
                .as_ref()
                .and_then(|(id, _)| state.settings.modpack_options.get(id).cloned())
                .unwrap_or_default(),
            Scope::Launcher => {
                let mut o = PackOptions::default();
                if let Some(dir) = &state.settings.data_dir {
                    o.vars.insert(pack_options::INSTALL_DIR.into(), dir.clone());
                }
                o.vars.insert(pack_options::LANGUAGE.into(), state.settings.language.tag().into());
                o.features.insert(pack_options::CLOSE_TO_TRAY.into(), state.settings.close_to_tray);
                o
            }
        }
    }

    fn var(&self, name: &str, cx: &App) -> Option<String> {
        self.options(cx).vars.get(name).cloned()
    }

    fn set_var(&mut self, name: &str, value: Option<String>, cx: &mut Context<Self>) {
        // A slider drag calls this on every mouse move; only real changes count.
        if self.var(name, cx) == value {
            return;
        }
        let name = name.to_string();
        match self.scope {
            Scope::Pack => {
                let Some((id, _)) = self.pack.clone() else { return };
                self.state.update(cx, |s, cx| s.set_option_value(id, name, value, cx));
            }
            Scope::Launcher => match name.as_str() {
                pack_options::INSTALL_DIR => self.state.update(cx, |s, cx| s.set_data_dir(value, cx)),
                pack_options::LANGUAGE => {
                    let lang = if value.as_deref() == Some("en") { Lang::En } else { Lang::Uk };
                    self.state.update(cx, |s, cx| s.set_language(lang, cx));
                }
                _ => {}
            },
        }
        cx.notify();
    }

    fn set_feature(&mut self, name: SharedString, on: bool, cx: &mut Context<Self>) {
        self.toggled_at.insert(name.clone(), Instant::now());
        match self.scope {
            Scope::Pack => {
                let Some((id, _)) = self.pack.clone() else { return };
                self.state.update(cx, |s, cx| s.set_feature(id, name.to_string(), on, cx));
            }
            Scope::Launcher => {
                if name.as_ref() == pack_options::CLOSE_TO_TRAY {
                    self.state.update(cx, |s, cx| s.set_close_to_tray(on, cx));
                }
            }
        }
        cx.notify();
    }

    fn pick_path(&mut self, name: SharedString, directory: bool, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(picked))) = paths.await else { return };
            let Some(path) = picked.into_iter().next() else { return };
            this.update(cx, |this, cx| this.set_var(&name, Some(path.to_string_lossy().into_owned()), cx))
                .ok();
        })
        .detach();
    }

    /// Map a window-space cursor x to the slider's stepped, clamped value and save it.
    fn apply_slider(&mut self, x: Pixels, drag: &SliderDrag, cx: &mut Context<Self>) {
        if drag.width <= 0.0 {
            return;
        }
        let frac = ((f32::from(x) - drag.left) / drag.width).clamp(0.0, 1.0) as f64;
        let raw = drag.min + frac * (drag.max - drag.min);
        let stepped = if drag.step > 0.0 { (raw / drag.step).round() * drag.step } else { raw };
        let value = stepped.clamp(drag.min.min(drag.max), drag.min.max(drag.max));
        self.set_var(&drag.name, Some(fmt_num(value)), cx);
    }

    /// While a slider is dragged, follow the cursor at the window level.
    fn track_slider_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slider_drag.is_none() {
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
                    let Some(drag) = v.slider_drag.clone() else { return };
                    if e.pressed_button == Some(MouseButton::Left) {
                        v.apply_slider(e.position.x, &drag, cx);
                    } else {
                        v.slider_drag = None;
                        cx.notify();
                    }
                });
            }
        });
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                this.update(cx, |v, cx| {
                    v.slider_drag = None;
                    cx.notify();
                });
            }
        });
    }

    /// Fraction to draw for a slider now: snaps while dragged, glides otherwise.
    fn slider_shown(&mut self, name: &SharedString, frac: f32) -> f32 {
        let dragging = self.slider_drag.as_ref().is_some_and(|d| &d.name == name);
        let now = Instant::now();
        let entry = self.slider_tween.entry(name.clone()).or_insert((frac, frac, now));
        let progress = |e: &(f32, f32, Instant)| {
            let p = ease_out_expo(e.2.elapsed().as_secs_f32() / SLIDER_GLIDE_S);
            e.0 + (e.1 - e.0) * p
        };
        if dragging {
            *entry = (frac, frac, now);
        } else if (entry.1 - frac).abs() > 1e-4 {
            *entry = (progress(entry), frac, now);
        }
        progress(entry)
    }

    fn field(&mut self, option: &Opt, opts: &PackOptions, enabled: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (title, subtitle, control) = match option {
            Opt::Feature { name, title, subtitle, default, options } => {
                return self.feature(name.clone(), title.clone(), subtitle.clone(), *default, options, opts, window, cx);
            }
            Opt::Slider { name, title, subtitle, min, max, step, default, unit } => {
                (title, subtitle, self.slider(name.clone(), *min, *max, *step, *default, unit.clone(), opts, enabled, cx))
            }
            Opt::Select { name, title, subtitle, choices, default } => {
                (title, subtitle, self.select(name.clone(), choices, default, opts, enabled, cx))
            }
            Opt::Text { name, title, subtitle, default, placeholder } => {
                (title, subtitle, self.text(name.clone(), default.clone(), placeholder.clone(), opts, enabled, window, cx))
            }
            Opt::File { name, title, subtitle } => {
                (title, subtitle, self.path(name.clone(), false, None, false, opts, enabled, cx))
            }
            Opt::Directory { name, title, subtitle, default, reveal } => {
                (title, subtitle, self.path(name.clone(), true, default.clone(), *reveal, opts, enabled, cx))
            }
        };
        // Title, its description, then the control.
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py_3()
            .when(!enabled, |d| d.opacity(0.4))
            .child(labels(title.clone(), subtitle.clone()))
            .child(control)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn feature(
        &mut self,
        name: SharedString,
        title: SharedString,
        subtitle: Option<SharedString>,
        default: bool,
        options: &[Opt],
        opts: &PackOptions,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = pack_options::feature_on(opts, &name, default);
        let children: Vec<_> = options.iter().map(|o| self.field(o, opts, on, window, cx)).collect();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_6()
                    .py_3()
                    .child(labels(title, subtitle).flex_1().min_w_0())
                    .child(self.toggle(name.clone(), on, cx)),
            )
            // Options under the switch, indented along a guide line.
            .when(!children.is_empty(), |d| d.child(
                div()
                    .ml(px(2.))
                    .pl_4()
                    .border_l_2()
                    .border_color(if on { hexa(self.color, 0.5) } else { hexa(WHITE, 0.08) })
                    .flex()
                    .flex_col()
                    .children(children),
            ))
            .into_any_element()
    }

    /// Pixel switch: a square knob that slides inside a bordered track.
    fn toggle(&mut self, name: SharedString, on: bool, cx: &mut Context<Self>) -> AnyElement {
        const W: f32 = 34.;
        const KNOB: f32 = 10.;
        let (off_x, on_x) = (2., W - 4. - 2. - KNOB);
        let p = self.toggled_at.get(&name).map_or(1.0, |at| ease_out_expo(at.elapsed().as_secs_f32() / TOGGLE_S));
        let x = if on { off_x + (on_x - off_x) * p } else { on_x + (off_x - on_x) * p };
        let accent = hex(self.color);
        div()
            .id(SharedString::from(format!("toggle-{name}")))
            .relative()
            .flex_none()
            .w(px(W))
            .h(px(18.))
            .border_2()
            .border_color(if on { accent } else { hexa(WHITE, 0.2) })
            .bg(if on { hexa(self.color, 0.2) } else { hexa(BLACK, 0.3) })
            .cursor_pointer()
            .when(!on, |d| d.hover(|s| s.border_color(hexa(WHITE, 0.35))))
            .on_click(cx.listener(move |this, _, _, cx| this.set_feature(name.clone(), !on, cx)))
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(x))
                    .size(px(KNOB))
                    .bg(if on { accent } else { hex(ZINC_400) }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn slider(
        &mut self,
        name: SharedString,
        min: f64,
        max: f64,
        step: f64,
        default: f64,
        unit: Option<SharedString>,
        opts: &PackOptions,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = opts.vars.get(name.as_ref()).and_then(|v| v.parse::<f64>().ok()).unwrap_or(default);
        let frac = if max > min { ((cur - min) / (max - min)).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let shown = self.slider_shown(&name, frac);
        let accent = hex(self.color);
        let with_unit = |n: f64| match &unit {
            Some(u) => format!("{} {u}", fmt_num(n)),
            None => fmt_num(n),
        };

        let geo = self.slider_geo.entry(name.clone()).or_insert_with(|| Rc::new(Cell::new((0.0, 0.0)))).clone();
        let measure = geo.clone();
        let track = div()
            .id(SharedString::from(format!("slider-{name}")))
            .relative()
            .h(px(20.))
            .flex()
            .items_center()
            .child(
                div()
                    .w_full()
                    .h(px(4.))
                    .bg(hexa(WHITE, 0.1))
                    .child(div().h_full().w(relative(shown)).bg(accent)),
            )
            .child(div().absolute().top(px(2.)).left(relative(shown)).ml(px(-4.)).w(px(8.)).h(px(16.)).bg(hex(WHITE)))
            .child(
                canvas(move |b, _, _| measure.set((f32::from(b.origin.x), f32::from(b.size.width))), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .when(enabled, |d| {
                d.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        let (left, width) = geo.get();
                        let drag = SliderDrag { name: name.clone(), left, width, min, max, step };
                        this.apply_slider(e.position.x, &drag, cx);
                        this.slider_drag = Some(drag);
                        cx.notify();
                    }),
                )
            });

        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(track)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .font_family(MONO)
                            .text_size(px(10.))
                            .text_color(hex(ZINC_500))
                            .child(with_unit(min))
                            .child(with_unit(max)),
                    ),
            )
            .child(
                div()
                    .w(px(92.))
                    .flex_none()
                    .text_right()
                    .font_family(MONO)
                    .text_sm()
                    .text_color(hex(WHITE))
                    .child(with_unit(cur)),
            )
            .into_any_element()
    }

    fn select(
        &mut self,
        name: SharedString,
        choices: &[(SharedString, SharedString)],
        default: &SharedString,
        opts: &PackOptions,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = opts.vars.get(name.as_ref()).map(String::as_str).unwrap_or(default.as_ref()).to_string();
        let current_label =
            choices.iter().find(|(v, _)| v.as_ref() == current).map_or(current.clone(), |(_, l)| l.to_string());
        let open = enabled && self.open_select.as_ref() == Some(&name);
        let accent = hex(self.color);
        let button_id: SharedString = format!("select-{name}").into();

        let button = div()
            .id(gpui::ElementId::Name(button_id.clone()))
            .group(button_id.clone())
            .h(px(36.))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .bg(hexa(BLACK, 0.35))
            .text_size(px(13.))
            .text_color(hex(WHITE))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(hexa(WHITE, 0.05)))
                    .when(open, |d| d.bg(hexa(WHITE, 0.05)))
                    // On press, not click: a press outside closes the list first.
                    .on_mouse_down(MouseButton::Left, {
                        let name = name.clone();
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.focus);
                            this.open_select = if open { None } else { Some(name.clone()) };
                            cx.notify();
                        })
                    })
            })
            .child(current_label)
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .size(px(14.))
                    .text_color(hex(ZINC_400))
                    .group_hover(button_id, |s| s.text_color(hex(WHITE))),
            );

        // The list paints after everything else (deferred), so it overlaps the
        // options below instead of pushing them down.
        let list = open.then(|| {
            gpui::deferred(
                div()
                    .id(SharedString::from(format!("select-list-{name}")))
                    .absolute()
                    .top(px(38.))
                    .left_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .py_1()
                    .bg(hex(modal::PANEL_BG))
                    .shadow(vec![gpui::BoxShadow {
                        color: hexa(BLACK, 0.5),
                        offset: gpui::point(px(0.), px(8.)),
                        blur_radius: px(24.),
                        spread_radius: px(0.),
                    }])
                    .occlude()
                    .children(choices.iter().map(|(value, label)| {
                        let active = value.as_ref() == current;
                        let (name, value, label) = (name.clone(), value.clone(), label.clone());
                        div()
                            .id(SharedString::from(format!("choice-{name}-{value}")))
                            .h(px(32.))
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(13.))
                            .cursor_pointer()
                            .text_color(hex(if active { WHITE } else { ZINC_300 }))
                            .hover(|s| s.bg(hexa(WHITE, 0.06)).text_color(hex(WHITE)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_select = None;
                                    this.set_var(&name, Some(value.to_string()), cx);
                                    cx.notify();
                                }),
                            )
                            // Square marker in the accent for the chosen one.
                            .child(div().size(px(6.)).when(active, |d| d.bg(accent)))
                            .child(label)
                    })),
            )
            .with_priority(1)
        });

        div().relative().child(button).children(list).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        name: SharedString,
        default: Option<SharedString>,
        placeholder: Option<SharedString>,
        opts: &PackOptions,
        enabled: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = self.text_focus.entry(name.clone()).or_insert_with(|| cx.focus_handle()).clone();
        let value = opts.vars.get(name.as_ref()).cloned().or(default.as_ref().map(|d| d.to_string())).unwrap_or_default();
        let focused = handle.is_focused(window);
        let empty = value.is_empty();
        // Blinking caret while focused.
        let caret = focused && blink_on();
        div()
            .id(SharedString::from(format!("text-{name}")))
            .track_focus(&handle)
            .h(px(36.))
            .px_3()
            .flex()
            .items_center()
            .bg(hexa(BLACK, 0.35))
            .border_1()
            // Border only while typing; transparent otherwise so nothing shifts.
            .border_color(if focused { hex(self.color) } else { hexa(WHITE, 0.0) })
            .font_family(MONO)
            .text_size(px(13.))
            .overflow_hidden()
            .when(enabled, |d| {
                let focus = handle.clone();
                d.cursor_text()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        focus.focus(window);
                    })
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                        let ks = &e.keystroke;
                        if ks.modifiers.control || ks.modifiers.platform {
                            return;
                        }
                        let mut cur =
                            this.var(&name, cx).or(default.as_ref().map(|d| d.to_string())).unwrap_or_default();
                        match ks.key.as_str() {
                            "backspace" => {
                                cur.pop();
                            }
                            "enter" | "escape" => {
                                // Leave the field; Escape doesn't close the dialog from here.
                                window.focus(&this.focus);
                                cx.stop_propagation();
                                cx.notify();
                                return;
                            }
                            "tab" => return,
                            _ => match &ks.key_char {
                                Some(ch) => cur.push_str(ch),
                                None => return,
                            },
                        }
                        cx.stop_propagation();
                        this.set_var(&name, Some(cur), cx);
                    }))
            })
            .map(|d| {
                if empty && !focused {
                    d.child(div().text_color(hex(ZINC_500)).child(placeholder.clone().unwrap_or("—".into())))
                } else {
                    d.child(div().text_color(hex(WHITE)).child(value))
                        .when(caret, |d| d.child(div().w(px(1.)).h(px(16.)).bg(hex(WHITE))))
                }
            })
            .into_any_element()
    }

    /// File / folder field. With a `default`, an unset field shows it dimmed and the
    /// clear button becomes "reset to default"; `reveal` adds an open-folder button.
    #[allow(clippy::too_many_arguments)]
    fn path(
        &mut self,
        name: SharedString,
        directory: bool,
        default: Option<String>,
        reveal: bool,
        opts: &PackOptions,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = opts.vars.get(name.as_ref()).cloned();
        let has_default = default.is_some();
        let effective = current.clone().or(default);
        let icon = if directory { "icons/folder.svg" } else { "icons/file.svg" };
        let pick_id: SharedString = format!("pick-{name}").into();
        // The whole field opens the picker; hovering it lights up the icon block.
        let field = div()
            .id(gpui::ElementId::Name(pick_id.clone()))
            .group(pick_id.clone())
            .flex()
            .items_center()
            .h(px(36.))
            .bg(hexa(BLACK, 0.35))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .on_click({
                        let name = name.clone();
                        cx.listener(move |this, _, _, cx| this.pick_path(name.clone(), directory, cx))
                    })
            })
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .w(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(hexa(WHITE, 0.06))
                    .when(enabled, |d| d.group_hover(pick_id.clone(), |s| s.bg(hexa(WHITE, 0.1))))
                    .child(
                        svg()
                            .path(icon)
                            .size(px(16.))
                            .text_color(hex(ZINC_400))
                            .when(enabled, |d| d.group_hover(pick_id, |s| s.text_color(hex(WHITE)))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(hex(if current.is_some() { WHITE } else { ZINC_500 }))
                    .child(effective.clone().map_or(i18n::t().not_set.to_string(), |p| truncate_start(&p, 40))),
            )
            .when(enabled && current.is_some(), |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("clear-{name}")))
                        .flex_none()
                        .size(px(34.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(hexa(WHITE, 0.06)))
                        .on_click({
                            let name = name.clone();
                            cx.listener(move |this, _, _, cx| {
                                // Clearing shouldn't also open the picker.
                                cx.stop_propagation();
                                this.set_var(&name, None, cx);
                            })
                        })
                        .child(
                            svg()
                                .path(if has_default { "icons/rotate-ccw.svg" } else { "icons/x.svg" })
                                .size(px(if has_default { 14. } else { 12. }))
                                .text_color(hex(ZINC_400)),
                        ),
                )
            });
        if !reveal {
            return field.into_any_element();
        }
        // Separate square button: open the folder in the file manager.
        let open_id: SharedString = format!("reveal-{name}").into();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(field.flex_1().min_w_0())
            .child(
                div()
                    .id(gpui::ElementId::Name(open_id.clone()))
                    .group(open_id.clone())
                    .flex_none()
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(hexa(WHITE, 0.06))
                    .when_some(effective.filter(|_| enabled), |d, path| {
                        d.cursor_pointer().hover(|s| s.bg(hexa(WHITE, 0.1))).on_click(move |_, _, cx| {
                            let path = std::path::PathBuf::from(&path);
                            std::fs::create_dir_all(&path).ok();
                            cx.open_with_system(&path);
                        })
                    })
                    .child(
                        svg()
                            .path("icons/folder-open.svg")
                            .size(px(16.))
                            .text_color(hex(ZINC_400))
                            .group_hover(open_id, |s| s.text_color(hex(WHITE))),
                    ),
            )
            .into_any_element()
    }

    /// "Update": a button, the running version and the last outcome.
    fn update_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = i18n::t();
        let version = format!("v{}", env!("CARGO_PKG_VERSION"));
        let status = update_status(&self.state.read(cx).manual_update);
        let state = self.state.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py_3()
            .child(labels(t.update_title_short.into(), Some(t.update_desc.into())))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id("update-now")
                            .h(px(36.))
                            .px_4()
                            .flex()
                            .items_center()
                            .bg(hexa(WHITE, 0.06))
                            .text_size(px(13.))
                            .text_color(hex(WHITE))
                            .cursor_pointer()
                            .hover(|s| s.bg(hexa(WHITE, 0.1)))
                            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.update_now(cx)))
                            .child(t.update_now),
                    )
                    .child(
                        div()
                            .font_family(MONO)
                            .text_size(px(12.))
                            .text_color(hex(ZINC_500))
                            .child(match status {
                                Some(status) => format!("{version} · {status}"),
                                None => version,
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// What a manual update press led to, if anything.
pub fn update_status(update: &ManualUpdate) -> Option<&'static str> {
    let t = i18n::t();
    match update {
        ManualUpdate::Idle => None,
        ManualUpdate::Checking => Some(t.update_checking),
        ManualUpdate::UpToDate => Some(t.update_up_to_date),
        ManualUpdate::Busy => Some(t.update_busy),
        ManualUpdate::Failed => Some(t.update_failed),
    }
}

/// Caret blink: on for half of every second.
fn blink_on() -> bool {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(true, |d| d.subsec_millis() < 500)
}

fn labels(title: SharedString, subtitle: Option<SharedString>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(div().text_sm().text_color(hex(WHITE)).child(title))
        .when_some(subtitle, |d, s| d.child(div().text_xs().text_color(hex(ZINC_500)).child(s)))
}

/// Keep the end of a long path visible.
fn truncate_start(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let kept: String = s.chars().skip(count - (max_chars - 1)).collect();
    format!("…{kept}")
}

impl Render for OptionsEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.visible.hidden() {
            return div().into_any_element();
        }
        window.request_animation_frame();
        self.track_slider_drag(window, cx);
        let shown = self.visible.shown();
        let accent: Hsla = hex(self.color);
        let opts = self.options(cx);
        let t = i18n::t();
        let (schema, note) = match self.scope {
            Scope::Pack => {
                let state = self.state.read(cx);
                let head = self.pack.as_ref().and_then(|(_, url)| state.bundle_heads.get(url));
                let pack_id = self.pack.as_ref().map_or("", |(id, _)| id.as_str());
                match head.and_then(|h| h.head.as_ref()) {
                    Some(head) => {
                        let schema =
                            pack_options::from_bundle(head.options.as_slice(), pack_id, state.permissions.as_ref());
                        let note = schema.is_empty().then_some(t.no_modpack_settings);
                        (schema, note)
                    }
                    None if head.is_some_and(|h| h.error.is_some()) => (Vec::new(), Some(t.modpack_settings_failed)),
                    None => (Vec::new(), Some(t.modpack_settings_loading)),
                }
            }
            Scope::Launcher => (pack_options::launcher(), None),
        };
        let mut fields: Vec<_> = schema.iter().map(|o| self.field(o, &opts, true, window, cx)).collect();
        if let Some(note) = note {
            fields.push(div().py_3().text_sm().text_color(hex(ZINC_400)).child(note).into_any_element());
        }
        if self.scope == Scope::Launcher {
            fields.push(self.update_row(cx));
        }

        let body = div()
            .id("options-body")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll.handle)
            .px(px(32.))
            .pt(px(20.))
            .pb_5()
            .flex()
            .flex_col()
            // A press anywhere else leaves a focused text field and closes a dropdown.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                window.focus(&this.focus);
                this.open_select = None;
                cx.notify();
            }))
            .children(fields);

        let shades = self.scroll.render();
        let panel = modal::panel("options-panel", PANEL_W, PANEL_H, shown, accent)
            .flex_col()
            .child(div().relative().flex_1().min_h_0().child(body).children(shades))
            .child(modal::close_button("options-close").on_click(cx.listener(|this, _, _, cx| this.close(cx))));

        modal::backdrop("options-modal", &self.focus, shown)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    if this.open_select.take().is_some() {
                        cx.notify();
                    } else {
                        this.close(cx);
                    }
                }
            }))
            .when(self.visible.is_open(), |d| {
                d.on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            })
            .child(div().opacity(shown).child(panel))
            .into_any_element()
    }
}
