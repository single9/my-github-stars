use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::api::ApiClient;
use crate::config::Config;
use crate::storage::{Database, RepoRow};

const PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

/// Run the stdio MCP server loop.
pub async fn run() -> Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let resp = JsonRpcResponse::err(Value::Null, -32700, format!("Parse error: {e}"));
                write_response(&mut stdout, &resp).await?;
                continue;
            }
        };

        // Notifications have no id and expect no response
        let Some(id) = req.id else {
            continue;
        };

        let resp = handle_request(id, &req.method, &req.params).await;
        write_response(&mut stdout, &resp).await?;
    }

    Ok(())
}

async fn write_response<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    resp: &JsonRpcResponse,
) -> Result<()> {
    let mut bytes = serde_json::to_vec(resp)?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

async fn handle_request(id: Value, method: &str, params: &Value) -> JsonRpcResponse {
    match method {
        "initialize" => {
            let client_version = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(PROTOCOL_VERSION);
            JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": client_version,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "ghstars",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )
        }
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => JsonRpcResponse::ok(id, json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_tool(name, &args).await {
                Ok(text) => JsonRpcResponse::ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }),
                ),
                Err(err_msg) => JsonRpcResponse::ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": err_msg }],
                        "isError": true
                    }),
                ),
            }
        }
        _ => JsonRpcResponse::err(id, -32601, format!("Method not found: {method}")),
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "search_stars",
            "description": "Search your GitHub starred repositories using multi-keyword FTS5 and substring matching. Supports optional language filtering.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search keywords (space-separated words are ANDed across name, description, language, and topics)"
                    },
                    "language": {
                        "type": "string",
                        "description": "Optional programming language filter (case-insensitive, e.g. 'Rust', 'Python')"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of repositories to return (default: 20, max: 100)",
                        "minimum": 1,
                        "maximum": 100
                    }
                },
                "required": ["query"]
            }
        },
        {
            "name": "list_categories",
            "description": "List language and topic categories across your GitHub starred repositories, ordered by repository count.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category_type": {
                        "type": "string",
                        "enum": ["language", "topic", "other"],
                        "description": "Optional filter by category type"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of categories to return (default: 50, max: 200)",
                        "minimum": 1,
                        "maximum": 200
                    }
                }
            }
        },
        {
            "name": "list_repos_by_category",
            "description": "List starred repositories belonging to a specific language or topic category (specify either category_name or category_id).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category_name": {
                        "type": "string",
                        "description": "Category name (case-insensitive, e.g. 'Rust' or 'cli')"
                    },
                    "category_id": {
                        "type": "integer",
                        "description": "Category ID returned by list_categories"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of repositories to return (default: 30, max: 100)",
                        "minimum": 1,
                        "maximum": 100
                    }
                }
            }
        },
        {
            "name": "list_recent_stars",
            "description": "List your most recently starred GitHub repositories.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of repositories to return (default: 20, max: 100)",
                        "minimum": 1,
                        "maximum": 100
                    }
                }
            }
        },
        {
            "name": "get_stats",
            "description": "Get summary statistics for your local GitHub stars database (total repos, total categories, last sync time, authentication status).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "sync_stars",
            "description": "Sync your GitHub starred repositories from the GitHub API into the local SQLite database. Adds new stars, updates metadata, and removes unstarred repos.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }
    ])
}

