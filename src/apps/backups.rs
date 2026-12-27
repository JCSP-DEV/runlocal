//! Backups of a web app and their restoration, and what is left of the deleted ones.
use super::*;

/// Backups of apps that no longer exist.
pub fn leftovers() -> Res<Vec<Value>> {
    let apps: Vec<String> = App::all()?.into_iter().map(|a| a.name).collect();
    let mut list = vec![];
    for name in fs::read_dir(data("backups")).map_err(e)?.flatten().filter_map(|d| d.file_name().into_string().ok()) {
        if apps.contains(&name) || !valid_name(&name) {
            continue;
        }
        let files: Vec<_> = fs::read_dir(data("backups").join(&name)).map_err(e)?.flatten().filter_map(|f| f.metadata().ok()).collect();
        list.push(json!({ "name": name, "size": files.iter().map(|m| m.len()).sum::<u64>(), "backups": backups(&name)?.len(), "last": backups(&name)?.first().map(|b| text(b, "name")) }));
    }
    list.sort_by_key(|x| text(x, "name"));
    Ok(list)
}

pub fn delete_leftovers(name: &str, confirm: &str) -> Res<()> {
    if confirm != name {
        return Err("To delete them, type the exact name of the web app.".into());
    }
    if !leftovers()?.iter().any(|x| x["name"] == name) {
        return Err("There is nothing left of that web app, or it exists again.".into());
    }
    fs::remove_dir_all(data("backups").join(name)).map_err(e)
}

/// Each backup is NAME.tar.gz (files), NAME.sql.gz (database) and NAME.json (settings), kept apart on purpose: the app
/// takes part in writing the first one, the second one is loaded into the database and the third one is not for everyone.
pub fn backup_path(app: &str, file: &str) -> Res<String> {
    if !valid_name(app) || !(file.ends_with(".tar.gz") || file.ends_with(".sql.gz")) || !valid_path(file) || file.contains('/') {
        return Err("Invalid backup.".into());
    }
    Ok(format!("/var/lib/runlocal/backups/{app}/{file}"))
}

pub fn dump_name(file: &str) -> String {
    file.replace(".tar.gz", ".sql.gz")
}

pub fn backups(app: &str) -> Res<Vec<Value>> {
    backup_path(app, "x.tar.gz")?;
    let files = fs::read_dir(data("backups").join(app)).into_iter().flatten().flatten();
    Ok(storage::group(&files.filter_map(|f| Some((f.file_name().into_string().ok()?, f.metadata().ok()?.len()))).collect()))
}

