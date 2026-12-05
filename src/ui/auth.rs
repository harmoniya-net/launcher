//! Sign-in page, shown instead of the launcher while signed out: title, "sign in
//! with Harmoniya / Discord", the browser code to confirm (device flow, see
//! `AppState::login`), version + update and the language at the bottom, a hero
//! picture on the right.

use gpui::{
    App, Entity, FontWeight, IntoElement, ObjectFit, ParentElement, SharedString, Styled, StyledImage, div, img,
    prelude::*, px, svg,
};
use harmoniya_api::auth::Provider;

use crate::i18n::{self, Lang};
use crate::state::{AppState, LoginPhase};
use crate::ui::options_modal::update_status;
use crate::ui::{MONO, hex, hexa};

const PANEL_BG: u32 = crate::ui::modal::PANEL_BG;
const WHITE: u32 = 0xffffff;
const ZINC_200: u32 = 0xe4e4e7;
const ZINC_400: u32 = 0xa1a1aa;
const ZINC_500: u32 = 0x71717a;
const RED: u32 = 0xf87171;

pub fn page(state: &Entity<AppState>, cx: &App) -> impl IntoElement {
    let t = i18n::t();
    let s = state.read(cx);
    let (language, status) = (s.settings.language, update_status(&s.manual_update));
    let phase = s.login_phase.clone();

    let actions = match &phase {
        LoginPhase::AwaitingApproval { user_code, .. } => awaiting(user_code.clone(), state).into_any_element(),
        _ => div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(sign_in_button("login-harmoniya", t.login_harmoniya, "icons/harmoniya.svg", Provider::Harmoniya, state))
            .child(sign_in_button("login-discord", t.login_discord, "icons/discord.svg", Provider::Discord, state))
            .when_some(
                match &phase {
                    LoginPhase::Error(e) => Some(e.clone()),
                    _ => None,
                },
                |d, e| d.child(div().mt(px(4.)).text_size(px(12.)).text_color(hex(RED)).child(e)),
            )
            .when(matches!(phase, LoginPhase::Starting), |d| d.opacity(0.6))
            .into_any_element(),
    };

    let version = format!("v{}", env!("CARGO_PKG_VERSION"));
    let update = state.clone();
    let footer_left = div()
        .absolute()
        .bottom(px(20.))
        .left(px(24.))
        .flex()
        .items_center()
        .gap(px(6.))
        .font_family(MONO)
        .text_size(px(12.))
        .text_color(hex(ZINC_500))
        .child(version)
        .child("·")
        .child(
            div()
                .id("login-update")
                .cursor_pointer()
                .hover(|s| s.text_color(hex(WHITE)))
                .on_click(move |_, _, cx| update.update(cx, |s, cx| s.update_now(cx)))
                .child(status.unwrap_or(t.update_now)),
        );

    let lang = |id: &'static str, value: Lang, label: &'static str| {
        let active = language == value;
        let state = state.clone();
        div()
            .id(id)
            .text_size(px(12.))
            .text_color(hex(if active { WHITE } else { ZINC_500 }))
            .when(!active, |d| {
                d.cursor_pointer()
                    .hover(|s| s.text_color(hex(ZINC_400)))
                    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.set_language(value, cx)))
            })
            .child(label)
    };
    let footer_right = div()
        .absolute()
        .bottom(px(20.))
        .right(px(24.))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(lang("login-lang-uk", Lang::Uk, "Українська"))
        .child(div().size(px(3.)).bg(hex(ZINC_500)))
        .child(lang("login-lang-en", Lang::En, "English"));

    let left = div()
        .relative()
        .flex_none()
        .w(px(440.))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(hex(PANEL_BG))
        .child(
            div()
                .w(px(280.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(42.))
                        .line_height(px(46.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(hex(WHITE))
                        .child(t.login_title),
                )
                .child(div().text_base().text_color(hex(ZINC_400)).child(t.login_subtitle))
                // Fixed height that fits both the buttons and the waiting-for-code block,
                // so the centered column (and the title) doesn't move between them.
                .child(div().mt(px(28.)).h(px(124.)).child(actions)),
        )
        .child(footer_left)
        .child(footer_right);

    let hero = div()
        .relative()
        .flex_1()
        .h_full()
        .overflow_hidden()
        .bg(hex(0x16151a))
        .child(img("images/hero.webp").size_full().object_fit(ObjectFit::Cover));

    // Edge to edge: the panel and the picture fill the area under the titlebar.
    div().size_full().flex().child(left).child(hero)
}

/// White, square, label on the left and the provider's mark on the right.
fn sign_in_button(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    provider: Provider,
    state: &Entity<AppState>,
) -> impl IntoElement {
    let state = state.clone();
    div()
        .id(id)
        .h(px(44.))
        .px(px(14.))
        .flex()
        .items_center()
        .justify_between()
        .bg(hex(WHITE))
        .text_color(hex(0x000000))
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.bg(hex(ZINC_200)))
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.login(provider, cx)))
        .child(label)
        .child(svg().path(icon).size(px(20.)).text_color(hex(0x000000)))
}

/// The code to confirm in the browser, with a way to reopen the page or give up.
fn awaiting(code: String, state: &Entity<AppState>) -> impl IntoElement {
    let t = i18n::t();
    let link = |id: &'static str, label: &'static str| {
        div()
            .id(SharedString::from(id))
            .text_size(px(13.))
            .text_color(hex(ZINC_400))
            .cursor_pointer()
            .hover(|s| s.text_color(hex(WHITE)))
            .child(label)
    };
    let (reopen, cancel) = (state.clone(), state.clone());
    div()
        .flex()
        .flex_col()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(hex(WHITE)).child(t.login_waiting))
        .child(
            div()
                .mt(px(12.))
                .h(px(56.))
                .flex()
                .items_center()
                .justify_center()
                .bg(hexa(WHITE, 0.06))
                .font_family(MONO)
                .text_size(px(26.))
                .font_weight(FontWeight::BOLD)
                .text_color(hex(WHITE))
                .child(code),
        )
        .child(
            div()
                .mt(px(1.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .text_color(hex(ZINC_500))
                .child(link("login-reopen", t.login_reopen).on_click(move |_, _, cx| reopen.read(cx).reopen_login_page()))
                .child("·")
                .child(
                    link("login-cancel", t.login_cancel)
                        .on_click(move |_, _, cx| cancel.update(cx, |s, cx| s.cancel_login(cx))),
                ),
        )
}
