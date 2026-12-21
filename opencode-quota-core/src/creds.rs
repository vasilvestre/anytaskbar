//! Finds the OpenCode Go credential and the account it belongs to.
//!
//! OpenCode stores credentials in `opencode.db`, table `credential`, since v2:
//!
//! - `opencode-go` holds a Go API key, used on Windows;
//! - `opencode` holds the console OAuth session, used on Linux.
//!
//! Older versions stored them in `auth.json`. The key may also live in a WSL home seen from
//! Windows, so every data directory is searched, newest file first.
//!
//! The console OAuth token expires after about a month. When it is expired or close to it, the
//! credential lookup refreshes it with the refresh token and writes the new values back to
//! `opencode.db` or `auth.json`, so the OpenCode CLI keeps a valid session.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::USER_AGENT;

const GO_INTEGRATION: &str = "opencode-go";
const ACCOUNT_INTEGRATION: &str = "opencode";
const CONSOLE_URL: &str = "https://opencode.ai/console";
const CLIENT_ID: &str = "opencode-cli";
/// Refresh the OAuth token this long before it expires, like the OpenCode CLI does.
const REFRESH_MARGIN_MS: u64 = 5 * 60 * 1000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Workspace the credential belongs to, when the credential carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Organisation name, or the account email.
    pub name: Option<String>,
    /// Console page that shows the workspace usage.
    pub usage_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundKey {
    pub key: String,
    /// File the credential came from.
    pub source: String,
    /// Account the credential belongs to, when known.
    pub account: Option<Account>,
}

/// Returns the usable OpenCode Go key and, when known, the account it belongs to.
pub fn find_key() -> Option<FoundKey> {
    for dir in ordered_data_dirs() {
        if let Some(db) = &dir.database
            && let Some(found) = key_from_db(db)
        {
            return Some(found);
        }
        if let Some(auth) = &dir.auth_json
            && let Some(found) = key_from_auth_json(auth)
        {
            return Some(found);
        }
    }
    None
}

struct OAuth {
    access: String,
    refresh: Option<String>,
    expires_ms: Option<u64>,
    server: String,
    account: Option<Account>,
}

enum StoredCredential {
    Key(String),
    OAuth(OAuth),
}

enum Store<'a> {
    Database {
        path: &'a Path,
        id: &'a str,
    },
    AuthJson {
        path: &'a Path,
        integration: &'a str,
    },
}

struct DataFiles {
    database: Option<PathBuf>,
    auth_json: Option<PathBuf>,
    modified: Option<SystemTime>,
}

fn existing(path: PathBuf) -> Option<PathBuf> {
    path.is_file().then_some(path)
}

fn ordered_data_dirs() -> Vec<DataFiles> {
    let mut dirs: Vec<DataFiles> = data_dirs()
        .into_iter()
        .map(|dir| {
            let database = existing(dir.join("opencode.db"));
            let auth_json = existing(dir.join("auth.json"));
            let modified = [&database, &auth_json]
                .into_iter()
                .flatten()
                .filter_map(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
                .max();
            DataFiles {
                database,
                auth_json,
                modified,
            }
        })
        .filter(|dir| dir.database.is_some() || dir.auth_json.is_some())
        .collect();
    // Newest file wins, so a recent re-login in either environment is picked up.
    dirs.sort_by_key(|dir| std::cmp::Reverse(dir.modified));
    dirs
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE") {
        dirs.push(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("opencode"),
        );
    }
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("opencode");
        if !dirs.contains(&path) {
            dirs.push(path);
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(xdg).join("opencode");
        if !dirs.contains(&path) {
            dirs.push(path);
        }
    }
    // WSL distributions exposed to Windows as a UNC share.
    if let Ok(entries) = fs::read_dir(r"\\wsl.localhost") {
        for distro in entries.flatten() {
            let root = distro.path();
            if let Ok(homes) = fs::read_dir(root.join("home")) {
                for home in homes.flatten() {
                    dirs.push(home.path().join(".local").join("share").join("opencode"));
                }
            }
            dirs.push(
                root.join("root")
                    .join(".local")
                    .join("share")
                    .join("opencode"),
            );
        }
    }
    dirs
}

fn credential_rows(path: &Path) -> Option<Vec<(String, String)>> {
    // Read-only; SQLite may still need the WAL/SHM files next to the database.
    // The rows are collected and the connection closed before any refresh, because the refresh
    // writes to this same database.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT id, value FROM credential \
             WHERE integration_id IN (?1, ?2) \
             ORDER BY (integration_id = ?1) DESC, active DESC, time_updated DESC",
        )
        .ok()?;
    let rows = stmt
        .query_map([GO_INTEGRATION, ACCOUNT_INTEGRATION], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .ok()?
        .flatten()
        .collect();
    Some(rows)
}

