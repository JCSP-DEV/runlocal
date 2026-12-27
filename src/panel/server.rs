//! HTTPS server: interface, JSON API and file transfers.
use crate::db::{self, e, text, Res};
use crate::panel::access::{self, Who};
use crate::{apps, monitor, system};
use crate::apps::{check, files, git, laravel, logs, moving, nginx, phpmyadmin, staging, storage, tasks, waf, wordpress};
use crate::host::{addons, database, keys, php, security, users};
use crate::monitor::{processes, usage};
use crate::panel::{backup, console, enroll, mcp, overview, remote, web};
use axum::body::{to_bytes, Body, Bytes};
use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::IpAddr;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::spawn_blocking;
use tokio_util::io::ReaderStream;

/// The interface is one script, in this order: each file uses what the ones before it define.
/// The translations of the panel (see ui/lang.js). English is the code itself.
const LANGUAGES: [(&str, &str); 5] = [
    ("es", include_str!("../../ui/lang/es.json")),
    ("fr", include_str!("../../ui/lang/fr.json")),
    ("de", include_str!("../../ui/lang/de.json")),
    ("it", include_str!("../../ui/lang/it.json")),
    ("pt", include_str!("../../ui/lang/pt.json")),
];

const APP_JS: &str = concat!(
    include_str!("../../ui/core.js"),
    include_str!("../../ui/pages/overview.js"),
    include_str!("../../ui/pages/new-app.js"),
    include_str!("../../ui/pages/app.js"),
    include_str!("../../ui/pages/tasks.js"),
    include_str!("../../ui/pages/files.js"),
    include_str!("../../ui/pages/databases.js"),
    include_str!("../../ui/pages/server.js"),
    include_str!("../../ui/pages/servers.js"),
    include_str!("../../ui/pages/settings.js"),
    include_str!("../../ui/pages/keys.js"),
    include_str!("../../ui/pages/users.js"),
    include_str!("../../ui/pages/console.js"),
    include_str!("../../ui/app.js"),
);

const SESSION_SECONDS: i64 = 7 * 86400;
const MAX_JSON: usize = 4_000_000;

static FAILURES: Mutex<Option<HashMap<IpAddr, (u32, Instant)>>> = Mutex::new(None);
static TICKETS: Mutex<Option<HashMap<String, (Value, Instant)>>> = Mutex::new(None);

/// Requests arrive only through this socket, from the unprivileged process that faces the network.
pub async fn serve() -> Res<()> {
    let socket = std::path::Path::new(web::SOCKET);
    let _ = std::fs::remove_file(socket);
    std::fs::create_dir_all(socket.parent().expect("has a folder")).map_err(e)?;
    let _ = system::run(&["systemctl", "stop", "runlocal-console-*"]); // nobody can close those of an agent that crashed or restarted
    // The folder, closed to everyone else, exists before the socket does.
    let gid = system::group_id(users::WEB)?;
    std::os::unix::fs::chown(socket.parent().expect("has a folder"), Some(0), Some(gid)).map_err(e)?;
    std::fs::set_permissions(socket.parent().expect("has a folder"), std::fs::Permissions::from_mode(0o750)).map_err(e)?;
    let listener = tokio::net::UnixListener::bind(socket).map_err(e)?;
    std::os::unix::fs::chown(socket, Some(0), Some(gid)).map_err(e)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o660)).map_err(e)?;
    axum::serve(listener, axum::Router::new().fallback(handle)).await.map_err(e)
}

fn respond(status: StatusCode, kind: &str, body: impl Into<Body>) -> Response {
    Response::builder().status(status).header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'")
        .body(body.into()).expect("fixed headers")
}

