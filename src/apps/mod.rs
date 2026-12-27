//! Web apps: folder, PHP-FPM, nginx, SSL, deployments, cron jobs, workers and backups.
pub mod check;
pub mod files;
pub mod git;
pub mod laravel;
pub mod logs;
pub mod moving;
pub mod nginx;
pub mod phpmyadmin;
pub mod programs;
pub mod staging;
pub mod storage;
pub mod tasks;
pub mod waf;
pub mod wordpress;
mod backups;
mod config;
mod deploy;
mod lifecycle;
mod ssl;
mod validate;

pub use backups::*;
pub use config::*;
pub use deploy::*;
pub use lifecycle::*;
pub use ssl::*;
pub use validate::*;
use crate::host::addons;
use tasks::{add_cron, add_worker, apply_crons, remove_worker, worker};
use crate::host::{php, users};
use crate::db::{self, data, e, text, Res};
use crate::host::database::{create_database, create_db_user, create_like, db_exists, db_user_exists, drop_database, drop_db_user, engine, Engine};
use crate::system::*;
use rusqlite::{params, types::Value as Sql};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::os::unix::fs::{chown, PermissionsExt};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct App {
    pub id: i64,
    pub name: String,
    pub uid: u32,
    #[serde(rename = "type")]
    pub kind: String,
    pub domains: String,
    pub public_path: String,
    pub php: String,
    pub port: u16,
    pub memory_mb: u32,
    pub upload_mb: u32,
    pub max_seconds: u32,
    pub max_children: u32,
    pub php_pm: String,
    pub max_requests: u32,
    pub php_ini: String,
    pub ssl: String,
    pub force_https: u8,
    pub repo: String,
    pub branch: String,
    pub deploy_script: String,
    pub hook_token: String,
    pub db_name: String,
    pub backup_daily: u8,
    pub backup_keep: u32,
    pub atomic: u8,
    pub shared: String,
    pub cache_minutes: u32,
    pub waf: String,
    pub auth_user: String,
    pub auth_hash: String,
    pub staging_of: i64,
    pub redis: u8,
    pub www: String,
    pub hsts: u8,
    pub headers: String,
    pub maintenance: u8,
    pub block_bots: u8,
    pub default_app: u8,
    pub backup_every: u32,
    pub backup_exclude: String,
    pub backup_skip_tables: String,
    pub waf_level: u8,
    pub waf_app: String,
    pub waf_exclude: String,
    pub repo_link: String,
    pub program: String,
    pub disable_functions: String,
    pub post_mb: u32,
    pub pm_start: u32,
    pub pm_min_spare: u32,
    pub pm_max_spare: u32,
    /// System user that runs it, and the absolute folder of its content.
    pub owner: String,
    pub path: String,
    pub uptime: u8,
    pub slow_seconds: u32,
    pub created: String,
}

/// Fields the panel can change with a PATCH.
const EDITABLE: [&str; 42] = [
    "redis", "www", "hsts", "headers", "maintenance", "block_bots", "default_app", "backup_every", "backup_exclude", "backup_skip_tables", "php_pm",
    "max_requests", "php_ini", "domains", "public_path", "php", "port", "memory_mb", "upload_mb", "max_seconds", "max_children", "force_https", "repo",
    "branch", "deploy_script", "db_name", "backup_daily", "backup_keep", "atomic", "shared", "cache_minutes", "waf", "waf_level", "waf_app",
    "waf_exclude", "disable_functions", "post_mb", "pm_start", "pm_min_spare", "pm_max_spare", "uptime", "slow_seconds"];

/// PHP options an app can change. Those missing would break the isolation between apps or affect all of them.
const PHP_INI: [&str; 28] = ["allow_url_fopen", "assert.exception", "date.timezone", "default_charset", "default_socket_timeout", "display_errors",
    "display_startup_errors", "error_reporting", "html_errors", "ignore_repeated_errors", "log_errors_max_len", "max_file_uploads", "max_input_nesting_level",
    "max_input_time", "max_input_vars", "output_buffering", "pcre.backtrack_limit", "pcre.recursion_limit", "precision",
    "serialize_precision", "session.cookie_httponly", "session.cookie_lifetime", "session.cookie_samesite", "session.cookie_secure",
    "session.gc_maxlifetime", "session.name", "short_open_tag", "zlib.output_compression"];

