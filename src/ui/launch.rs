//! Launch dialog: shown from "Play" while the selected pack installs and starts
//! (`AppState::launch_state`): the phase, a stepped progress bar, the files being
//! downloaded, and on failure what went wrong with a retry. Closing it cancels
//! the install (`AppState::close_modal`).

use gpui::{
    Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, Styled,
    Window, div, prelude::*, px, relative,
};
use harmoniya_launch::pipeline::{ErrorCode, LaunchError, LaunchProgress, LaunchState};

use crate::i18n;
use crate::state::{ActiveModal, AppState};
use crate::ui::modal::{self, Fade};
use crate::ui::{MONO, hex, hexa};

const PANEL_W: f32 = 620.;
const PANEL_H: f32 = 460.;
const WHITE: u32 = 0xffffff;
const ZINC_400: u32 = 0xa1a1aa;
const ZINC_500: u32 = 0x71717a;
const RED: u32 = 0xf87171;
/// Progress bar cells: the bar fills in whole pixel-art steps.
const CELLS: usize = 40;
/// Files listed at most (the rest are still downloading behind them).
const MAX_FILES: usize = 8;

pub struct LaunchDialog {
    state: Entity<AppState>,
    /// Accent and pack title, set by the launcher every frame.
    pub color: u32,
    pub title: String,
    focus: FocusHandle,
    visible: Fade,
}

impl LaunchDialog {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self { state, color: 0x22c55e, title: String::new(), focus: cx.focus_handle(), visible: Fade::new() }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.close_modal(cx));
    }
}

fn format_bytes(n: u64) -> String {
    const KB: f64 = 1024.;
    const MB: f64 = KB * 1024.;
    const GB: f64 = MB * 1024.;
    let f = n as f64;
    if f < KB {
        format!("{n} B")
    } else if f < MB {
        format!("{:.1} KB", f / KB)
    } else if f < GB {
        format!("{:.1} MB", f / MB)
    } else {
        format!("{:.2} GB", f / GB)
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// A bar of square cells, lit up to `frac`.
fn cells(frac: f32, color: u32, h: f32) -> impl IntoElement {
    let lit = (frac.clamp(0.0, 1.0) * CELLS as f32).round() as usize;
    div()
        .w_full()
        .h(px(h))
        .flex()
        .gap(px(2.))
        .children((0..CELLS).map(move |i| div().flex_1().h_full().bg(if i < lit { hex(color) } else { hexa(WHITE, 0.06) })))
}

fn message(text: &'static str) -> gpui::AnyElement {
    div().flex_1().flex().items_center().justify_center().text_sm().text_color(hex(ZINC_400)).child(text).into_any_element()
}

fn progress(p: &LaunchProgress, color: u32) -> gpui::AnyElement {
    let t = i18n::t();
    let files = p.files.iter().take(MAX_FILES).map(|f| {
        let bytes = match f.total {
            Some(total) => format!("{} / {}", format_bytes(f.bytes), format_bytes(total)),
            None => format_bytes(f.bytes),
        };
        let frac = f.total.filter(|t| *t > 0).map(|t| (f.bytes as f32 / t as f32).clamp(0.0, 1.0));
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_3()
                    .text_size(px(12.))
                    .child(div().flex_1().min_w_0().truncate().text_color(hex(WHITE)).child(file_name(&f.path).to_string()))
                    .child(div().flex_none().font_family(MONO).text_color(hex(ZINC_500)).child(bytes)),
            )
            .when_some(frac, |d, frac| {
                d.child(div().w_full().h(px(2.)).bg(hexa(WHITE, 0.06)).child(div().h_full().w(relative(frac)).bg(hexa(color, 0.7))))
            })
    });
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .justify_between()
                .items_end()
                .child(div().text_sm().text_color(hex(WHITE)).child(t.phase_label(p.phase)))
                .child(
                    div()
                        .font_family(MONO)
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(20.))
                        .text_color(hex(color))
                        .child(format!("{}%", p.percent)),
                ),
        )
        .child(cells(p.percent as f32 / 100.0, color, 14.))
        .when(!p.files.is_empty(), |d| {
            d.child(div().mt_3().pt_4().border_t_1().border_color(hexa(WHITE, 0.06)).flex().flex_col().gap_3().children(files))
        })
        .into_any_element()
}

fn error(e: &LaunchError, cx: &mut Context<LaunchDialog>) -> gpui::AnyElement {
    let t = i18n::t();
    let code = format!("{:?}", e.code).to_uppercase();
    let code = match e.phase {
        Some(phase) => format!("{code} · {}", t.phase_short(phase)),
        None => code,
    };
    let paths = (!e.paths.is_empty()).then(|| {
        div()
            .max_h(px(120.))
            .overflow_hidden()
            .p_3()
            .bg(hexa(0x000000, 0.35))
            .font_family(MONO)
            .text_size(px(11.))
            .text_color(hex(ZINC_400))
            .child(i18n::files_count(e.paths.len()))
            .children(e.paths.iter().take(50).map(|p| div().truncate().child(p.clone())))
    });
    let retry = (e.code != ErrorCode::Cancelled).then(|| {
        div()
            .id("launch-retry")
            .mt_2()
            .h(px(36.))
            .px_5()
            .flex()
            .items_center()
            .bg(hexa(WHITE, 0.08))
            .text_sm()
            .text_color(hex(WHITE))
            .cursor_pointer()
            .hover(|s| s.bg(hexa(WHITE, 0.12)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.launch_state = LaunchState::Idle;
                    s.start_launch(cx);
                })
            }))
            .child(t.retry)
    });
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(div().text_base().font_weight(FontWeight::BOLD).text_color(hex(RED)).child(t.error_label(e.code)))
        .child(div().font_family(MONO).text_size(px(11.)).text_color(hex(ZINC_500)).child(code))
        .child(div().text_sm().text_color(hex(WHITE)).child(e.message.clone()))
        .children(paths)
        .children(retry.map(|r| div().flex().child(r)))
        .into_any_element()
}

impl Render for LaunchDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.state.read(cx).active_modal == Some(ActiveModal::Launch);
        if open != self.visible.is_open() {
            self.visible.set(open);
            if open {
                window.focus(&self.focus);
            }
        }
        if self.visible.hidden() {
            return div().into_any_element();
        }
        window.request_animation_frame();
        let shown = self.visible.shown();
        let accent = hex(self.color);
        let launch = self.state.read(cx).launch_state.clone();
        let t = i18n::t();
        let body = match &launch {
            LaunchState::Idle | LaunchState::Starting => message(t.preparing),
            LaunchState::Progress(p) => progress(p, self.color),
            LaunchState::Error(e) => error(e, cx),
            LaunchState::Done { .. } => message(t.game_starting),
        };

        let panel = modal::panel("launch-panel", PANEL_W, PANEL_H, shown, accent)
            .flex_col()
            .p(px(32.))
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_xs().text_color(hex(ZINC_500)).child(t.launch_title))
                    .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(hex(WHITE)).child(self.title.clone())),
            )
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .child(modal::close_button("launch-close").on_click(cx.listener(|this, _, _, cx| this.close(cx))));

        modal::backdrop("launch-modal", &self.focus, shown)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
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