fn json_response(result: Res<Value>, bad: StatusCode) -> Response {
    match result {
        Ok(v) => respond(StatusCode::OK, "application/json", json!({ "ok": v }).to_string()),
        Err(error) => respond(bad, "application/json", json!({ "error": error }).to_string()),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    spawn_blocking(f).await.unwrap_or_else(|_| Err("Internal panel error. Check `journalctl -u runlocal`.".into()))
}

async fn handle(request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let Some(ip) = parts.headers.get(web::CLIENT_HEADER).and_then(|v| v.to_str().ok()?.parse::<IpAddr>().ok()) else {
        return respond(StatusCode::BAD_REQUEST, "text/plain; charset=utf-8", "Bad request");
    };
    let path = parts.uri.path().to_string();
    let query: HashMap<String, String> = parts.uri.query().unwrap_or("").split('&').filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_string(), percent_decode(v))).collect();
    let get = parts.method == Method::GET;
    match path.as_str() {
        "/" if get => return respond(StatusCode::OK, "text/html; charset=utf-8", include_str!("../../ui/index.html")),
        "/app.js" if get => return respond(StatusCode::OK, "text/javascript; charset=utf-8", APP_JS),
        "/lang.js" if get => return respond(StatusCode::OK, "text/javascript; charset=utf-8", include_str!("../../ui/lang.js")),
        "/editor.js" if get => return respond(StatusCode::OK, "text/javascript; charset=utf-8", include_str!("../../ui/editor.js")),
        "/nginx.js" if get => return respond(StatusCode::OK, "text/javascript; charset=utf-8", include_str!("../../ui/pages/nginx.js")),
        "/api.md" if get => return respond(StatusCode::OK, "text/plain; charset=utf-8", include_str!("../../docs/API.md")),
        "/xterm.js" if get => return respond(StatusCode::OK, "text/javascript; charset=utf-8", include_str!("../../ui/vendor/xterm.js")),
        "/xterm.css" if get => return respond(StatusCode::OK, "text/css; charset=utf-8", include_str!("../../ui/vendor/xterm.css")),
        "/style.css" if get => return respond(StatusCode::OK, "text/css; charset=utf-8", include_str!("../../ui/style.css")),
        "/api/download" if get => return download(query.get("ticket").cloned().unwrap_or_default()).await,
        _ => {}
    }
    if let Some((_, texts)) = LANGUAGES.iter().find(|(name, _)| get && path == format!("/lang/{name}.json")) {
        return respond(StatusCode::OK, "application/json", *texts);
    }
    if let (Some(token), Method::POST) = (path.strip_prefix("/hook/"), parts.method.clone()) {
        let token = token.to_string();
        // Whoever calls the webhook has no need to know which job was created.
        // Only to know the branch: if it is too long to read, it deploys anyway.
        let body = to_bytes(body, 5_000_000).await.unwrap_or_default();
        return json_response(blocking(move || apps::hook(&token, &body)).await.map(|_| Value::Null), StatusCode::NOT_FOUND);
    }
    if let Some(rest) = path.strip_prefix("/install/") {
        return install(rest.to_string(), body).await;
    }
    let is_mcp = path == "/mcp";
    let Some(route) = path.strip_prefix("/api/").or(is_mcp.then_some("mcp")).map(String::from) else {
        return respond(StatusCode::NOT_FOUND, "text/plain; charset=utf-8", "Not found");
    };
    match blocking(move || ip_allowed(ip)).await {
        Ok(true) => {}
        _ => return json_response(Err("This address is not allowed to use the panel.".into()), StatusCode::FORBIDDEN),
    }
    let public = route == "login" && parts.method == Method::POST;
    let mut who = None;
    if !public {
        let token = bearer(&parts.headers);
        who = match blocking(move || access::authenticate(&token)).await {
            Ok(Some(who)) => Some(who),
            Ok(None) => return json_response(Err("Log in to continue.".into()), StatusCode::UNAUTHORIZED),
            Err(error) => return json_response(Err(error), StatusCode::INTERNAL_SERVER_ERROR),
        };
    }
    if is_mcp {
        return answer_mcp(&parts, body).await;
    }
    let forbidden = || json_response(Err("Your role does not allow this.".into()), StatusCode::FORBIDDEN);
    // /api/@3/apps → the same route, on linked server number 3
    let (server, route) = match route.strip_prefix('@').and_then(|r| r.split_once('/')) {
        Some((id, rest)) => match id.parse::<i64>() {
            Ok(id) => (Some(id), rest.to_string()),
            Err(_) => return json_response(Err("Invalid server.".into()), StatusCode::BAD_REQUEST),
        },
        None => (None, route),
    };
    // The link to another server acts as an admin there, so only admins use it.
    if server.is_some() && !who.as_ref().is_some_and(Who::is_admin) {
        return forbidden();
    }
    if parts.method == Method::PUT && route == "upload" {
        if !who.as_ref().is_some_and(|w| access::allowed(w, "PUT", &["upload"], &json!(query))) {
            return forbidden();
        }
        let action = query.get("database").map(|name| format!("PUT import {name}"));
        let result = upload(server, &parts.headers, query, parts.uri.query().unwrap_or("").to_string(), body).await;
        if let (Some(action), Some(who)) = (action, who) {
            let action = format!("{action}{}", if result.is_ok() { "" } else { " (rejected)" });
            let _ = blocking(move || db::exec("INSERT INTO events (ip,user,action) VALUES (?,?,?)", params![ip.to_string(), who.name, action])).await;
        }
        return json_response(result, StatusCode::BAD_REQUEST);
    }
    if let (true, Some(id), Some(who)) = (get, route.strip_prefix("console/"), &who) {
        return if who.is_admin() { console_output(who, server, id).await } else { forbidden() };
    }
    let Ok(mut bytes) = to_bytes(body, MAX_JSON).await else {
        return json_response(Err("The request is too large.".into()), StatusCode::PAYLOAD_TOO_LARGE);
    };
    let (method, token, raw_query) = (parts.method.to_string(), bearer(&parts.headers), parts.uri.query().map(|q| format!("?{q}")).unwrap_or_default());
    let result = blocking(move || {
        let mut body: Value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).map_err(|_| "Invalid JSON.")? };
        // A session left open somewhere is not enough to get a terminal. It is asked here, where the person is known.
        if let (Some(who), "POST", "console") = (&who, method.as_str(), route.as_str()) {
            if who.is_admin() && who.id > 0 {
                access::sign_in(&who.name, &text(&body, "password"))?;
                body["password"] = Value::Null;
                bytes = body.to_string().into();
            }
        }
        let typing = route.starts_with("console/");
        if let (Some(id), false) = (server, route == "ticket") {
            let result = remote::call(id, &method, &format!("{route}{raw_query}"), &String::from_utf8_lossy(&bytes));
            // The other server only knows that this panel asked: who it was is written down here.
            if let (Some(who), true) = (&who, method != "GET" && !route.ends_with("/check") && !typing) {
                record(ip, who, &format!("{method} @{id}/{route}"), result.is_ok())?;
            }
            return result;
        }
        let Some(who) = who else {
            return login(ip, &text(&body, "name"), &text(&body, "password"));
        };
        if (method.as_str(), route.as_str()) == ("POST", "logout") {
            return db::exec("DELETE FROM sessions WHERE hash=?", [remote::hash(&token)]).map(|_| Value::Null);
        }
        let parts: Vec<&str> = route.split('/').collect();
        let checking = matches!(parts[..], ["apps", _, "check"] | ["apps", _, "nginx", "check"]); // changes nothing
        let result = if !access::allowed(&who, &method, &parts, &body) {
            Err("Your role does not allow this.".into())
        } else if route == "ticket" {
            return ticket(server, body);
        } else {
            // These wait for other servers or for the code of an app, and nobody else should have to.
            let alone = checking || matches!(parts[..], ["apps", _, "files" | "wordpress" | "laravel" | "connect", ..] | ["servers" | "console", ..] | ["settings", "test-alert" | "mail" | "git" | "s3" | "panel", ..]);
            let _lock = (method != "GET" && !alone).then(|| system::CONFIG.lock());
            dispatch(&who, ip, &method, &parts, &query, &body)
        };
        if method != "GET" && !checking && !typing {
            // It has already been done: with a full disk, deleting files must not look like it failed.
            let _ = record(ip, &who, &format!("{method} {route}"), result.is_ok()).inspect_err(|error| eprintln!("runlocal: {method} {route} by {} was not recorded: {error}", who.name));
        }
        result.and_then(|answer| if method == "GET" { access::visible(&who, &parts, answer) } else { Ok(answer) })
    }).await;
    let status = if public { StatusCode::UNAUTHORIZED } else { StatusCode::BAD_REQUEST };
    json_response(result, status)
}