const LARAVEL_DEPLOY: &str = "composer install --no-dev --no-interaction --prefer-dist --optimize-autoloader
if [ -f package.json ] && command -v npm > /dev/null; then npm install --no-audit --no-fund; npm run build --if-present; fi
php artisan migrate --force
php artisan optimize
";

const PLACEHOLDER: &str = "<!doctype html><meta charset=\"utf-8\"><meta name=\"generator\" content=\"runlocal-placeholder\">\
<title>App ready</title><h1>This app is up and running</h1><p>Upload your files or deploy from Git.</p>\n";

const MAINTENANCE: &str = "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><title>Back soon</title><body style=\"font:18px/1.5 system-ui;text-align:center;padding:20vh 1rem\"><h1>Back soon</h1><p>This site is under maintenance. Please try again in a few minutes.</p>";

impl App {
    pub fn get(name: &str) -> Res<App> {
        let row = db::one("SELECT * FROM apps WHERE name=?", [name])?.ok_or("That app does not exist.")?;
        serde_json::from_value(row).map_err(e)
    }
    pub fn all() -> Res<Vec<App>> {
        db::q("SELECT * FROM apps ORDER BY name", [])?.into_iter().map(|r| serde_json::from_value(r).map_err(e)).collect()
    }
    /// Where a new app goes.
    pub fn place(name: &str, owner: &str) -> String {
        format!("/home/{owner}/webapps/{name}")
    }
    /// Apps of older versions: the whole user is theirs, and is deleted with them.
    pub fn has_own_user(&self) -> bool {
        self.owner == self.name && self.path == format!("/home/{}/app", self.name)
    }
    pub fn home(&self) -> String {
        users::home(&self.owner)
    }
    /// What the app needs besides its content: temporary files, sessions, releases, shared paths, Redis and its deploy key.
    pub fn private(&self) -> String {
        if self.has_own_user() { self.home() } else { format!("{}/.runlocal/{}", self.home(), self.name) }
    }
    pub fn logs(&self) -> String {
        format!("/var/log/runlocal/{}", self.name)
    }
    pub fn save(&self) -> Res<()> {
        let Value::Object(map) = serde_json::to_value(self).map_err(e)? else { unreachable!() };
        let cols: Vec<_> = map.into_iter().filter(|(k, _)| k != "created" && k != "id").collect();
        let sets = cols.iter().map(|(k, _)| format!("{k}=?")).collect::<Vec<_>>().join(",");
        let mut values: Vec<Sql> = cols.iter().map(|(_, v)| match v {
            Value::Number(n) => Sql::Integer(n.as_i64().unwrap_or(0)),
            v => Sql::Text(v.as_str().unwrap_or("").into()),
        }).collect();
        values.push(Sql::Integer(self.id));
        db::exec(&format!("UPDATE apps SET {sets} WHERE id=?"), rusqlite::params_from_iter(values)).map(|_| ())
    }

