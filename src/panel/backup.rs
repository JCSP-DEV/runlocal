//! A copy of what belongs to the panel and to no web app: people, tokens, linked servers, SSH keys and settings.
//! It opens every linked server, so it always leaves encrypted with a password.
use crate::apps::{self, storage};
use crate::db::{self, data, e, text, Res};
use crate::system::*;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde_json::{json, Value};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const TABLES: [(&str, &str); 5] = [("users", "id,name,role,hash"), ("tokens", "name,hash,created,user_id"), ("keys", "name,key"),
    ("servers", "name,url,token,pin"), ("nginx_templates", "name,type,text")];
/// Those that make sense on another machine.
const SETTINGS: [&str; 14] = ["server_name", "email", "alert_url", "alert_percent", "alert_cpu", "alert_memory", "alert_disk", "mail", "git_github", "git_gitlab",
    "allowed_ips", "heal", "s3_keep", "panel_password"];
/// Where it goes in the storage. It cannot be the name of a web app.
const PLACE: &str = "_panel";
const MARK: &str = "runlocal-panel-1:";

// --- Encryption --------------------------------------------------------------

/// Each copy has a salt of its own and so another key, which is why the nonce can be fixed.
fn key(password: &str, salt: &[u8]) -> Res<LessSafeKey> {
    let mut key = [0u8; 32];
    argon2::Argon2::default().hash_password_into(password.as_bytes(), salt, &mut key).map_err(e)?;
    Ok(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).map_err(e)?))
}