fn record(ip: IpAddr, who: &Who, action: &str, ok: bool) -> Res<()> {
    db::exec("INSERT INTO events (ip,user,action) VALUES (?,?,?)", params![ip.to_string(), who.name, format!("{action}{}", if ok { "" } else { " (rejected)" })]).map(|_| ())
}

fn dispatch(who: &Who, ip: IpAddr, method: &str, route: &[&str], query: &HashMap<String, String>, body: &Value) -> Res<Value> {
    let done = |r: Res<()>| r.map(|_| Value::Null);
    let id = |s: &str| s.parse::<i64>().map_err(|_| "Invalid ID.".to_string());
    let t = |key: &str| text(body, key);
    let flag = |key: &str| body[key].as_bool().unwrap_or(false);
    let param = |key: &str| query.get(key).cloned().unwrap_or_default();
    match (method, route) {
        ("GET", ["me"]) => Ok(json!({ "name": who.name, "role": who.role, "server": overview::name()?, "version": env!("CARGO_PKG_VERSION"), "php": system::php_installed(), "php_default": php::cli(), "redis": addons::has_redis(), "node": addons::has_node(), "python": addons::has_python(), "waf": waf::available(), "database": database::engine().ok().map(database::Engine::id), "phpmyadmin": phpmyadmin::available(), "ssh_port": security::ssh().ok().map(|s| s["port"].clone()) })),
        ("GET", ["status"]) => system::status(),
        ("GET", ["summary"]) => overview::summary(),
        ("GET", ["crons"]) => tasks::crons(None),
        ("GET", ["workers"]) => tasks::workers(None),
        ("GET", ["server-logs", which]) => overview::log(which),
        ("GET", ["usage"]) => usage::all(),
        ("GET", ["apps", app, "usage"]) => usage::of_app(app, param("hours").parse().unwrap_or(24)),
        ("GET", ["apps", app, "visits"]) => logs::visits(&apps::App::get(app)?, param("hours").parse().unwrap_or(24)),
        ("GET", ["apps", app, "slow"]) => logs::slow(&apps::App::get(app)?, param("hours").parse().unwrap_or(24)),
        ("GET", ["metrics"]) => monitor::history().map(Value::from),
        ("GET", ["events"]) => db::q("SELECT * FROM events ORDER BY id DESC LIMIT 200", []).map(Value::from),
        ("GET", ["jobs"]) => db::q("SELECT * FROM jobs WHERE ?1='' OR app=?1 ORDER BY id DESC LIMIT 50", [param("app")]).map(Value::from),
        ("GET", ["jobs", n]) => system::job(id(n)?),

        ("GET", ["apps"]) => db::q(APP_LIST, []).map(Value::from),
        ("POST", ["apps"]) => apps::create(body),
        ("GET", ["apps", app]) => apps::detail(app),
        ("PATCH", ["apps", app]) => apps::patch(app, body),
        ("POST", ["apps", app, "check"]) => check::app(app, body),
        ("GET", ["apps", app, "nginx"]) => nginx::list(app),
        ("POST", ["apps", app, "nginx"]) => nginx::change(app, None, body),
        ("POST", ["apps", app, "nginx", "check"]) => nginx::test(app, body),
        ("PATCH", ["apps", app, "nginx", n]) => nginx::change(app, Some(id(n)?), body),
        ("DELETE", ["apps", app, "nginx", n]) => nginx::delete(app, id(n)?),
        ("DELETE", ["apps", app]) => apps::delete(app, body),
        ("POST", ["apps", app, "clone"]) => apps::clone(app, body),
        ("POST", ["apps", app, "owner"]) => moving::start(app, &t("owner")),
        ("POST", ["apps", app, "ssl"]) => apps::set_ssl(app, body),
        ("GET", ["apps", app, "waf"]) => waf::matches(app),
        ("GET", ["apps", app, "config"]) => apps::config(app),
        ("POST", ["apps", app, "laravel"]) => apps::setup_laravel(app, body),
        ("POST", ["apps", app, "deploy"]) => apps::deploy(app, flag("force")),
        ("GET", ["apps", app, "releases"]) => apps::releases(app),
        ("POST", ["apps", app, "rollback"]) => apps::rollback(app, &t("release")),
        ("POST", ["apps", app, "purge"]) => apps::purge_cache(app),
        ("POST", ["apps", app, "crons"]) => tasks::add_cron(app, body),
        ("PATCH", ["apps", app, "crons", n]) => tasks::update_cron(app, id(n)?, body),
        ("POST", ["apps", app, "crons", n]) => tasks::run_cron(app, id(n)?),
        ("DELETE", ["apps", app, "crons", n]) => tasks::delete_cron(app, id(n)?),
        ("POST", ["apps", app, "workers"]) => tasks::add_worker(app, body),
        ("PATCH", ["apps", app, "workers", n]) => tasks::update_worker(app, id(n)?, body),
        ("POST", ["apps", app, "workers", n]) => tasks::worker_action(app, id(n)?, &t("action")),
        ("POST", ["apps", app, "keys"]) => apps::set_ssh_key(app, body, true),
        ("DELETE", ["apps", app, "keys"]) => apps::set_ssh_key(app, body, false),
        ("GET", ["apps", app, "logs", which]) => apps::log(app, which, &logs::Filter { text: param("q"), status: param("status"), method: param("method"), from: param("from").parse::<u32>().unwrap_or(0).into(), to: param("to").parse::<u32>().unwrap_or(0).into() }),
        ("POST", ["apps", app, "files", op @ ("list" | "read" | "mkdir" | "delete" | "rename" | "chmod")]) => {
            let args = json!({ "path": t("path"), "to": t("to"), "mode": t("mode") }).to_string();
            let out = system::output(apps::App::get(app)?.command(120, &[RUNLOCAL, "files", op, &args])?, None)?;
            if out.is_empty() { Ok(Value::Null) } else { serde_json::from_str(&out).map_err(e) }
        }
        ("POST", ["apps", app, "files", op @ ("zip" | "unzip")]) => files::archive(app, op, body),
        ("GET", ["apps", app, "backups"]) => apps::backups(app).map(Value::from),
        ("GET", ["apps", app, "stored"]) => storage::backups(app).map(Value::from),
        ("POST", ["apps", app, "backups"]) => apps::start_backup(app),
        ("POST", ["apps", app, "backups", file]) => apps::restore(app, file, &t("to")),
        ("GET", ["apps", app, "sync"]) => staging::info(app),
        ("POST", ["apps", app, "sync"]) => staging::sync(app, body),
        ("DELETE", ["apps", app, "backups", file]) => apps::delete_backup(app, file),

        ("GET", ["git", "repositories"]) => git::repositories(),
        ("POST", ["apps", app, "connect"]) => git::connect(app, body),
        ("GET", ["apps", app, "wordpress"]) => wordpress::info(app),
        ("POST", ["apps", app, "wordpress", "update"]) => wordpress::update(app, body),
        ("POST", ["apps", app, "wordpress", "login"]) => wordpress::login(app, body["user"].as_i64().unwrap_or(0)),
        ("POST", ["apps", app, "wordpress", "debug"]) => wordpress::debug(app, flag("on")),
        ("GET", ["apps", app, "laravel"]) => laravel::info(app),
        ("GET", ["apps", app, "laravel", "env"]) => laravel::env(app),
        ("POST", ["apps", app, "laravel", "env"]) => laravel::set_env(app, &t("text")),
        ("POST", ["apps", app, "laravel", "run"]) => laravel::run_command(app, &t("command")),
        ("GET", ["apps", app, "phpmyadmin"]) => phpmyadmin::info(app),
        ("POST", ["apps", app, "phpmyadmin", "update"]) => phpmyadmin::update(app),

        ("GET", ["databases"]) => {
            let mut all = database::databases()?;
            let used = db::q("SELECT name, db_name FROM apps WHERE db_name!=''", [])?;
            for d in all["databases"].as_array_mut().into_iter().flatten() {
                d["apps"] = used.iter().filter(|a| a["db_name"] == d["name"]).map(|a| a["name"].clone()).collect();
            }
            Ok(all)
        }
        ("POST", ["databases"]) => {
            // `user`: true for a new one with the same name, or the name of one that exists.
            let (name, new, user) = (t("name"), flag("user"), t("user"));
            if new && database::db_user_exists(&name)? {
                return Err("A user with that name already exists. Choose another name.".into());
            }
            if !user.is_empty() && !database::db_user_exists(&user)? {
                return Err("That user does not exist.".into());
            }
            database::create_database(&name, &t("collation"))?;
            if !user.is_empty() {
                database::grant(&user, &name, false)?;
            }
            Ok(json!({ "password": if new { Some(database::create_db_user(&name, &name)?) } else { None } }))
        }
        ("DELETE", ["databases", name]) => {
            if t("confirm") != *name {
                return Err("To delete it, type the exact name of the database.".into());
            }
            database::drop_database(name)?;
            done(db::exec("UPDATE apps SET db_name='' WHERE db_name=?", [name]).map(|_| ()))
        }
        ("POST", ["dbusers"]) => Ok(json!({ "password": database::create_db_user(&t("name"), &t("database"))? })),
        ("DELETE", ["dbusers", name]) => done(database::drop_db_user(name)),
        ("POST", ["dbusers", name, "password"]) => Ok(json!({ "password": database::reset_db_password(name)? })),
        ("POST", ["dbusers", name, "grant"]) => done(database::grant(name, &t("database"), flag("revoke"))),

        ("GET", ["leftovers"]) => apps::leftovers().map(Value::from),
        ("GET", ["stored"]) => storage::lost().map(Value::from),
        ("POST", ["leftovers", name]) => storage::recover(name, body),
        ("DELETE", ["leftovers", name]) => done(apps::delete_leftovers(name, &t("confirm"))),
        ("GET", ["nginx-templates"]) => db::q("SELECT * FROM nginx_templates ORDER BY name", []).map(Value::from),
        ("POST", ["nginx-templates"]) => nginx::save_template(body),
        ("DELETE", ["nginx-templates", n]) => done(db::exec("DELETE FROM nginx_templates WHERE id=?", [id(n)?]).map(|_| ())),

        ("GET", ["processes"]) => processes::list(),
        ("GET", ["checks"]) => check::server(),
        ("GET", ["services"]) => system::services().map(Value::from),
        ("GET", ["healing"]) => Ok(json!({ "on": db::setting("heal")? != "off" })),
        ("POST", ["healing"]) => done(db::set_setting("heal", if flag("on") { "" } else { "off" })),
        ("POST", ["services", name]) => done(system::service_action(name, &t("action"))),
        ("GET", ["php"]) => php::list(),
        ("POST", ["php"]) => php::install(&t("version")),
        ("DELETE", ["php", version]) => php::remove(version),
        ("POST", ["php", "cli"]) => done(php::set_cli(&t("version"))),

        ("GET", ["firewall"]) => system::firewall(),
        ("POST", ["firewall"]) => done(system::firewall_toggle(flag("active"))),
        ("POST", ["firewall", "rules"]) => {
            let port = body["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).ok_or("Invalid port: use a number from 1 to 65535.")?;
            done(system::firewall_add(&t("action"), port, &t("proto"), t("source").trim()))
        }
        ("DELETE", ["firewall", "rules"]) => done(system::firewall_delete(&t("rule"))),
        ("GET", ["security"]) => security::review().map(Value::from),
        ("GET", ["fail2ban"]) => security::fail2ban().map(Value::from),
        ("POST", ["fail2ban"]) => done(security::ban(&t("jail"), &t("ip"), flag("ban"))),
        ("GET", ["ssh"]) => security::ssh_details(),
        ("POST", ["ssh", "alerts"]) => done(security::set_ssh_alerts(flag("alert"), &t("trusted"))),
        ("POST", ["ssh"]) => done(security::set_ssh(flag("password"), &t("root_login"))),
        ("GET", ["updates"]) => security::updates(),
        ("POST", ["updates"]) => done(security::set_updates(body)),
        ("POST", ["updates", "run"]) => security::update_now(flag("all")),
        ("POST", ["reboot"]) => done(system::run(&["systemctl", "--no-block", "reboot"]).map(|_| ())),

        ("POST", ["console"]) => console::open(who, body),
        ("POST", ["console", n]) => done(console::input(who, n, body)),

        ("GET", ["servers"]) => db::q("SELECT id,name,url FROM servers ORDER BY name", []).map(Value::from),
        ("POST", ["servers", "ssh"]) => enroll::over_ssh(body),
        ("POST", ["servers", "invite"]) => enroll::invite(body),
        ("POST", ["servers"]) => remote::add(&t("name"), &t("code")),
        ("PATCH", ["servers", n]) => done(overview::rename_linked(id(n)?, body)),
        ("DELETE", ["servers", n]) => done(db::exec("DELETE FROM servers WHERE id=?", [id(n)?]).map(|_| ())),
        ("GET", ["keys"]) => keys::library(),
        ("POST", ["keys"]) => done(keys::save(body)),
        ("DELETE", ["keys", n]) => done(db::exec("DELETE FROM keys WHERE id=?", [id(n)?]).map(|_| ())),
        ("GET", ["ssh-access"]) => keys::access(),
        ("POST", ["ssh-access"]) => done(keys::set_access(&t("user"), &t("key"), &t("name"), true, flag("temporary"))),
        ("DELETE", ["ssh-access"]) => done(keys::set_access(&t("user"), &t("key"), "", false, false)),
        ("GET", ["system-users"]) => users::list().map(Value::from),
        ("POST", ["system-users"]) => done(users::create(t("name").trim())),
        ("DELETE", ["system-users", name]) => done(users::delete(name, &t("confirm"))),
        ("GET", ["users"]) => access::list(),
        ("POST", ["users"]) => done(access::create(body)),
        ("PATCH", ["users", n]) => done(access::update(who, id(n)?, body)),
        ("DELETE", ["users", n]) => done(access::delete(who, id(n)?)),
        ("GET", ["tokens"]) => db::q("SELECT t.id, t.name, t.created, COALESCE(u.name,'') AS user FROM tokens t LEFT JOIN users u ON u.id=t.user_id ORDER BY t.id", []).map(Value::from),
        ("POST", ["tokens"]) => Ok(json!({ "token": remote::new_token(&t("name"), (who.id > 0).then_some(who.id))? })),
        ("DELETE", ["tokens", n]) => done(db::exec("DELETE FROM tokens WHERE id=?", [id(n)?]).map(|_| ())),

        ("GET", ["settings"]) => Ok(json!({ "email": db::setting("email")?, "alert_url": db::setting("alert_url")?,
            "limits": monitor::limits()?, "mail": monitor::mail()?, "git": git::accounts()?, "s3_bucket": db::setting("s3_bucket")?, "s3_keep": db::setting("s3_keep")?.parse::<u32>().ok(), "panel_backup": !db::setting("panel_password")?.is_empty(), "cloudflare": std::path::Path::new(apps::CLOUDFLARE).exists(), "allowed_ips": db::setting("allowed_ips")?, "your_ip": ip.to_string() })),
        ("POST", ["settings", "name"]) => done(db::set_setting("server_name", overview::valid_name(&t("name"))?)),
        ("POST", ["settings", "ips"]) => done(set_allowed_ips(ip, &t("allowed_ips"))),
        ("POST", ["settings"]) => {
            let (email, url) = (t("email"), t("alert_url"));
            if !email.is_empty() && (!email.contains('@') || email.starts_with('-') || email.contains(char::is_whitespace)) {
                return Err("Invalid email address.".into());
            }
            if !url.is_empty() && !url.starts_with("https://") {
                return Err("The alert URL must start with https://".into());
            }
            monitor::set_limits(body)?;
            db::set_setting("email", &email)?;
            done(db::set_setting("alert_url", &url))
        }
        ("POST", ["settings", "test-alert"]) => done(monitor::test()),
        ("POST", ["settings", "git"]) => done(git::set_account(body)),
        ("POST", ["settings", "mail"]) => done(monitor::set_mail(body)),
        ("POST", ["settings", "cloudflare"]) => done(apps::set_cloudflare(&t("token"))),
        ("POST", ["settings", "s3"]) => done(remote::set_s3(body)),
        ("GET", ["settings", "panel"]) => backup::list().map(Value::from),
        ("POST", ["settings", "panel"]) => done(backup::set(body)),
        ("POST", ["settings", "panel", "restore"]) => done(backup::restore(body)),
        ("POST", ["password"]) => {
            done(access::change_own_password(who, &t("current"), &t("new")))
        }
        _ => Err("That operation does not exist.".into()),
    }
}

const APP_LIST: &str = "SELECT a.name,owner,type,program,domains,php,ssl,repo,waf,created,maintenance,
    CASE WHEN uptime=1 AND maintenance=0 AND u.fails>1 THEN u.problem ELSE '' END AS down,
    (SELECT status FROM jobs WHERE app=a.name AND kind IN ('deploy','laravel') ORDER BY id DESC LIMIT 1) AS last_deploy,
    (SELECT status FROM jobs WHERE app=a.name AND kind='backup' ORDER BY id DESC LIMIT 1) AS last_backup FROM apps a LEFT JOIN app_uptime u ON u.app_id=a.id ORDER BY a.name";

/// Fixed path: after updating the binary, current_exe() would point to the deleted one.
pub const RUNLOCAL: &str = "/usr/local/bin/runlocal";

// --- Access -------------------------------------------------------------------------

fn bearer(headers: &HeaderMap) -> String {
    headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()?.strip_prefix("Bearer ")).unwrap_or("").into()
}

