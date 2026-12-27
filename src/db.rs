//! Panel state in SQLite. This is the source of truth: `runlocal sync` rebuilds the system from here.
use rusqlite::{types::ValueRef, Connection, Params};
use serde_json::{Map, Value};
use std::fmt::Display;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

/// Errors are text shown as is to whoever manages the panel.
pub type Res<T> = Result<T, String>;

pub fn e(error: impl Display) -> String {
    error.to_string()
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL COLLATE NOCASE, role TEXT NOT NULL, hash TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS user_apps (
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  app_id INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE, PRIMARY KEY (user_id, app_id));
CREATE TABLE IF NOT EXISTS sessions (hash TEXT PRIMARY KEY, expires INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS apps (
  id INTEGER PRIMARY KEY,
  name TEXT UNIQUE NOT NULL,
  uid INTEGER NOT NULL,
  type TEXT NOT NULL,                       -- php | static | proxy
  domains TEXT NOT NULL,                    -- space-separated
  public_path TEXT NOT NULL DEFAULT '',
  php TEXT NOT NULL DEFAULT '',
  port INTEGER NOT NULL DEFAULT 0,
  memory_mb INTEGER NOT NULL DEFAULT 256,
  upload_mb INTEGER NOT NULL DEFAULT 64,
  max_seconds INTEGER NOT NULL DEFAULT 60,
  max_children INTEGER NOT NULL DEFAULT 10,
  php_pm TEXT NOT NULL DEFAULT 'ondemand',  -- ondemand | dynamic | static
  max_requests INTEGER NOT NULL DEFAULT 500,
  php_ini TEXT NOT NULL DEFAULT '',         -- lines of name = value
  nginx_extra TEXT NOT NULL DEFAULT '',     -- no longer used: see nginx_configs
  ssl TEXT NOT NULL DEFAULT 'none',         -- none | selfsigned | letsencrypt
  force_https INTEGER NOT NULL DEFAULT 0,
  repo TEXT NOT NULL DEFAULT '',
  branch TEXT NOT NULL DEFAULT 'main',
  deploy_script TEXT NOT NULL DEFAULT '',
  hook_token TEXT NOT NULL,
  db_name TEXT NOT NULL DEFAULT '',
  backup_daily INTEGER NOT NULL DEFAULT 0,
  backup_keep INTEGER NOT NULL DEFAULT 7,
  atomic INTEGER NOT NULL DEFAULT 0,
  shared TEXT NOT NULL DEFAULT '',          -- paths that survive each atomic deployment
  cache_minutes INTEGER NOT NULL DEFAULT 0,
  waf TEXT NOT NULL DEFAULT 'off',          -- off | detect | block
  auth_user TEXT NOT NULL DEFAULT '',
  auth_hash TEXT NOT NULL DEFAULT '',
  harden_php INTEGER NOT NULL DEFAULT 1,    -- replaced by disable_functions
  created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE IF NOT EXISTS system_users (name TEXT PRIMARY KEY, uid INTEGER UNIQUE NOT NULL);
CREATE TABLE IF NOT EXISTS crons (
  id INTEGER PRIMARY KEY,
  app_id INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  schedule TEXT NOT NULL, command TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workers (
  id INTEGER PRIMARY KEY,
  app_id INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  command TEXT NOT NULL, procs INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS tokens (id INTEGER PRIMARY KEY, name TEXT NOT NULL, hash TEXT UNIQUE NOT NULL,
  created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, user_id INTEGER REFERENCES users(id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS keys (id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, key TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS servers (id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, url TEXT NOT NULL,
  token TEXT NOT NULL, pin TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS nginx_templates (id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, text TEXT NOT NULL,
  type TEXT NOT NULL DEFAULT 'location.main-before');
CREATE TABLE IF NOT EXISTS nginx_configs (
  id INTEGER PRIMARY KEY,
  app_id INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
  name TEXT NOT NULL, type TEXT NOT NULL, text TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
  updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, UNIQUE (app_id, type, name)
);
CREATE TABLE IF NOT EXISTS metrics (at INTEGER PRIMARY KEY, cpu REAL NOT NULL, mem REAL NOT NULL, disk REAL NOT NULL, load REAL NOT NULL);
CREATE TABLE IF NOT EXISTS app_metrics (app_id INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE, at INTEGER NOT NULL,
  cpu REAL NOT NULL, memory INTEGER NOT NULL, requests INTEGER NOT NULL, errors INTEGER NOT NULL, bytes INTEGER NOT NULL, PRIMARY KEY (app_id, at)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS app_disk (app_id INTEGER PRIMARY KEY REFERENCES apps(id) ON DELETE CASCADE, at INTEGER NOT NULL,
  files INTEGER NOT NULL, logs INTEGER NOT NULL, database INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS app_uptime (app_id INTEGER PRIMARY KEY REFERENCES apps(id) ON DELETE CASCADE, at INTEGER NOT NULL,
  problem TEXT NOT NULL, ms INTEGER NOT NULL, fails INTEGER NOT NULL, since INTEGER NOT NULL, seen INTEGER NOT NULL, told INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS jobs (
  id INTEGER PRIMARY KEY, app TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'queued',    -- queued | running | ok | error
  created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, finished TEXT
);
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY, at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, ip TEXT NOT NULL, action TEXT NOT NULL,
  user TEXT NOT NULL DEFAULT ''
);
";

/// Columns added after the first version: this is what brings an existing server up to date.
const NEW_COLUMNS: [&str; 25] = [
    "staging_of INTEGER NOT NULL DEFAULT 0",       // id of the app this one was cloned from
    "redis INTEGER NOT NULL DEFAULT 0",
    "www TEXT NOT NULL DEFAULT ''",                // '' | add | remove
    "hsts INTEGER NOT NULL DEFAULT 0",
    "headers TEXT NOT NULL DEFAULT ''",            // lines of Name: value
    "maintenance INTEGER NOT NULL DEFAULT 0",
    "block_bots INTEGER NOT NULL DEFAULT 0",
    "default_app INTEGER NOT NULL DEFAULT 0",
    "backup_every INTEGER NOT NULL DEFAULT 24",    // hours
    "backup_exclude TEXT NOT NULL DEFAULT ''",     // space-separated paths
    "backup_skip_tables TEXT NOT NULL DEFAULT ''", // space-separated tables
    "waf_level INTEGER NOT NULL DEFAULT 1",        // paranoia level of the OWASP rules, 1 to 4
    "waf_app TEXT NOT NULL DEFAULT ''",            // '' | wordpress | drupal | ...
    "waf_exclude TEXT NOT NULL DEFAULT ''",        // space-separated rules
    "repo_link TEXT NOT NULL DEFAULT ''",          // provider:owner/repository, if the panel connected it
    "program TEXT NOT NULL DEFAULT ''",            // '' | phpmyadmin: what the panel installed and looks after
    "disable_functions TEXT NOT NULL DEFAULT ''",  // separated by commas
    "post_mb INTEGER NOT NULL DEFAULT 0",          // 0: the same as upload_mb
    "pm_start INTEGER NOT NULL DEFAULT 0",         // these three only in dynamic; 0: from max_children
    "pm_min_spare INTEGER NOT NULL DEFAULT 0",
    "pm_max_spare INTEGER NOT NULL DEFAULT 0",
    "owner TEXT NOT NULL DEFAULT ''",              // system user that runs it
    "path TEXT NOT NULL DEFAULT ''",               // absolute folder of its content
    "uptime INTEGER NOT NULL DEFAULT 1",           // check that the site answers
    "slow_seconds INTEGER NOT NULL DEFAULT 5",     // PHP requests that take longer go to a log; 0: none
];

static CON: OnceLock<Mutex<Connection>> = OnceLock::new();

pub fn data(sub: &str) -> PathBuf {
    PathBuf::from("/var/lib/runlocal").join(sub)
}

pub fn init() -> Res<()> {
    for sub in ["", "jobs", "backups", "ssl"] {
        let dir = data(sub);
        std::fs::create_dir_all(&dir).map_err(|x| format!("Cannot create {}: {x} (are you root?)", dir.display()))?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(e)?;
    }
    let con = Connection::open(data("runlocal.db")).map_err(e)?;
    con.busy_timeout(std::time::Duration::from_secs(15)).map_err(e)?;
    con.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;").map_err(e)?;
    con.execute_batch(SCHEMA).map_err(e)?;
    for column in NEW_COLUMNS {
        let name = column.split(' ').next().unwrap_or("");
        let exists: i64 = con.query_row("SELECT count(*) FROM pragma_table_info('apps') WHERE name=?", [name], |r| r.get(0)).map_err(e)?;
        if exists == 0 {
            // Apps with the old "block dangerous functions" on get the list in its place. In one step: halfway they would have neither.
            let fill = if name == "disable_functions" { format!("UPDATE apps SET disable_functions='{}' WHERE harden_php=1;", crate::host::php::DISABLED) } else { String::new() };
            con.execute_batch(&format!("BEGIN; ALTER TABLE apps ADD COLUMN {column}; {fill} COMMIT;")).map_err(e)?;
        }
    }
    if con.prepare("SELECT type FROM nginx_templates").is_err() {
        con.execute_batch("ALTER TABLE nginx_templates ADD COLUMN type TEXT NOT NULL DEFAULT 'location.main-before'").map_err(e)?;
    }
    if con.prepare("SELECT stop_signal FROM workers").is_err() {
        con.execute_batch("BEGIN;
            ALTER TABLE workers ADD COLUMN auto_start INTEGER NOT NULL DEFAULT 1;
            ALTER TABLE workers ADD COLUMN auto_restart INTEGER NOT NULL DEFAULT 1;
            ALTER TABLE workers ADD COLUMN directory TEXT NOT NULL DEFAULT '';     -- inside the app's folder
            ALTER TABLE workers ADD COLUMN stop_seconds INTEGER NOT NULL DEFAULT 90;
            ALTER TABLE workers ADD COLUMN stop_signal TEXT NOT NULL DEFAULT 'TERM';
            COMMIT;").map_err(e)?;
    }
    // Until this version each app had a single text, before the location blocks.
    con.execute_batch("BEGIN IMMEDIATE;
        INSERT INTO nginx_configs (app_id,name,type,text) SELECT id,'custom','location.main-before',nginx_extra FROM apps WHERE trim(nginx_extra,' '||char(9,10,13))<>'';
        UPDATE apps SET nginx_extra='' WHERE nginx_extra<>'';
        COMMIT;").map_err(e)?;
    // Apps of older versions: each one has a user of its own.
    con.execute_batch("UPDATE apps SET owner=name, path='/home/'||name||'/app' WHERE owner=''").map_err(e)?;
    CON.set(Mutex::new(con)).map_err(|_| "The database is already open".to_string())
}

fn con() -> MutexGuard<'static, Connection> {
    CON.get().expect("db::init").lock().unwrap_or_else(|p| p.into_inner())
}

pub fn q(sql: &str, params: impl Params) -> Res<Vec<Value>> {
    let con = con();
    let mut stmt = con.prepare(sql).map_err(e)?;
    let cols: Vec<String> = stmt.column_names().map(|c| c.to_string()).collect();
    let rows = stmt.query_map(params, |row| {
        let mut m = Map::new();
        for (i, col) in cols.iter().enumerate() {
            m.insert(col.clone(), match row.get_ref(i)? {
                ValueRef::Integer(n) => n.into(),
                ValueRef::Real(n) => n.into(),
                ValueRef::Text(t) => String::from_utf8_lossy(t).into(),
                _ => Value::Null,
            });
        }
        Ok(Value::Object(m))
    }).map_err(e)?;
    rows.collect::<Result<_, _>>().map_err(e)
}

pub fn one(sql: &str, params: impl Params) -> Res<Option<Value>> {
    Ok(q(sql, params)?.into_iter().next())
}

/// For INSERT, UPDATE and DELETE. Returns the last inserted id.
pub fn exec(sql: &str, params: impl Params) -> Res<i64> {
    let con = con();
    con.execute(sql, params).map_err(e)?;
    Ok(con.last_insert_rowid())
}

pub fn transaction(work: impl FnOnce(&rusqlite::Transaction) -> rusqlite::Result<()>) -> Res<()> {
    let mut con = con();
    let t = con.transaction().map_err(e)?;
    work(&t).map_err(e)?;
    t.commit().map_err(e)
}

pub fn setting(key: &str) -> Res<String> {
    Ok(one("SELECT value FROM settings WHERE key=?", [key])?.map_or(String::new(), |r| text(&r, "value")))
}

pub fn set_setting(key: &str, value: &str) -> Res<()> {
    exec("INSERT INTO settings VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key, value]).map(|_| ())
}

pub fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}
