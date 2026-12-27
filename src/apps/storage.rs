//! Backups in the external storage (S3), and web apps that come back from a backup when this server does not have them.
use crate::apps::{self, App};
use crate::host::database;
use crate::db::{self, data, e, text, Res};
use crate::apps::nginx;
use crate::system::*;
use crate::apps::{tasks, waf};
use crate::host::users;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

/// Where the backups of an app are in the storage. The bucket can be followed by a folder: my-bucket/server-1
pub fn place(app: &str) -> Res<Option<String>> {
    let bucket = db::setting("s3_bucket")?;
    Ok((!bucket.is_empty()).then(|| format!("runlocal:{}/{app}", bucket.trim_end_matches('/'))))
}

/// The settings that go with a backup.
pub fn settings_name(file: &str) -> String {
    file.replace(".tar.gz", ".json")
}

// --- Lists -----------------------------------------------------------------

/// One entry per backup, the newest first, from the names and sizes of its files.
pub fn group(files: &BTreeMap<String, u64>) -> Vec<Value> {
    files.iter().rev().filter(|(n, _)| n.ends_with(".tar.gz")).map(|(n, size)| {
        let dump = apps::dump_name(n);
        let rows = files.get(&dump);
        json!({ "name": n, "size": size, "database": rows.map(|_| dump), "database_size": rows, "settings": files.contains_key(&settings_name(n)) })
    }).collect()
}

pub fn listing(path: &str, depth: &str) -> Res<BTreeMap<String, u64>> {
    let out = output(apps::rclone(60, &["lsjson", "-R", "--max-depth", depth, "--files-only", "--no-modtime", "--no-mimetype", "--retries", "1", "--low-level-retries", "2", "--contimeout", "10s", "--timeout", "20s", path]), None);
    let out = match out {
        Err(error) if error.contains("directory not found") => return Ok(BTreeMap::new()),
        out => out.map_err(|error| format!("The backup storage does not answer: {error}"))?,
    };
    let files: Vec<Value> = serde_json::from_str(&out).map_err(e)?;
    Ok(files.iter().map(|f| (text(f, "Path"), f["Size"].as_u64().unwrap_or(0))).collect())
}

/// Backups of an app in the storage. Nothing if there is no storage.
pub fn backups(app: &str) -> Res<Vec<Value>> {
    apps::backup_path(app, "x.tar.gz")?;
    let Some(path) = place(app)? else { return Ok(vec![]) };
    let mut files = listing(&path, "1")?;
    files.retain(|name, _| name.ends_with(".json") || apps::backup_path(app, name).is_ok());
    Ok(group(&files))
}

/// Web apps with backups in the storage that this server does not have.
pub fn lost() -> Res<Vec<Value>> {
    let Some(root) = place("")? else { return Ok(vec![]) };
    let here: Vec<String> = App::all()?.into_iter().map(|a| a.name).collect();
    let mut found: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for (path, size) in listing(&root, "2")? {
        if let Some((app, file)) = path.split_once('/').filter(|(app, _)| apps::valid_name(app) && !here.iter().any(|h| h == app)) {
            found.entry(app.into()).or_default().insert(file.into(), size);
        }
    }
    Ok(found.iter().map(|(name, files)| (name, files, group(files))).filter(|(.., list)| !list.is_empty())
        .map(|(name, files, list)| json!({ "name": name, "size": files.values().sum::<u64>(), "backups": list.len(), "last": list[0]["name"] })).collect())
}

/// A backup, wherever it is.
pub fn find(app: &str, file: &str) -> Res<Option<Value>> {
    apps::backup_path(app, file)?;
    let is = |b: &Value| b["name"] == file;
    match apps::backups(app)?.into_iter().find(is) {
        Some(found) => Ok(Some(found)),
        None => Ok(backups(app)?.into_iter().find(is)),
    }
}

// --- Copies ----------------------------------------------------------------

