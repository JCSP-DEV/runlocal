//! Tools of the Laravel apps: state, a fixed list of artisan commands and the .env file.
use crate::apps::{self, App};
use crate::db::Res;
use crate::system::*;
use serde_json::{json, Value};
use std::process::Command;

/// What the panel can run, with what it does. Anything else is for the terminal.
const COMMANDS: [(&str, &str, &str); 12] = [
    ("migrate", "migrate --force", "Applies the migrations that are pending to the database."),
    ("migrate-status", "migrate:status", "Lists the migrations and which ones have run."),
    ("optimize", "optimize", "Caches the configuration, routes and views. Run it after changing any of them."),
    ("optimize-clear", "optimize:clear", "Clears those caches."),
    ("cache-clear", "cache:clear", "Empties the cache of the application, including what your code keeps in it."),
    ("queue-restart", "queue:restart", "Queue workers finish their current job and start again with the new code."),
    ("queue-failed", "queue:failed", "Lists the jobs that failed."),
    ("queue-retry", "queue:retry all", "Puts the failed jobs back in the queue."),
    ("schedule-list", "schedule:list", "Lists the scheduled tasks and when each one runs next."),
    ("storage-link", "storage:link", "Makes the public files of storage reachable from the web."),
    ("down", "down --retry=60", "Laravel's maintenance mode: visitors get a 503 page."),
    ("up", "up", "Ends maintenance mode."),
];

pub fn is_laravel(a: &App) -> bool {
    a.kind == "php" && a.quick("cd \"$RUNLOCAL_PATH\" && [ -f artisan ] && [ -f bootstrap/app.php ]", &[], None).is_ok()
}

fn get(name: &str) -> Res<App> {
    let a = App::get(name)?;
    if is_laravel(&a) { Ok(a) } else { Err("There is no Laravel project in the folder of this web app.".into()) }
}

fn inside(a: &App, seconds: u32, argv: &[&str]) -> Res<Command> {
    let mut c = a.command(seconds, argv)?;
    c.current_dir(&a.path);
    Ok(c)
}

/// A project that does not start is part of the answer: its commands and its .env are what may fix it.
pub fn info(name: &str) -> Res<Value> {
    let a = get(name)?;
    let commands: Vec<Value> = COMMANDS.iter().map(|(id, command, what)| json!({ "id": id, "command": command, "what": what })).collect();
    let state = output(inside(&a, 60, &["php", "-r", &include_str!("../scripts/laravel/info.php")["<?php".len()..]])?, None).and_then(|out| {
        out.rsplit_once("\n@runlocal@").and_then(|(_, answer)| serde_json::from_str::<Value>(answer.lines().next().unwrap_or("")).ok())
            .ok_or("Laravel stopped before answering. Look at its log in storage/logs.".into())
    });
    Ok(json!({ "commands": commands, "error": state.as_ref().err(), "state": state.ok() }))
}

pub fn run_command(name: &str, id: &str) -> Res<Value> {
    let a = get(name)?;
    let (_, command, _) = COMMANDS.iter().find(|(x, ..)| *x == id).ok_or("That command is not on the list.")?;
    start_job("artisan", &format!("php artisan {command} on {name}"), name, move |log| {
        let mut argv = vec!["php", "artisan"];
        argv.extend(command.split(' '));
        argv.extend(["--no-ansi", "--no-interaction"]);
        log.exec(inside(&a, 1800, &argv)?)
    })
}

pub fn env(name: &str) -> Res<Value> {
    get(name)?.quick("cd \"$RUNLOCAL_PATH\"; [ ! -e .env ] || head -c 200000 .env", &[], None).map(Value::from)
}

pub fn set_env(name: &str, text: &str) -> Res<Value> {
    let a = get(name)?;
    if text.trim().is_empty() || text.len() > 200_000 {
        return Err("Write the settings of the app, up to 200,000 characters.".into());
    }
    let text = format!("{}\n", text.replace("\r\n", "\n").trim_end());
    output(inside(&a, 60, &["bash", "-c", include_str!("../scripts/laravel/env.sh"), "runlocal"])?, Some(text.as_bytes()))?;
    apps::after_release(&a)?; // the queue workers read it when they start
    Ok(Value::Null)
}