fn key_from_db(path: &Path) -> Option<FoundKey> {
    let rows = credential_rows(path)?;
    let source = path.display().to_string();
    for (id, value) in rows {
        let Ok(json) = serde_json::from_str::<Value>(&value) else {
            continue;
        };
        match parse_credential(&json) {
            Some(StoredCredential::Key(key)) => {
                return Some(FoundKey {
                    key,
                    source,
                    account: account_from_metadata(json.get("metadata")),
                });
            }
            Some(StoredCredential::OAuth(oauth)) => {
                let store = Store::Database { path, id: &id };
                let oauth = ensure_fresh(oauth, &store);
                return Some(FoundKey {
                    key: oauth.access,
                    source,
                    account: oauth.account,
                });
            }
            None => {}
        }
    }
    None
}

fn key_from_auth_json(path: &Path) -> Option<FoundKey> {
    let text = fs::read_to_string(path).ok()?;
    let json: Value = serde_json::from_str(&text).ok()?;
    let source = path.display().to_string();
    for integration in [GO_INTEGRATION, ACCOUNT_INTEGRATION] {
        let Some(entry) = json.get(integration) else {
            continue;
        };
        match parse_credential(entry) {
            Some(StoredCredential::Key(key)) => {
                return Some(FoundKey {
                    key,
                    source,
                    account: None,
                });
            }
            Some(StoredCredential::OAuth(oauth)) => {
                let store = Store::AuthJson { path, integration };
                let oauth = ensure_fresh(oauth, &store);
                return Some(FoundKey {
                    key: oauth.access,
                    source,
                    account: oauth.account,
                });
            }
            None => {}
        }
    }
    None
}

fn parse_credential(json: &Value) -> Option<StoredCredential> {
    let kind = json.get("type").and_then(Value::as_str).unwrap_or("key");
    if kind != "oauth" {
        let key = json.get("key").and_then(Value::as_str)?.to_string();
        return Some(StoredCredential::Key(key));
    }
    let access = json.get("access").and_then(Value::as_str)?.to_string();
    let refresh = json
        .get("refresh")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let expires_ms = json.get("expires").and_then(Value::as_u64);
    let server = json
        .pointer("/metadata/server")
        .and_then(Value::as_str)
        .unwrap_or(CONSOLE_URL)
        .to_string();
    Some(StoredCredential::OAuth(OAuth {
        access,
        refresh,
        expires_ms,
        server,
        account: account_from_metadata(json.get("metadata")),
    }))
}

fn account_from_metadata(metadata: Option<&Value>) -> Option<Account> {
    let metadata = metadata?;
    let server = metadata
        .get("server")
        .and_then(Value::as_str)
        .unwrap_or(CONSOLE_URL)
        .trim_end_matches('/');
    let org_name = metadata
        .get("orgName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let email = metadata
        .get("email")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let org_id = metadata
        .get("orgID")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let usage_url = org_id.map(|id| format!("{server}/{id}/activity/overview"));
    let name = org_name.or(email).map(str::to_owned);
    if name.is_none() && usage_url.is_none() {
        return None;
    }
    Some(Account { name, usage_url })
}

fn ensure_fresh(oauth: OAuth, store: &Store) -> OAuth {
    if !needs_refresh(&oauth) {
        return oauth;
    }
    let Some(refresh_token) = oauth.refresh.clone() else {
        return oauth;
    };
    let Ok(fresh) = request_refresh(&oauth.server, &refresh_token) else {
        return oauth;
    };
    persist_refresh(store, &fresh);
    OAuth {
        server: oauth.server,
        account: oauth.account,
        ..fresh
    }
}

fn needs_refresh(oauth: &OAuth) -> bool {
    oauth
        .expires_ms
        .is_some_and(|expires| expires <= now_ms().saturating_add(REFRESH_MARGIN_MS))
}

fn request_refresh(server: &str, refresh_token: &str) -> Result<OAuth, String> {
    let url = format!("{}/auth/device/token", server.trim_end_matches('/'));
    let body = json!({
        "grant_type": "refresh_token",
        "refresh_token": refresh_token,
        "client_id": CLIENT_ID,
    });
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut response = agent
        .post(&url)
        .header("Content-Type", "application/json")
        .header("User-Agent", USER_AGENT)
        .send(body.to_string())
        .map_err(|err| err.to_string())?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|err| err.to_string())?;
    if status != 200 {
        return Err(format!("refresh refused with HTTP {status}"));
    }
    let parsed: RefreshResponse = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    let expires_in_ms = (parsed.expires_in.max(0.0) * 1000.0) as u64;
    Ok(OAuth {
        access: parsed.access_token,
        refresh: parsed.refresh_token,
        expires_ms: Some(now_ms().saturating_add(expires_in_ms)),
        server: server.to_string(),
        account: None,
    })
}