/// Uploads a backup, if there is a storage.
pub fn upload(app: &str, file: &str, log: &mut Log) -> Res<()> {
    let Some(to) = place(app)? else { return Ok(()) };
    log.line("Uploading the backup to external storage…");
    // The files go last: a backup without them is not listed, so one that was cut halfway is not taken for a good one.
    for file in [settings_name(file), apps::dump_name(file), file.to_string()] {
        let path = data("backups").join(app).join(&file);
        if path.exists() {
            log.exec(apps::rclone(7200, &["copyto", &path.to_string_lossy(), &format!("{to}/{file}")]))?;
        }
    }
    Ok(())
}

/// How many automatic copies to leave there. All of them unless someone chose a number: nothing is deleted without being asked.
pub fn keep() -> Res<usize> {
    Ok(db::setting("s3_keep")?.parse().ok().filter(|n| *n > 0).unwrap_or(usize::MAX))
}

/// Deletes the oldest automatic backups of an app from the storage. The ones made by hand stay.
pub fn prune(app: &str) -> Res<()> {
    let (Some(at), keep) = (place(app)?, keep()?) else { return Ok(()) };
    if keep == usize::MAX {
        return Ok(());
    }
    for old in backups(app)?.iter().filter(|b| text(b, "name").ends_with("-auto.tar.gz")).skip(keep) {
        let name = text(old, "name");
        // The files first: without them it is no longer listed, so half a backup is never offered.
        let files = [Some(name.clone()), old["database"].as_str().map(String::from), (old["settings"] == true).then(|| settings_name(&name))];
        for file in files.into_iter().flatten() {
            output(apps::rclone(60, &["deletefile", &format!("{at}/{file}")]), None).map_err(|error| format!("The backup was made, but {name} could not be deleted from the storage: {error}"))?;
        }
    }
    Ok(())
}

/// A backup that is on the server. The one that had to be downloaded is deleted at the end: it is still in the storage.
pub struct Copy {
    app: String,
    pub file: String,
    temporary: bool,
}

impl Drop for Copy {
    fn drop(&mut self) {
        if self.temporary {
            let _ = apps::delete_backup(&self.app, &self.file);
        }
    }
}

pub fn fetch(app: &str, file: &str, log: &mut Log) -> Res<Copy> {
    if Path::new(&apps::backup_path(app, file)?).exists() {
        return Ok(Copy { app: app.into(), file: file.into(), temporary: false });
    }
    let found = find(app, file)?.ok_or("That backup no longer exists.")?;
    let from = place(app)?.ok_or("The backup storage is not set up.")?;
    // With another name, so that the cleaning of old automatic backups does not take it away meanwhile.
    let copy = Copy { app: app.into(), file: format!("stored-{}.tar.gz", random_hex()), temporary: true };
    let dir = data("backups").join(app);
    fs::create_dir_all(&dir).map_err(e)?;
    log.line("Downloading the backup from external storage…");
    let mut files = vec![(file.to_string(), copy.file.clone())];
    if !found["database"].is_null() {
        files.push((apps::dump_name(file), apps::dump_name(&copy.file)));
    }
    for (name, local) in files {
        log.exec(apps::rclone(7200, &["copyto", &format!("{from}/{name}"), &dir.join(local).to_string_lossy()]))?;
    }
    Ok(copy)
}

/// What to run to read one of its files.
pub fn read(app: &str, file: &str) -> Res<Command> {
    let path = apps::backup_path(app, file)?;
    match place(app)? {
        Some(from) if !Path::new(&path).exists() => Ok(apps::rclone(7200, &["cat", &format!("{from}/{file}")])),
        _ => Ok(cmd(7200, &["cat", &path])),
    }
}

// --- Web apps that are not here ----------------------------------------------

/// What is needed to create the app again. Its files and its database are in the rest of the backup.
pub fn settings(a: &App) -> Res<Value> {
    let mut app = serde_json::to_value(a).map_err(e)?;
    for key in ["id", "uid", "path", "hook_token", "repo_link", "staging_of"] {
        app.as_object_mut().map(|o| o.remove(key)); // of this server
    }
    Ok(json!({ "app": app,
        "crons": db::q("SELECT schedule, command FROM crons WHERE app_id=? ORDER BY id", [a.id])?,
        "workers": db::q("SELECT command, procs, auto_start, auto_restart, directory, stop_seconds, stop_signal FROM workers WHERE app_id=? ORDER BY id", [a.id])?,
        "nginx": nginx::load(a.id)? }))
}

