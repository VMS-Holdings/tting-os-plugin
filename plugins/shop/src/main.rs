//! shop: collects products, keeps them in a pool, sells them in several shops and handles buyers and inquiries.
//! No argument: host JSON-RPC on stdin/stdout. `mcp`: standalone stdio MCP server over the plugin's SQLite file.
mod app;
mod base;
mod buyers;
mod calc;
mod collect;
mod db;
mod fx;
mod host;
mod inquiries;
mod jobs;
mod link;
mod mall;
mod mask;
mod mcp;
mod net;
mod pool;
mod rpc;
mod sell;
mod sheet;
#[cfg(test)]
mod tests;
mod text;
mod util;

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
