# My GitHub Stars (`ghstars`)

A terminal UI, desktop GUI, local web app, and stdio MCP server for browsing, searching, and syncing your GitHub starred repositories.

```
┌ My GitHub Stars ──────────────────────────────────────────────┐
│  ★ Starred repos : 1029                                       │
│  ⊕ Categories   : 94                                          │
│  ↺ Last sync    : 2026-04-09 03:32 UTC                        │
│                                                               │
│  [b] Browse by category   [/] Search repos                    │
│  [s] Settings             [u] Sync now       [q] Quit         │
└───────────────────────────────────────────────────────────────┘
```

## Features

- **Browse** stars grouped by programming language and GitHub topic tags
- **Fast Search** — multi-keyword SQLite FTS5 + substring search across repo name, description, language, and topics
- **MCP Server (`ghstars mcp`)** — expose your local stars database over stdio MCP so AI assistants (Claude, Cursor, Antigravity, etc.) can search, browse, and sync your stars directly
- **Atomic Sync** — fetches all starred repos from the GitHub API into SQLite in a single transaction, pruning unstarred repos and orphaned categories
- **Auto-update** — runs a background sync check on startup so the UI is immediately usable
- **OAuth Device Flow** — no secrets stored in code; authorisation happens in your browser
- **Three UI modes** — classic terminal (TUI), native desktop window (GUI, powered by Dioxus), or local web app (Web)

## Installation

Requires Rust 1.88+ (edition 2024).

### System dependencies

**TUI / Web build** — no system libraries required (SQLite is bundled).

**GUI build** (`--features gui`) requires the following system libraries on Linux:

```bash
# Debian / Ubuntu
sudo apt-get install -y \
  libsoup-3.0-dev \
  libwebkit2gtk-4.1-dev \
  libxdo-dev
```

> On Fedora/RHEL: `sudo dnf install libsoup3-devel webkit2gtk4.1-devel libxdo-devel`
> On Arch: `sudo pacman -S libsoup3 webkit2gtk-4.1 xdotool`

### Build

```bash
git clone https://github.com/single9/my-gh-stars
cd my-gh-stars

# TUI (default)
cargo install --path .

# Desktop GUI
cargo install --path . --features gui --no-default-features

# Web server
cargo install --path . --features web --no-default-features
```

## Running

```bash
# Terminal UI (default)
ghstars

# Desktop GUI
cargo run --features gui --no-default-features

# Local web app (opens browser at http://127.0.0.1:3000)
cargo run --features web --no-default-features

# Stdio MCP server (works with any build)
ghstars mcp
```

## MCP Server

Run `ghstars mcp` to expose your starred repositories to any MCP-compatible AI client over stdio (JSON-RPC 2.0).

Example MCP configuration:

```json
{
  "mcpServers": {
    "ghstars": {
      "command": "ghstars",
      "args": ["mcp"]
    }
  }
}
```

### Available MCP Tools

| Tool | Description |
| --- | --- |
| `search_stars` | Multi-keyword FTS5 + substring search (`query`, optional `language`, `limit`) |
| `list_categories` | List language and topic categories ordered by repo count (`category_type`, `limit`) |
| `list_repos_by_category` | List repos in a category by `category_name` or `category_id` (`limit`) |
| `list_recent_stars` | List most recently starred repositories (`limit`) |
| `get_stats` | Get local database stats (total repos, categories, last sync, auth status) |
| `sync_stars` | Sync starred repositories from GitHub into the local SQLite database |

## Setup

### 1. Create a GitHub OAuth App

1. Go to <https://github.com/settings/developers> → **New OAuth App**
2. Fill in any name and homepage URL
3. Set **Authorization callback URL** to `http://localhost` (unused by Device Flow)
4. Tick **Enable Device Flow**
5. Click **Register application** and copy the **Client ID**

### 2. First launch

```bash
ghstars
```

On first run you will be prompted to paste your **Client ID**.
The app will then display a short code and open `github.com/login/device` in your browser.
Enter the code there to authorise — the app starts automatically once confirmed.

## Usage

### Home screen

| Key | Action |
| --- | --- |
| `b` | Browse repos by category |
| `/` | Search repos (real-time, multi-keyword) |
| `s` | Settings |
| `u` | Manual sync |
| `q` | Quit |

> In GUI mode, all actions are available via clickable buttons on the Home screen.

### Browse

`Tab` switches between the category list and repo list. `↑↓` to navigate; `Enter` on a repo opens it in your browser.

> In GUI mode, click a category to load its repos; double-click a repo to open it in your browser.

### Search

Type space-separated keywords (e.g. `rust http`) to filter across name, description, language, and topics; `↑↓` to select; `Enter` to open in browser; `Esc` to go back.

### Settings (`s`)

| Key | Action |
| --- | --- |
| `a` | Toggle auto-update on startup |
| `l` | Log out (clear stored token) |

### Web mode

The web mode starts a lightweight HTTP server on `http://127.0.0.1:3000` and opens your default browser automatically.
It supports GitHub Device Flow login, manual/auto sync, category browsing, and real-time search backed by the same local SQLite database.

## Data storage

| OS      | Path                                         |
| ------- | -------------------------------------------- |
| macOS   | `~/Library/Application Support/my-gh-stars/` |
| Linux   | `~/.config/my-gh-stars/`                     |
| Windows | `%APPDATA%\my-gh-stars\`                     |

| File       | Contents                                                   |
| ---------- | ---------------------------------------------------------- |
| `stars.db` | SQLite database — repos, categories, FTS5 index, settings  |

## Architecture

```
src/
├── main.rs          Entry point — dispatches `mcp` subcommand or TUI/GUI/Web
├── app.rs           TUI app state machine, event handling, background sync
├── api/             GitHub REST API client (paginated starred fetch)
├── auth/            OAuth Device Flow (request code → poll for token)
├── classifier/      Categorise repos by language + topic tags
├── config/          Config struct; load/save via SQLite settings table
├── mcp/             Stdio MCP server (JSON-RPC 2.0) for AI assistants
├── storage/         SQLite schema, atomic sync, FTS5 + multi-term search
├── tui/
│   ├── events.rs    Crossterm event polling
│   ├── ui.rs        All screen renderers (ratatui)
│   └── mod.rs       Terminal init/restore
├── gui/             Desktop GUI (Dioxus 0.7, compiled with --features gui)
│   ├── mod.rs       Root App component, window config, run() entry point
│   ├── state.rs     GuiAppState, GuiScreen enum, SyncStatus, LogEntry
│   ├── db.rs        Async DB helpers (spawn_blocking, fresh connections)
│   └── screens/     One file per screen: setup, login, home, browse,
│                    search, settings, syncing
└── web/             Local web server (axum, compiled with --features web)
    ├── mod.rs       HTTP server, REST API handlers, SSE sync, run() entry point
    └── frontend.html  Embedded single-page app (dark GitHub-style UI)
```

## License

MIT