/// Empty list: from anywhere. Webhooks and the installation of new servers do not go through here.
fn ip_allowed(ip: IpAddr) -> Res<bool> {
    let list = db::setting("allowed_ips")?;
    Ok(list.is_empty() || ip.is_loopback() || list.split(' ').any(|net| in_network(ip, net)))
}

/// Where Cloudflare connects from: https://www.cloudflare.com/ips
/// shortcut: the list is fixed; download it if Cloudflare adds networks.
pub const CLOUDFLARE_NETWORKS: [&str; 22] = ["173.245.48.0/20", "103.21.244.0/22", "103.22.200.0/22", "103.31.4.0/22", "141.101.64.0/18", "108.162.192.0/18",
    "190.93.240.0/20", "188.114.96.0/20", "197.234.240.0/22", "198.41.128.0/17", "162.158.0.0/15", "104.16.0.0/13", "104.24.0.0/14", "172.64.0.0/13", "131.0.72.0/22",
    "2400:cb00::/32", "2606:4700::/32", "2803:f800::/32", "2405:b500::/32", "2405:8100::/32", "2a06:98c0::/29", "2c0f:f248::/32"];

/// The visitor, when the connection comes through Cloudflare. Anyone else could write whatever they want in the header.
pub fn visitor(peer: IpAddr, forwarded_for: &str) -> IpAddr {
    let cloudflare = |ip: &IpAddr| CLOUDFLARE_NETWORKS.iter().any(|net| in_network(*ip, net));
    if !cloudflare(&peer) {
        return peer;
    }
    // Each hop adds the address it sees at the end, so what comes before the last one is not to be trusted.
    forwarded_for.rsplit(',').map_while(|ip| ip.trim().parse().ok()).find(|ip| !cloudflare(ip)).unwrap_or(peer)
}

