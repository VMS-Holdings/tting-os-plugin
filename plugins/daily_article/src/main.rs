//! daily_article: blog posts → rewritten article + 60-second vertical short. No argument: host JSON-RPC on stdin/stdout.
//! `mcp`: standalone stdio MCP server over the plugin's SQLite file (`TTING_TASK_MANAGER_PLUGIN_DB`) and data folder.
mod app;
mod export;
mod fetch;
mod generate;
mod host;
mod mcp;
mod scene;
mod store;
mod text;
mod tts;

use std::path::{Path, PathBuf};

const ENV_PREFIX: &str = "TTING_TASK_MANAGER_";
const LEGACY_ENV_PREFIX: &str = "TTING_OS_"; // keep-legacy-name

/// A variable the app sets for the plugin. Apps released before the rename to tting-task-manager set only the legacy prefix.
pub fn host_env(name: &str) -> Option<String> {
    host_var(name, |key| std::env::var(key).ok())
}

fn host_var(name: &str, var: impl Fn(&str) -> Option<String>) -> Option<String> {
    var(name).or_else(|| var(&name.replacen(ENV_PREFIX, LEGACY_ENV_PREFIX, 1)))
}

pub fn plugin_dir() -> PathBuf {
    if let Some(dir) = host_env("TTING_TASK_MANAGER_PLUGIN_DIR") {
        return PathBuf::from(dir);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    exe.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        mcp::run()
    } else {
        app::serve()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_app_variables_under_the_new_prefix_then_the_legacy_one() {
        let old_app = |key: &str| {
            key.starts_with(LEGACY_ENV_PREFIX)
                .then(|| format!("old {key}"))
        };
        let both = |key: &str| Some(format!("set {key}"));
        let legacy_db = format!("old {LEGACY_ENV_PREFIX}PLUGIN_DB");
        assert_eq!(
            host_var("TTING_TASK_MANAGER_PLUGIN_DB", old_app),
            Some(legacy_db)
        );
        assert_eq!(
            host_var("TTING_TASK_MANAGER_LANG", both).as_deref(),
            Some("set TTING_TASK_MANAGER_LANG")
        );
        assert_eq!(host_var("TTING_TASK_MANAGER_LANG", |_| None), None);
    }
}
