//! People who can sign in, and what each one may do. Whatever is not listed here is denied.
use crate::db::{self, e, text, Res};
use crate::panel::remote;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use rusqlite::params;
use serde_json::{json, Value};

pub const ROLES: [&str; 4] = ["admin", "manager", "developer", "viewer"];

/// App settings a developer can change. The rest could take over a domain, reach another app's
/// database or, in the case of the nginx directives, act as root.
const DEVELOPER_SETTINGS: [&str; 8] = ["public_path", "php", "repo", "branch", "deploy_script", "atomic", "shared", "cache_minutes"];

#[derive(Clone)]
pub struct Who {
    pub id: i64,
    pub name: String,
    pub role: String,
    /// Assigned apps: only matters for developers and viewers.
    pub apps: Vec<String>,
}

impl Who {
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
    fn sees_everything(&self) -> bool {
        self.is_admin() || self.role == "manager"
    }
    pub fn sees(&self, app: &str) -> bool {
        self.sees_everything() || self.apps.iter().any(|a| a == app)
    }
}

pub fn authenticate(token: &str) -> Res<Option<Who>> {
    let hash = remote::hash(token);
    if let Some(u) = db::one("SELECT u.id, u.name, u.role FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.hash=? AND s.expires>unixepoch()", [&hash])? {
        let id = u["id"].as_i64().unwrap_or(0);
        return Ok(Some(Who { id, name: text(&u, "name"), role: text(&u, "role"), apps: assigned(id)? }));
    }
    // Only an admin can create API tokens, and they act as one.
    Ok(db::one("SELECT t.name FROM tokens t LEFT JOIN users u ON u.id=t.user_id WHERE t.hash=? AND (t.user_id IS NULL OR u.role='admin')", [&hash])?
        .map(|t| Who { id: 0, name: format!("token: {}", text(&t, "name")), role: "admin".into(), apps: vec![] }))
}

fn assigned(user: i64) -> Res<Vec<String>> {
    Ok(db::q("SELECT a.name FROM user_apps x JOIN apps a ON a.id=x.app_id WHERE x.user_id=? ORDER BY a.name", [user])?.iter().map(|r| text(r, "name")).collect())
}

pub fn allowed(who: &Who, method: &str, route: &[&str], body: &Value) -> bool {
    if who.is_admin() {
        return true;
    }
    let get = method == "GET";
    // For everyone: their own account and lists, which are filtered in `visible`.
    if matches!((method, route), ("GET", ["me" | "status" | "metrics" | "usage" | "apps" | "jobs"] | ["jobs", _]) | ("POST", ["password"])) {
        return true;
    }
    match (who.role.as_str(), route) {
        // nginx starts as root, and its configuration is as powerful as root.
        (_, ["apps", _, "nginx" | "config", ..]) => false,
        ("manager", ["apps", ..]) => true,
        ("manager", ["databases" | "dbusers", ..]) => true,
        ("manager", ["services" | "system-users"] | ["git", "repositories"]) => get,
        ("manager", ["crons" | "workers"]) => get,
        ("manager", ["services", _]) => body["action"] == "restart",
        ("manager", ["upload" | "ticket"]) => body.get("panel").is_none(),

        ("developer", ["apps", app, rest @ ..]) if who.sees(app) => match (method, rest) {
            ("GET", [] | ["releases"] | ["backups"] | ["stored"] | ["usage" | "visits" | "slow"] | ["logs", _] | ["wordpress"] | ["laravel"] | ["laravel", "env"]) => true,
            ("PATCH", []) => body.as_object().is_some_and(|b| b.keys().all(|k| DEVELOPER_SETTINGS.contains(&k.as_str()))),
            ("POST", ["check"]) => body.as_object().is_some_and(|b| b.keys().all(|k| DEVELOPER_SETTINGS.contains(&k.as_str()) || ["command", "file", "text"].contains(&k.as_str()))),
            ("POST", ["deploy" | "rollback" | "purge" | "crons" | "workers" | "keys" | "backups"]) => true,
            // Whoever can change the files can already do all of this.
            ("POST", ["workers" | "crons" | "files" | "wordpress" | "laravel", _]) | ("PATCH", ["workers" | "crons", _]) => true,
            // A backup can also be restored on another app.
            ("POST", ["backups", _]) => body.get("to").is_none_or(|to| to == "" || to.as_str().is_some_and(|to| who.sees(to))),
            ("DELETE", ["crons", _] | ["keys"]) => true,
            _ => false,
        },
        // The same routes also export and import databases, which belong to no app.
        ("developer", ["ticket" | "upload"]) => who.sees(&text(body, "app")) && body.get("database").is_none() && body.get("panel").is_none(),

        ("viewer", ["apps", app, rest @ ..]) if who.sees(app) => get && matches!(rest, [] | ["releases"] | ["backups"] | ["stored"] | ["usage" | "visits" | "slow"] | ["logs", _]),
        _ => false,
    }
}

