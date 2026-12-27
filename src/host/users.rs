//! System users: the Linux accounts that own the web apps. `runlocal` always exists and is the default one.
//! Several apps can share a user, and then nothing in Linux keeps them apart.
use crate::apps::valid_name;
use crate::db::{self, e, text, Res};
use crate::host::keys;
use crate::system::*;
use rusqlite::params;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{chown, PermissionsExt};
use std::path::Path;
use std::process::Command;

pub const DEFAULT: &str = "runlocal";
/// Whom the part that faces the network runs as. Never a user that runs web apps: it can reach the agent.
pub const WEB: &str = "runlocal-web";

pub fn home(name: &str) -> String {
    format!("/home/{name}")
}

pub fn exists(name: &str) -> bool {
    run(&["getent", "passwd", name]).is_ok()
}

fn group_exists(name: &str) -> bool {
    run(&["getent", "group", name]).is_ok()
}

/// The uid of a user that web apps can have. Its group has the same number.
pub fn uid(name: &str) -> Res<u32> {
    let row = db::one("SELECT uid FROM system_users WHERE name=?1 UNION SELECT uid FROM apps WHERE owner=?1", [name])?;
    row.and_then(|r| r["uid"].as_u64()?.try_into().ok()).ok_or(format!("There is no system user called {name}."))
}

/// Whether new apps can go in this user: those of older versions have one each, and only theirs.
pub fn is_shared(name: &str) -> Res<bool> {
    Ok(db::one("SELECT 1 AS x FROM system_users WHERE name=?", [name])?.is_some())
}

/// Command with the user's permissions and a clean environment. `timeout` stays root, so the user cannot stop it.
pub fn command(name: &str, uid: u32, seconds: u32, argv: &[&str]) -> Command {
    let uid = uid.to_string();
    let mut full = vec!["setpriv", "--reuid", &uid, "--regid", &uid, "--clear-groups", "--"];
    full.extend(argv);
    let mut c = cmd(seconds, &full);
    c.env_clear().current_dir(home(name)).envs([("HOME", home(name).as_str()), ("USER", name), ("LOGNAME", name), ("LANG", "C.UTF-8"), ("PATH", "/usr/local/bin:/usr/bin:/bin")]);
    c
}

// --- Accounts ------------------------------------------------------------------

/// A uid is never reused: files left behind by a deleted user must not pass to another one.
fn next_uid() -> Res<u32> {
    let mut uid = db::setting("next_uid")?.parse::<u32>().unwrap_or(20000);
    while exists(&uid.to_string()) || group_exists(&uid.to_string()) {
        uid += 1;
    }
    db::set_setting("next_uid", &(uid + 1).to_string())?;
    Ok(uid)
}

/// Creates the account if it is missing. Safe to run repeatedly.
pub fn ensure(name: &str, uid: u32) -> Res<()> {
    let (id, home) = (uid.to_string(), home(name));
    if !exists(name) {
        if !group_exists(name) {
            run(&["groupadd", "-g", &id, name])?;
        }
        run(&["useradd", "-m", "-u", &id, "-g", &id, "-s", "/bin/bash", name])?;
    }
    // Only nginx (www-data) and the user itself can enter its folder.
    chown(&home, Some(uid), Some(group_id("www-data")?)).map_err(e)?;
    fs::set_permissions(&home, fs::Permissions::from_mode(0o750)).map_err(e)
}

/// Every user in the database, starting with the default one.
pub fn ensure_all() -> Res<()> {
    if !is_shared(DEFAULT)? {
        if exists(DEFAULT) {
            // Someone's own account: usable only if web apps would get nothing from it.
            let (id, groups) = (run(&["id", "-u", DEFAULT])?, run(&["id", "-G", DEFAULT])?);
            let id = id.trim().parse::<u32>().ok().filter(|n| *n >= 1000 && n.to_string() == groups.trim());
            let id = id.ok_or("This server has a user called runlocal in other groups, such as sudo. RunLocal needs that name for the web apps: rename that user and try again.")?;
            db::exec("INSERT INTO system_users (name,uid) VALUES (?,?)", params![DEFAULT, id])?;
        } else {
            add(DEFAULT)?;
        }
    }
    for user in db::q("SELECT name FROM system_users", [])? {
        let name = text(&user, "name");
        ensure(&name, uid(&name)?)?;
    }
    Ok(())
}

/// In older versions `runlocal` was the account of the part that faces the network. It changes its name, which
/// keeps its number and so everything it owns, and leaves the old one free for the web apps.
/// Says whether it stopped the panel for it: the caller starts it with the new unit, because the old one would
/// run as the new `runlocal`.
pub fn web_account() -> Res<bool> {
    let passwd = |name: &str| run(&["getent", "passwd", name]).unwrap_or_default();
    let system = |name: &str| passwd(name).split(':').nth(5) == Some("/nonexistent");
    let old = system(DEFAULT);
    if old {
        if exists(WEB) {
            return Err(format!("RunLocal needs the user name {WEB}, which this server already uses for something else."));
        }
        if Path::new("/run/systemd/system").is_dir() {
            run(&["systemctl", "stop", WEB])?;
        }
        if group_exists(DEFAULT) {
            run(&["groupmod", "--new-name", WEB, DEFAULT])?;
        }
        run(&["usermod", "--login", WEB, DEFAULT])?;
    }
    if !exists(WEB) {
        run(&["useradd", "--system", "--user-group", "--no-create-home", "--home-dir", "/nonexistent", "--shell", "/usr/sbin/nologin", WEB])?;
    }
    if system(WEB) { Ok(old) } else { Err(format!("RunLocal needs the user name {WEB}, which this server already uses for something else.")) }
}

