//! metric_board: dashboards, record search, metric analysis and questions over data_link metrics.
//! No argument: host JSON-RPC on stdin/stdout. `mcp`: standalone stdio MCP server over the plugin's SQLite file.
mod app;
mod calc;
mod filters;
mod host;
mod i18n;
mod layout;
mod mcp;
mod period;
mod store;
mod util;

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
