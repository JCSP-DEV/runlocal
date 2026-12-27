//! WordPress sites: updates, sign-in without a password and debug mode.
use crate::apps::{self, App};
use crate::db::Res;
use crate::system::*;
use serde_json::{json, Value};
use std::process::Command;

/// Copies made before updating that are kept.
const KEEP: usize = 3;

pub fn is_wordpress(a: &App) -> bool {
    a.kind == "php" && a.quick("cd \"$RUNLOCAL_PATH/$1\" && [ -f wp-load.php ] && [ -f wp-config.php ]", &[&a.public_path], None).is_ok()
}

fn get(name: &str) -> Res<App> {
    let a = App::get(name)?;
    if is_wordpress(&a) { Ok(a) } else { Err("There is no WordPress in the public folder of this web app.".into()) }
}

pub fn address(a: &App) -> String {
    format!("{}://{}", if a.ssl == "none" { "http" } else { "https" }, a.domains.split(' ').next().unwrap_or(""))
}

fn wp(a: &App, seconds: u32, args: &[&str]) -> Res<Command> {
    let mut argv = vec!["php", "-r", &include_str!("../scripts/wordpress/wp.php")["<?php".len()..], "--"];
    argv.extend(args);
    let mut c = a.command(seconds, &argv)?;
    c.current_dir(format!("{}/{}", a.path, a.public_path)).env("RUNLOCAL_URL", address(a));
    Ok(c)
}

fn ask(a: &App, args: &[&str]) -> Res<Value> {
    let out = output(wp(a, 60, args)?, None).map_err(|x| format!("WordPress does not start: {x}"))?;
    let answer = out.rsplit("\n@runlocal@").next().filter(|x| x.len() < out.len()).ok_or("WordPress stopped before answering. Look at its error log.")?;
    serde_json::from_str(answer.lines().next().unwrap_or("")).map_err(|_| "WordPress sent an unreadable answer.".into())
}

pub fn info(name: &str) -> Res<Value> {
    ask(&get(name)?, &["info"])
}

/// A link that signs in as that administrator. It works once and for one minute.
pub fn login(name: &str, user: i64) -> Res<Value> {
    let a = get(name)?;
    let file = ask(&a, &["login", &user.to_string()])?;
    Ok(json!({ "url": format!("{}/{}", address(&a), file.as_str().unwrap_or("")) }))
}

pub fn debug(name: &str, on: bool) -> Res<Value> {
    output(wp(&get(name)?, 20, &["debug", if on { "on" } else { "off" }])?, None).map(|_| Value::Null)
}

/// Without `items`, updates everything. If the site stops working, it goes back to how it was.
pub fn update(name: &str, body: &Value) -> Res<Value> {
    let a = get(name)?;
    let items: Vec<String> = body["items"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).map(String::from).collect();
    if items.iter().any(|i| i != "core" && !i.starts_with("plugin:") && !i.starts_with("theme:")) {
        return Err("Unknown item to update.".into());
    }
    start_job("wp-update", &format!("Update WordPress on {name}"), name, move |log| {
        let before = apps::answers(&a);
        let saved = apps::backup(&a, "before-update", log)?;
        log.line("Updating...");
        let mut args = vec!["update"];
        args.extend(items.iter().map(String::as_str));
        let updated = log.exec(wp(&a, 1800, &args)?);
        // In a new process, because this one has to use the new code.
        let works = log.exec(wp(&a, 600, &["database"])?).and_then(|_| ask(&a, &["check"]).map(|_| ()));
        apps::after_release(&a)?;
        if works.is_err() || (before && !apps::answers(&a)) {
            log.line("The site stopped working after the update: putting back what was there.");
            apps::restore_file(&a, &a.name, &saved, log)?;
            apps::after_release(&a)?;
            return Err("The update broke the site, so it was undone.".into());
        }
        for old in apps::backups(&a.name)?.iter().filter_map(|b| b["name"].as_str()).filter(|n| n.ends_with("-before-update.tar.gz")).skip(KEEP) {
            apps::delete_backup(&a.name, old)?;
        }
        updated.map_err(|_| "Some items were not updated: see above. The site is working.")?;
        log.line(&format!("Done. To undo it, restore {saved} from the Backups tab."));
        Ok(())
    })
}