/// Removes from an answer what this person must not see.
pub fn visible(who: &Who, route: &[&str], mut answer: Value) -> Res<Value> {
    if who.is_admin() {
        return Ok(answer);
    }
    match route {
        ["apps"] => {
            filter(&mut answer, |a| who.sees(&text(a, "name")));
            if who.role == "viewer" {
                answer.as_array_mut().into_iter().flatten().for_each(|a| a["repo"] = "".into());
            }
        }
        ["usage"] => filter(&mut answer, |u| who.sees(&text(u, "app"))),
        ["jobs"] if !who.sees_everything() => filter(&mut answer, |j| who.sees(&text(j, "app"))),
        ["jobs", _] if !who.sees_everything() && !who.sees(&text(&answer, "app")) => return Err("That job does not exist.".into()),
        // These can hold passwords, and the webhook token is enough to trigger a deployment.
        ["apps", _] if who.role == "viewer" => for key in ["repo", "hook_token", "deploy_script", "crons", "workers", "ssh_keys", "same_user"] {
            answer[key] = if answer[key].is_array() { json!([]) } else { json!("") };
        },
        _ => {}
    }
    Ok(answer)
}

fn filter(list: &mut Value, keep: impl Fn(&Value) -> bool) {
    if let Some(items) = list.as_array_mut() {
        items.retain(|i| keep(i));
    }
}

// --- Passwords --------------------------------------------------------------------

fn hash_password(password: &str) -> Res<String> {
    if password.chars().count() < 12 {
        return Err("The password must be at least 12 characters long.".into());
    }
    Ok(Argon2::default().hash_password(password.as_bytes()).map_err(e)?.to_string())
}

pub fn sign_in(name: &str, password: &str) -> Res<i64> {
    let wrong = || "Incorrect user or password.".to_string();
    let Some(user) = db::one("SELECT id, hash FROM users WHERE name=?", [name])? else {
        if db::one("SELECT 1 AS x FROM users", [])?.is_none() {
            return Err("There are no users yet: run `sudo runlocal passwd` on the server.".into());
        }
        let _ = Argon2::default().hash_password(password.as_bytes()); // same time as for a user that exists
        return Err(wrong());
    };
    let stored = text(&user, "hash");
    let hash = argon2::PasswordHash::new(&stored).map_err(e)?;
    Argon2::default().verify_password(password.as_bytes(), &hash).map_err(|_| wrong())?;
    user["id"].as_i64().ok_or_else(wrong)
}

pub fn change_own_password(who: &Who, current: &str, new: &str) -> Res<()> {
    let id = sign_in(&who.name, current)?;
    set_hash(id, &hash_password(new)?)
}

fn set_hash(id: i64, hash: &str) -> Res<()> {
    db::exec("UPDATE users SET hash=? WHERE id=?", params![hash, id])?;
    sign_out(id)
}

fn sign_out(id: i64) -> Res<()> {
    db::exec("DELETE FROM sessions WHERE user_id=?", [id]).map(|_| ())
}

/// `runlocal passwd`: whoever is root on the server can always get back in as an admin.
pub fn reset_from_console(name: &str, password: &str) -> Res<()> {
    let hash = hash_password(password)?;
    match db::one("SELECT id FROM users WHERE name=?", [name])? {
        Some(user) => set_hash(user["id"].as_i64().unwrap_or(0), &hash),
        None => db::exec("INSERT INTO users (name,role,hash) VALUES (?,'admin',?)", [valid_user(name)?, &hash]).map(|_| ()),
    }
}