    /// Command with the permissions of the app's user, in its private folder and with a clean environment.
    pub fn command(&self, seconds: u32, argv: &[&str]) -> Res<Command> {
        let mut c = users::command(&self.owner, self.uid, seconds, argv);
        c.current_dir(self.private()).envs([
            ("RUNLOCAL_APP", self.name.clone()), ("RUNLOCAL_PATH", self.path.clone()), ("RUNLOCAL_PRIVATE", self.private()),
            ("PATH", format!("{}/usr/local/bin:/usr/bin:/bin", php_path(&self.php)?)),
            ("GIT_TERMINAL_PROMPT", "0".into()), ("GIT_SSH_COMMAND", self.git_ssh()),
        ]);
        Ok(c)
    }
    /// Each app has its own deploy key: GitHub only takes a key in one repository.
    fn git_ssh(&self) -> String {
        let key = if self.has_own_user() { String::new() } else { format!("-i {}/.ssh/id_ed25519 ", self.private()) };
        format!("ssh {key}-o BatchMode=yes -o StrictHostKeyChecking=accept-new")
    }
    pub fn bash(&self, script: &str, args: &[&str]) -> Res<Command> {
        let name = format!("runlocal-{}", self.name); // how `processes` knows whose it is
        let mut argv = vec!["bash", "-c", script, &name];
        argv.extend(args);
        self.command(900, &argv)
    }
    /// For small steps that run while a request or CONFIG waits: the app could make them block on purpose.
    pub fn quick(&self, script: &str, args: &[&str], input: Option<&str>) -> Res<String> {
        let name = format!("runlocal-{}", self.name); // how `processes` knows whose it is
        let mut argv = vec!["bash", "-c", script, &name];
        argv.extend(args);
        output(self.command(20, &argv)?, input.map(str::as_bytes))
    }
}

pub fn timestamp() -> Res<String> {
    Ok(text(&db::one("SELECT strftime('%Y%m%d-%H%M%S','now') AS t", [])?.unwrap_or_default(), "t"))
}

pub fn detail(name: &str) -> Res<Value> {
    let a = App::get(name)?;
    let key = a.quick("head -c 2000 .ssh/id_ed25519.pub", &[], None).unwrap_or_default();
    let expires = cert_paths(&a).and_then(|(crt, _)| run(&["openssl", "x509", "-enddate", "-noout", "-in", &crt]).ok())
        .map(|s| s.trim().replace("notAfter=", ""));
    let mut v = serde_json::to_value(&a).map_err(e)?;
    v["auth_hash"] = Value::Null;
    v["disable_functions_default"] = php::DISABLED.into();
    v["wordpress"] = wordpress::is_wordpress(&a).into();
    v["laravel"] = laravel::is_laravel(&a).into();
    let index = if a.kind == "php" { "index.php" } else { "index.html" };
    v["has_code"] = (a.kind == "proxy" || a.quick("grep -sqm1 runlocal-placeholder \"$RUNLOCAL_PATH/$1/$2\"", &[&a.public_path, index], None).is_err()).into();
    v["crons"] = tasks::crons(Some(a.id))?;
    v["workers"] = tasks::workers(Some(a.id))?;
    v["deploy_key"] = key.trim().into();
    v["ssl_expires"] = expires.into();
    v["checked"] = db::one("SELECT at, problem, ms, since FROM app_uptime WHERE app_id=?", [a.id])?.filter(|_| a.uptime == 1 && a.maintenance == 0).into();
    v["ssh_keys"] = users::ssh_keys(&a.owner)?.into();
    v["own_user"] = a.has_own_user().into();
    v["same_user"] = db::q("SELECT name FROM apps WHERE owner=? AND id<>? ORDER BY name", params![a.owner, a.id])?.iter().map(|r| text(r, "name")).collect::<Vec<_>>().into();
    Ok(v)
}

pub fn log(name: &str, which: &str, filter: &logs::Filter) -> Res<Value> {
    let a = App::get(name)?;
    if let Some(id) = which.strip_prefix("worker-").and_then(|x| x.parse::<i64>().ok()) {
        worker(&a, id)?;
        return Ok(run(&["journalctl", "--no-pager", "-n", "300", "-o", "short-iso", "-u", &format!("runlocal-w{id}@*")])?.into());
    }
    if !["access", "error", "php", "cron"].contains(&which) {
        return Err("Unknown log.".into());
    }
    logs::search(&a, which, filter)
}

/// The keys are of the system user, and so of all its apps.
pub fn set_ssh_key(name: &str, body: &Value, add: bool) -> Res<Value> {
    users::set_ssh_key(&App::get(name)?.owner, &text(body, "key"), &text(body, "name"), add, body["temporary"] == true)
}
