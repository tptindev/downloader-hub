// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `--mcp`: run as an MCP server on stdio (for Claude / Codex), no window.
    if std::env::args().any(|a| a == "--mcp") {
        downloader_hub_lib::mcp::run();
        return;
    }
    downloader_hub_lib::run()
}
