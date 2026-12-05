//! The options the options dialog shows, read from where they come from:
//! - a modpack's: its bundle's head (opys `OptionDef`s), texts in the launcher's
//!   language, features hidden unless the player's permissions show them;
//! - the launcher's own: install folder, hide to tray and language, stored in
//!   `AppState::settings` under these names.
//!
//! Every option has a `name`; for a leaf it's the var it fills, for a `Feature` it's
//! the feature it switches, and a feature holds options of its own that only apply
//! while it's on (same model as the bundle's).

use gpui::SharedString;
use harmoniya_api::services::jus::Permissions;
use harmoniya_launch::options::{self as bundle, Localized, OptionDef};

pub use harmoniya_launch::options::{ModpackOptions as PackOptions, fmt_num};

pub enum Opt {
    Slider {
        name: SharedString,
        title: SharedString,
        subtitle: Option<SharedString>,
        min: f64,
        max: f64,
        step: f64,
        default: f64,
        unit: Option<SharedString>,
    },
    Select {
        name: SharedString,
        title: SharedString,
        subtitle: Option<SharedString>,
        /// (value, label)
        choices: Vec<(SharedString, SharedString)>,
        default: SharedString,
    },
    Text {
        name: SharedString,
        title: SharedString,
        subtitle: Option<SharedString>,
        default: Option<SharedString>,
        placeholder: Option<SharedString>,
    },
    File { name: SharedString, title: SharedString, subtitle: Option<SharedString> },
    Directory {
        name: SharedString,
        title: SharedString,
        subtitle: Option<SharedString>,
        /// What applies when nothing is chosen; shown dimmed, and "reset" returns to it.
        default: Option<String>,
        /// Adds a button that opens the folder in the file manager.
        reveal: bool,
    },
    Feature {
        name: SharedString,
        title: SharedString,
        subtitle: Option<SharedString>,
        default: bool,
        options: Vec<Opt>,
    },
}

pub fn feature_on(opts: &PackOptions, name: &str, default: bool) -> bool {
    bundle::feature_on(opts, name, default)
}

fn text(t: &Localized) -> SharedString {
    bundle::localize(t, crate::i18n::current().tag()).to_string().into()
}

/// `modpack`'s bundle options as the dialog shows them. Features need
/// `launcher.feature.<name>` in the modpack's scope; until permissions load none
/// are shown, so they don't flash in and vanish.
pub fn from_bundle(options: &[OptionDef], modpack: &str, perms: Option<&Permissions>) -> Vec<Opt> {
    options
        .iter()
        .filter_map(|o| {
            let label = o.label();
            let name: SharedString = o.name().to_string().into();
            let title = text(&label.title);
            let subtitle = label.subtitle.as_ref().map(text);
            Some(match o {
                OptionDef::Slider { min, max, step, default, unit, .. } => Opt::Slider {
                    name,
                    title,
                    subtitle,
                    min: *min,
                    max: *max,
                    step: *step,
                    default: *default,
                    unit: unit.as_ref().map(text),
                },
                OptionDef::Select { choices, default, .. } => Opt::Select {
                    name,
                    title,
                    subtitle,
                    choices: choices.iter().map(|c| (c.value.clone().into(), text(&c.label))).collect(),
                    default: default.clone().into(),
                },
                OptionDef::Text { placeholder, default, .. } => Opt::Text {
                    name,
                    title,
                    subtitle,
                    default: default.clone().map(Into::into),
                    placeholder: placeholder.as_ref().map(text),
                },
                OptionDef::File { .. } => Opt::File { name, title, subtitle },
                OptionDef::Directory { .. } => Opt::Directory { name, title, subtitle, default: None, reveal: false },
                OptionDef::Feature { name: feature, default, options, .. } => {
                    if !perms.is_some_and(|p| p.can_view_feature(modpack, feature)) {
                        return None;
                    }
                    Opt::Feature { name, title, subtitle, default: *default, options: from_bundle(options, modpack, perms) }
                }
            })
        })
        .collect()
}

/// Names of the launcher's own settings (see `OptionsEditor`'s launcher scope).
pub const INSTALL_DIR: &str = "install_dir";
pub const CLOSE_TO_TRAY: &str = "close_to_tray";
pub const LANGUAGE: &str = "language";

/// The launcher's own settings; the update row is added by the dialog.
pub fn launcher() -> Vec<Opt> {
    let t = crate::i18n::t();
    vec![
        Opt::Directory {
            name: INSTALL_DIR.into(),
            title: t.install_dir_title.into(),
            subtitle: Some(t.install_dir_desc.into()),
            default: Some(harmoniya_launch::pipeline::default_data_dir()),
            reveal: true,
        },
        Opt::Feature {
            name: CLOSE_TO_TRAY.into(),
            title: t.hide_to_tray_title.into(),
            subtitle: Some(t.hide_to_tray_desc.into()),
            default: true,
            options: Vec::new(),
        },
        Opt::Select {
            name: LANGUAGE.into(),
            title: t.language_title.into(),
            subtitle: Some(t.language_desc.into()),
            choices: vec![("uk".into(), "Українська".into()), ("en".into(), "English".into())],
            default: "uk".into(),
        },
    ]
}
