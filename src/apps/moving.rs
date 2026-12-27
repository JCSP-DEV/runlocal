//! Moving a web app to another system user. The files are copied, and the originals stay until everything works.
use crate::host::addons;
use crate::apps::{self, App};
use crate::db::{self, e, text, Res};
use crate::system::*;
use crate::apps::tasks;
use crate::host::users;
use rusqlite::params;
use serde_json::Value;
use std::fs;
use std::process::{Command, Stdio};

/// The app as it will be with the other user.
fn placed(a: &App, owner: &str) -> Res<App> {
    if !users::is_shared(owner)? {
        return Err("Choose one of the system users of this server.".into());
    }
    if a.owner == owner {
        return Err(format!("It already belongs to {owner}."));
    }
    Ok(App { owner: owner.into(), uid: users::uid(owner)?, path: App::place(&a.name, owner), ..a.clone() })
}

fn check_free(new: &App) -> Res<()> {
    if [&new.path, &new.private()].iter().any(|p| fs::symlink_metadata(p).is_ok()) {
        return Err(format!("There is already something in {} or {}. Move it or delete it first.", new.path, new.private()));
    }
    Ok(())
}

/// `POST apps/{app}/owner`
pub fn start(name: &str, owner: &str) -> Res<Value> {
    let a = App::get(name)?;
    check_free(&placed(&a, owner)?)?;
    let (name, owner) = (name.to_string(), owner.to_string());
    start_job("move", &format!("Move {name} to {owner}"), &name.clone(), move |log| run_move(&name, &owner, log))
}

fn run_move(name: &str, owner: &str, log: &mut Log) -> Res<()> {
    let old = App::get(name)?; // it may have waited in the queue
    let new = placed(&old, owner)?;
    check_free(&new)?;
    let texts = Texts::load(&old)?;
    log.line("Backing up first:");
    apps::backup(&old, "before-move", log)?;
    let result = (|| {
        log.line("Copying the files. Until it ends, visitors see the maintenance page…");
        freeze(&old)?;
        copy(&old, &new, log)?;
        let _lock = CONFIG.lock();
        texts.change(|text| rewrite(&old, &new, text))?;
        // Settings may have changed meanwhile, and the user may have been deleted.
        let now = App::get(name)?;
        let new = App { maintenance: old.maintenance, deploy_script: rewrite(&old, &new, &now.deploy_script)?, ..placed(&now, owner)? };
        new.save()?;
        apps::apply(&new)
    })();
    if let Err(error) = result {
        log.line(&format!("ERROR: {error}\nPutting everything back as it was…"));
        let _lock = CONFIG.lock();
        let undone = (|| {
            addons::apply_redis(&App { redis: 0, ..new.clone() })?;
            texts.change(|text| Ok(text.into()))?;
            let back = App { owner: old.owner.clone(), uid: old.uid, path: old.path.clone(), maintenance: old.maintenance, deploy_script: old.deploy_script.clone(), ..App::get(name)? };
            back.save()?;
            apps::apply(&back)?;
            apps::delete_folders(&new)
        })();
        return Err(match undone {
            Ok(()) => format!("{error}\nThe web app has not been moved: it is as it was."),
            Err(worse) => format!("{error}\nIt could not be put back completely: {worse}\nIts files are still in {}.", old.path),
        });
    }
    log.line(&format!("{name} is now in {} and runs as {owner}.", new.path));
    if let Err(error) = clean(&old, log) {
        log.line(&format!("WARNING: what was left in {} could not be deleted: {error}", old.path));
    }
    log.line(&format!("Whoever signed in over SSH or SFTP as {} to work on it needs a key for {owner}.", old.owner));
    Ok(())
}

/// Nothing writes in the app while it is copied. It is saved, so if the server goes down halfway, turning
/// off the maintenance mode in the panel starts everything again.
fn freeze(a: &App) -> Res<()> {
    let _lock = CONFIG.lock();
    let closed = App { maintenance: 1, ..a.clone() };
    closed.save()?;
    apps::write_vhost(&closed)?;
    let _ = fs::remove_file(format!("/etc/cron.d/runlocal-{}", a.name));
    tasks::take_down_workers(a)?;
    addons::apply_redis(&App { redis: 0, ..a.clone() })
}