pub fn in_network(ip: IpAddr, net: &str) -> bool {
    let (base, bits) = net.split_once('/').map_or((net, None), |(b, n)| (b, Some(n)));
    let (a, b, size) = match (ip, base.parse()) {
        (IpAddr::V4(a), Ok(IpAddr::V4(b))) => (a.to_bits() as u128, b.to_bits() as u128, 32),
        (IpAddr::V6(a), Ok(IpAddr::V6(b))) => (a.to_bits(), b.to_bits(), 128),
        _ => return false,
    };
    match bits.map_or(Ok(size), str::parse::<u32>) {
        Ok(n) if n <= size => (a ^ b).checked_shr(size - n).unwrap_or(0) == 0,
        _ => false,
    }
}

pub fn networks(text: &str) -> Res<Vec<&str>> {
    let list: Vec<&str> = text.split([' ', ',', '\n']).filter(|x| !x.is_empty()).collect();
    if let Some(bad) = list.iter().find(|net| !net.split('/').next().unwrap_or("").parse::<IpAddr>().is_ok_and(|base| in_network(base, net))) {
        return Err(format!("Not an address or a network: {bad}"));
    }
    Ok(list)
}

fn set_allowed_ips(ip: IpAddr, text: &str) -> Res<()> {
    let list = networks(text)?;
    if !list.is_empty() && !list.iter().any(|net| in_network(ip, net)) {
        return Err(format!("Your own address ({ip}) is not in the list, so you would lock yourself out."));
    }
    db::set_setting("allowed_ips", &list.join(" "))
}

