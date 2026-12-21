//! data_link: connects data sources (CSV files and addresses, workbooks, typed-in tables, Postgres), defines objects,
//! AI properties and metrics, and answers metric queries for other plugins (`host.plugins.call`) and MCP clients.
//! No argument: host JSON-RPC on stdin/stdout. `mcp`: standalone stdio MCP server over the plugin's SQLite file.
mod ai;
mod app;
mod engine;
mod host;
mod ingest;
mod mcp;
mod model;
mod pg;
mod query;
mod sources;
mod store;
mod suggest;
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