fn add(name: &str) -> Res<()> {
    let uid = next_uid()?;
    db::exec("INSERT INTO system_users (name,uid) VALUES (?,?)", params![name, uid])?;
    ensure(name, uid).inspect_err(|_| {
        let _ = remove(name, uid);
        let _ = db::exec("DELETE FROM system_users WHERE name=?", [name]);
    })
}

/// Deletes the account and its folder, with whatever it is running.
pub fn remove(name: &str, uid: u32) -> Res<()> {
    if exists(name) {
        let _ = run(&["pkill", "-KILL", "-U", &uid.to_string()]);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let _ = run(&["crontab", "-u", name, "-r"]);
        run(&["userdel", "-f", name])?;
        let _ = run(&["groupdel", name]);
    }
    // /home belongs to root, and remove_dir_all does not follow symlinks.
    if Path::new(&home(name)).exists() {
        fs::remove_dir_all(home(name)).map_err(e)?;
    }
    Ok(())
}

// --- From the panel --------------------------------------------------------------

/// All of them, including those that belong to a single app of an older version.
pub fn list() -> Res<Vec<Value>> {
    let rows = db::q("SELECT name, uid, 1 AS shared FROM system_users UNION SELECT owner, uid, 0 FROM apps WHERE owner NOT IN (SELECT name FROM system_users) ORDER BY name", [])?;
    let apps = db::q("SELECT name, owner FROM apps ORDER BY name", [])?;
    Ok(rows.into_iter().map(|u| {
        let mine: Vec<&Value> = apps.iter().filter(|a| a["owner"] == u["name"]).map(|a| &a["name"]).collect();
        json!({ "name": u["name"], "uid": u["uid"], "shared": u["shared"] == 1, "default": u["name"] == DEFAULT, "apps": mine })
    }).collect())
}

pub fn create(name: &str) -> Res<()> {
    if !valid_name(name) {
        return Err("Invalid name: use 2 to 30 lowercase letters, numbers or hyphens, starting with a letter and not ending with a hyphen.".into());
    }
    // Groups that sudo, Docker or LXD treat as root, even if they do not exist yet, and RunLocal's own names.
    if ["admin", "wheel", "docker", "lxd"].contains(&name) || name.starts_with("runlocal") || uid(name).is_ok() || exists(name) || group_exists(name) || Path::new(&home(name)).exists() {
        return Err("The server already has a user, group or folder with that name. Choose another one.".into());
    }
    add(name)
}

pub fn delete(name: &str, confirm: &str) -> Res<()> {
    if name == DEFAULT {
        return Err("runlocal is the default user of the web apps and cannot be deleted.".into());
    }
    if !is_shared(name)? {
        return Err("That system user does not exist, or it belongs to a web app and is deleted with it.".into());
    }
    let apps: Vec<String> = db::q("SELECT name FROM apps WHERE owner=? ORDER BY name", [name])?.iter().map(|a| text(a, "name")).collect();
    if !apps.is_empty() {
        return Err(format!("It still has web apps: {}. Delete them first.", apps.join(", ")));
    }
    if confirm != name {
        return Err("To delete it, type the exact name of the user.".into());
    }
    remove(name, uid(name)?)?;
    db::exec("DELETE FROM system_users WHERE name=?", [name]).map(|_| ())
}

/// Developers who can reach apps nobody gave them, because they share the system user with one of theirs.
pub fn beyond_assigned() -> Res<Vec<Value>> {
    db::q("SELECT u.name AS user, o.owner, group_concat(DISTINCT o.name) AS apps FROM users u JOIN user_apps x ON x.user_id=u.id
        JOIN apps a ON a.id=x.app_id JOIN apps o ON o.owner=a.owner
        WHERE u.role='developer' AND o.id NOT IN (SELECT app_id FROM user_apps WHERE user_id=u.id) GROUP BY u.id, o.owner ORDER BY u.name", [])
}

// --- SSH keys --------------------------------------------------------------------

/// For small steps that run while a request waits: the user could make them block on purpose.
fn quick(name: &str, script: &str, input: Option<&str>) -> Res<String> {
    output(command(name, uid(name)?, 20, &["bash", "-c", script]), input.map(str::as_bytes))
}

pub fn ssh_keys(name: &str) -> Res<Vec<String>> {
    Ok(keys::lines(&quick(name, "head -c 50000 .ssh/authorized_keys 2>/dev/null || true", None)?))
}

pub fn set_ssh_key(name: &str, key: &str, alias: &str, add: bool, temporary: bool) -> Res<Value> {
    let mut all = ssh_keys(name)?;
    if temporary && all.iter().any(|k| keys::same(k, key) && !keys::is_temporary(k)) {
        return Err(keys::ALREADY.into());
    }
    all.retain(|k| !keys::same(k, key));
    if add {
        all.push(keys::entry(key, alias, temporary)?);
    }
    let body = all.join("\n") + "\n";
    quick(name, "umask 077; mkdir -p .ssh; cat > .ssh/authorized_keys.new && mv .ssh/authorized_keys.new .ssh/authorized_keys", Some(&body))?;
    Ok(Value::Null)
}