fn login(ip: IpAddr, name: &str, password: &str) -> Res<Value> {
    // The lock is held during the check: trying passwords in parallel gains nothing.
    let mut guard = FAILURES.lock().unwrap_or_else(|p| p.into_inner());
    let failures = guard.get_or_insert_default();
    failures.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(900));
    if failures.get(&ip).is_some_and(|(n, _)| *n >= 5) {
        return Err("Too many attempts. Wait 15 minutes and try again.".into());
    }
    let user = access::sign_in(name, password).inspect_err(|_| {
        failures.entry(ip).or_insert((0, Instant::now())).0 += 1;
        eprintln!("runlocal: failed login from {ip}"); // fail2ban reads this
    })?;
    failures.remove(&ip);
    let token = system::random_hex();
    db::exec("DELETE FROM sessions WHERE expires<unixepoch()", [])?;
    db::exec("INSERT INTO sessions (hash,user_id,expires) VALUES (?,?,unixepoch()+?)", params![remote::hash(&token), user, SESSION_SECONDS])?;
    Ok(json!({ "token": token }))
}

// --- Transfers ---------------------------------------------------------------------------

/// A browser download cannot carry headers, so it uses a single-use ticket.
fn ticket(server: Option<i64>, mut body: Value) -> Res<Value> {
    if !body.is_object() {
        return Err("Invalid JSON.".into());
    }
    // Always overwritten: only admins get here with a server, and the body must not be able to name one.
    body["server"] = server.map_or(Value::Null, Value::from);
    let id = system::random_hex();
    let mut guard = TICKETS.lock().unwrap_or_else(|p| p.into_inner());
    let tickets = guard.get_or_insert_default();
    tickets.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(60));
    tickets.insert(id.clone(), (body, Instant::now()));
    Ok(json!({ "ticket": id }))
}

