//! doc_answer: indexes vault folders and added files (Markdown, text, CSV, HTML, PDF text) into paragraphs,
//! answers questions with numbered citations, and makes FAQ and reply scripts from data link records.
//! No argument: host JSON-RPC on stdin/stdout. `mcp`: standalone stdio MCP server over the plugin's SQLite file.
mod answer;
mod app;
mod extract;
mod host;
mod index;
mod kms;
mod mcp;
mod model;
mod search;
mod store;
mod util;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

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
