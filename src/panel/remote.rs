//! Several servers from one panel: each runs the same `runlocal` as its agent and is reached
//! through its API, with a token and its certificate key pinned (they are self-signed).
use crate::db::{self, data, e, text, Res};
use crate::system::*;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;

/// Temporary file only root can read, deleted when dropped: arguments are public, so secrets go here.
pub struct Secret(PathBuf);

impl Secret {
    pub fn new(content: &str) -> Res<Secret> {
        let path = data(&format!("secret-{}", random_hex()));
        write_file(&path.to_string_lossy(), content, 0o600, 0)?;
        Ok(Secret(path))
    }
    pub fn path(&self) -> &str {
        self.0.to_str().expect("ASCII path")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn curl(seconds: u32, options: &[(&str, &str)]) -> Res<(Command, Secret)> {
    let quote = |v: &str| v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r");
    let lines: String = options.iter().map(|(k, v)| if v.is_empty() { format!("{k}\n") } else { format!("{k} = \"{}\"\n", quote(v)) }).collect();
    let config = Secret::new(&lines)?;
    Ok((cmd(seconds, &["curl", "-sS", "--proto", "=https", "-K", config.path()]), config))
}

/// Request to another server's API. `extra` allows adding, for example, a file upload.
pub fn request(id: i64, method: &str, path: &str, seconds: u32, extra: &[(&str, &str)]) -> Res<(Command, Secret)> {
    let s = db::one("SELECT * FROM servers WHERE id=?", [id])?.ok_or("That server is not linked.")?;
    let (url, auth) = (format!("{}/api/{path}", text(&s, "url")), format!("Authorization: Bearer {}", text(&s, "token")));
    let pin = text(&s, "pin");
    let mut options = vec![("url", url.as_str()), ("request", method), ("header", &auth), ("insecure", ""), ("pinnedpubkey", &pin), ("noproxy", "*")];
    options.extend(extra);
    curl(seconds, &options)
}

pub fn call(id: i64, method: &str, path: &str, body: &str) -> Res<Value> {
    call_within(150, id, method, path, body)
}

pub fn call_within(seconds: u32, id: i64, method: &str, path: &str, body: &str) -> Res<Value> {
    let mut extra = vec![("header", "Content-Type: application/json"), ("connect-timeout", "8")];
    if !body.is_empty() {
        extra.push(("data-binary", body));
    }
    let (c, _config) = request(id, method, path, seconds, &extra)?;
    let out = output(c, None).map_err(|x| format!("Cannot reach that server: {x}"))?;
    let mut v: Value = serde_json::from_str(&out).map_err(|_| "That server sent an unreadable response. Check that both servers run the same version of RunLocal.")?;
    match v["error"].as_str() {
        Some(error) => Err(error.into()),
        None => Ok(v["ok"].take()),
    }
}

/// `code` is what `runlocal link` prints on the other server: url#token#key
pub fn add(name: &str, code: &str) -> Res<Value> {
    let parts: Vec<&str> = code.trim().split('#').collect();
    let [url, token, pin] = parts[..] else { return Err("Invalid code: paste everything `runlocal link` prints.".into()) };
    let host_ok = url.strip_prefix("https://").is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)));
    if name.trim().is_empty() || !host_ok || token.len() != 48 || !pin.starts_with("sha256//") {
        return Err("The name is missing or the code is invalid. Enter a name and paste the whole code `runlocal link` prints.".into());
    }
    let id = db::exec("INSERT INTO servers (name,url,token,pin) VALUES (?,?,?,?)", [name.trim(), url, token, pin])
        .map_err(|_| "A server with that name already exists. Choose another name.")?;
    // Better to find out now about a badly copied token or a closed port.
    call(id, "GET", "me", "").inspect_err(|_| { let _ = db::exec("DELETE FROM servers WHERE id=?", [id]); })?;
    Ok(json!({ "id": id }))
}

/// Fingerprint of this panel's public key, in the format curl uses to pin it.
pub fn panel_pin() -> Res<String> {
    let key = run(&["bash", "-c", "set -o pipefail; openssl x509 -in /var/lib/runlocal/ssl/_panel.crt -pubkey -noout | openssl pkey -pubin -outform der | openssl dgst -sha256 -binary | base64"])?;
    Ok(format!("sha256//{}", key.trim()))
}

pub fn join_code() -> Res<String> {
    let token = new_token("link", None)?;
    let pin = panel_pin()?;
    let ip = run(&["hostname", "-I"])?.split_whitespace().next().unwrap_or("SERVER-IP").to_string();
    let ip = if ip.contains(':') { format!("[{ip}]") } else { ip };
    Ok(format!("https://{ip}:{PANEL_PORT}#{token}#{pin}"))
}

/// With an owner, it stops working when they are no longer an admin.
pub fn new_token(name: &str, owner: Option<i64>) -> Res<String> {
    let token = random_hex();
    db::exec("INSERT INTO tokens (name,hash,user_id) VALUES (?,?,?)", rusqlite::params![name, hash(&token), owner])?;
    Ok(token)
}

/// Tokens are random and long, so a fast hash is enough.
pub fn hash(token: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn set_s3(body: &Value) -> Res<()> {
    let [endpoint, region, bucket, key, secret] = ["endpoint", "region", "bucket", "key", "secret"].map(|k| text(body, k).trim().to_string());
    if bucket.is_empty() {
        let _ = std::fs::remove_file(data("rclone.conf"));
        return db::set_setting("s3_bucket", "");
    }
    if let Some(keep) = body["keep"].as_u64() {
        if keep > 3650 {
            return Err("Copies to keep: up to 3650, or 0 for all of them.".into());
        }
        // The keys are never shown again: without writing them, only this changes.
        if endpoint.is_empty() && key.is_empty() && secret.is_empty() && bucket == db::setting("s3_bucket")? {
            return db::set_setting("s3_keep", &keep.to_string());
        }
    }
    if [&endpoint, &region, &bucket, &key, &secret].iter().any(|v| v.contains(char::is_whitespace)) || bucket.starts_with('-') || !endpoint.starts_with("https://") || key.is_empty() || secret.is_empty() {
        return Err("Enter the endpoint (https://…), bucket, access key and secret key, without spaces.".into());
    }
    let path = data("rclone.conf");
    let before = std::fs::read_to_string(&path).ok();
    write_file(&path.to_string_lossy(), &format!("[runlocal]\ntype = s3\nprovider = Other\nendpoint = {endpoint}\nregion = {region}\naccess_key_id = {key}\nsecret_access_key = {secret}\nno_check_bucket = true\n"), 0o600, 0)?;
    if let Err(error) = output(crate::apps::rclone(40, &["lsf", "--max-depth", "1", "--retries", "1", &format!("runlocal:{bucket}")]), None) {
        match before {
            Some(text) => write_file(&path.to_string_lossy(), &text, 0o600, 0)?,
            None => std::fs::remove_file(&path).map_err(e)?,
        }
        return Err(format!("Cannot use that storage: {error}"));
    }
    if let Some(keep) = body["keep"].as_u64() {
        db::set_setting("s3_keep", &keep.to_string())?;
    }
    db::set_setting("s3_bucket", &bucket)
}