async fn call_tool(name: &str, args: &Value) -> std::result::Result<String, String> {
    if name == "sync_stars" {
        return tool_sync_stars().await;
    }

    let db_path = Config::db_path().map_err(|e| format!("Failed to resolve DB path: {e}"))?;
    let config = Config::load().map_err(|e| format!("Failed to load config: {e}"))?;
    let name_owned = name.to_string();
    let args_owned = args.clone();

    tokio::task::spawn_blocking(move || {
        let db = Database::open(&db_path).map_err(|e| format!("Failed to open DB: {e}"))?;
        dispatch_db_tool(&db, &config, &name_owned, &args_owned)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

fn dispatch_db_tool(
    db: &Database,
    config: &Config,
    name: &str,
    args: &Value,
) -> std::result::Result<String, String> {
    match name {
        "search_stars" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let language = args.get("language").and_then(|v| v.as_str());
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(20)
                .clamp(1, 100) as usize;
            let repos = db
                .search_repos_filtered(query, language, limit)
                .map_err(|e| format!("Search failed: {e}"))?;
            Ok(format_repos_json(&repos))
        }
        "list_categories" => {
            let cat_type = args.get("category_type").and_then(|v| v.as_str());
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            let cats: Vec<_> = db
                .get_categories()
                .map_err(|e| format!("Failed to list categories: {e}"))?
                .into_iter()
                .filter(|c| cat_type.is_none_or(|t| c.category_type.eq_ignore_ascii_case(t)))
                .take(limit)
                .collect();
            serde_json::to_string_pretty(&cats).map_err(|e| e.to_string())
        }
        "list_repos_by_category" => {
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(30)
                .clamp(1, 100) as usize;
            let repos = if let Some(id) = args.get("category_id").and_then(|v| v.as_i64()) {
                db.get_repos_by_category(id)
                    .map_err(|e| format!("Query failed: {e}"))?
                    .into_iter()
                    .take(limit)
                    .collect()
            } else if let Some(cat_name) = args.get("category_name").and_then(|v| v.as_str()) {
                db.get_repos_by_category_name(cat_name, limit)
                    .map_err(|e| format!("Query failed: {e}"))?
            } else {
                return Err("Provide either 'category_name' or 'category_id'.".to_string());
            };
            Ok(format_repos_json(&repos))
        }
        "list_recent_stars" => {
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(20)
                .clamp(1, 100) as usize;
            let repos = db
                .get_recent_repos(limit)
                .map_err(|e| format!("Query failed: {e}"))?;
            Ok(format_repos_json(&repos))
        }
        "get_stats" => {
            let total_repos = db.count_repos().unwrap_or(0);
            let total_categories = db.count_categories().unwrap_or(0);
            let stats = json!({
                "total_repos": total_repos,
                "total_categories": total_categories,
                "last_sync": config.last_sync,
                "authenticated": config.is_authenticated(),
            });
            serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

async fn tool_sync_stars() -> std::result::Result<String, String> {
    let mut config = Config::load().map_err(|e| format!("Failed to load config: {e}"))?;
    let Some(token) = config.github_token.clone().filter(|t| !t.is_empty()) else {
        return Err(
            "Not authenticated. Run `ghstars` (TUI, GUI, or Web) first to sign in to GitHub."
                .to_string(),
        );
    };

    let repos = ApiClient::new(&token)
        .fetch_all_starred(None)
        .await
        .map_err(|e| format!("GitHub fetch failed: {e}"))?;

    let db_path = Config::db_path().map_err(|e| format!("Failed to resolve DB path: {e}"))?;
    let summary = tokio::task::spawn_blocking(move || {
        let db = Database::open(&db_path).map_err(|e| format!("Failed to open DB: {e}"))?;
        db.sync_repos(&repos).map_err(|e| format!("DB sync failed: {e}"))
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))??;

    let ts = chrono::Utc::now().format("%Y-%m-%d %H:%M UTC").to_string();
    config.last_sync = Some(ts.clone());
    let _ = config.save();

    let out = json!({
        "status": "ok",
        "total": summary.total,
        "added": summary.added,
        "updated": summary.updated,
        "removed": summary.removed,
        "last_sync": ts,
    });
    serde_json::to_string_pretty(&out).map_err(|e| e.to_string())
}

fn format_repos_json(repos: &[RepoRow]) -> String {
    let items: Vec<Value> = repos
        .iter()
        .map(|r| {
            json!({
                "full_name": r.full_name,
                "description": r.description,
                "language": r.language,
                "stars": r.stars_count,
                "topics": r.topics(),
                "url": r.url,
                "starred_at": r.starred_at,
            })
        })
        .collect();
    serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::StarredRepo;
    use chrono::Utc;

    fn sample_repo(id: i64, name: &str, desc: &str, lang: &str, topics: &[&str]) -> StarredRepo {
        StarredRepo {
            github_id: id,
            name: name.to_string(),
            full_name: format!("owner/{name}"),
            owner: "owner".to_string(),
            description: Some(desc.to_string()),
            language: Some(lang.to_string()),
            html_url: format!("https://github.com/owner/{name}"),
            stargazers_count: id * 50,
            topics: topics.iter().map(|s| s.to_string()).collect(),
            starred_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn mcp_db_tools_return_expected_results() {
        let db = Database::open_in_memory().unwrap();
        let config = Config::default();
        db.sync_repos(&[
            sample_repo(1, "axum", "Ergonomic Rust web framework", "Rust", &["web", "http"]),
            sample_repo(2, "tokio", "Async runtime for Rust", "Rust", &["async"]),
        ])
        .unwrap();

        let search_out =
            dispatch_db_tool(&db, &config, "search_stars", &json!({ "query": "rust web" })).unwrap();
        assert!(search_out.contains("owner/axum"));
        assert!(!search_out.contains("owner/tokio"));

        let cats_out = dispatch_db_tool(
            &db,
            &config,
            "list_categories",
            &json!({ "category_type": "language" }),
        )
        .unwrap();
        assert!(cats_out.contains("Rust"));

        let by_cat = dispatch_db_tool(
            &db,
            &config,
            "list_repos_by_category",
            &json!({ "category_name": "async" }),
        )
        .unwrap();
        assert!(by_cat.contains("owner/tokio"));

        let stats = dispatch_db_tool(&db, &config, "get_stats", &json!({})).unwrap();
        assert!(stats.contains("\"total_repos\": 2"));
    }

    #[tokio::test]
    async fn mcp_initialize_and_tools_list() {
        let init = handle_request(json!(1), "initialize", &json!({"protocolVersion": "2024-11-05"})).await;
        assert!(init.error.is_none());
        let res = init.result.unwrap();
        assert_eq!(res["serverInfo"]["name"], "ghstars");

        let list = handle_request(json!(2), "tools/list", &json!({})).await;
        assert!(list.error.is_none());
        let tools = list.result.unwrap()["tools"].as_array().unwrap().len();
        assert_eq!(tools, 6);
    }
}
