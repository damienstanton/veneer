//! Where veneer keeps a project's files.
//!
//! By default one global directory (`$VENEER_HOME`, else `~/.config/veneer`)
//! holds a subdirectory per project, keyed by the project's canonical path.
//! A project can opt into keeping its state in `<root>/.veneer/` instead
//! (`veneer init --local`, `veneer project local`).
//!
//! The law config is looked up independently of where state lives: the
//! repo's own `.veneer/config.toml` when one exists (commit it so CI and every
//! clone check the same laws), else the project's global `config.toml`, else
//! the global default `config.toml`, else the built-in defaults. The first
//! file found wins; files are never merged.
//!
//! This is the only module that decides storage paths.

use crate::laws::{fnv64, Finding, Law};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The in-repo directory: committed config, and state in local mode.
pub const LOCAL_DIR: &str = ".veneer";
pub const CONFIG_FILE: &str = "config.toml";
const PROJECT_FILE: &str = "project.toml";
const PROJECTS_DIR: &str = "projects";
/// Generated files that move when a project switches between modes.
const STATE_FILES: &[&str] = &["state.toon", "state.json", "graph.toon", "usage.jsonl", "task.json", "leaf.log"];
/// The oxidize scratch crate: regenerable, so it is deleted, never moved.
const SCRATCH: &str = "oxidize";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Global,
    Local,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Global => "global",
            Mode::Local => "local",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigSource {
    Repo,
    Project,
    Global,
    Default,
}

/// `projects/<key>/project.toml`: the pointer from the global dir back to
/// the project, and the project's storage mode. One file per project, so
/// projects never contend for a shared registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub path: String,
    #[serde(default)]
    pub mode: Mode,
}

/// A resolved storage layout for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The project tree veneer checks.
    pub root: PathBuf,
    pub mode: Mode,
    /// Where generated state lives (`state.toon`, `graph.toon`, ...).
    pub state_dir: PathBuf,
    /// The law config in effect, if any file exists.
    pub config_file: Option<PathBuf>,
    pub config_source: ConfigSource,
    /// The global dir, when there is one.
    pub home: Option<PathBuf>,
    /// The project's key under `<home>/projects/`.
    pub key: Option<String>,
}

/// The global dir: `$VENEER_HOME`, else `$HOME/.config/veneer`.
pub fn home_dir() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("VENEER_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(h));
    }
    user_home().map(|h| h.join(".config/veneer"))
}