/// New servers download the agent from here and report back when they are ready.
async fn install(path: String, body: Body) -> Response {
    let plain = "text/plain; charset=utf-8";
    let Ok(bytes) = to_bytes(body, 4096).await else {
        return respond(StatusCode::PAYLOAD_TOO_LARGE, plain, "Too large\n");
    };
    match blocking(move || enroll::answer(&path, &bytes)).await {
        Ok(enroll::Reply::Text(text)) => respond(StatusCode::OK, plain, text),
        Ok(enroll::Reply::Binary(file)) => match tokio::fs::File::open(file).await {
            Ok(f) => respond(StatusCode::OK, "application/octet-stream", Body::from_stream(ReaderStream::new(f))),
            Err(x) => respond(StatusCode::INTERNAL_SERVER_ERROR, plain, x.to_string()),
        },
        Err(error) => respond(StatusCode::BAD_REQUEST, plain, format!("{error}\n")),
    }
}

/// When the browser leaves, curl ends too, and with it the console of the other server.
/// Asked with a signal that `timeout`, which is what runs it, passes on: killing it would leave curl alone.
struct Hangup(tokio::process::Child);

impl Drop for Hangup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.id() {
            let _ = std::process::Command::new("kill").arg(pid.to_string()).stderr(Stdio::null()).status();
        }
    }
}

async fn console_output(who: &Who, server: Option<i64>, id: &str) -> Response {
    let fail = |error: String| json_response(Err(error), StatusCode::BAD_REQUEST);
    let Some(server) = server else {
        return match console::output(who, id) {
            Ok(stream) => respond(StatusCode::OK, "application/octet-stream", Body::from_stream(stream)),
            Err(error) => fail(error),
        };
    };
    if !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return fail("Invalid console.".into());
    }
    let path = format!("console/{id}");
    let started = blocking(move || remote::request(server, "GET", &path, 43200, &[("fail", ""), ("no-buffer", "")])).await.and_then(|(c, config)| {
        let mut child = tokio::process::Command::from(c).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(e)?;
        Ok((child.stdout.take().expect("piped"), Hangup(child), config))
    });
    match started {
        Ok((stdout, child, config)) => respond(StatusCode::OK, "application/octet-stream", Body::from_stream(ReaderStream::new(stdout).map(move |bytes| { let _ = (&child, &config); bytes }))),
        Err(error) => fail(error),
    }
}

/// Each call of the assistant is a normal request to the API, with the same token, limits and record.
async fn answer_mcp(parts: &axum::http::request::Parts, body: Body) -> Response {
    let reply = |status, body: String| respond(status, "application/json", body);
    if parts.method != Method::POST {
        return reply(StatusCode::METHOD_NOT_ALLOWED, String::new()); // nothing is sent without being asked
    }
    let Some(message) = to_bytes(body, MAX_JSON).await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
        return reply(StatusCode::BAD_REQUEST, json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Invalid JSON" } }).to_string());
    };
    let call = match mcp::read(&message) {
        mcp::Step::Nothing => return reply(StatusCode::ACCEPTED, String::new()),
        mcp::Step::Answer(answer) => return reply(StatusCode::OK, answer.to_string()),
        mcp::Step::Call(call) => call,
    };
    let body = match call.body { Value::Null => String::new(), Value::String(text) => text, other => other.to_string() };
    let mut request = Request::builder().method(call.method.as_str()).uri(format!("/api/{}", call.path)).header(header::CONTENT_LENGTH, body.len());
    for name in [header::AUTHORIZATION.as_str(), web::CLIENT_HEADER] {
        if let Some(value) = parts.headers.get(name) {
            request = request.header(name, value);
        }
    }
    let result = match request.body(Body::from(body)) {
        Err(error) => Err(e(error)),
        // A terminal or a download has no end that an assistant could wait for.
        Ok(r) if r.uri().path().contains("/console/") || r.uri().path().ends_with("/download") => Err("Not available here.".into()),
        Ok(request) => {
            let bytes = to_bytes(Box::pin(handle(request)).await.into_body(), 50_000_000).await.unwrap_or_default();
            match serde_json::from_slice::<Value>(&bytes) {
                Ok(v) if v["error"].is_string() => Err(text(&v, "error")),
                Ok(v) => Ok(v["ok"].to_string()),
                Err(_) => Err("There is no such route.".into()),
            }
        }
    };
    reply(StatusCode::OK, mcp::tool_result(&message["id"], result).to_string())
}

async fn download(ticket: String) -> Response {
    let found = TICKETS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_default().remove(&ticket);
    let Some((what, _)) = found.filter(|(_, at)| at.elapsed() < Duration::from_secs(60)) else {
        return respond(StatusCode::NOT_FOUND, "text/plain; charset=utf-8", "The download link has expired. Start the download again.");
    };
    let (app, path, file, database) = (text(&what, "app"), text(&what, "path"), text(&what, "backup"), text(&what, "database"));
    let panel = what["panel"] == true;
    let name = if panel { "runlocal-panel.backup".to_string() } else if !database.is_empty() { format!("{database}.sql.gz") } else if file.is_empty() { path.rsplit('/').next().unwrap_or("").to_string() } else { file.clone() };
    let prepared = blocking(move || {
        if let Some(id) = what["server"].as_i64() {
            let mut inner = what.clone();
            inner["server"] = Value::Null;
            let ticket = text(&remote::call(id, "POST", "ticket", &inner.to_string())?, "ticket");
            let (c, config) = remote::request(id, "GET", &format!("download?ticket={ticket}"), 7200, &[("fail", "")])?;
            return Ok((c, Some(config)));
        }
        if panel {
            return backup::read().map(|c| (c, None));
        }
        if !database.is_empty() {
            return database::export(&database).map(|(c, file)| (c, Some(file)));
        }
        if !file.is_empty() {
            return Ok((storage::read(&app, &file)?, None));
        }
        Ok((apps::App::get(&app)?.command(7200, &[RUNLOCAL, "files", "download", &json!({ "path": path }).to_string()])?, None))
    }).await;
    let fail = |error: String| respond(StatusCode::BAD_REQUEST, "text/plain; charset=utf-8", error);
    let (command, config) = match prepared { Ok(c) => c, Err(error) => return fail(error) };
    let mut command = tokio::process::Command::from(command);
    let mut child = match command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() { Ok(c) => c, Err(x) => return fail(e(x)) };
    let (mut stdout, mut stderr) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    // Wait for the first chunk so an error can be returned if it cannot be read.
    let mut first = vec![0u8; 65536];
    let n = stdout.read(&mut first).await.unwrap_or(0);
    first.truncate(n);
    if n == 0 {
        let mut error = String::new();
        let _ = stderr.read_to_string(&mut error).await;
        if !child.wait().await.is_ok_and(|s| s.success()) {
            return fail(error);
        }
    } else {
        tokio::spawn(async move { let _ = child.wait().await; drop((config, stderr)); });
    }
    let stream = futures_util::stream::once(async move { Ok::<_, std::io::Error>(Bytes::from(first)) }).chain(ReaderStream::new(stdout));
    let mut response = respond(StatusCode::OK, "application/octet-stream", Body::from_stream(stream));
    let encoded: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b".-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    response.headers_mut().insert(header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{encoded}").parse().expect("ASCII only"));
    response
}

