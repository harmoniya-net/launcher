//! The modpacks as the launcher screen shows them, made from the CMS's modpacks.

use harmoniya_api::services::modpacks::{ModSide, Modpack, ServerStatus};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModKind {
    Tech,
    Magic,
    Misc,
}

pub struct Mod {
    pub name: String,
    pub kind: ModKind,
}

pub struct Pack {
    pub id: String,
    pub name: String,
    pub version: String,
    pub tagline: String,
    /// BlockNote document (JSON), or markdown when `description_is_markdown`.
    pub description: String,
    pub description_is_markdown: bool,
    /// Live server status; `None` when the pack has no server.
    pub status: Option<ServerStatus>,
    pub maintaining: bool,
    /// The opys bundle it installs from (its head holds the pack's options).
    pub bundle_url: String,
    pub color: u32,
    /// Stage character model (GLB, see `glb.rs`); empty for the built-in one.
    pub model_url: String,
    /// From the CMS, in its order.
    pub mods: Vec<Mod>,
}

impl Pack {
    pub fn new(m: &Modpack) -> Pack {
        // The CMS's, else one of a few, picked by the id so a pack keeps its look.
        let color = m.color.unwrap_or_else(|| {
            FALLBACK_COLORS[crate::ui::skin_history::hash(m.id.as_bytes()) as usize % FALLBACK_COLORS.len()]
        });
        let mods = m
            .mods
            .iter()
            .map(|x| Mod {
                name: x.name.clone(),
                kind: match x.side {
                    ModSide::Tech => ModKind::Tech,
                    ModSide::Magic => ModKind::Magic,
                    ModSide::Common => ModKind::Misc,
                },
            })
            .collect();
        let (description, description_is_markdown) = match (&m.description_blocks, &m.description) {
            (Some(blocks), _) => (blocks.clone(), false),
            (None, Some(md)) => (md.clone(), true),
            (None, None) => (String::new(), true),
        };
        Pack {
            id: m.id.clone(),
            name: m.title.clone(),
            version: m.version.clone().unwrap_or_default(),
            tagline: m.summary.clone().unwrap_or_default(),
            description,
            description_is_markdown,
            status: m.status.clone(),
            maintaining: m.maintaining,
            bundle_url: m.bundle_url.clone(),
            color,
            model_url: m.model.clone().unwrap_or_default(),
            mods,
        }
    }
}

/// Accent colors for packs the CMS gives none.
const FALLBACK_COLORS: [u32; 6] = [0xf59e0b, 0xef4444, 0xa855f7, 0x10b981, 0x06b6d4, 0x3b82f6];