fn saved_settings(app: &str, file: &str) -> Res<Value> {
    let name = settings_name(file);
    let local = data("backups").join(app).join(&name);
    let raw = match place(app)? {
        Some(from) if !local.exists() => output(apps::rclone(60, &["cat", "--retries", "1", &format!("{from}/{name}")]), None)?,
        _ => fs::read_to_string(local).map_err(e)?,
    };
    serde_json::from_str(&raw).map_err(|_| "The settings saved with this backup cannot be read.".into())
}

/// The app as its backup says. Whoever can write to the storage chooses this text, so it is checked like that of a request.
fn as_saved(name: &str, saved: &Value, body: &Value) -> Res<(App, App)> {
    let was: App = serde_json::from_value(saved["app"].clone()).map_err(|_| "The settings saved with this backup are not valid.")?;
    if !was.program.is_empty() {
        return Err("This was phpMyAdmin, which keeps nothing of its own: create it again.".into());
    }
    if was.kind == "php" && !php_installed().contains(&was.php.as_str()) {
        return Err(format!("This web app uses PHP {}, which this server does not have. Install it first, in PHP.", was.php));
    }
    let base = App { name: name.into(), kind: was.kind.clone(), hook_token: random_hex(), auth_user: was.auth_user.clone(), auth_hash: was.auth_hash.clone(),
        owner: Some(text(body, "owner")).filter(|o| !o.is_empty()).unwrap_or(users::DEFAULT.into()), uptime: 1, slow_seconds: 5, ..App::default() };
    let mut a = apps::merge(&base, &saved["app"])?;
    let allowed = |s: &str, more: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c));
    if !allowed(&a.auth_user, "._-") || !allowed(&a.auth_hash, "$./") {
        return Err("The settings saved with this backup are not valid.".into());
    }
    // Its certificate is not in the backup. With this one HTTPS answers until there is a real one.
    a.ssl = if was.ssl == "none" { "none" } else { "selfsigned" }.into();
    a.db_name.clear(); // linked once it exists
    if !waf::available() {
        a.waf = "off".into();
    }
    let domains = text(body, "domains");
    if !domains.trim().is_empty() {
        a.domains = domains;
        a.www.clear();
    }
    if db::one("SELECT 1 AS x FROM apps WHERE default_app=1", [])?.is_some() {
        a.default_app = 0;
    }
    apps::validate(&mut a)?;
    Ok((was, a))
}

