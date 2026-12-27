//! SSH keys: a library shared by the whole panel, and which of them open each server.
use crate::db::{self, e, text, Res};
use crate::host::security;
use crate::host::users;
use crate::system::{cmd, output, write_file};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;

const ROOT_KEYS: &str = "/root/.ssh/authorized_keys";

pub fn validate(key: &str) -> Res<&str> {
    let key = key.trim();
    if key.contains("PRIVATE KEY") {
        return Err("That is the private key, which never leaves your computer. Paste the public one: the file that ends in .pub.".into());
    }
    if key.lines().count() != 1 || !["ssh-", "ecdsa-", "sk-"].iter().any(|p| key.starts_with(p))
        || output(cmd(10, &["ssh-keygen", "-l", "-f", "-"]), Some(key.as_bytes())).is_err() {
        return Err("That is not an SSH public key. Paste one that starts with, for example, ssh-ed25519 or ssh-rsa.".into());
    }
    Ok(key)
}

/// Two lines are the same key even if the comment or the options differ.
pub fn same(a: &str, b: &str) -> bool {
    let blob = |line: &str| line.split_whitespace().find(|w| w.starts_with("AAAA")).unwrap_or(line).to_string();
    blob(a) == blob(b)
}

pub fn library() -> Res<Value> {
    db::q("SELECT id, name, key FROM keys ORDER BY name", []).map(Value::from)
}

pub fn save(body: &Value) -> Res<()> {
    let name = text(body, "name").trim().to_string();
    if name.is_empty() || name.len() > 60 {
        return Err("Give the key a name of up to 60 characters.".into());
    }
    let pasted = text(body, "key");
    let key = validate(&pasted)?;
    if library()?.as_array().into_iter().flatten().any(|k| same(&text(k, "key"), key)) {
        return Err("That key is already saved.".into());
    }
    db::exec("INSERT INTO keys (name,key) VALUES (?,?)", [name.as_str(), key]).map(|_| ()).map_err(|_| "There is already a key with that name.".into())
}

/// Which keys can sign in to this server, and as whom.
pub fn access() -> Res<Value> {
    let mut users = vec![json!({ "user": "root", "keys": lines(&fs::read_to_string(ROOT_KEYS).unwrap_or_default()) })];
    for user in users::list()? {
        let name = text(&user, "name");
        users.push(json!({ "user": name, "keys": users::ssh_keys(&name)?, "apps": user["apps"] }));
    }
    Ok(json!({ "users": users, "root_login": security::ssh()?["root_login"] }))
}

/// The keys in an authorized_keys file. The expired ones no longer open anything, and disappear on the next change.
pub fn lines(file: &str) -> Vec<String> {
    let now = now().unwrap_or_default();
    file.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#') && !expired(l, &now)).map(String::from).collect()
}

const EXPIRY: &str = "expiry-time=\"";
pub const ALREADY: &str = "That key already has access without a time limit. Remove it first.";

/// In the time zone of the server: the sshd of Ubuntu 22.04 does not understand the Z of UTC and would refuse the key.
fn local(offset: &str) -> Res<String> {
    Ok(db::one("SELECT strftime('%Y%m%d%H%M','now',?,'localtime') AS t", [offset])?.map_or(String::new(), |r| text(&r, "t")))
}

/// In UTC, with a Z as older versions wrote it, and in the time zone of the server.
fn now() -> Res<[String; 2]> {
    Ok([db::one("SELECT strftime('%Y%m%d%H%MZ','now') AS t", [])?.map_or(String::new(), |r| text(&r, "t")), local("+0 hours")?])
}

fn expired(line: &str, now: &[String; 2]) -> bool {
    line.strip_prefix(EXPIRY).and_then(|l| l.split('"').next()).is_some_and(|t| t <= now[usize::from(!t.ends_with('Z'))].as_str())
}

pub fn is_temporary(line: &str) -> bool {
    line.contains(EXPIRY)
}

/// The line for authorized_keys. sshd itself refuses it after the time is up, whatever happens to RunLocal.
/// The alias takes the place of the comment, so it is seen from anywhere; without one, the key keeps its own.
pub fn entry(key: &str, alias: &str, temporary: bool) -> Res<String> {
    let (key, alias) = (validate(key)?, alias.trim());
    if alias.chars().count() > 60 || alias.contains(char::is_control) {
        return Err("The alias can have up to 60 characters.".into());
    }
    let line = if alias.is_empty() { key.to_string() } else { format!("{} {alias}", key.split_whitespace().take(2).collect::<Vec<_>>().join(" ")) };
    Ok(if temporary { format!("{EXPIRY}{}\" {line}", local("+12 hours")?) } else { line })
}

pub fn set_access(user: &str, key: &str, alias: &str, add: bool, temporary: bool) -> Res<()> {
    if user != "root" {
        return users::set_ssh_key(user, key, alias, add, temporary).map(|_| ());
    }
    let ssh = security::ssh()?;
    if add && ssh["root_login"] == "no" {
        return Err("This server does not let root sign in. Allow it with a key only in Security, SSH access, and try again.".into());
    }
    let before = fs::read_to_string(ROOT_KEYS).unwrap_or_default();
    if temporary && lines(&before).iter().any(|l| same(l, key) && !is_temporary(l)) {
        return Err(ALREADY.into());
    }
    let now = now()?;
    let mut after: Vec<String> = before.lines().filter(|l| l.starts_with('#') || !(same(l, key) || expired(l, &now))).map(String::from).collect();
    if add {
        after.push(entry(key, alias, temporary)?);
    } else if lines(&after.join("\n")).iter().all(|l| is_temporary(l)) && ssh["password"] == false && !security::sudo_user_with_key() {
        return Err("It is the last key an administrator can sign in with, and passwords are turned off. Add another one first.".into());
    }
    fs::create_dir_all("/root/.ssh").map_err(e)?;
    fs::set_permissions("/root/.ssh", fs::Permissions::from_mode(0o700)).map_err(e)?;
    write_file(ROOT_KEYS, &(after.join("\n") + "\n"), 0o600, 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_key_is_the_same_with_other_comments_and_options() {
        assert!(super::same("ssh-ed25519 AAAAC3x me@laptop", "command=\"x\",no-pty ssh-ed25519 AAAAC3x"));
        assert!(!super::same("ssh-ed25519 AAAAC3x me", "ssh-ed25519 AAAAC3y me") && !super::same("", "ssh-ed25519 AAAAC3x"));
    }

    #[test]
    fn a_temporary_key_expires() {
        let line = "expiry-time=\"202612221200Z\" ssh-ed25519 AAAAC3x";
        let now = |utc: &str, local: &str| [utc.to_string(), local.to_string()];
        assert!(super::expired(line, &now("202612221200Z", "202612221100")) && !super::expired(line, &now("202612221159Z", "202612221300")));
        let without_zone = &line.replace('Z', "");
        assert!(super::expired(without_zone, &now("202612221100Z", "202612221200")) && !super::expired(without_zone, &now("202612221300Z", "202612221159")));
        assert!(!super::expired("ssh-ed25519 AAAAC3x", &now("202612221200Z", "202612221200")));
        assert!(super::is_temporary(line) && super::same(line, "ssh-ed25519 AAAAC3x"));
    }
}
