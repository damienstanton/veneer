//! `veneer init`, `veneer project`, `veneer projects`: setting up a project
//! and choosing where its files live (see `home`).

use crate::home::{self, ConfigSource, Layout, Mode, CONFIG_FILE, LOCAL_DIR};
use std::path::{Path, PathBuf};

/// The embedded skill (kept in sync by include_str!: a build error if files move).
pub const SKILL_FILES: &[(&str, &str)] = &[("SKILL.md", include_str!("../../skill/veneer/SKILL.md"))];

pub const DEFAULT_CONFIG: &str = "\
# veneer configuration — see spec/veneer.md
loc_soft = 500
loc_hard = 1000

# Exclude file types and directories from the LoC budget check:
# loc_exclude = [\".json\", \".yaml\", \"docs/\"]

# Declare sealed modules:
# [[modules]]
# path = \"src/core\"
# public = [\"api.rs\"]

# Agent context budget for `veneer usage` (tokens; a warning, never a gate):
# [usage]
# budget_tokens = 150000
";

const SKILL_HOSTS: [&str; 2] = [".claude/skills/veneer", ".agents/skills/veneer"];

pub const USAGE: &str = concat!(
    "  veneer init [--local] [--link <skill-src-dir>]\n",
    "  veneer project [local|global]          # where this project's state and config live\n",
    "  veneer projects [--prune]              # every project in the global dir\n",
);

/// `veneer init [--local] [--link <dir>]`. Global by default: the config and
/// state go to the global dir and the skill to `~/.claude` and `~/.agents`.
/// `--local` keeps all three in the project, as before global state existed.
pub fn cmd_init(at: &Layout, args: &[String]) -> i32 {
    let (mut local, mut link) = (false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--local" => local = true,
            "--link" => match it.next() {
                Some(src) => link = Some(src.as_str()),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    let at = if local && at.home.is_some() {
        match at.set_mode(Mode::Local) {
            Ok(l) => l,
            Err(f) => return fail(&f.message),
        }
    } else {
        at.clone()
    };
    let local = local || at.home.is_none();
    let cfg_path = match (local, at.config_source) {
        (true, ConfigSource::Repo) => None,
        (true, _) => Some(at.root.join(LOCAL_DIR).join(CONFIG_FILE)),
        (false, ConfigSource::Default) => at.project_dir().map(|d| d.join(CONFIG_FILE)),
        (false, _) => None,
    };
    if let Some(p) = &cfg_path {
        let parent = p.parent().unwrap_or(Path::new("."));
        if std::fs::create_dir_all(parent).is_err() || std::fs::write(p, DEFAULT_CONFIG).is_err() {
            return fail(&format!("cannot write {}", p.display()));
        }
    }
    if let Err(e) = at.ensure_state_dir() {
        return fail(&format!("cannot create {}: {e}", at.state_dir.display()));
    }
    let skill_base = if local { Some(at.root.clone()) } else { home::user_home() };
    let Some(skill_base) = skill_base else { return fail("HOME is unset; run `veneer init --local`") };
    for host in SKILL_HOSTS {
        if let Err(e) = install_skill(&skill_base.join(host), link) {
            return fail(&e);
        }
        // A copy left in the project by an older `veneer init` would shadow
        // the global skill with a stale version: refresh it too.
        let in_project = at.root.join(host);
        if !local && in_project.join("SKILL.md").is_file() && !in_project.is_symlink() {
            if let Err(e) = install_skill(&in_project, None) {
                return fail(&e);
            }
        }
    }
    let config = at.reload().config_file.map(|p| p.display().to_string());
    eprintln!(
        "veneer initialized ({} state: {}, config: {}, skill: {})",
        at.mode.name(),
        at.state_dir.display(),
        config.unwrap_or_else(|| "built-in defaults".into()),
        skill_base.display()
    );
    0
}

fn install_skill(dest: &Path, link: Option<&str>) -> Result<(), String> {
    if let Some(src) = link {
        let src_abs: PathBuf = std::fs::canonicalize(src).map_err(|_| format!("--link source not found: {src}"))?;
        let _ = std::fs::create_dir_all(dest.parent().unwrap_or(Path::new(".")));
        if dest.exists() {
            return Ok(());
        }
        #[cfg(unix)]
        return std::os::unix::fs::symlink(&src_abs, dest).map_err(|_| format!("cannot symlink {}", dest.display()));
        #[cfg(not(unix))]
        {
            let _ = &src_abs;
            return Err("--link requires a unix platform (symlinks); run `veneer init` without --link".into());
        }
    }
    for (rel_path, contents) in SKILL_FILES {
        let p = dest.join(rel_path);
        let _ = std::fs::create_dir_all(p.parent().unwrap_or(Path::new(".")));
        let current = std::fs::read_to_string(&p).map(|existing| existing == *contents).unwrap_or(false);
        if !current && std::fs::write(&p, contents).is_err() {
            return Err(format!("cannot write {}", p.display()));
        }
    }
    Ok(())
}

/// `veneer project [local|global]`: show, or switch, where state lives.
pub fn cmd_project(at: &Layout, args: &[String]) -> i32 {
    let at = match args.first().map(String::as_str) {
        None => at.clone(),
        Some("local") if args.len() == 1 => match at.set_mode(Mode::Local) {
            Ok(l) => l,
            Err(f) => return fail(&f.message),
        },
        Some("global") if args.len() == 1 => match at.set_mode(Mode::Global) {
            Ok(l) => l,
            Err(f) => return fail(&f.message),
        },
        _ => return usage(),
    };
    println!("{}", at.describe());
    0
}

/// `veneer projects [--prune]`: list the global dir's projects, or delete
/// the entries whose project directory is gone.
pub fn cmd_projects(args: &[String]) -> i32 {
    let Some(home) = home::home_dir() else { return fail("no global veneer directory: HOME and VENEER_HOME are unset") };
    match args {
        [] => {
            println!("{}", serde_json::to_string(&home::list_projects(&home)).expect("serializable"));
            0
        }
        [flag] if flag == "--prune" => match home::prune_projects(&home) {
            Ok(removed) => {
                println!("{}", serde_json::json!({ "pruned": removed }));
                0
            }
            Err(e) => fail(&format!("cannot prune: {e}")),
        },
        _ => usage(),
    }
}

fn usage() -> i32 {
    eprintln!("USAGE:\n{USAGE}");
    2
}

fn fail(msg: &str) -> i32 {
    eprintln!("error: {msg}");
    2
}
