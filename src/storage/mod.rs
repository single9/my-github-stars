use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use std::collections::HashSet;
use std::path::Path;

use crate::api::StarredRepo;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct SyncSummary {
    pub total: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path).context("Failed to open SQLite database")?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
            .context("Failed to set PRAGMA")?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("Failed to open in-memory SQLite DB")?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "
            CREATE TABLE IF NOT EXISTS repos (
                id          INTEGER PRIMARY KEY,
                github_id   INTEGER UNIQUE NOT NULL,
                name        TEXT NOT NULL,
                full_name   TEXT NOT NULL,
                owner       TEXT NOT NULL,
                description TEXT,
                language    TEXT,
                url         TEXT NOT NULL,
                stars_count INTEGER DEFAULT 0,
                topics      TEXT NOT NULL DEFAULT '[]',
                starred_at  TEXT NOT NULL,
                updated_at  TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS categories (
                id            INTEGER PRIMARY KEY,
                name          TEXT UNIQUE NOT NULL,
                category_type TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS repo_categories (
                repo_id     INTEGER NOT NULL REFERENCES repos(id) ON DELETE CASCADE,
                category_id INTEGER NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
                PRIMARY KEY (repo_id, category_id)
            );

            CREATE INDEX IF NOT EXISTS idx_repos_language ON repos(language);
            CREATE INDEX IF NOT EXISTS idx_repos_starred_at ON repos(starred_at);

            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS repos_fts USING fts5(
                name,
                full_name,
                description,
                language,
                topics,
                content='repos',
                content_rowid='id',
                tokenize='unicode61'
            );

            CREATE TRIGGER IF NOT EXISTS repos_ai AFTER INSERT ON repos BEGIN
                INSERT INTO repos_fts(rowid, name, full_name, description, language, topics)
                VALUES (new.id, new.name, new.full_name, COALESCE(new.description, ''), COALESCE(new.language, ''), new.topics);
            END;

            CREATE TRIGGER IF NOT EXISTS repos_ad AFTER DELETE ON repos BEGIN
                INSERT INTO repos_fts(repos_fts, rowid, name, full_name, description, language, topics)
                VALUES ('delete', old.id, old.name, old.full_name, COALESCE(old.description, ''), COALESCE(old.language, ''), old.topics);
            END;

            CREATE TRIGGER IF NOT EXISTS repos_au AFTER UPDATE ON repos BEGIN
                INSERT INTO repos_fts(repos_fts, rowid, name, full_name, description, language, topics)
                VALUES ('delete', old.id, old.name, old.full_name, COALESCE(old.description, ''), COALESCE(old.language, ''), old.topics);
                INSERT INTO repos_fts(rowid, name, full_name, description, language, topics)
                VALUES (new.id, new.name, new.full_name, COALESCE(new.description, ''), COALESCE(new.language, ''), new.topics);
            END;
            ",
            )
            .context("Failed to run database migration")?;

        // Backfill FTS5 index if migrating an existing DB that already has repos.
        let repo_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM repos", [], |r| r.get(0))
            .unwrap_or(0);
        if repo_count > 0 {
            let fts_count: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM repos_fts", [], |r| r.get(0))
                .unwrap_or(0);
            if fts_count != repo_count {
                self.conn
                    .execute("INSERT INTO repos_fts(repos_fts) VALUES('rebuild')", [])
                    .context("Failed to rebuild FTS5 index")?;
            }
        }

        Ok(())
    }

    /// Atomically sync the full list of starred repos in a single SQLite transaction:
    /// - Upserts all fetched repos
    /// - Removes repos that are no longer starred on GitHub
    /// - Rebuilds repo_categories and prunes orphaned categories
    pub fn sync_repos(&self, repos: &[StarredRepo]) -> Result<SyncSummary> {
        let tx = self
            .conn
            .unchecked_transaction()
            .context("Failed to start sync transaction")?;

        let existing_ids: HashSet<i64> = {
            let mut stmt = tx.prepare("SELECT github_id FROM repos")?;
            let rows = stmt
                .query_map([], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<HashSet<i64>>>()?;
            rows
        };

        let incoming_ids: HashSet<i64> = repos.iter().map(|r| r.github_id).collect();

        // Delete repos that were unstarred on GitHub
        let mut removed = 0usize;
        {
            let mut del_stmt = tx.prepare("DELETE FROM repos WHERE github_id = ?1")?;
            for old_id in existing_ids.difference(&incoming_ids) {
                removed += del_stmt.execute(params![old_id])?;
            }
        }

        let mut added = 0usize;
        let mut updated = 0usize;
        let mut row_pairs: Vec<(i64, &StarredRepo)> = Vec::with_capacity(repos.len());

        {
            let mut upsert_stmt = tx.prepare(
                "INSERT INTO repos
                    (github_id, name, full_name, owner, description, language, url,
                     stars_count, topics, starred_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                 ON CONFLICT(github_id) DO UPDATE SET
                    name=excluded.name, full_name=excluded.full_name,
                    owner=excluded.owner, description=excluded.description,
                    language=excluded.language, url=excluded.url,
                    stars_count=excluded.stars_count, topics=excluded.topics,
                    starred_at=excluded.starred_at, updated_at=excluded.updated_at",
            )?;
            let mut id_stmt = tx.prepare("SELECT id FROM repos WHERE github_id = ?1")?;

            for repo in repos {
                if existing_ids.contains(&repo.github_id) {
                    updated += 1;
                } else {
                    added += 1;
                }
                let topics = serde_json::to_string(&repo.topics)?;
                upsert_stmt.execute(params![
                    repo.github_id,
                    repo.name,
                    repo.full_name,
                    repo.owner,
                    repo.description,
                    repo.language,
                    repo.html_url,
                    repo.stargazers_count,
                    topics,
                    repo.starred_at.to_rfc3339(),
                    repo.updated_at.to_rfc3339(),
                ])?;
                let row_id: i64 = id_stmt.query_row(params![repo.github_id], |r| r.get(0))?;
                row_pairs.push((row_id, repo));
            }
        }

        // Rebuild category links cleanly and prune orphaned categories
        tx.execute("DELETE FROM repo_categories", [])?;
        {
            let mut cat_insert = tx.prepare(
                "INSERT OR IGNORE INTO categories (name, category_type) VALUES (?1, ?2)",
            )?;
            let mut cat_id_stmt = tx.prepare("SELECT id FROM categories WHERE name = ?1")?;
            let mut link_stmt = tx.prepare(
                "INSERT OR IGNORE INTO repo_categories (repo_id, category_id) VALUES (?1, ?2)",
            )?;

            for (row_id, repo) in &row_pairs {
                if let Some(lang) = &repo.language {
                    if !lang.is_empty() {
                        cat_insert.execute(params![lang, "language"])?;
                        let cat_id: i64 = cat_id_stmt.query_row(params![lang], |r| r.get(0))?;
                        link_stmt.execute(params![row_id, cat_id])?;
                    }
                }
                for topic in &repo.topics {
                    if !topic.is_empty() {
                        cat_insert.execute(params![topic, "topic"])?;
                        let cat_id: i64 = cat_id_stmt.query_row(params![topic], |r| r.get(0))?;
                        link_stmt.execute(params![row_id, cat_id])?;
                    }
                }
                if repo.language.as_deref().unwrap_or("").is_empty() && repo.topics.is_empty() {
                    cat_insert.execute(params!["Uncategorized", "other"])?;
                    let cat_id: i64 =
                        cat_id_stmt.query_row(params!["Uncategorized"], |r| r.get(0))?;
                    link_stmt.execute(params![row_id, cat_id])?;
                }
            }
        }

        tx.execute(
            "DELETE FROM categories WHERE id NOT IN (SELECT DISTINCT category_id FROM repo_categories)",
            [],
        )?;

        tx.commit().context("Failed to commit sync transaction")?;

        Ok(SyncSummary {
            total: repos.len(),
            added,
            updated,
            removed,
        })
    }

    pub fn upsert_repo(&self, repo: &StarredRepo) -> Result<i64> {
        let topics = serde_json::to_string(&repo.topics)?;
        self.conn
            .execute(
                "INSERT INTO repos
                    (github_id, name, full_name, owner, description, language, url,
                     stars_count, topics, starred_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                 ON CONFLICT(github_id) DO UPDATE SET
                    name=excluded.name, full_name=excluded.full_name,
                    description=excluded.description, language=excluded.language,
                    stars_count=excluded.stars_count, topics=excluded.topics,
                    updated_at=excluded.updated_at",
                params![
                    repo.github_id,
                    repo.name,
                    repo.full_name,
                    repo.owner,
                    repo.description,
                    repo.language,
                    repo.html_url,
                    repo.stargazers_count,
                    topics,
                    repo.starred_at.to_rfc3339(),
                    repo.updated_at.to_rfc3339(),
                ],
            )
            .context("Failed to upsert repo")?;

        let row_id: i64 = self.conn.query_row(
            "SELECT id FROM repos WHERE github_id = ?1",
            params![repo.github_id],
            |row| row.get(0),
        )?;
        Ok(row_id)
    }

    pub fn upsert_category(&self, name: &str, category_type: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT OR IGNORE INTO categories (name, category_type) VALUES (?1, ?2)",
            params![name, category_type],
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM categories WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    pub fn link_repo_category(&self, repo_id: i64, category_id: i64) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO repo_categories (repo_id, category_id) VALUES (?1, ?2)",
            params![repo_id, category_id],
        )?;
        Ok(())
    }

    pub fn get_categories(&self) -> Result<Vec<CategoryRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.name, c.category_type, COUNT(rc.repo_id) as count
             FROM categories c
             LEFT JOIN repo_categories rc ON rc.category_id = c.id
             GROUP BY c.id
             ORDER BY count DESC, c.name ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(CategoryRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    category_type: row.get(2)?,
                    count: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("Failed to fetch categories")?;
        Ok(rows)
    }

    pub fn get_repos_by_category(&self, category_id: i64) -> Result<Vec<RepoRow>> {
        self.query_repos(
            "SELECT r.id, r.github_id, r.name, r.full_name, r.owner, r.description,
                    r.language, r.url, r.stars_count, r.topics, r.starred_at
             FROM repos r
             JOIN repo_categories rc ON rc.repo_id = r.id
             WHERE rc.category_id = ?1
             ORDER BY r.stars_count DESC",
            params![category_id],
        )
    }

    pub fn get_repos_by_category_name(&self, name: &str, limit: usize) -> Result<Vec<RepoRow>> {
        self.query_repos(
            "SELECT r.id, r.github_id, r.name, r.full_name, r.owner, r.description,
                    r.language, r.url, r.stars_count, r.topics, r.starred_at
             FROM repos r
             JOIN repo_categories rc ON rc.repo_id = r.id
             JOIN categories c ON c.id = rc.category_id
             WHERE LOWER(c.name) = LOWER(?1)
             ORDER BY r.stars_count DESC
             LIMIT ?2",
            params![name, limit as i64],
        )
    }

    pub fn search_repos(&self, query: &str) -> Result<Vec<RepoRow>> {
        self.search_repos_filtered(query, None, 200)
    }

    /// Multi-keyword search combining FTS5 BM25 ranking with multi-term substring matching
    /// (so both English multi-word queries and CJK / partial-word substrings work well).
    pub fn search_repos_filtered(
        &self,
        query: &str,
        language: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RepoRow>> {
        let limit = limit.clamp(1, 500);
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        let lang_filter = language.map(|l| l.trim()).filter(|l| !l.is_empty());

        if terms.is_empty() {
            return match lang_filter {
                Some(lang) => self.query_repos(
                    "SELECT r.id, r.github_id, r.name, r.full_name, r.owner, r.description,
                            r.language, r.url, r.stars_count, r.topics, r.starred_at
                     FROM repos r
                     WHERE LOWER(COALESCE(r.language, '')) = LOWER(?1)
                     ORDER BY r.stars_count DESC
                     LIMIT ?2",
                    params![lang, limit as i64],
                ),
                None => self.get_recent_repos(limit),
            };
        }

        let mut results: Vec<RepoRow> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();

        // Stage 1: FTS5 prefix-AND query ranked by BM25 + stars
        let fts_tokens: Vec<String> = terms
            .iter()
            .filter_map(|t| {
                let cleaned: String = t
                    .chars()
                    .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                    .collect();
                if cleaned.is_empty() {
                    None
                } else {
                    Some(format!("\"{}\"*", cleaned.replace('"', "")))
                }
            })
            .collect();

        if !fts_tokens.is_empty() {
            let fts_query = fts_tokens.join(" AND ");
            let fts_rows = if let Some(lang) = lang_filter {
                self.query_repos(
                    "SELECT r.id, r.github_id, r.name, r.full_name, r.owner, r.description,
                            r.language, r.url, r.stars_count, r.topics, r.starred_at
                     FROM repos_fts f
                     JOIN repos r ON r.id = f.rowid
                     WHERE repos_fts MATCH ?1
                       AND LOWER(COALESCE(r.language, '')) = LOWER(?2)
                     ORDER BY bm25(repos_fts), r.stars_count DESC
                     LIMIT ?3",
                    params![fts_query, lang, limit as i64],
                )
            } else {
                self.query_repos(
                    "SELECT r.id, r.github_id, r.name, r.full_name, r.owner, r.description,
                            r.language, r.url, r.stars_count, r.topics, r.starred_at
                     FROM repos_fts f
                     JOIN repos r ON r.id = f.rowid
                     WHERE repos_fts MATCH ?1
                     ORDER BY bm25(repos_fts), r.stars_count DESC
                     LIMIT ?2",
                    params![fts_query, limit as i64],
                )
            };

            if let Ok(rows) = fts_rows {
                for r in rows {
                    if seen.insert(r.id) {
                        results.push(r);
                    }
                }
            }
        }

        // Stage 2: Multi-term LIKE fallback for substring & CJK matches
        if results.len() < limit {
            let mut clauses: Vec<String> = Vec::with_capacity(terms.len() + 1);
            let mut owned_params: Vec<String> = Vec::with_capacity(terms.len() + 1);

            for (i, term) in terms.iter().enumerate() {
                let idx = i + 1;
                clauses.push(format!(
                    "(LOWER(r.name) LIKE ?{idx} OR LOWER(r.full_name) LIKE ?{idx} \
                     OR LOWER(COALESCE(r.description, '')) LIKE ?{idx} \
                     OR LOWER(COALESCE(r.language, '')) LIKE ?{idx} \
                     OR LOWER(r.topics) LIKE ?{idx})"
                ));
                owned_params.push(format!("%{term}%"));
            }

            if let Some(lang) = lang_filter {
                let idx = owned_params.len() + 1;
                clauses.push(format!("LOWER(COALESCE(r.language, '')) = LOWER(?{idx})"));
                owned_params.push(lang.to_string());
            }

            let limit_idx = owned_params.len() + 1;
            let sql = format!(
                "SELECT r.id, r.github_id, r.name, r.full_name, r.owner, r.description,
                        r.language, r.url, r.stars_count, r.topics, r.starred_at
                 FROM repos r
                 WHERE {}
                 ORDER BY r.stars_count DESC
                 LIMIT ?{limit_idx}",
                clauses.join(" AND ")
            );

            let limit_i64 = limit as i64;
            let mut param_refs: Vec<&dyn rusqlite::ToSql> = owned_params
                .iter()
                .map(|s| s as &dyn rusqlite::ToSql)
                .collect();
            param_refs.push(&limit_i64);

            let mut stmt = self.conn.prepare(&sql)?;
            let like_rows = stmt
                .query_map(param_refs.as_slice(), Self::map_repo_row)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .context("Failed to execute LIKE search")?;

            for r in like_rows {
                if results.len() >= limit {
                    break;
                }
                if seen.insert(r.id) {
                    results.push(r);
                }
            }
        }

        Ok(results)
    }

    pub fn get_recent_repos(&self, limit: usize) -> Result<Vec<RepoRow>> {
        let limit = limit.clamp(1, 500) as i64;
        self.query_repos(
            "SELECT r.id, r.github_id, r.name, r.full_name, r.owner, r.description,
                    r.language, r.url, r.stars_count, r.topics, r.starred_at
             FROM repos r
             ORDER BY r.starred_at DESC
             LIMIT ?1",
            params![limit],
        )
    }

    pub fn get_all_repos(&self) -> Result<Vec<RepoRow>> {
        self.query_repos(
            "SELECT r.id, r.github_id, r.name, r.full_name, r.owner, r.description,
                    r.language, r.url, r.stars_count, r.topics, r.starred_at
             FROM repos r
             ORDER BY r.starred_at DESC",
            [],
        )
    }

    pub fn count_repos(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM repos", [], |r| r.get(0))?)
    }

    pub fn count_categories(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM categories", [], |r| r.get(0))?)
    }

    fn map_repo_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RepoRow> {
        Ok(RepoRow {
            id: row.get(0)?,
            github_id: row.get(1)?,
            name: row.get(2)?,
            full_name: row.get(3)?,
            owner: row.get(4)?,
            description: row.get(5)?,
            language: row.get(6)?,
            url: row.get(7)?,
            stars_count: row.get(8)?,
            topics_json: row.get(9)?,
            starred_at: row.get(10)?,
        })
    }

    fn query_repos(&self, sql: &str, params: impl rusqlite::Params) -> Result<Vec<RepoRow>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt
            .query_map(params, Self::map_repo_row)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("Failed to query repos")?;
        Ok(rows)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CategoryRow {
    pub id: i64,
    pub name: String,
    pub category_type: String,
    pub count: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RepoRow {
    pub id: i64,
    pub github_id: i64,
    pub name: String,
    pub full_name: String,
    pub owner: String,
    pub description: Option<String>,
    pub language: Option<String>,
    pub url: String,
    pub stars_count: i64,
    pub topics_json: String,
    pub starred_at: String,
}

impl RepoRow {
    pub fn topics(&self) -> Vec<String> {
        serde_json::from_str(&self.topics_json).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn sample_repo(id: i64, name: &str, desc: &str, lang: Option<&str>, topics: &[&str]) -> StarredRepo {
        StarredRepo {
            github_id: id,
            name: name.to_string(),
            full_name: format!("owner/{name}"),
            owner: "owner".to_string(),
            description: Some(desc.to_string()),
            language: lang.map(str::to_string),
            html_url: format!("https://github.com/owner/{name}"),
            stargazers_count: id * 100,
            topics: topics.iter().map(|s| s.to_string()).collect(),
            starred_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn sync_prunes_unstarred_repos_and_orphan_categories() {
        let db = Database::open_in_memory().unwrap();
        let r1 = sample_repo(1, "ratatui", "Terminal UI library in Rust", Some("Rust"), &["tui"]);
        let r2 = sample_repo(2, "fastapi", "Modern Python web framework", Some("Python"), &["web"]);

        let s1 = db.sync_repos(&[r1.clone(), r2]).unwrap();
        assert_eq!((s1.total, s1.added, s1.updated, s1.removed), (2, 2, 0, 0));
        assert_eq!(db.count_repos().unwrap(), 2);

        // Unstar fastapi (r2) and re-sync
        let s2 = db.sync_repos(&[r1]).unwrap();
        assert_eq!((s2.total, s2.added, s2.updated, s2.removed), (1, 0, 1, 1));
        assert_eq!(db.count_repos().unwrap(), 1);

        let cats: Vec<String> = db.get_categories().unwrap().into_iter().map(|c| c.name).collect();
        assert!(cats.contains(&"Rust".to_string()));
        assert!(cats.contains(&"tui".to_string()));
        assert!(!cats.contains(&"Python".to_string()));
        assert!(!cats.contains(&"web".to_string()));
    }

    #[test]
    fn search_supports_multi_keyword_fts_and_substring_and_language() {
        let db = Database::open_in_memory().unwrap();
        let r1 = sample_repo(1, "reqwest", "An ergonomic async HTTP client", Some("Rust"), &["http", "async"]);
        let r2 = sample_repo(2, "ratatui", "Terminal user interfaces", Some("Rust"), &["cli"]);
        let r3 = sample_repo(3, "httpx", "Async HTTP client for Python", Some("Python"), &["http"]);
        db.sync_repos(&[r1, r2, r3]).unwrap();

        // Multi-word cross-column (language + description)
        let res = db.search_repos("rust http").unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].name, "reqwest");

        // Substring match via LIKE fallback ("tui" inside "ratatui")
        let res = db.search_repos("tui").unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].name, "ratatui");

        // Language filter
        let res = db.search_repos_filtered("http", Some("Python"), 10).unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].name, "httpx");
    }
}