fn seal(plain: &str, password: &str) -> Res<String> {
    let (salt, mut bytes) = (random_hex(), plain.as_bytes().to_vec());
    key(password, salt.as_bytes())?.seal_in_place_append_tag(Nonce::assume_unique_for_key([0; 12]), Aad::empty(), &mut bytes).map_err(e)?;
    Ok(format!("{MARK}{salt}:{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

fn open(sealed: &str, password: &str) -> Res<Value> {
    let (salt, hex) = sealed.trim().strip_prefix(MARK).and_then(|s| s.split_once(':')).ok_or("That file is not a copy of the panel.")?;
    let mut bytes = hex.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect::<Option<Vec<u8>>>().ok_or("The copy is damaged.")?;
    let plain = key(password, salt.as_bytes())?.open_in_place(Nonce::assume_unique_for_key([0; 12]), Aad::empty(), &mut bytes)
        .map_err(|_| "Wrong password, or the copy is damaged.")?;
    serde_json::from_slice(plain).map_err(e)
}

// --- Copy --------------------------------------------------------------------

fn contents() -> Res<Value> {
    let mut all = json!({ "version": env!("CARGO_PKG_VERSION"), "settings": {}, "cloudflare": std::fs::read_to_string(apps::CLOUDFLARE).unwrap_or_default() });
    for (table, columns) in TABLES {
        // The tokens without an owner are the ones other panels use to manage this very server.
        all[table] = db::q(&format!("SELECT {columns} FROM {table} {}", if table == "tokens" { "WHERE user_id IS NOT NULL" } else { "" }), [])?.into();
    }
    all["access"] = db::q("SELECT u.user_id, a.name AS app FROM user_apps u JOIN apps a ON a.id=u.app_id", [])?.into();
    for name in SETTINGS {
        all["settings"][name] = db::setting(name)?.into();
    }
    Ok(all)
}

/// Writes a new copy next to the database and returns its path.
fn create() -> Res<String> {
    let password = db::setting("panel_password")?;
    if password.is_empty() {
        return Err("Choose a password for the copies of the panel first.".into());
    }
    let path = data("panel.backup").to_string_lossy().into_owned();
    write_file(&path, &seal(&contents()?.to_string(), &password)?, 0o600, 0)?;
    Ok(path)
}

/// What to run to read a new copy.
pub fn read() -> Res<Command> {
    Ok(cmd(60, &["cat", &create()?]))
}

fn upload() -> Res<()> {
    let to = storage::place(PLACE)?.ok_or("Set up the backup storage first.")?;
    output(apps::rclone(300, &["copyto", &create()?, &format!("{to}/{}.backup", apps::timestamp()?)]), None)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(e)?.as_secs();
    db::set_setting("panel_backup_at", &now.to_string())?;
    let keep = storage::keep()?;
    for old in list()?.iter().skip(keep) {
        output(apps::rclone(60, &["deletefile", &format!("{to}/{}", text(old, "name"))]), None)?;
    }
    Ok(())
}

/// Once a day, with the backups of the web apps.
pub fn automatic(hour: u32) -> Res<()> {
    if db::setting("panel_password")?.is_empty() || storage::place(PLACE)?.is_none() {
        return Ok(());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(e)?.as_secs();
    let age = db::setting("panel_backup_at")?.parse::<u64>().ok().map(|at| (now.saturating_sub(at) + 600) / 3600);
    if apps::backup_due(24, age, hour) { upload() } else { Ok(()) }
}

/// The password is saved: without it there would be no automatic copies.
pub fn set(body: &Value) -> Res<()> {
    let password = text(body, "password");
    if !password.is_empty() {
        if password.chars().count() < 12 {
            return Err("Use at least 12 characters: whoever opens the copy controls all your servers.".into());
        }
        db::set_setting("panel_password", &password)?;
    }
    if storage::place(PLACE)?.is_some() { upload() } else { create().map(|_| ()) }
}

/// The ones in the storage, the newest first.
pub fn list() -> Res<Vec<Value>> {
    let Some(at) = storage::place(PLACE)? else { return Ok(vec![]) };
    Ok(storage::listing(&at, "1")?.iter().rev().filter(|(name, _)| valid(name)).map(|(name, size)| json!({ "name": name, "size": size })).collect())
}

fn valid(name: &str) -> bool {
    name.strip_suffix(".backup").is_some_and(|n| n.len() == 15 && n.chars().all(|c| c.is_ascii_digit() || c == '-'))
}

// --- Restore -----------------------------------------------------------------

/// `text` is a copy that was downloaded, and `file` one from the storage.
pub fn restore(body: &Value) -> Res<()> {
    let (file, password, mut sealed) = (text(body, "file"), text(body, "password"), text(body, "text"));
    if !file.is_empty() {
        if !valid(&file) {
            return Err("Invalid copy.".into());
        }
        let at = storage::place(PLACE)?.ok_or("Set up the backup storage first.")?;
        sealed = output(apps::rclone(60, &["cat", &format!("{at}/{file}")]), None)?;
    }
    apply(&open(&sealed, &password)?)?;
    db::set_setting("panel_password", &password)
}

/// Replaces what there is, all or nothing.
fn apply(saved: &Value) -> Res<()> {
    let list = |key: &str| saved[key].as_array().cloned().unwrap_or_default();
    if !list("users").iter().any(|u| u["role"] == "admin") {
        return Err("That copy has no administrator, so nobody could sign in.".into());
    }
    db::transaction(|t| {
        t.execute_batch("DELETE FROM users; DELETE FROM keys; DELETE FROM servers; DELETE FROM nginx_templates;")?; // sessions and tokens go with their users
        for (table, columns) in TABLES {
            for row in list(table) {
                let values = columns.split(',').map(|c| match &row[c] {
                    Value::Number(n) => n.as_i64().into(),
                    v => v.as_str().map(String::from).into(),
                }).collect::<Vec<rusqlite::types::Value>>();
                t.execute(&format!("INSERT INTO {table} ({columns}) VALUES ({})", vec!["?"; values.len()].join(",")), rusqlite::params_from_iter(values))?;
            }
        }
        for a in list("access") {
            t.execute("INSERT INTO user_apps SELECT ?, id FROM apps WHERE name=?", rusqlite::params![a["user_id"].as_i64(), a["app"].as_str()])?;
        }
        for name in SETTINGS {
            if let Some(value) = saved["settings"][name].as_str() {
                t.execute("INSERT INTO settings VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [name, value])?;
            }
        }
        Ok(())
    })?;
    let cloudflare = text(saved, "cloudflare");
    if cloudflare.is_empty() { Ok(()) } else { write_file(apps::CLOUDFLARE, &cloudflare, 0o600, 0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_password_opens_a_copy() {
        let sealed = seal("{\"a\":\"ñ\"}", "correct horse").unwrap();
        assert_eq!(open(&format!("{sealed}\n"), "correct horse").unwrap(), json!({ "a": "ñ" }));
        assert!(!sealed.contains("ñ") && sealed != seal("{\"a\":\"ñ\"}", "correct horse").unwrap());
        let changed = format!("{}{}", &sealed[..sealed.len() - 1], if sealed.ends_with('0') { '1' } else { '0' });
        for (copy, password) in [(sealed.as_str(), "other"), (&changed, "correct horse"), (&sealed[..sealed.len() - 4], "correct horse"), ("x", ""), ("runlocal-panel-1:a:zz", ""), ("runlocal-panel-1::ñ", "")] {
            assert!(open(copy, password).is_err(), "{copy}");
        }
        assert!(valid("20260102-030000.backup") && !valid("../20260102-0300.backup") && !valid("x"));
    }
}