async fn upload(server: Option<i64>, headers: &HeaderMap, query: HashMap<String, String>, raw_query: String, body: Body) -> Res<Value> {
    let size = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok()).ok_or("The file size is missing. Send a Content-Length header.")?;
    let import = query.get("database").filter(|_| server.is_none()).cloned();
    let empty = query.get("empty").is_some_and(|v| v == "1");
    let (command, file) = blocking(move || {
        if let Some(id) = server {
            let length = format!("Content-Length: {size}");
            let (mut c, config) = remote::request(id, "PUT", &format!("upload?{raw_query}"), 7200, &[("header", &length), ("header", "Expect:"), ("upload-file", "-")])?;
            c.stdin(Stdio::piped());
            return Ok((c, Some(config)));
        }
        if let Some(name) = query.get("database") {
            if !database::db_exists(name)? {
                return Err("That database does not exist.".into());
            }
            let file = remote::Secret::new("")?;
            return Ok((system::cmd(7200, &["dd", "status=none", "bs=1M", &format!("of={}", file.path())]), Some(file)));
        }
        let args = json!({ "path": query.get("path"), "size": size }).to_string();
        Ok((apps::App::get(query.get("app").map_or("", |a| a))?.command(7200, &[RUNLOCAL, "files", "write", &args])?, None))
    }).await?;
    let mut child = tokio::process::Command::from(command).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(e)?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut stream = body.into_data_stream();
    while let Some(Ok(chunk)) = stream.next().await {
        if stdin.write_all(&chunk).await.is_err() {
            break; // the process ended early: its error is read below
        }
    }
    drop(stdin);
    let out = child.wait_with_output().await.map_err(e)?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    if server.is_some() {
        let reply: Value = serde_json::from_slice(&out.stdout).map_err(|_| "That server sent an unreadable response. Check that both servers run the same version of RunLocal.")?;
        if let Some(error) = reply["error"].as_str() {
            return Err(error.into());
        }
        return Ok(reply["ok"].clone());
    }
    if let (Some(name), Some(file)) = (import, file) {
        return blocking(move || {
            if std::fs::metadata(file.path()).map_err(e)?.len() != size {
                return Err("The upload was interrupted and nothing was changed. Try again.".into());
            }
            database::import(&name, file, empty)
        }).await;
    }
    Ok(Value::Null)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn languages_have_the_same_texts() {
        let holes = |s: &str| { let mut all: Vec<_> = s.match_indices('{').map(|(i, _)| s[i..].chars().take(3).collect::<String>()).collect(); all.sort(); all };
        let texts = |json| serde_json::from_str::<std::collections::BTreeMap<String, String>>(json).unwrap();
        let first = texts(super::LANGUAGES[0].1);
        for (name, json) in super::LANGUAGES {
            let all = texts(json);
            assert!(all.keys().eq(first.keys()), "{name} does not have the same texts as {}", super::LANGUAGES[0].0);
            for (key, text) in all {
                assert!(!text.trim().is_empty() && holes(&key) == holes(&text), "{name}: {key}");
            }
        }
    }

    #[test]
    fn only_cloudflare_says_who_the_visitor_is() {
        let visitor = |peer: &str, header| super::visitor(peer.parse().unwrap(), header).to_string();
        assert_eq!(visitor("173.245.48.5", "1.1.1.1, 198.51.100.7"), "198.51.100.7");
        assert_eq!(visitor("2606:4700::1", "2001:db8::7, 172.64.0.1"), "2001:db8::7");
        assert_eq!(visitor("203.0.113.9", "198.51.100.7"), "203.0.113.9");
        assert_eq!(visitor("173.245.48.5", "1.1.1.1, nonsense"), "173.245.48.5");
        assert_eq!(visitor("173.245.48.5", ""), "173.245.48.5");
    }

    #[test]
    fn networks() {
        let inside = |ip: &str, net: &str| super::in_network(ip.parse().unwrap(), net);
        assert!(inside("10.1.2.3", "10.0.0.0/8") && inside("10.1.2.3", "10.1.2.3") && inside("1.1.1.1", "0.0.0.0/0") && inside("2001:db8::1", "2001:db8::/32"));
        assert!(!inside("11.1.2.3", "10.0.0.0/8") && !inside("10.1.2.4", "10.1.2.3") && !inside("10.1.2.3", "10.0.0.0/33") && !inside("::1", "0.0.0.0/0") && !inside("10.1.2.3", "x"));
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(super::percent_decode("a%2Fb%20%C3%B1"), "a/b ñ");
        assert_eq!(super::percent_decode("100%"), "100%");
        assert_eq!(super::percent_decode("%ñ1"), "%ñ1");
    }
}
