//! Modpack catalog: the list, bundle heads, and the per-modpack option store.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::Context;
use harmoniya_api::config;
use harmoniya_api::services::modpacks::{fetch_all, group};

use super::{AppEvent, AppState, BundleHead};

/// Don't refetch the catalog from the live CMS more than once per this window;
/// the select-server / regain-focus refreshes are best-effort freshness, not a
/// reason to hammer prod.
const CATALOG_REFRESH_COOLDOWN: Duration = Duration::from_secs(30);

impl AppState {
    pub fn select_modpack(&mut self, modpack_id: Option<String>, cx: &mut Context<Self>) {
        let changed = self.selection.selected_modpack_id != modpack_id;
        self.selection.selected_modpack_id = modpack_id;
        let _ = config::save_json(config::SELECTION_FILE, &self.selection);
        cx.notify();
        // Switching server is a natural moment to pull fresh CMS data.
        if changed {
            self.refresh_modpacks(cx);
        }
    }

    /// Initial catalog load: shows the loading state and surfaces errors.
    pub fn fetch_modpacks(&mut self, cx: &mut Context<Self>) {
        if self.modpacks_loading {
            return;
        }
        self.modpacks_error = None;
        self.spawn_catalog_fetch(false, cx);
    }

    /// Silently re-pull the catalog, updating it in place — no loading flash, and
    /// a transient failure keeps the current data. Triggered by switching server
    /// and regaining focus; a no-op until the initial load has populated the
    /// catalog, and rate-limited so we don't hammer the live CMS.
    pub fn refresh_modpacks(&mut self, cx: &mut Context<Self>) {
        if self.modpacks.is_empty() || self.modpacks_loading {
            return;
        }
        if self.last_catalog_fetch.is_some_and(|t| t.elapsed() < CATALOG_REFRESH_COOLDOWN) {
            return;
        }
        self.spawn_catalog_fetch(true, cx);
    }

    /// Manual refresh (Ctrl+R): refetch now, bypassing the background cooldown.
    /// An empty catalog does a visible load; otherwise it refreshes in place.
    pub fn reload_modpacks(&mut self, cx: &mut Context<Self>) {
        if self.modpacks_loading {
            return;
        }
        if self.modpacks.is_empty() {
            self.modpacks_error = None;
            self.spawn_catalog_fetch(false, cx);
        } else {
            self.spawn_catalog_fetch(true, cx);
        }
    }

    fn spawn_catalog_fetch(&mut self, silent: bool, cx: &mut Context<Self>) {
        self.modpacks_loading = true;
        self.last_catalog_fetch = Some(Instant::now());
        if !silent {
            cx.notify(); // surface the loading state for the initial load
        }
        cx.spawn(async move |this, cx| {
            let result = harmoniya_api::http::on_tokio(fetch_all()).await;
            this.update(cx, |state, cx| {
                state.modpacks_loading = false;
                match result {
                    Ok(items) => {
                        state.groups = group(&items);
                        state.modpacks = items;
                        state.connect_jus(cx);
                        cx.emit(AppEvent::ModpacksLoaded);
                        cx.notify();
                    }
                    // Keep the stale-but-valid catalog on a background refresh.
                    Err(e) if silent => tracing::warn!(error = %harmoniya_api::obs::Chain(&e), "modpack refresh failed"),
                    Err(e) => {
                        state.modpacks_error = Some(e.to_string());
                        cx.notify();
                    }
                }
            }).ok();
        }).detach();
    }

    // ── Per-modpack options ──────────────────────────────────────────────

    /// (Re)read the head of the bundle at `url` — one small range request off
    /// the front of the file — so the settings form shows the options of the
    /// bundle as it is published now. A head already read stays shown while
    /// the new one loads, and stays if the refresh fails.
    pub fn load_bundle_head(&mut self, url: String, cx: &mut Context<Self>) {
        if url.trim().is_empty() {
            return;
        }
        let entry = self.bundle_heads.entry(url.clone()).or_default();
        if entry.loading {
            return;
        }
        entry.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = {
                let url = url.clone();
                async move { harmoniya_launch::options::read_head(&url).await }
            };
            let result = harmoniya_api::http::on_tokio(read).await;
            this.update(cx, |state, cx| {
                let entry = state.bundle_heads.entry(url).or_insert_with(BundleHead::default);
                entry.loading = false;
                match result {
                    Ok(head) => {
                        entry.head = Some(Arc::new(head));
                        entry.error = None;
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "bundle head read failed");
                        entry.error = Some(e.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Saved value for a leaf option (var), if the user set one.
    /// Set (or clear, with `None`) a leaf option's value.
    pub fn set_option_value(&mut self, modpack_id: String, name: String, value: Option<String>, cx: &mut Context<Self>) {
        let entry = self.settings.modpack_options.entry(modpack_id).or_default();
        // Skip redundant writes: a slider drag calls this on every mouse-move,
        // but the stepped value only crosses a boundary occasionally.
        let changed = match &value {
            Some(v) => entry.vars.get(&name) != Some(v),
            None => entry.vars.contains_key(&name),
        };
        if !changed {
            return;
        }
        match value {
            Some(v) => { entry.vars.insert(name, v); }
            None => { entry.vars.remove(&name); }
        }
        let _ = config::save_json(config::SETTINGS_FILE, &self.settings);
        cx.notify();
    }

    /// Toggle a feature on/off for a modpack.
    pub fn set_feature(&mut self, modpack_id: String, name: String, enabled: bool, cx: &mut Context<Self>) {
        self.settings.modpack_options.entry(modpack_id).or_default().features.insert(name, enabled);
        let _ = config::save_json(config::SETTINGS_FILE, &self.settings);
        cx.notify();
    }
}