/// `POST leftovers/{app}`: creates again an app that was deleted or that was on another server, from one of its backups.
pub fn recover(name: &str, body: &Value) -> Res<Value> {
    if App::get(name).is_ok() {
        return Err("That web app is on this server: restore it from its Backups.".into());
    }
    let file = text(body, "backup");
    let found = find(name, &file)?.ok_or("That backup no longer exists.")?;
    if found["settings"] != true {
        return Err("This backup is from a version of RunLocal that did not save the settings of the web app. Create a web app with the same name and restore it from its Backups.".into());
    }
    let saved = saved_settings(name, &file)?;
    let (was, mut a) = as_saved(name, &saved, body)?;
    let db = if found["database"].is_null() { String::new() } else { was.db_name.clone() };
    let mut there = false;
    if !db.is_empty() {
        there = database::db_exists(&db)?;
        if let Some(other) = db::one("SELECT name FROM apps WHERE db_name=?", [&db])? {
            return Err(format!("Its database, {db}, is now the one of {}. Unlink it there first.", text(&other, "name")));
        }
        if !there && database::db_user_exists(&db)? {
            return Err(format!("There is already a database user named \"{db}\". Delete it first, in Databases."));
        }
    }
    apps::insert(&mut a)?;
    let undo = move |a: &App| {
        let _ = apps::destroy(a);
        if !there && !a.db_name.is_empty() {
            let _ = database::drop_database(&a.db_name);
            let _ = database::drop_db_user(&a.db_name);
        }
    };
    let mut password = String::new();
    let mut prepare = || -> Res<()> {
        if a.ssl == "selfsigned" {
            apps::self_sign(&a)?;
        }
        apps::apply(&a)?;
        if !db.is_empty() {
            if !there {
                database::create_database(&db, "")?;
                a.db_name = db.clone(); // from here on, `undo` deletes it
                password = database::create_db_user(&db, &db)?;
            }
            a.db_name = db.clone();
            a.save()?;
        }
        Ok(())
    };
    if let Err(error) = prepare() {
        undo(&a);
        return Err(error);
    }
    start_job("restore", &format!("Bring back {name}"), &a.name.clone(), move |log| {
        let restored = (|| {
            if there {
                log.line(&format!("Database {} is still on this server. Backing it up first, in case you need what it has now:", a.db_name));
                apps::backup(&a, "before-restore", log)?;
            }
            let copy = fetch(&a.name, &file, log)?;
            apps::restore_file(&a, &a.name, &copy.file, log)
        })();
        if let Err(error) = restored {
            log.line("Rolling back what was created…");
            let _lock = CONFIG.lock();
            undo(&a);
            return Err(error);
        }
        // From here on the app is there: what fails is told, and not a reason to delete it.
        let mut problems: Vec<String> = Vec::new();
        let mut adapt = a.bash(include_str!("../scripts/copies/adapt-clone.sh"), &[&a.name])?;
        // A database that was still here keeps its users and passwords.
        adapt.envs([("RUNLOCAL_DB", if there { "" } else { &a.db_name }), ("RUNLOCAL_DB_PASS", &password)]);
        if log.exec(adapt).is_err() {
            problems.push(format!("Write the credentials of its database by hand: {0}, with the user {0}. Get a new password in Databases.", a.db_name));
        }
        if a.domains != was.domains {
            problems.extend(apps::change_domains(&was, &a, log).err());
        }
        problems.extend(tasks(&a, &saved));
        if let Err(error) = apps::after_release(&a) {
            problems.push(error);
        }
        if a.ssl != was.ssl {
            log.line("It has a self-signed certificate for now. When its domains lead to this server, get a new one in HTTPS.");
        }
        if a.waf != was.waf {
            log.line("It has no web firewall now: this system does not have it.");
        }
        if !a.repo.is_empty() {
            log.line("To deploy from Git, add its new deploy key and webhook to the repository: they are in Deployment.");
        }
        if problems.is_empty() { log.line("The web app is back."); Ok(()) } else { Err(format!("The web app is back, but this needs your attention:\n{}", problems.join("\n"))) }
    })
}

/// Its nginx configs, cron jobs and workers. Returns what could not be put back.
fn tasks(a: &App, saved: &Value) -> Vec<String> {
    let _lock = CONFIG.lock();
    let list = |key: &str| saved[key].as_array().cloned().unwrap_or_default();
    let mut problems = Vec::new();
    let mut configs = list("nginx");
    if let Err(error) = nginx::restore(a, &configs) {
        configs.iter_mut().for_each(|c| c["enabled"] = false.into());
        problems.push(format!("Its nginx configs are turned off: {error}"));
        problems.extend(nginx::restore(a, &configs).err());
    }
    for c in list("crons") {
        problems.extend(tasks::add_cron(&a.name, &c).err().map(|x| format!("Cron job \"{}\": {x}", text(&c, "command"))));
    }
    for w in list("workers") {
        problems.extend(tasks::add_worker(&a.name, &w).err().map(|x| format!("Worker \"{}\": {x}", text(&w, "command"))));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_is_listed_with_what_it_has() {
        let files = [("20260102-030000-auto.tar.gz", 5), ("20260102-030000-auto.sql.gz", 2), ("20260102-030000-auto.json", 1), ("20260103-030000-auto.tar.gz", 7), ("20260104-030000-auto.sql.gz", 9)];
        let list = group(&files.iter().map(|(n, s)| (n.to_string(), *s)).collect());
        assert_eq!(list.len(), 2); // the last one has no files yet
        assert!(list[0]["size"] == 7 && list[0]["database"].is_null() && list[0]["settings"] == false);
        assert!(list[1]["database"] == "20260102-030000-auto.sql.gz" && list[1]["database_size"] == 2 && list[1]["settings"] == true);
    }
}
