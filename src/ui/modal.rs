//! Shared look of the dialogs (skin, modpack options): a dimmed backdrop under the
//! titlebar, a dark panel with HUD corners in the pack color, a close button, and a
//! short fade + slide on open and close.

use std::time::Instant;

use gpui::{
    BoxShadow, FocusHandle, Hsla, MouseButton, ParentElement, ScrollHandle, Stateful, Styled, div,
    linear_color_stop, linear_gradient, point, prelude::*, px, svg, Div,
};

use crate::ui::{ease_out_expo, hex, hexa};

pub const PANEL_BG: u32 = 0x141418;
/// HUD corners in the pack color on the panel (like the selected modpack card).
const CORNERS: bool = false;
/// Thin light outline around the panel.
const BORDER: bool = false;
const FADE_S: f32 = 0.22;
const ZINC_400: u32 = 0xa1a1aa;

/// Open / closed with the moment it last changed, for the fade.
pub struct Fade {
    open: bool,
    at: Instant,
}

impl Fade {
    pub fn new() -> Self {
        Self { open: false, at: Instant::now() }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set(&mut self, open: bool) {
        if self.open != open {
            self.open = open;
            self.at = Instant::now();
        }
    }

    /// 0 = hidden, 1 = fully shown.
    pub fn shown(&self) -> f32 {
        let p = ease_out_expo(self.at.elapsed().as_secs_f32() / FADE_S);
        if self.open { p } else { 1.0 - p }
    }

    /// Closed and done fading out: nothing to draw.
    pub fn hidden(&self) -> bool {
        !self.open && self.shown() <= 0.0
    }
}

/// The panel: fixed size, slid down a little while fading in (HUD corners if `CORNERS`).
/// Presses inside don't reach the backdrop (which closes the dialog).
pub fn panel(id: &'static str, w: f32, h: f32, shown: f32, accent: Hsla) -> Stateful<Div> {
    let corner = |top: bool, left: bool| {
        let d = div().absolute().w(px(12.)).h(px(12.)).border_color(accent);
        let d = if top { d.top(px(-1.)).border_t_2() } else { d.bottom(px(-1.)).border_b_2() };
        if left { d.left(px(-1.)).border_l_2() } else { d.right(px(-1.)).border_r_2() }
    };
    div()
        .id(id)
        .relative()
        .top(px(10.0 * (1.0 - shown)))
        .w(px(w))
        .h(px(h))
        .flex()
        .bg(hex(PANEL_BG))
        .when(BORDER, |d| d.border_1().border_color(hexa(0xffffff, 0.08)))
        .shadow(vec![BoxShadow {
            color: hexa(0x000000, 0.5),
            offset: point(px(0.), px(16.)),
            blur_radius: px(48.),
            spread_radius: px(0.),
        }])
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(CORNERS, |d| {
            d.child(corner(true, true))
                .child(corner(true, false))
                .child(corner(false, true))
                .child(corner(false, false))
        })
}

/// A 0..1 level that eases toward on / off over `SHADE_S`, reversing smoothly
/// from wherever it is when the target flips mid-way.
struct Tween {
    on: bool,
    at: Instant,
    from: f32,
}

const SHADE_S: f32 = 0.2;

impl Tween {
    fn new() -> Self {
        Self { on: false, at: Instant::now(), from: 0.0 }
    }

    fn level(&self) -> f32 {
        let target = if self.on { 1.0 } else { 0.0 };
        self.from + (target - self.from) * ease_out_expo(self.at.elapsed().as_secs_f32() / SHADE_S)
    }

    fn set(&mut self, on: bool) {
        if on != self.on {
            self.from = self.level();
            self.on = on;
            self.at = Instant::now();
        }
    }
}

/// Inner shades (with a thin edge line) at the edges of a scroll area that say
/// "there's more this way": at the bottom while more content is below, at the top
/// once scrolled down. Each fades in and out over `SHADE_S`. Track the area with
/// `handle`, and put `render()` in a `relative` box around it, after it; the shades
/// take no mouse input. Needs a redraw every frame while fading (the dialogs do).
pub struct ScrollShades {
    pub handle: ScrollHandle,
    top: Tween,
    bottom: Tween,
}

impl ScrollShades {
    pub fn new() -> Self {
        Self { handle: ScrollHandle::new(), top: Tween::new(), bottom: Tween::new() }
    }

    pub fn render(&mut self) -> [Div; 2] {
        const H: f32 = 28.;
        let y = -f32::from(self.handle.offset().y);
        let max = f32::from(self.handle.max_offset().height);
        self.top.set(y > 1.0);
        self.bottom.set(max - y > 1.0);
        let (top, bottom) = (self.top.level(), self.bottom.level());
        let shade = |a: f32| hexa(0x000000, 0.45 * a);
        let band = || div().absolute().left_0().right_0().h(px(H));
        // A thin light edge line on the shaded side only, fading with the shade.
        let line = |a: f32| div().absolute().left_0().right_0().h(px(1.)).bg(hexa(0xffffff, 0.08 * a));
        [
            band()
                .top_0()
                .bg(linear_gradient(180., linear_color_stop(shade(top), 0.), linear_color_stop(shade(0.), 1.)))
                .child(line(top).top_0()),
            band()
                .bottom_0()
                .bg(linear_gradient(180., linear_color_stop(shade(0.), 0.), linear_color_stop(shade(bottom), 1.)))
                .child(line(bottom).bottom_0()),
        ]
    }
}

/// ✕ flush in the panel's top-right corner; the caller adds `on_click`.
pub fn close_button(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .group(id)
        .absolute()
        .top_0()
        .right_0()
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(hexa(0xffffff, 0.06)))
        .child(
            svg()
                .path("icons/x.svg")
                .size(px(16.))
                .text_color(hex(ZINC_400))
                .group_hover(id, |s| s.text_color(hex(0xffffff))),
        )
}

/// Full-area dimmed backdrop that blocks the page under it and holds the keyboard
/// focus; the caller adds the close handlers and the panel.
pub fn backdrop(id: &'static str, focus: &FocusHandle, shown: f32) -> Stateful<Div> {
    div()
        .id(id)
        .track_focus(focus)
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(hexa(0x000000, 0.6 * shown))
        .occlude()
}
