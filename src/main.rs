// Don't pop a console window on Windows for the shipped (release) GUI build.
// Kept in debug so `tracing` console output is still visible during dev.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod gpui_http;
mod i18n;
mod logo;
mod shell;
mod state;
mod theme;
mod ui;
mod views;

use std::borrow::Cow;
use std::sync::Arc;

use futures::StreamExt;
use gpui::{px, size, App, AppContext, Application, Bounds, KeyBinding, WindowBounds, WindowOptions};
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

use crate::app::Root;
use crate::shell::tray::TrayCmd;
use crate::shell::{single_instance, tray};
use crate::state::{AppState, AppStateHandle, MainWindow};

// Ctrl/Cmd+R — manually refresh the catalog from the CMS.
gpui::actions!(harmoniya, [RefreshCatalog]);

fn main() {
    init_logging();

    // Single instance: a second launch just exits (the guard only does mutual
    // exclusion — it can't focus the running window). Handed to `hold` so it
    // lives for the process's lifetime; the updater releases it before re-exec.
    let instance = match single_instance::acquire() {
        single_instance::Instance::AlreadyRunning => {
            tracing::info!("another instance is already running; focusing it and exiting");
            single_instance::signal_focus();
            return;
        }
        single_instance::Instance::Primary(guard) => guard,
    };
    single_instance::hold(instance);

    // Capture our path now, while it still resolves — the self-updater replaces
    // the binary in place, after which `current_exe()` is unreliable (it points
    // at the unlinked old inode on Linux). The updater re-execs this path.
    crate::shell::update::record_exe_path();

    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            // Plug reqwest into GPUI so img(url) loads remote textures.
            cx.set_http_client(Arc::new(gpui_http::GpuiHttpClient::new()));

            // Bundle the fonts the UI uses (DejaVu Sans and Sans Mono), so it renders
            // identically everywhere without depending on installed system fonts.
            // The mono ones also draw SVG text (the mod ribbons' labels); Twemoji
            // draws emoji in descriptions (`ui::emoji`).
            const MONO: &[u8] = include_bytes!("../assets/fonts/DejaVuSansMono.ttf");
            const MONO_BOLD: &[u8] = include_bytes!("../assets/fonts/DejaVuSansMono-Bold.ttf");
            let fonts: Vec<Cow<'static, [u8]>> = vec![
                Cow::Borrowed(include_bytes!("../assets/fonts/DejaVuSans.ttf")),
                Cow::Borrowed(include_bytes!("../assets/fonts/DejaVuSans-Bold.ttf")),
                Cow::Borrowed(include_bytes!("../assets/fonts/DejaVuSans-Oblique.ttf")),
                Cow::Borrowed(include_bytes!("../assets/fonts/DejaVuSans-BoldOblique.ttf")),
                Cow::Borrowed(MONO),
                Cow::Borrowed(MONO_BOLD),
                Cow::Borrowed(include_bytes!("../assets/fonts/TwemojiMozilla.ttf")),
            ];
            if let Err(e) = cx.text_system().add_fonts(fonts) {
                tracing::warn!(error = %harmoniya_api::obs::Chain(&e), "failed to load bundled fonts");
            }
            gpui::register_svg_font(MONO);
            gpui::register_svg_font(MONO_BOLD);

            let state = AppState::boot(cx);

            // Ctrl/Cmd+R refreshes the catalog from the CMS (forces a fetch,
            // bypassing the focus/select cooldown).
            cx.bind_keys([
                KeyBinding::new("ctrl-r", RefreshCatalog, None),
                KeyBinding::new("cmd-r", RefreshCatalog, None),
            ]);
            cx.on_action(|_: &RefreshCatalog, cx: &mut App| {
                let state = cx.global::<AppStateHandle>().0.clone();
                state.update(cx, |s, cx| s.reload_modpacks(cx));
            });

            // Auto-update: check for a newer release; if one exists, take over the
            // window with an updating screen, download it, and relaunch.
            state.update(cx, |s, cx| s.check_for_update(cx));

            // The layout is designed for one size (three columns, the character stage
            // and the ribbons under Play), so the window is fixed at 1280×720. On Linux
            // the vendored gpui sends min = max size for it, so tiling compositors float
            // it (see vendor/gpui/HARMONIYA_PATCH.md).
            let bounds = Bounds::centered(None, size(px(WINDOW_W), px(WINDOW_H)), cx);
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        // The launcher's top bar is the titlebar: no system one.
                        titlebar: Some(gpui::TitlebarOptions {
                            title: Some("Harmoniya".into()),
                            appears_transparent: true,
                            traffic_light_position: Some(gpui::point(px(14.), px(13.))),
                        }),
                        window_decorations: Some(gpui::WindowDecorations::Client),
                        is_resizable: false,
                        app_id: Some("net.harmoniya.launcher".into()),
                        window_min_size: Some(size(px(WINDOW_W), px(WINDOW_H))),
                        ..Default::default()
                    },
                    move |window, cx| {
                        // Closing the window hides it to the tray when "close to
                        // tray" is on (the default), otherwise it quits the app.
                        window.on_window_should_close(cx, |window, cx| {
                            close_main_window(window, cx);
                            // Either way we never let GPUI close the window itself:
                            // closing the last window stops its loop, which would
                            // skip the graceful game shutdown that `begin_quit` runs.
                            false
                        });
                        // Pull fresh CMS data whenever the window regains focus —
                        // restored from the tray, alt-tabbed back, etc. (Rate-limited
                        // and a no-op until the catalog has first loaded.)
                        state.update(cx, |_, cx| {
                            cx.observe_window_activation(window, |s, window, cx| {
                                if window.is_window_active() {
                                    s.refresh_modpacks(cx);
                                }
                            })
                            .detach();
                        });
                        cx.new(|cx| Root::new(state, cx))
                    },
                )
                .expect("open window");
            cx.activate(true);

            // Stash the window handle so the launch flow and tray can hide/restore it.
            let handle = window.into();
            cx.set_global(MainWindow(handle));

            // System tray: toggle/restore the window (it hides on close or launch), or quit.
            start_tray(handle, cx);

            // Bring this window to the front when a duplicate launch pokes us.
            start_focus_listener(handle, cx);

            // Backstop: if the app quits some other way than tray Quit, at least
            // SIGTERM the game (the ~100ms quit budget rules out a full graceful wait).
            cx.on_app_quit(|_cx| {
                harmoniya_launch::game::sigterm_all();
                async {}
            })
            .detach();
        });
}

