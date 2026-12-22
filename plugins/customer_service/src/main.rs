//! customer_service: connects customer data, shows its metrics, raises alerts, suggests responses and answers from documents.
//! No argument: host JSON-RPC on stdin/stdout. `mcp`: standalone stdio MCP server over the plugin's SQLite file.
mod alert;
mod assist;
mod board;
mod cx;
mod data;
mod db;
mod docs;
mod host;
mod hub;
mod link;
mod mcp;
mod rpc;
mod text;
mod util;

use std::path::{Path, PathBuf};

pub const LANGS: [&str; 7] = ["en", "ja", "zh-Hans", "ko", "es", "fr", "pt-BR"];

pub fn plugin_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("TTING_TASK_MANAGER_PLUGIN_DIR") {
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
        hub::serve()
    }
}
