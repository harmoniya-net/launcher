//! The few shared colors the screens outside `ui/` use (the updating screen and
//! the root); the launcher's own palette lives in `ui/`.

use gpui::{Rgba, SharedString, rgb};

#[derive(Clone, Copy)]
pub struct Theme;

impl Theme {
    pub fn bg() -> Rgba {
        rgb(0x121216)
    }
    pub fn surface_raised() -> Rgba {
        rgb(0x27272a)
    }
    pub fn text() -> Rgba {
        rgb(0xffffff)
    }
    pub fn text_muted() -> Rgba {
        rgb(0xa1a1aa)
    }
    pub fn accent() -> Rgba {
        rgb(0x22c55e)
    }
    /// The bundled UI family (see main.rs).
    pub fn font() -> SharedString {
        "DejaVu Sans".into()
    }
}