const WINDOW_W: f32 = 1280.;
const WINDOW_H: f32 = 720.;

/// The window's close: hide to the tray when "close to tray" is on (the default),
/// otherwise quit. Only hides if a tray actually exists to restore from (e.g. no
/// tray host on bare wlroots), else the window would vanish unrecoverably.
pub fn close_main_window(window: &mut gpui::Window, cx: &mut App) {
    let close_to_tray =
        cx.try_global::<AppStateHandle>().map(|h| h.0.read(cx).settings.close_to_tray).unwrap_or(true);
    if close_to_tray && crate::shell::tray::is_available() {
        crate::shell::window_ctl::hide(window, cx);
    } else {
        begin_quit(cx);
    }
}

/// Spin up the tray and forward its commands onto the GPUI foreground loop.
fn start_tray(window: gpui::AnyWindowHandle, cx: &mut App) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<TrayCmd>();
    tray::spawn(tx.clone());
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        while let Some(cmd) = rx.next().await {
            match cmd {
                TrayCmd::Show => restore_window(window, cx),
                TrayCmd::Toggle if crate::shell::window_ctl::is_visible() => {
                    let _ = cx.update_window(window, |_, window, app| {
                        crate::shell::window_ctl::hide(window, app)
                    });
                }
                TrayCmd::Toggle => restore_window(window, cx),
                TrayCmd::Quit => graceful_quit().await,
            }
        }
    })
    .detach();
}

/// Listen for "focus me" pokes from duplicate launches and raise the window.
fn start_focus_listener(window: gpui::AnyWindowHandle, cx: &mut App) {
    let Some(mut rx) = single_instance::serve_focus() else { return };
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        while rx.next().await.is_some() {
            restore_window(window, cx);
        }
    })
    .detach();
}

/// Show and focus the window (tray, or a second launch poking us). Coming back
/// from hidden also checks for an update, so a launcher left in the tray for
/// days doesn't stay on an old version.
fn restore_window(window: gpui::AnyWindowHandle, cx: &mut gpui::AsyncApp) {
    let was_hidden = !crate::shell::window_ctl::is_visible();
    let _ = cx.update_window(window, |_, window, app| crate::shell::window_ctl::show(window, app));
    if was_hidden {
        let _ = cx.update(|app| {
            let state = app.global::<AppStateHandle>().0.clone();
            state.update(app, |s, cx| s.check_for_update_on_restore(cx));
        });
    }
}

/// Stop every running game gracefully (SIGTERM, ≤30s, SIGKILL), then exit. We
/// exit the process directly rather than via `cx.quit()`: GPUI's Wayland loop
/// doesn't reliably wake on `cx.quit()` from an idle, D-Bus-driven task. The
/// `-> !` return lets callers use it as a terminal expression.
async fn graceful_quit() -> ! {
    harmoniya_api::http::on_tokio(harmoniya_launch::game::stop_all()).await;
    std::process::exit(0);
}

/// Fire-and-forget [`graceful_quit`] from a synchronous context (the window
/// close handler). The window stays up until the process exits.
fn begin_quit(cx: &mut App) {
    cx.spawn(async move |_cx: &mut gpui::AsyncApp| graceful_quit().await)
        .detach();
}

fn init_logging() {
    // discord-rich-presence logs via the `log` facade (bridged into `tracing`
    // by tracing-subscriber's default features), and warns every retry while
    // the desktop Discord client isn't running — which is the common case, not
    // a problem. Left at the default level it'd spam the log file forever.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,harmoniya_launcher=debug,discord_rich_presence=off"));
    let console = fmt::layer().with_target(false);
    let registry = tracing_subscriber::registry().with(filter).with(console);

    if let Ok(dir) = harmoniya_api::config::logs_dir() {
        let appender = tracing_appender::rolling::daily(dir, "harmoniya.log");
        let file_layer = fmt::layer()
            .with_target(true)
            .with_ansi(false)
            .with_writer(appender);
        let _ = registry.with(file_layer).try_init();
    } else {
        let _ = registry.try_init();
    }

    // Route panics into the log too. The big one this catches is GPU/platform
    // init failing inside `Application::new()` (e.g. "Error creating
    // DirectWriteTextSystem" when D3D11 device creation fails on outdated
    // drivers / unsupported GPUs) — a panic that would otherwise vanish under
    // the windowed subsystem with no console, leaving affected users with
    // nothing to send. We log the full payload (which carries anyhow's cause
    // chain) before delegating to the default hook.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "<unknown>".into());
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic payload>");
        tracing::error!(target: "panic", "panic at {location}: {msg}");
        default_hook(info);
    }));
}