/// Returns the name of the .tar.gz.
pub fn backup(a: &App, kind: &str, log: &mut Log) -> Res<String> {
    let dir = data("backups").join(&a.name);
    fs::create_dir_all(&dir).map_err(e)?;
    let file = format!("{}-{kind}.tar.gz", timestamp()?);
    let part = dir.join(format!("{file}.part"));
    let dump = dir.join(dump_name(&file));
    // Copies made as a safety net, or to clone, are always complete.
    let partial = kind == "manual" || kind == "auto";
    let result = (|| -> Res<()> {
        if !a.db_name.is_empty() && !db_exists(&a.db_name)? {
            log.line(&format!("WARNING: database {} no longer exists, so only the files are saved.", a.db_name));
        } else if !a.db_name.is_empty() {
            log.line(&format!("Dumping database {}…", a.db_name));
            crate::host::database::dump(&a.db_name, &if partial { a.backup_skip_tables.split_whitespace().collect::<Vec<_>>() } else { vec![] }, &dump)?;
        }
        log.line("Compressing files…");
        // tar runs as the app and writes to a file root has opened: as root, a symlink in place of
        // the folder would put someone else's files in the backup.
        let mut argv = vec!["bash", "-c", include_str!("../scripts/copies/archive.sh"), "runlocal"];
        if partial {
            argv.extend(a.backup_exclude.split_whitespace());
        }
        let mut tar = a.command(7200, &argv)?;
        let out = File::create(&part).map_err(e)?;
        log.exec_to(&mut tar, out).map_err(|x| format!("Could not archive the files. {x}"))?;
        fs::write(dir.join(storage::settings_name(&file)), storage::settings(a)?.to_string()).map_err(e)?;
        fs::rename(&part, dir.join(&file)).map_err(e)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(&dump);
        let _ = fs::remove_file(dir.join(storage::settings_name(&file)));
    }
    result?;
    log.line(&format!("Backup saved: {file}"));
    Ok(file)
}

pub fn rclone(seconds: u32, args: &[&str]) -> Command {
    let mut c = cmd(seconds, &["rclone", "--config", "/var/lib/runlocal/rclone.conf"]);
    c.args(args);
    c
}

pub fn start_backup(name: &str) -> Res<Value> {
    let a = App::get(name)?;
    start_job("backup", &format!("Backup of {name}"), name, move |log| {
        let file = backup(&a, "manual", log)?;
        storage::upload(&a.name, &file, log)
    })
}

/// Hours since the last automatic backup and the current hour. Cron asks four times a day.
pub fn backup_due(every: u32, age: Option<u64>, hour: u32) -> bool {
    let (every, night) = (every as u64, hour == 3);
    // Daily and weekly ones go at night, unless the server is always off at that time.
    age.is_none_or(|age| age >= every * 2 || (age + 1 >= every && (every < 24 || night)))
}

/// Apps whose automatic backups have stopped, for whatever reason, with the hours to wait before saying so.
pub fn late_backups() -> Res<Vec<(String, i64)>> {
    let mut late = Vec::new();
    for a in App::all()?.into_iter().filter(|a| a.backup_daily == 1) {
        match last_auto(&a)? {
            None => late.push((format!("There is no automatic backup of {} yet, and there should be", a.name), 12)),
            // At the latest it is made when the time has passed twice, and cron asks every six hours.
            Some((name, hours)) if hours > a.backup_every as u64 * 2 + 12 => late.push((format!("The last automatic backup of {} is from {}-{}-{}", a.name, &name[..4], &name[4..6], &name[6..8]), 0)),
            _ => {}
        }
    }
    Ok(late)
}

/// Name and hours since the last automatic backup.
fn last_auto(a: &App) -> Res<Option<(String, u64)>> {
    let last = backups(&a.name)?.into_iter().map(|b| text(&b, "name")).find(|n| n.ends_with("-auto.tar.gz") && n.is_ascii() && n.len() > 20);
    Ok(last.and_then(|n| {
        let age = fs::metadata(data("backups").join(&a.name).join(&n)).ok()?.modified().ok()?.elapsed().ok()?;
        Some((n, (age.as_secs() + 600) / 3600))
    }))
}

pub fn backup_all() -> Res<()> {
    let mut failed = Vec::new();
    let hour = run(&["date", "+%H"])?.trim().parse().unwrap_or(3);
    for a in App::all()?.into_iter().filter(|a| a.backup_daily == 1) {
        if !backup_due(a.backup_every, last_auto(&a)?.map(|(_, hours)| hours), hour) {
            continue;
        }
        // Of those that went well, only the last one is worth keeping in the list of jobs.
        let title = format!("Automatic backup of {}", a.name);
        forget_jobs("app=?1 AND title=?2 AND status='ok'", params![a.name, title])?;
        let result = logged_job("backup", &title, &a.name, |log| backup(&a, "auto", log).and_then(|file| storage::upload(&a.name, &file, log)).and_then(|_| storage::prune(&a.name)));
        if let Err(error) = result {
            eprintln!("{}: {error}", a.name);
            failed.push(format!("{}: {error}", a.name));
        }
        // Only automatic backups are pruned, and never the most recent one.
        let autos = backups(&a.name)?.into_iter().map(|b| text(&b, "name")).filter(|n| n.ends_with("-auto.tar.gz"));
        for old in autos.skip(a.backup_keep as usize) {
            delete_backup(&a.name, &old)?;
        }
    }
    if let Err(error) = crate::panel::backup::automatic(hour) {
        failed.push(format!("The copy of the panel: {error}"));
    }
    if failed.is_empty() { Ok(()) } else { Err(format!("Some backups failed.\n{}", failed.join("\n"))) }
}

pub fn delete_backup(name: &str, file: &str) -> Res<Value> {
    if !file.ends_with(".tar.gz") {
        return Err("Invalid backup.".into());
    }
    fs::remove_file(backup_path(name, file)?).map_err(e)?;
    let _ = fs::remove_file(backup_path(name, &dump_name(file))?);
    let _ = fs::remove_file(data("backups").join(name).join(storage::settings_name(file)));
    Ok(Value::Null)
}

/// `to` is another existing app that receives the backup and keeps its own credentials.
pub fn restore(name: &str, file: &str, to: &str) -> Res<Value> {
    let source = App::get(name)?;
    let a = if to.is_empty() { source.clone() } else { App::get(to)? };
    let other = a.id != source.id;
    let file = file.to_string();
    let found = storage::find(name, &file)?.ok_or("That backup no longer exists.")?;
    if other {
        if a.kind != source.kind || a.atomic == 1 || source.atomic == 1 {
            return Err("The other web app has to be of the same type, and neither can use zero-downtime releases. You can restore it as a new web app instead.".into());
        }
        if !found["database"].is_null() && (a.db_name.is_empty() || a.quick("cd \"$RUNLOCAL_PATH\" && { [ -f wp-config.php ] || [ -f .env ]; } || echo no", &[], None)?.trim() == "no") {
            return Err(format!("{} needs a linked database and its own wp-config.php or .env, or it would end up using the database of {name}. You can restore it as a new web app instead.", a.name));
        }
    }
    let title = if other { format!("Restore a backup of {name} on {}", a.name) } else { format!("Restore {name}") };
    start_job("restore", &title, &a.name.clone(), move |log| {
        let copy = storage::fetch(&source.name, &file, log)?;
        log.line("Backing up the current state first, in case you need to go back:");
        let saved = backup(&a, "before-restore", log)?;
        restore_file(&a, &source.name, &copy.file, log).and_then(|_| if other { change_domains(&source, &a, log) } else { Ok(()) })
            .inspect_err(|_| put_back(&a, &saved, log))?;
        after_release(&a)?;
        log.line("Restored.");
        Ok(())
    })
}

/// After a change that failed, with the copy made just before it.
pub fn put_back(a: &App, saved: &str, log: &mut Log) {
    log.line("It failed halfway: putting back what was there.");
    if let Err(error) = restore_file(a, &a.name, saved, log) {
        log.line(&format!("It could not be put back: {error}\nRestore {saved} from the Backups tab."));
    }
}

/// What backups and clones leave behind when RunLocal stops in the middle: nothing lists it and it takes up space.
/// A day later, because the automatic ones run in another process and can still be writing.
pub fn sweep_backups() {
    for file in fs::read_dir(data("backups")).into_iter().flatten().flatten().flat_map(|dir| fs::read_dir(dir.path())).flatten().flatten().map(|f| f.path()) {
        let old = fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > 86400);
        if old && unfinished(&file.to_string_lossy(), |other| Path::new(other).exists()) {
            let _ = fs::remove_file(file);
        }
    }
}