/// `$HOME`, for files that belong to the user rather than to veneer.
pub fn user_home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn canonical(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

/// `<basename>-<8 hex digits of FNV-1a over the canonical path>`: readable,
/// and distinct for two projects that share a directory name.
pub fn project_key(root: &Path) -> String {
    let path = canonical(root);
    let base: String = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' })
        .take(40)
        .collect();
    let base = if base.is_empty() { "root".to_string() } else { base };
    let h = fnv64(path.to_string_lossy().as_bytes());
    format!("{base}-{:08x}", h as u32)
}

fn read_record(project_dir: &Path) -> Option<ProjectRecord> {
    let text = std::fs::read_to_string(project_dir.join(PROJECT_FILE)).ok()?;
    toml::from_str(&text).ok()
}

fn write_record(project_dir: &Path, rec: &ProjectRecord) -> std::io::Result<()> {
    std::fs::create_dir_all(project_dir)?;
    let text = toml::to_string(rec).map_err(std::io::Error::other)?;
    let path = project_dir.join(PROJECT_FILE);
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn first_config(candidates: [(PathBuf, ConfigSource); 3]) -> (Option<PathBuf>, ConfigSource) {
    candidates
        .into_iter()
        .find(|(p, _)| p.is_file())
        .map(|(p, s)| (Some(p), s))
        .unwrap_or((None, ConfigSource::Default))
}

impl Layout {
    /// Everything under `<root>/.veneer/`, with no global dir. Used when there
    /// is no home directory, and by tests.
    pub fn local(root: &Path) -> Layout {
        let repo_cfg = root.join(LOCAL_DIR).join(CONFIG_FILE);
        let (config_file, config_source) =
            if repo_cfg.is_file() { (Some(repo_cfg), ConfigSource::Repo) } else { (None, ConfigSource::Default) };
        Layout {
            root: root.to_path_buf(),
            mode: Mode::Local,
            state_dir: root.join(LOCAL_DIR),
            config_file,
            config_source,
            home: None,
            key: None,
        }
    }

    /// Resolve `root` against the global dir `home`. Pure lookup: writes
    /// nothing (see `migrate` and `ensure_state_dir`).
    pub fn resolve(root: &Path, home: &Path) -> Layout {
        let key = project_key(root);
        let project_dir = home.join(PROJECTS_DIR).join(&key);
        let mode = read_record(&project_dir).map(|r| r.mode).unwrap_or_default();
        let state_dir = match mode {
            Mode::Global => project_dir.clone(),
            Mode::Local => root.join(LOCAL_DIR),
        };
        let (config_file, config_source) = first_config([
            (root.join(LOCAL_DIR).join(CONFIG_FILE), ConfigSource::Repo),
            (project_dir.join(CONFIG_FILE), ConfigSource::Project),
            (home.join(CONFIG_FILE), ConfigSource::Global),
        ]);
        Layout {
            root: root.to_path_buf(),
            mode,
            state_dir,
            config_file,
            config_source,
            home: Some(home.to_path_buf()),
            key: Some(key),
        }
    }

    /// The layout the CLI and MCP server use: global when a home directory
    /// exists, otherwise local. `VENEER_STATE=local` forces local storage for
    /// this process without recording anything (throwaway sandboxes, tests).
    pub fn from_env(root: &Path) -> Layout {
        if std::env::var("VENEER_STATE").as_deref() == Ok("local") {
            return Layout::local(root);
        }
        match home_dir() {
            Some(home) => Layout::resolve(root, &home),
            None => Layout::local(root),
        }
    }

    /// Re-read the layout from disk, after a config file was written.
    pub fn reload(&self) -> Layout {
        match &self.home {
            Some(h) => Layout::resolve(&self.root, h),
            None => Layout::local(&self.root),
        }
    }

    /// The project's directory under the global dir.
    pub fn project_dir(&self) -> Option<PathBuf> {
        Some(self.home.as_ref()?.join(PROJECTS_DIR).join(self.key.as_ref()?))
    }

    /// A generated file's path.
    pub fn file(&self, name: &str) -> PathBuf {
        self.state_dir.join(name)
    }

    /// A generated file's path as findings report it: relative in local
    /// mode (as before global state existed), absolute otherwise.
    pub fn loc(&self, name: &str) -> String {
        match self.mode {
            Mode::Local => format!("{LOCAL_DIR}/{name}"),
            Mode::Global => self.file(name).display().to_string(),
        }
    }

    /// The config file as findings report it.
    pub fn config_loc(&self) -> String {
        match (&self.config_file, self.config_source) {
            (_, ConfigSource::Repo) | (None, _) => format!("{LOCAL_DIR}/{CONFIG_FILE}"),
            (Some(p), _) => p.display().to_string(),
        }
    }

    /// The config's raw bytes, or empty when the defaults are in effect.
    /// Feeds `clean_hash`, so the ship gate sees edits to whichever file is
    /// in effect.
    pub fn config_raw(&self) -> String {
        self.config_file.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default()
    }

    /// Create the state dir before a write and, in global mode, register the
    /// project so the global dir points back to it.
    pub fn ensure_state_dir(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.state_dir)?;
        if let Some(dir) = self.project_dir() {
            if !dir.join(PROJECT_FILE).exists() {
                let path = canonical(&self.root).display().to_string();
                write_record(&dir, &ProjectRecord { path, mode: self.mode })?;
            }
        }
        Ok(())
    }

    /// Move generated files left in `<root>/.veneer/` by an older veneer into
    /// the global dir. Runs once per file: a file already present globally is
    /// left alone. Returns the names moved.
    pub fn migrate(&self) -> Result<Vec<String>, Finding> {
        if self.mode != Mode::Global || self.home.is_none() {
            return Ok(Vec::new());
        }
        let from = self.root.join(LOCAL_DIR);
        let pending: Vec<&str> =
            STATE_FILES.iter().copied().filter(|n| from.join(n).is_file() && !self.file(n).exists()).collect();
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        self.ensure_state_dir().map_err(|e| self.move_finding(&e))?;
        move_files(&from, &self.state_dir, &pending).map_err(|e| self.move_finding(&e))?;
        let _ = std::fs::remove_dir_all(from.join(SCRATCH));
        let _ = std::fs::remove_dir(&from); // only succeeds when empty
        Ok(pending.iter().map(|n| n.to_string()).collect())
    }

    /// Switch the project between global and local storage, moving its
    /// generated files. Idempotent. Returns the new layout.
    pub fn set_mode(&self, mode: Mode) -> Result<Layout, Finding> {
        let (Some(home), Some(dir)) = (self.home.clone(), self.project_dir()) else {
            return Err(Finding::error(
                Law::Protocol,
                &self.loc(PROJECT_FILE),
                None,
                "no global veneer directory: HOME and VENEER_HOME are unset",
                Some("set VENEER_HOME or HOME"),
            ));
        };
        let path = canonical(&self.root).display().to_string();
        write_record(&dir, &ProjectRecord { path, mode }).map_err(|e| self.move_finding(&e))?;
        let next = Layout::resolve(&self.root, &home);
        if next.state_dir != self.state_dir {
            let present: Vec<&str> = STATE_FILES.iter().copied().filter(|n| self.file(n).is_file()).collect();
            std::fs::create_dir_all(&next.state_dir).map_err(|e| self.move_finding(&e))?;
            move_files(&self.state_dir, &next.state_dir, &present).map_err(|e| self.move_finding(&e))?;
            let _ = std::fs::remove_dir_all(self.state_dir.join(SCRATCH));
            if self.mode == Mode::Local {
                let _ = std::fs::remove_dir(&self.state_dir);
            }
        }
        Ok(next)
    }

    fn move_finding(&self, e: &std::io::Error) -> Finding {
        Finding::error(
            Law::Protocol,
            &self.state_dir.display().to_string(),
            None,
            &format!("cannot move veneer state: {e}"),
            Some("check permissions on the state directory and its parent"),
        )
    }

    /// `veneer project`: where this project's files live.
    pub fn describe(&self) -> serde_json::Value {
        serde_json::json!({
            "root": canonical(&self.root).display().to_string(),
            "key": self.key,
            "mode": self.mode.name(),
            "state_dir": self.state_dir.display().to_string(),
            "config": self.config_file.as_ref().map(|p| p.display().to_string()),
            "config_source": self.config_source,
        })
    }
}

/// Move each named file, falling back to copy-then-delete across filesystems.
fn move_files(from: &Path, to: &Path, names: &[&str]) -> std::io::Result<()> {
    for n in names {
        let (src, dst) = (from.join(n), to.join(n));
        if std::fs::rename(&src, &dst).is_err() {
            std::fs::copy(&src, &dst)?;
            std::fs::remove_file(&src)?;
        }
    }
    Ok(())
}

/// One registered project, as `veneer projects` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub key: String,
    pub path: String,
    pub mode: Mode,
    /// False when the project's path no longer exists.
    pub exists: bool,
}

/// Every project registered under `home`, sorted by key.
pub fn list_projects(home: &Path) -> Vec<Listed> {
    let Ok(rd) = std::fs::read_dir(home.join(PROJECTS_DIR)) else { return Vec::new() };
    let mut out: Vec<Listed> = rd
        .flatten()
        .filter_map(|e| {
            let rec = read_record(&e.path())?;
            Some(Listed {
                key: e.file_name().to_string_lossy().into_owned(),
                exists: Path::new(&rec.path).exists(),
                path: rec.path,
                mode: rec.mode,
            })
        })
        .collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

/// Delete the global dirs of projects whose path no longer exists. Returns
/// the keys removed.
pub fn prune_projects(home: &Path) -> std::io::Result<Vec<String>> {
    let mut removed = Vec::new();
    for p in list_projects(home).into_iter().filter(|p| !p.exists) {
        std::fs::remove_dir_all(home.join(PROJECTS_DIR).join(&p.key))?;
        removed.push(p.key);
    }
    Ok(removed)
}

#[cfg(test)]
#[path = "home_tests.rs"]
mod tests;
