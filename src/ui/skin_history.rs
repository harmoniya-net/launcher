//! Previously saved skins and capes, kept on disk so they can be picked again.
//!
//! Layout: `$XDG_DATA_HOME/harmoniya-launcher/{skins,capes}/` (or `~/.local/share/...`)
//! each hold one `<hash>.png` per texture plus `index.txt`, one line per texture,
//! newest first: `<hash hex>\t<classic|slim>\t<original file name>` (capes always
//! say `classic`).

use std::path::PathBuf;

use crate::ui::skin_render::Model;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Skin,
    Cape,
}

pub struct Stored {
    pub hash: u64,
    pub model: Model,
    pub name: String,
}

/// FNV-1a: stable across builds, so file names stay valid.
pub fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn dir(kind: Kind) -> Option<PathBuf> {
    let name = match kind {
        Kind::Skin => "skins",
        Kind::Cape => "capes",
    };
    Some(crate::ui::paths::data_dir()?.join(name))
}

pub fn file(kind: Kind, hash: u64) -> Option<PathBuf> {
    Some(dir(kind)?.join(format!("{hash:016x}.png")))
}

pub fn load_index(kind: Kind) -> Vec<Stored> {
    let Some(path) = dir(kind).map(|d| d.join("index.txt")) else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let hash = u64::from_str_radix(parts.next()?, 16).ok()?;
            let model = if parts.next()? == "slim" { Model::Slim } else { Model::Classic };
            Some(Stored { hash, model, name: parts.next().unwrap_or_default().to_string() })
        })
        .collect()
}

pub fn write_index(kind: Kind, entries: &[Stored]) -> std::io::Result<()> {
    let dir = dir(kind).ok_or_else(|| std::io::Error::other("no data directory"))?;
    std::fs::create_dir_all(&dir)?;
    let text: String = entries
        .iter()
        .map(|e| {
            let model = if e.model == Model::Slim { "slim" } else { "classic" };
            format!("{:016x}\t{model}\t{}\n", e.hash, e.name.replace(['\t', '\n'], " "))
        })
        .collect();
    std::fs::write(dir.join("index.txt"), text)
}

pub fn store(kind: Kind, hash: u64, bytes: &[u8]) -> std::io::Result<()> {
    let path = file(kind, hash).ok_or_else(|| std::io::Error::other("no data directory"))?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    if !path.exists() {
        std::fs::write(path, bytes)?;
    }
    Ok(())
}

pub fn remove(kind: Kind, hash: u64) {
    if let Some(path) = file(kind, hash) {
        std::fs::remove_file(path).ok();
    }
}
