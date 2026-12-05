//! Where the launcher keeps its local data (skin history, stage models).

use std::path::PathBuf;

/// The launcher's data folder (`ProjectDirs` "net.harmoniya.launcher").
pub fn data_dir() -> Option<PathBuf> {
    Some(harmoniya_api::config::project_dirs().ok()?.data_dir().to_path_buf())
}
