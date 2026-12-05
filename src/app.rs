use gpui::{AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div};

use crate::state::AppState;
use crate::theme::Theme;
use crate::ui::Launcher;

/// The window's root: the launcher screen, or the updating screen while a
/// self-update takes over.
pub struct Root {
    state: Entity<AppState>,
    launcher: Entity<Launcher>,
}

impl Root {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let launcher = cx.new(|cx| Launcher::new(state.clone(), cx));
        Self { state, launcher }
    }
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().relative().size_full().bg(Theme::bg()).text_color(Theme::text()).font_family(Theme::font());
        // An in-progress self-update takes over the whole window.
        match self.state.read(cx).update.clone() {
            Some(phase) => root.child(crate::views::updating::updating_view(&phase)),
            None => root.child(self.launcher.clone()),
        }
    }
}