// --- Users ------------------------------------------------------------------------

fn valid_user(name: &str) -> Res<&str> {
    let ok = (2..=60).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-@+".contains(c));
    if ok { Ok(name) } else { Err("The user name can be an email or a name with letters, digits, dots and hyphens.".into()) }
}

pub fn list() -> Res<Value> {
    db::q("SELECT id, name, role FROM users ORDER BY name", [])?.into_iter().map(|mut u| {
        u["apps"] = assigned(u["id"].as_i64().unwrap_or(0))?.into();
        Ok(u)
    }).collect::<Res<Vec<_>>>().map(Value::from)
}

fn role_and_apps(body: &Value) -> Res<(String, Vec<i64>)> {
    let role = text(body, "role");
    if !ROLES.contains(&role.as_str()) {
        return Err("Unknown role.".into());
    }
    let mut ids = Vec::new();
    for app in body["apps"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        ids.push(crate::apps::App::get(app)?.id);
    }
    Ok((role, ids))
}

fn assign(user: i64, apps: &[i64]) -> Res<()> {
    db::exec("DELETE FROM user_apps WHERE user_id=?", [user])?;
    for app in apps {
        db::exec("INSERT OR IGNORE INTO user_apps VALUES (?,?)", [user, *app])?;
    }
    Ok(())
}

pub fn create(body: &Value) -> Res<()> {
    let (name, hash) = (text(body, "name").trim().to_string(), hash_password(&text(body, "password"))?);
    let (role, apps) = role_and_apps(body)?;
    let id = db::exec("INSERT INTO users (name,role,hash) VALUES (?,?,?)", [valid_user(&name)?, &role, &hash])
        .map_err(|_| "There is already a user with that name.")?;
    assign(id, &apps)
}

pub fn update(who: &Who, id: i64, body: &Value) -> Res<()> {
    let (role, apps) = role_and_apps(body)?;
    if role != "admin" {
        keep_an_admin(who, id)?;
    }
    let password = text(body, "password");
    if !password.is_empty() {
        db::exec("UPDATE users SET hash=? WHERE id=?", params![hash_password(&password)?, id])?;
    }
    db::exec("UPDATE users SET role=? WHERE id=?", params![role, id])?;
    assign(id, &apps)?;
    if id == who.id && password.is_empty() { Ok(()) } else { sign_out(id) }
}

pub fn delete(who: &Who, id: i64) -> Res<()> {
    keep_an_admin(who, id)?;
    db::exec("DELETE FROM users WHERE id=?", [id]).map(|_| ())
}