#[derive(Deserialize)]
struct RefreshResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: f64,
}

fn persist_refresh(store: &Store, fresh: &OAuth) {
    let _ = match store {
        Store::Database { path, id } => persist_database_refresh(path, id, fresh),
        Store::AuthJson { path, integration } => {
            persist_auth_json_refresh(path, integration, fresh)
        }
    };
}

fn persist_database_refresh(path: &Path, id: &str, fresh: &OAuth) -> Result<(), String> {
    let conn = Connection::open(path).map_err(|err| err.to_string())?;
    conn.busy_timeout(Duration::from_secs(2))
        .map_err(|err| err.to_string())?;
    let value: String = conn
        .query_row("SELECT value FROM credential WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .map_err(|err| err.to_string())?;
    let mut json: Value = serde_json::from_str(&value).map_err(|err| err.to_string())?;
    let Some(object) = json.as_object_mut() else {
        return Err("credential value is not an object".to_string());
    };
    object.insert("access".to_string(), Value::String(fresh.access.clone()));
    if let Some(refresh) = &fresh.refresh {
        object.insert("refresh".to_string(), Value::String(refresh.clone()));
    }
    if let Some(expires) = fresh.expires_ms {
        object.insert("expires".to_string(), Value::from(expires));
    }
    let updated_at = i64::try_from(now_ms()).unwrap_or(i64::MAX);
    conn.execute(
        "UPDATE credential SET value = ?1, time_updated = ?2 WHERE id = ?3",
        rusqlite::params![json.to_string(), updated_at, id],
    )
    .map_err(|err| err.to_string())?;
    Ok(())
}

fn persist_auth_json_refresh(path: &Path, integration: &str, fresh: &OAuth) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    let mut json: Value = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    let Some(entry) = json.get_mut(integration).and_then(Value::as_object_mut) else {
        return Err("auth.json entry is not an object".to_string());
    };
    entry.insert("access".to_string(), Value::String(fresh.access.clone()));
    if let Some(refresh) = &fresh.refresh {
        entry.insert("refresh".to_string(), Value::String(refresh.clone()));
    }
    if let Some(expires) = fresh.expires_ms {
        entry.insert("expires".to_string(), Value::from(expires));
    }
    let text = serde_json::to_string_pretty(&json).map_err(|err| err.to_string())?;
    fs::write(path, text).map_err(|err| err.to_string())?;
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("opencode-quota-core-{}-{name}", std::process::id()))
    }

    fn write_db(path: &Path, rows: &[(&str, &str, Value)]) {
        let _ = fs::remove_file(path);
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE credential (
                id TEXT PRIMARY KEY,
                integration_id TEXT,
                value TEXT NOT NULL,
                active INTEGER,
                time_updated INTEGER NOT NULL
            )",
        )
        .unwrap();
        for (id, integration, value) in rows {
            conn.execute(
                "INSERT INTO credential (id, integration_id, value, active, time_updated) \
                 VALUES (?1, ?2, ?3, 1, 0)",
                rusqlite::params![id, integration, value.to_string()],
            )
            .unwrap();
        }
    }

    /// Accepts one POST, returns its body, and answers with a fresh token.
    fn token_server() -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(len) = lower.strip_prefix("content-length:") {
                    content_length = len.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).unwrap();
            let payload = r#"{"access_token":"st_new","refresh_token":"rt_new","expires_in":3600}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
            String::from_utf8_lossy(&body).into_owned()
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn reads_go_key_from_database() {
        let path = temp_path("go-key.db");
        write_db(
            &path,
            &[(
                "c1",
                GO_INTEGRATION,
                json!({"type": "key", "key": "oc_sk_abc"}),
            )],
        );
        let found = key_from_db(&path).expect("key");
        assert_eq!(found.key, "oc_sk_abc");
        assert_eq!(found.source, path.display().to_string());
        assert_eq!(found.account, None);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn prefers_the_go_key_over_the_account_session() {
        let path = temp_path("precedence.db");
        let oauth = json!({
            "type": "oauth", "access": "st_old", "refresh": "rt_old", "expires": 1u64,
            "metadata": {"server": "http://127.0.0.1:1"}
        });
        write_db(
            &path,
            &[
                ("c1", ACCOUNT_INTEGRATION, oauth),
                (
                    "c2",
                    GO_INTEGRATION,
                    json!({"type": "key", "key": "oc_sk_win"}),
                ),
            ],
        );
        assert_eq!(key_from_db(&path).unwrap().key, "oc_sk_win");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn reads_fresh_account_session_and_keeps_its_account() {
        let path = temp_path("fresh.db");
        let value = json!({
            "type": "oauth", "methodID": "device",
            "access": "st_fresh", "refresh": "rt_x",
            "expires": now_ms() + 3_600_000,
            "metadata": {
                "server": "https://opencode.ai/console",
                "orgID": "wrk_01KPR",
                "orgName": "OC",
                "email": "user@example.com"
            }
        });
        write_db(&path, &[("c1", ACCOUNT_INTEGRATION, value)]);
        let found = key_from_db(&path).expect("key");
        assert_eq!(found.key, "st_fresh");
        let account = found.account.expect("account");
        assert_eq!(account.name.as_deref(), Some("OC"));
        assert_eq!(
            account.usage_url.as_deref(),
            Some("https://opencode.ai/console/wrk_01KPR/activity/overview")
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn refreshes_expired_session_and_writes_it_back() {
        let path = temp_path("expired.db");
        let (server, handle) = token_server();
        let value = json!({
            "type": "oauth", "methodID": "device",
            "access": "st_old", "refresh": "rt_old", "expires": 1u64,
            "metadata": {"server": server, "orgID": "wrk_abc", "orgName": "OC"}
        });
        write_db(&path, &[("c1", ACCOUNT_INTEGRATION, value)]);

        let found = key_from_db(&path).expect("key");
        assert_eq!(found.key, "st_new");
        assert_eq!(found.account.unwrap().name.as_deref(), Some("OC"));

        let request = handle.join().unwrap();
        assert!(
            request.contains(r#""grant_type":"refresh_token""#),
            "{request}"
        );
        assert!(request.contains(r#""refresh_token":"rt_old""#), "{request}");
        assert!(
            request.contains(r#""client_id":"opencode-cli""#),
            "{request}"
        );

        let conn = Connection::open(&path).unwrap();
        let stored: String = conn
            .query_row("SELECT value FROM credential WHERE id = 'c1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        let stored: Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(stored["access"], "st_new");
        assert_eq!(stored["refresh"], "rt_new");
        assert!(stored["expires"].as_u64().unwrap() > now_ms());
        assert_eq!(stored["metadata"]["orgName"], "OC");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn keeps_the_old_token_when_refresh_fails() {
        let path = temp_path("refresh-fails.db");
        let value = json!({
            "type": "oauth", "access": "st_old", "refresh": "rt_old", "expires": 1u64,
            "metadata": {"server": "http://127.0.0.1:1"}
        });
        write_db(&path, &[("c1", ACCOUNT_INTEGRATION, value)]);
        let found = key_from_db(&path).expect("key");
        assert_eq!(found.key, "st_old");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn reads_legacy_auth_json_key_and_account_session() {
        let path = temp_path("auth.json");
        fs::write(
            &path,
            r#"{"opencode-go":{"type":"api","key":"oc_sk_legacy"},"other":{"type":"api","key":"x"}}"#,
        )
        .unwrap();
        let found = key_from_auth_json(&path).expect("key");
        assert_eq!(found.key, "oc_sk_legacy");
        assert_eq!(found.source, path.display().to_string());

        fs::write(
            &path,
            json!({"opencode": {
                "type": "oauth", "access": "st_legacy", "refresh": "rt_legacy",
                "expires": now_ms() + 3_600_000
            }})
            .to_string(),
        )
        .unwrap();
        let found = key_from_auth_json(&path).expect("key");
        assert_eq!(found.key, "st_legacy");
        assert_eq!(found.account, None);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn parses_key_and_oauth_values() {
        let key = parse_credential(&json!({"type": "key", "key": "oc_sk_abc"}));
        assert!(matches!(key, Some(StoredCredential::Key(ref k)) if k == "oc_sk_abc"));
        let oauth = parse_credential(&json!({
            "type": "oauth", "access": "tok", "refresh": "rt", "expires": 42u64,
            "metadata": {"server": "https://example.test/console", "orgID": "wrk_1", "email": "a@b.c"}
        }));
        let Some(StoredCredential::OAuth(oauth)) = oauth else {
            panic!("expected oauth")
        };
        assert_eq!(oauth.access, "tok");
        assert_eq!(oauth.refresh.as_deref(), Some("rt"));
        assert_eq!(oauth.expires_ms, Some(42));
        assert_eq!(oauth.server, "https://example.test/console");
        let account = oauth.account.expect("account");
        assert_eq!(account.name.as_deref(), Some("a@b.c"));
        assert_eq!(
            account.usage_url.as_deref(),
            Some("https://example.test/console/wrk_1/activity/overview")
        );
        assert!(parse_credential(&json!("not an object")).is_none());
    }
}
