use dioxus::prelude::*;

use crate::gui::state::{GuiAppState, GuiScreen};

#[component]
pub fn SettingsScreen() -> Element {
    let mut state = use_context::<Signal<GuiAppState>>();

    let auto_update = state.read().config.auto_update;
    let client_id = state.read().config.client_id.clone();
    let token_status = if state.read().config.github_token.is_some() {
        "✓ Authenticated"
    } else {
        "✗ Not authenticated"
    };
    let client_id_display = client_id.unwrap_or_else(|| "Not set".to_string());

    rsx! {
        div {
            style: "display:flex;flex-direction:column;height:100vh;",

            // ── Header ────────────────────────────────────────────────────
            div {
                style: "background:#161b22;border-bottom:1px solid #30363d;padding:12px 20px;display:flex;align-items:center;gap:12px;",
                button {
                    style: "background:none;border:none;color:#8b949e;cursor:pointer;font-family:inherit;font-size:13px;padding:4px 8px;border-radius:4px;",
                    onclick: move |_| { state.write().screen = GuiScreen::Home; },
                    "← Back"
                }
                h2 { style: "color:#8b949e;font-size:16px;margin:0;", "⚙ Settings" }
            }

            div {
                style: "flex:1;overflow-y:auto;padding:24px;max-width:640px;",

                // ── GitHub account ────────────────────────────────────────
                Section { title: "GitHub Account",
                    Row { label: "OAuth Client ID".to_string(), value: client_id_display }
                    Row { label: "Token status".to_string(), value: token_status.to_string() }
                    button {
                        style: "background:#2d1a1a;border:1px solid #f85149;border-radius:6px;color:#f85149;cursor:pointer;font-family:inherit;font-size:12px;padding:6px 14px;margin-top:8px;",
                        onclick: move |_| {
                            spawn(async move {
                                let mut cfg = state.peek().config.clone();
                                cfg.github_token = None;
                                let _ = cfg.save();
                                let mut s = state.write();
                                s.config.github_token = None;
                                s.screen = GuiScreen::Login;
                            });
                        },
                        "Log out (re-authenticate)"
                    }
                }

                // ── General ───────────────────────────────────────────────
                Section { title: "General",
                    div { style: "display:flex;align-items:center;justify-content:space-between;margin-bottom:8px;",
                        span { style: "color:#c9d1d9;font-size:13px;", "Auto-update on startup" }
                        {
                            let btn_bg = if auto_update { "#1f6feb" } else { "#21262d" };
                            let label = if auto_update { "On" } else { "Off" };
                            rsx! {
                                button {
                                    style: "background:{btn_bg};border:1px solid #30363d;border-radius:20px;color:white;cursor:pointer;font-family:inherit;font-size:12px;padding:4px 14px;",
                                    onclick: move |_| {
                                        let new_val = !state.peek().config.auto_update;
                                        state.write().config.auto_update = new_val;
                                        let cfg_clone = state.peek().config.clone();
                                        spawn(async move { let _ = cfg_clone.save(); });
                                    },
                                    "{label}"
                                }
                            }
                        }
                    }
                }

                // ── MCP Server ────────────────────────────────────────────
                Section { title: "MCP Server",
                    Row { label: "Command".to_string(), value: "ghstars mcp".to_string() }
                    div { style: "color:#8b949e;font-size:12px;line-height:1.5;",
                        "Run `ghstars mcp` as a stdio MCP server so AI assistants (Claude, Cursor, Antigravity, etc.) can search and browse your starred repositories."
                    }
                }
            }
        }
    }
}

#[component]
fn Section(title: String, children: Element) -> Element {
    rsx! {
        div {
            style: "margin-bottom:24px;",
            h3 { style: "color:#8b949e;font-size:11px;letter-spacing:0.08em;margin-bottom:12px;", "{title}" }
            div { style: "background:#161b22;border:1px solid #30363d;border-radius:8px;padding:16px;display:flex;flex-direction:column;gap:8px;",
                {children}
            }
        }
    }
}

#[component]
fn Row(label: String, value: String) -> Element {
    rsx! {
        div { style: "display:flex;align-items:center;justify-content:space-between;",
            span { style: "color:#8b949e;font-size:12px;", "{label}" }
            span { style: "color:#c9d1d9;font-size:12px;", "{value}" }
        }
    }
}