fn keep_an_admin(who: &Who, id: i64) -> Res<()> {
    if id == who.id {
        return Err("You cannot remove your own access. Ask another admin.".into());
    }
    if db::one("SELECT 1 AS x FROM users WHERE role='admin' AND id<>?", [id])?.is_none() {
        return Err("There has to be at least one admin.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(role: &str) -> Who {
        Who { id: 1, name: "ana".into(), role: role.into(), apps: vec!["mine".into()] }
    }
    fn can(role: &str, method: &str, route: &str, body: Value) -> bool {
        allowed(&who(role), method, &route.split('/').collect::<Vec<_>>(), &body)
    }

    #[test]
    fn only_admins_touch_the_server() {
        for route in ["updates", "firewall", "firewall/rules", "ssh", "ssh/alerts", "healing", "fail2ban", "reboot", "users", "users/1", "tokens", "keys", "keys/1", "ssh-access", "servers", "servers/ssh", "settings", "settings/s3", "stored", "leftovers", "leftovers/x", "system-users/x", "php", "php/cli", "php/8.4", "events", "summary", "settings/name", "server-logs/system", "server-logs/ssh"] {
            for method in ["GET", "POST", "PATCH", "DELETE"] {
                assert!(can("admin", method, route, Value::Null));
                for role in ["manager", "developer", "viewer", "", "nonsense"] {
                    assert!(!can(role, method, route, Value::Null), "{role} {method} {route}");
                }
            }
        }
    }

    #[test]
    fn nginx_directives_are_only_for_admins() {
        for (method, route) in [("GET", "apps/mine/config"), ("GET", "apps/mine/nginx"), ("POST", "apps/mine/nginx"), ("POST", "apps/mine/nginx/check"), ("PATCH", "apps/mine/nginx/1"), ("DELETE", "apps/mine/nginx/1"), ("GET", "nginx-templates")] {
            assert!(can("admin", method, route, Value::Null));
            for role in ["manager", "developer", "viewer"] {
                assert!(!can(role, method, route, Value::Null), "{role} {method} {route}");
            }
        }
        assert!(can("manager", "GET", "system-users", Value::Null) && !can("manager", "POST", "system-users", Value::Null) && !can("developer", "GET", "system-users", Value::Null));
    }

    #[test]
    fn developers_stay_in_their_apps() {
        assert!(can("developer", "POST", "apps/mine/deploy", Value::Null) && !can("developer", "POST", "apps/other/deploy", Value::Null));
        assert!(can("developer", "POST", "apps/mine/files/read", Value::Null) && !can("developer", "POST", "apps/other/files/read", Value::Null));
        assert!(can("developer", "PATCH", "apps/mine", json!({ "branch": "x" })));
        assert!(can("developer", "POST", "apps/mine/wordpress/login", Value::Null) && !can("developer", "POST", "apps/other/wordpress/login", Value::Null) && !can("viewer", "POST", "apps/mine/wordpress/login", Value::Null));
        assert!(can("developer", "GET", "apps/mine/laravel/env", Value::Null) && can("developer", "POST", "apps/mine/laravel/run", Value::Null) && !can("developer", "GET", "apps/other/laravel/env", Value::Null));
        assert!(!can("viewer", "GET", "apps/mine/laravel/env", Value::Null) && !can("viewer", "GET", "apps/mine/laravel", Value::Null) && !can("developer", "PATCH", "apps/other/crons/1", Value::Null));
        let restore = |to: Value| can("developer", "POST", "apps/mine/backups/x.tar.gz", json!({ "to": to }));
        assert!(can("developer", "POST", "apps/mine/backups/x.tar.gz", json!({})) && restore("".into()) && restore("mine".into()) && !restore("other".into()) && !restore(json!(["other"])));
        for key in ["domains", "db_name", "php_ini", "disable_functions", "memory_mb", "waf", "auth_user"] {
            assert!(!can("developer", "PATCH", "apps/mine", json!({ "branch": "x", key: "y" })), "{key}");
        }
        for (method, route) in [("DELETE", "apps/mine"), ("POST", "apps"), ("POST", "apps/mine/clone"), ("POST", "apps/mine/owner"), ("POST", "apps/mine/ssl"), ("DELETE", "apps/mine/backups/x"), ("GET", "databases"), ("GET", "apps/mine/config"), ("POST", "apps/mine/sync"), ("GET", "apps/mine/sync"), ("POST", "apps/mine/connect"), ("GET", "git/repositories"), ("GET", "processes"), ("POST", "apps/mine/laravel")] {
            assert!(!can("developer", method, route, Value::Null), "{method} {route}");
        }
        assert!(can("developer", "POST", "ticket", json!({ "app": "mine" })) && !can("developer", "POST", "ticket", json!({ "app": "other" })) && !can("developer", "POST", "ticket", Value::Null));
        assert!(!can("developer", "POST", "ticket", json!({ "app": "mine", "panel": true })) && !can("manager", "POST", "ticket", json!({ "panel": true })) && !can("manager", "GET", "settings/panel", Value::Null));
        for (method, route) in [("POST", "ticket"), ("PUT", "upload")] {
            let body = json!({ "app": "mine", "database": "other" });
            assert!(!can("developer", method, route, body.clone()) && !can("viewer", method, route, body.clone()) && can("manager", method, route, body));
        }
    }

    #[test]
    fn viewers_change_nothing() {
        assert!(can("viewer", "GET", "apps/mine/logs/error", Value::Null) && !can("viewer", "GET", "apps/other/logs/error", Value::Null));
        for route in ["apps/mine", "apps/mine/deploy", "apps/mine/files/read", "apps/mine/keys", "ticket", "upload", "databases"] {
            for method in ["POST", "PUT", "PATCH", "DELETE"] {
                assert!(!can("viewer", method, route, json!({ "app": "mine" })), "{method} {route}");
            }
        }
    }
}