fn unfinished(file: &str, exists: impl Fn(&str) -> bool) -> bool {
    file.ends_with(".part") || file.ends_with("-clone.tar.gz") || file.strip_suffix(".sql.gz").or(file.strip_suffix(".json")).is_some_and(|base| !exists(&format!("{base}.tar.gz")))
}

pub fn restore_file(a: &App, from: &str, file: &str, log: &mut Log) -> Res<()> {
    log.line("Extracting…");
    // The app cannot read the backups folder, so it receives the file already open.
    let mut extract = a.command(7200, &["bash", "-c", "rm -rf tmp/restore; mkdir -p tmp/restore && tar -xzf - -C tmp/restore"])?;
    extract.stdin(File::open(backup_path(from, file)?).map_err(e)?);
    log.exec(extract)?;
    let dump = backup_path(from, &dump_name(file))?;
    if !Path::new(&dump).exists() {
        log.line("This backup has no database.");
    } else if a.db_name.is_empty() {
        log.line("WARNING: the backup contains a database, but this app has none linked, so it was not restored.");
    } else {
        log.line(&format!("Restoring database {}…", a.db_name));
        crate::host::database::restore(&a.db_name, &dump, log)?;
    }
    log.exec(a.bash(concat!(include_str!("../scripts/copies/relink.sh"), include_str!("../scripts/copies/restore.sh")), &["tmp/restore", &format!("{}-restored", timestamp()?), from, if from == a.name { "" } else { "keep-credentials" }])?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_backups_are_due_on_time() {
        assert!(backup_due(24, None, 15)); // the first one does not wait
        assert!(backup_due(24, Some(24), 3) && !backup_due(24, Some(12), 3) && !backup_due(24, Some(30), 9));
        assert!(backup_due(24, Some(48), 9)); // the server is off every night
        assert!(backup_due(6, Some(6), 9) && backup_due(12, Some(12), 15) && !backup_due(12, Some(6), 9));
        assert!(backup_due(168, Some(168), 3) && !backup_due(168, Some(144), 3));
    }

    #[test]
    fn only_unfinished_backups_are_swept() {
        let gone = |file| unfinished(file, |other| other == "/b/web/1-auto.tar.gz");
        assert!(gone("/b/web/1-auto.tar.gz.part") && gone("/b/web/2-auto.sql.gz") && gone("/b/web/2-auto.json") && gone("/b/web/3-clone.tar.gz"));
        assert!(!gone("/b/web/1-auto.tar.gz") && !gone("/b/web/1-auto.sql.gz") && !gone("/b/web/1-auto.json") && !gone("/b/web/4-final.tar.gz"));
    }
}
