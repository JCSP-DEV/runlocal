//! Copying a staging app over its production app, or the other way round.
use crate::apps::{self, App};
use crate::db::{self, e, text, Res};
use crate::host::database::{self, db_exists};
use crate::system::*;
use serde_json::{json, Value};
use std::process::Stdio;

struct Plan {
    from: App,
    to: App,
    files: bool,
    keep: Vec<String>,
    database: bool,
    tables: Vec<String>,
}

fn production(staging: &App) -> Res<App> {
    let row = db::one("SELECT name FROM apps WHERE id=?", [staging.staging_of])?.ok_or("This web app is not a clone of another one, or the original no longer exists.")?;
    App::get(&text(&row, "name"))
}

fn tables(database: &str) -> Res<Vec<String>> {
    if database.is_empty() || !db_exists(database)? {
        return Ok(vec![]);
    }
    database::tables(database)
}

pub fn info(name: &str) -> Res<Value> {
    let staging = App::get(name)?;
    Ok(json!({ "production": production(&staging)?.name, "tables": tables(&staging.db_name)? }))
}

pub fn sync(name: &str, body: &Value) -> Res<Value> {
    let staging = App::get(name)?;
    let live = production(&staging)?;
    let (from, to) = match text(body, "direction").as_str() {
        "push" => (staging, live),
        "pull" => (live, staging),
        _ => return Err("Choose a direction: push or pull.".into()),
    };
    let on = |key: &str| body[key].as_bool().unwrap_or(false);
    let list = |key: &str| text(body, key).split([' ', ',', '\n']).filter(|x| !x.is_empty()).map(|x| x.trim_matches('/').to_string()).collect::<Vec<_>>();
    let plan = Plan { files: on("files"), keep: list("keep"), database: on("database"), tables: list("tables"), from, to };
    if !plan.files && !plan.database {
        return Err("Choose what to copy: files, database or both.".into());
    }
    if plan.files && (plan.from.atomic == 1 || plan.to.atomic == 1) {
        return Err("Files cannot be copied when one of the two web apps uses zero-downtime releases: deploy with Git instead. The database can.".into());
    }
    if let Some(bad) = plan.keep.iter().find(|p| p.is_empty() || !apps::valid_path(p)) {
        return Err(format!("Invalid path to keep: {bad}"));
    }
    if plan.database {
        let existing = tables(&plan.from.db_name)?;
        if existing.is_empty() || plan.to.db_name.is_empty() || !db_exists(&plan.to.db_name)? {
            return Err("Both web apps need a linked database to copy it.".into());
        }
        if let Some(bad) = plan.tables.iter().find(|t| !existing.contains(t)) {
            return Err(format!("There is no table called {bad} in {}.", plan.from.db_name));
        }
    }
    start_job("sync", &format!("Copy {} to {}", plan.from.name, plan.to.name), &plan.to.name.clone(), move |log| {
        log.line(&format!("Backing up {} first:", plan.to.name));
        let saved = apps::backup(&plan.to, "before-sync", log)?;
        copy(&plan, log).inspect_err(|_| apps::put_back(&plan.to, &saved, log))?;
        apps::after_release(&plan.to)?;
        log.line(&format!("Done. To undo it, restore {saved} from the Backups tab."));
        Ok(())
    })
}

fn copy(plan: &Plan, log: &mut Log) -> Res<()> {
    let (from, to) = (&plan.from, &plan.to);
    if plan.files {
        log.line("Copying files...");
        // Each side works as its own user, so a link in one cannot take the other out of its folder.
        let mut read = from.command(7200, &["tar", "--warning=no-file-changed", "-cf", "-", "-C", &from.path, "."])?;
        let mut reader = read.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(e)?;
        let args: Vec<&str> = std::iter::once(&from.name).chain(&plan.keep).map(String::as_str).collect();
        let mut write = to.bash(concat!(include_str!("../scripts/copies/relink.sh"), include_str!("../scripts/copies/sync.sh")), &args)?;
        write.stdin(reader.stdout.take().ok_or("tar has no output")?);
        let written = log.exec(write);
        let read = reader.wait().map_err(e)?;
        written?;
        if !matches!(read.code(), Some(0 | 1)) { // 1: a file changed while being read
            return Err(format!("Could not read all the files of {}.", from.name));
        }
    }
    if plan.database {
        log.line(&format!("Copying {}...", if plan.tables.is_empty() { "the whole database".into() } else { format!("tables {}", plan.tables.join(", ")) }));
        database::copy(&from.db_name, &to.db_name, &plan.tables, log)?;
        apps::change_domains(from, to, log)?;
    }
    Ok(())
}
