# Vendored gpui 0.2.2 — Harmoniya patch

This is an unmodified copy of the crates.io `gpui` 0.2.2 source (the `examples/`
directory is removed to keep the tree small) **except** for the changes below,
applied via `[patch.crates-io]` in the workspace root `Cargo.toml`.

Search the source for `HARMONIYA PATCH` to find every modified line.

## Change 1 — DirectWrite font-collection crash (Windows)

`src/platform/windows/direct_write.rs` — `DirectWriteTextSystem::new`

Upstream builds the system font collection with a bare `?`:

```rust
components.factory.GetSystemFontCollection(false, &mut result, true)?;
```

On some Windows installs this fails with `ERROR_MORE_DATA` (`0x800700EA`) —
caused by a corrupt Windows Font Cache or stale `HKLM\…\Fonts` registry entries
pointing at missing/garbage font files. Because it's a bare `?`, the whole text
system fails to construct and the app **panics during `Application::new()`**,
before any of our code runs ("Error creating DirectWriteTextSystem").

The launcher only ever renders bundled fonts (Inter + Twemoji images), so the
system font collection is just fallback/enumeration we never exercise. The patch
makes that call non-fatal: on failure it logs and falls back to the (empty)
custom font collection, so the app starts normally with bundled fonts instead of
crashing.

## Change 2 — hide-to-tray on Wayland (Linux)

Adds a `PlatformWindow::set_hidden(bool)` method (default no-op) exposed as
`Window::set_window_hidden`, implemented for the Wayland backend:

- `src/platform.rs` — trait method with a no-op default.
- `src/window.rs` — `Window::set_window_hidden` wrapper.
- `src/platform/linux/wayland/window.rs` — the real implementation, plus a
  `hidden` flag on `WaylandWindowState`.

The launcher hides its window to the system tray on close. The old path called
`xdg_toplevel.set_minimized`, but **wlroots compositors (Hyprland, Sway, …)
ignore minimize requests** — so the window simply never disappeared.

`set_hidden(true)` instead unmaps the surface by attaching a null buffer and
committing; while hidden, `draw`/`completed_frame` skip presenting so a stray
redraw can't re-map it. `set_hidden(false)` does an empty commit, which makes
the compositor send a fresh `xdg_surface.configure`; because we reset
`acknowledged_first_configure`, that runs the same frame → draw → buffer-attach
sequence as initial window creation, re-mapping the window. The `wl_surface`
(and the Blade/Vulkan swapchain built on it) is never destroyed, so the window
identity and renderer survive the cycle. This works on every compositor,
including wlroots.

## Why vendored

`gpui` 0.2.2 is the newest published version, and zed `main` / `gpui-ce` /
`gpui-unofficial` all carry the identical unfixed code — there is no fixed
release to upgrade to. When both changes land in a published gpui (the
DirectWrite fix upstreamed, and a portable window hide/show API), delete
`vendor/gpui` and the `[patch.crates-io]` block.

## Change — fixed-size windows on Linux (Wayland and X11)

gpui ignores `WindowOptions::is_resizable` on Linux and only sends a minimum size.
A window opened with `is_resizable: false` now sends **min size = max size = its
initial size**: `xdg_toplevel.set_min_size` + `set_max_size` in
`src/platform/linux/wayland/window.rs`, and `WM_NORMAL_HINTS` with equal min and max
in `src/platform/linux/x11/window.rs`. Tiling compositors (Hyprland, sway, …) float
fixed-size windows, so the launcher's fixed 1280×720 layout floats there. On Wayland
the size is also kept in `WaylandWindowState::fixed_size` and sent again when
`set_hidden(false)` recreates the toplevel (Change 2); otherwise a window shown
from the tray comes back resizable and gets tiled to fill the screen.

## Change — bundled fonts for SVG text

`src/svg_renderer.rs`: `gpui::register_svg_font(&'static [u8])` adds a font to the
database SVG `<text>` is drawn with (otherwise only system fonts). The mod ribbons
draw their labels as SVG text (gpui can rotate SVGs, not text) in the bundled
DejaVu Sans Mono, which Windows and macOS don't have.

## Change — font family in `HighlightStyle`

`src/style.rs` — `HighlightStyle` gains `font_family: Option<&'static str>`
(`&'static` keeps the struct `Copy`), applied by `TextStyle::highlight`, merged
by `HighlightStyle::highlight` and hashed. The launcher uses it to draw emoji in
the system's color emoji font (`src/ui/emoji.rs`): the bundled DejaVu has plain
glyphs for many emoji (⚔ ✨ ⚡), which would otherwise win over the color font.

## Change — bundled Twemoji drawn in color (Linux, macOS)

`src/platform/linux/text_system.rs` (`check_is_known_emoji_font`) and
`src/platform/mac/text_system.rs` (`is_emoji`) also treat the postscript name
`TwemojiMozilla` as a color emoji font, so the launcher's bundled Twemoji
(COLR) is drawn as a color sprite instead of a text-colored mask. Windows needs
no change: DirectWrite already detects COLR fonts.
