#![cfg_attr(
    all(feature = "gui", target_os = "windows"),
    windows_subsystem = "windows"
)]

mod api;
mod app;
mod auth;
mod classifier;
mod config;
mod mcp;
mod storage;
mod tui;

#[cfg(feature = "gui")]
mod gui;

#[cfg(feature = "web")]
mod web;

use anyhow::Result;

fn wants_mcp() -> bool {
    matches!(
        std::env::args().nth(1).as_deref(),
        Some("mcp") | Some("--mcp")
    )
}

// ── GUI entry point ───────────────────────────────────────────────────────────
#[cfg(feature = "gui")]
fn main() {
    if wants_mcp() {
        let rt = tokio::runtime::Runtime::new().expect("Failed to create tokio runtime");
        if let Err(e) = rt.block_on(mcp::run()) {
            eprintln!("MCP error: {:#}", e);
            std::process::exit(1);
        }
        return;
    }
    gui::run();
}

// ── Web entry point ───────────────────────────────────────────────────────────
#[cfg(all(feature = "web", not(feature = "gui")))]
#[tokio::main]
async fn main() -> Result<()> {
    if wants_mcp() {
        return mcp::run().await;
    }
    web::run().await
}

// ── TUI entry point ───────────────────────────────────────────────────────────
#[cfg(not(any(feature = "gui", feature = "web")))]
#[tokio::main]
async fn main() -> Result<()> {
    if wants_mcp() {
        return mcp::run().await;
    }

    let config = config::Config::load()?;
    let db_path = config::Config::db_path()?;
    let db = storage::Database::open(&db_path)?;

    let mut app = app::App::new(config);

    // Pre-load data if we already have it
    app.load_stats(&db);
    app.load_categories(&db);

    let mut terminal = tui::init_terminal()?;

    let result = app::run_app(&mut terminal, &mut app, &db).await;

    tui::restore_terminal(&mut terminal)?;

    if let Err(e) = result {
        eprintln!("Error: {:#}", e);
        std::process::exit(1);
    }

    Ok(())
}