/// Each user only touches its own: one reads and the other one writes.
fn copy(old: &App, new: &App, log: &mut Log) -> Res<()> {
    apps::ensure_folders(new)?;
    // With zero-downtime releases, the app is a link to the live one.
    let live = old.quick("[ ! -L \"$RUNLOCAL_PATH\" ] || basename \"$(readlink \"$RUNLOCAL_PATH\")\"", &[], None)?;
    let live = live.trim();
    let mut from = old.bash(include_str!("../scripts/copies/move-out.sh"), &[live])?.stdout(Stdio::piped()).stderr(log.share()?).spawn().map_err(e)?;
    let mut into = new.bash(concat!(include_str!("../scripts/copies/relink.sh"), include_str!("../scripts/copies/move-in.sh")), &[live, &old.name])?;
    into.stdin(from.stdout.take().ok_or("The files could not be read.")?);
    let written = log.exec(into);
    if !from.wait().map_err(e)?.success() || written.is_err() {
        return Err("The files could not be copied. The reason is above.".into());
    }
    let mut paths = new.bash(include_str!("../scripts/copies/move-paths.sh"), &[&old.path])?;
    paths.args(expressions(old, new));
    log.exec(paths)
}

/// The absolute paths of the app that end where a name ends: webapps/one is not webapps/one-staging.
fn expressions(old: &App, new: &App) -> Vec<String> {
    let after = "([^A-Za-z0-9_.-]|$)";
    let plain = |path: &str| path.replace('.', "\\.");
    vec![format!("s#{}{after}#{}\\1#g", plain(&old.path), new.path),
        format!("s#{}/(shared|releases|redis|tmp){after}#{}/\\1\\2#g", plain(&old.private()), new.private())]
}

fn rewrite(old: &App, new: &App, text: &str) -> Res<String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let mut c = Command::new("sed");
    c.arg("-E").args(expressions(old, new).iter().flat_map(|x| ["-e", x]));
    output(c, Some(text.as_bytes()))
}

/// What people wrote about the app and can have its folder in it, as it was before the move.
struct Texts(Vec<(&'static str, i64, String)>);

impl Texts {
    fn load(a: &App) -> Res<Texts> {
        let mut all = Vec::new();
        for (table, column) in [("crons", "command"), ("workers", "command"), ("nginx_configs", "text")] {
            for row in db::q(&format!("SELECT id, {column} AS text FROM {table} WHERE app_id=?"), [a.id])? {
                all.push((table, row["id"].as_i64().unwrap_or(0), text(&row, "text")));
            }
        }
        Ok(Texts(all))
    }
    fn change(&self, to: impl Fn(&str) -> Res<String>) -> Res<()> {
        let changed = self.0.iter().map(|(table, id, text)| Ok((*table, *id, to(text)?))).collect::<Res<Vec<_>>>()?;
        db::transaction(|t| {
            for (table, id, text) in &changed {
                let column = if *table == "nginx_configs" { "text" } else { "command" };
                t.execute(&format!("UPDATE {table} SET {column}=? WHERE id=?"), params![text, id])?;
            }
            Ok(())
        })
    }
}

/// The originals. A user of an older version was only for this app, but its home can have more things: it becomes
/// one like the others, and whoever manages the server decides when to delete it.
fn clean(old: &App, log: &mut Log) -> Res<()> {
    let _lock = CONFIG.lock();
    if !old.has_own_user() {
        return apps::delete_folders(old);
    }
    db::exec("INSERT INTO system_users (name,uid) VALUES (?,?)", params![old.owner, old.uid])?;
    for path in [old.path.clone(), format!("{}/releases", old.home()), format!("{}/shared", old.home()), format!("{}/redis", old.home())] {
        apps::remove_in_home(&old.home(), &path)?;
    }
    log.line(&format!("Anything else that was in {} is still there. When you do not need it, delete {} in System users.", old.home(), old.owner));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_paths_of_the_app_change() {
        let old = App { name: "one".into(), owner: "runlocal".into(), path: App::place("one", "runlocal"), ..App::default() };
        let new = App { owner: "duo".into(), path: App::place("one", "duo"), ..old.clone() };
        let text = "cd /home/runlocal/webapps/one && php /home/runlocal/webapps/one/x /home/runlocal/webapps/one-staging /home/runlocal/.runlocal/one/shared/.env";
        assert_eq!(rewrite(&old, &new, text).unwrap(), "cd /home/duo/webapps/one && php /home/duo/webapps/one/x /home/runlocal/webapps/one-staging /home/duo/.runlocal/one/shared/.env");
        let old = App { owner: "one".into(), path: "/home/one/app".into(), ..old };
        assert_eq!(rewrite(&old, &new, "/home/one/app\n/home/one/apple /home/one/shared /home/one/notes").unwrap(), "/home/duo/webapps/one\n/home/one/apple /home/duo/.runlocal/one/shared /home/one/notes");
    }
}
