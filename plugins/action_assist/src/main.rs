//! action_assist: responses to metric alerts or questions, ideas, and repeat decisions over data_link records.
//! Evidence comes from data_link metrics, doc_answer passages and app knowledge; the model only picks and words it.
//! No argument: host JSON-RPC on stdin/stdout. `mcp`: standalone stdio MCP server over the plugin's SQLite file.
mod app;
mod engine;
mod host;
mod mcp;
mod model;
mod store;
mod text;
mod util;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

pub const LANGS: [&str; 7] = ["en", "ja", "zh-Hans", "ko", "es", "fr", "pt-BR"];

pub fn plugin_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("TTING_TASK_MANAGER_PLUGIN_DIR") {
        return PathBuf::from(dir);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    exe.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default()
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        mcp::run()
    } else {
        app::serve()
    }
}
