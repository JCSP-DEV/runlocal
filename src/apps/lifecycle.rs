//! Creating, changing, cloning and deleting web apps.
use super::*;

pub fn create(body: &Value) -> Res<Value> {
    let kind = text(body, "type");
    let (wordpress, laravel) = (kind == "wordpress", kind == "laravel");
    let phpmyadmin = kind == "phpmyadmin";
    let program = ["node", "python"].contains(&kind.as_str()).then(|| kind.clone());
    let mut a = App {
        name: text(body, "name"), domains: text(body, "domains"), public_path: text(body, "public_path"), php: Some(text(body, "php")).filter(|v| !v.is_empty()).or_else(php::cli).unwrap_or_default(),
        owner: Some(text(body, "owner")).filter(|o| !o.is_empty()).unwrap_or(users::DEFAULT.into()),
        kind: if wordpress || laravel { "php".into() } else if program.is_some() { "proxy".into() } else { kind }, port: body["port"].as_u64().and_then(|p| p.try_into().ok()).unwrap_or(0),
        memory_mb: 256, upload_mb: 64, max_seconds: 60, max_children: 10, backup_keep: 7, backup_every: 24, uptime: 1, slow_seconds: 5, disable_functions: php::DISABLED.into(), php_ini: php::NEW_APP.into(), php_pm: "ondemand".into(), max_requests: 500,
        ssl: "none".into(), waf: "off".into(), waf_level: 1, waf_app: if wordpress { "wordpress".into() } else { String::new() }, branch: "main".into(), hook_token: random_hex(), ..App::default()
    };
    if laravel {
        a.public_path = "public".into();
        a.repo = text(body, "repo").trim().into();
        a.shared = ".env storage".into();
        if !text(body, "branch").is_empty() {
            a.branch = text(body, "branch");
        }
        if !a.repo.is_empty() {
            a.deploy_script = LARAVEL_DEPLOY.into();
        }
    }
    if wordpress && engine()? == Engine::Postgres {
        return Err("WordPress only works with MySQL or MariaDB, and this server has PostgreSQL. Create it on another server.".into());
    }
    if phpmyadmin {
        phpmyadmin::prepare(&mut a, body)?;
    }
    if let Some(program) = &program {
        programs::prepare(&mut a, program, body)?;
    }
    validate(&mut a)?;
    let wp = json!({ "title": text(body, "wp_title"), "user": text(body, "wp_user"), "email": text(body, "wp_email"), "password": text(body, "wp_password") });
    if laravel {
        free_database(&a)?;
    }
    if wordpress {
        if text(&wp, "title").is_empty() || text(&wp, "user").is_empty() || !text(&wp, "email").contains('@') || text(&wp, "password").len() < 10 {
            return Err("WordPress needs a title, a username, an email and a password of at least 10 characters.".into());
        }
        free_database(&a)?;
    }
    insert(&mut a)?;
    let setup = apply(&a).and_then(|_| {
        let file = if a.kind == "php" { "index.php" } else { "index.html" };
        if a.kind == "proxy" || wordpress || laravel || phpmyadmin {
            return Ok(());
        }
        a.quick("cd \"$RUNLOCAL_PATH\"; mkdir -p \"./$1\"; [ -n \"$(ls -A \"./$1\")\" ] || cat > \"./$1/$2\"", &[&a.public_path, file], Some(PLACEHOLDER)).map(|_| ())
    });
    if let Err(error) = setup {
        let _ = destroy(&a);
        return Err(error);
    }
    if laravel {
        return start_laravel(a, body);
    }
    if phpmyadmin {
        return phpmyadmin::start(a);
    }
    if let Some(program) = &program {
        return programs::start(&a, program, body);
    }
    if !wordpress {
        return Ok(json!({ "name": a.name }));
    }
    let db = a.name.replace('-', "_");
    let created = create_database(&db, "").and_then(|_| create_db_user(&db, &db).inspect_err(|_| { let _ = drop_database(&db); }));
    let password = created.inspect_err(|_| { let _ = destroy(&a); })?;
    let title = format!("Install WordPress on {}", a.name);
    start_job("wordpress", &title, &a.name.clone(), move |log| {
        install_wordpress(&a, wp, password, log).inspect_err(|_| {
            log.line("Rolling back what was created…");
            let _lock = CONFIG.lock();
            let name = a.name.replace('-', "_");
            let _ = drop_database(&name);
            let _ = drop_db_user(&name);
            let _ = destroy(&a);
        })
    })
}

fn free_database(a: &App) -> Res<String> {
    let name = a.name.replace('-', "_");
    if db_exists(&name)? || db_user_exists(&name)? {
        return Err(format!("There is already a database or database user named \"{name}\"."));
    }
    Ok(name)
}

/// For an app that already has its repository: when its first installation failed (a private repository
/// needs the deploy key, which does not exist until the app does) or it was created as plain PHP.
pub fn setup_laravel(name: &str, body: &Value) -> Res<Value> {
    let mut a = App::get(name)?;
    if a.kind != "php" || a.repo.is_empty() {
        return Err("This needs a PHP app with a Git repository.".into());
    }
    if a.atomic == 1 || !a.db_name.is_empty() {
        return Err("This only works on an app without a linked database and without zero-downtime releases. You can turn those on afterwards.".into());
    }
    free_database(&a)?;
    let old = a.clone();
    a.public_path = "public".into();
    if a.shared.is_empty() {
        a.shared = ".env storage".into();
    }
    if a.deploy_script.trim().is_empty() {
        a.deploy_script = LARAVEL_DEPLOY.into();
    }
    commit(&old, &a)?;
    start_laravel(a, body)
}

fn start_laravel(a: App, body: &Value) -> Res<Value> {
    let (scheduler, queue) = (body["scheduler"].as_bool().unwrap_or(true), body["queue"].as_bool().unwrap_or(false));
    start_job("laravel", &format!("Install Laravel on {}", a.name), &a.name.clone(), move |log| {
        let db = free_database(&a)?;
        let result = install_laravel(&a, &db, scheduler, queue, log);
        if result.is_err() {
            log.line("Rolling back what was created…");
            let _lock = CONFIG.lock();
            let _ = db::exec("UPDATE apps SET db_name='' WHERE id=?", [a.id]);
            let _ = drop_database(&db);
            let _ = drop_db_user(&db);
            if a.repo.is_empty() {
                let _ = destroy(&a);
            } else {
                log.line("The web app is still there. If the repository is private, add the deploy key shown in Deployment to it and press “Set up Laravel” there.");
            }
        }
        result
    })
}

fn install_laravel(a: &App, db: &str, scheduler: bool, queue: bool, log: &mut Log) -> Res<()> {
    create_database(db, "")?;
    let password = create_db_user(db, db)?;
    if a.repo.is_empty() {
        log.line("Downloading Laravel…");
        log.exec(a.bash("set -e; rm -rf \"$RUNLOCAL_PATH\"; composer create-project --no-install --no-scripts --no-interaction --prefer-dist laravel/laravel \"$RUNLOCAL_PATH\"", &[])?)?;
    } else {
        log.exec(a.bash(include_str!("../scripts/deploy/deploy.sh"), &[&a.repo, &a.branch, "0"])?)?;
    }
    let scheme = if a.ssl == "none" { "http" } else { "https" };
    let mut setup = a.bash(include_str!("../scripts/laravel/install.sh"), &[&format!("{scheme}://{}", a.domains.split(' ').next().unwrap_or(""))])?;
    setup.env("RUNLOCAL_DB_ENGINE", engine()?.id()).env("RUNLOCAL_DB", db).env("RUNLOCAL_DB_PASS", password);
    log.exec(setup)?;
    let _lock = CONFIG.lock();
    db::exec("UPDATE apps SET db_name=? WHERE id=?", params![db, a.id])?;
    if scheduler {
        add_cron(&a.name, &json!({ "schedule": "* * * * *", "command": "php artisan schedule:run" }))?;
    }
    if queue {
        add_worker(&a.name, &json!({ "command": "exec php artisan queue:work --sleep=3 --tries=3 --max-time=3600", "procs": 1 }))?;
    }
    after_release(a)?;
    log.line("Laravel is ready.");
    Ok(())
}

/// The configuration files as they are now, to understand what the options above produce.
pub fn config(name: &str) -> Res<Value> {
    let a = App::get(name)?;
    let read = |path: String| fs::read_to_string(path).unwrap_or_default();
    Ok(json!({
        "nginx": read(format!("/etc/nginx/sites-enabled/runlocal-{name}.conf")),
        "php": if a.kind == "php" { read(format!("/etc/php/{}/fpm/pool.d/runlocal-{name}.conf", a.php)) } else { String::new() },
    }))
}

pub fn insert(a: &mut App) -> Res<()> {
    if !users::is_shared(&a.owner)? {
        return Err("Choose one of the system users of this server.".into());
    }
    if db::one("SELECT 1 AS x FROM apps WHERE name=?", [&a.name])?.is_some() {
        return Err("There is already a web app with that name. Choose another one.".into());
    }
    (a.uid, a.path) = (users::uid(&a.owner)?, App::place(&a.name, &a.owner));
    if [&a.path, &a.private()].iter().any(|p| fs::symlink_metadata(p).is_ok()) {
        return Err(format!("There is already something in {} or {}. Move it or choose another name.", a.path, a.private()));
    }
    a.id = db::exec("INSERT INTO apps (name,uid,type,domains,hook_token,owner,path) VALUES (?,?,?,?,?,?,?)",
        params![a.name, a.uid, a.kind, a.domains, a.hook_token, a.owner, a.path])?;
    a.save()
}

fn install_wordpress(a: &App, mut wp: Value, password: String, log: &mut Log) -> Res<()> {
    let name = a.name.replace('-', "_");
    wp["db_pass"] = password.into();
    wp["db"] = name.clone().into();
    wp["db_user"] = name.clone().into();
    wp["domain"] = a.domains.split(' ').next().unwrap_or("").into();
    log.line("Downloading WordPress…");
    log.exec(a.bash("set -eo pipefail; rm -rf tmp/wp; mkdir -p tmp/wp
        curl -fsSL --retry 3 https://wordpress.org/latest.tar.gz | tar -xz -C tmp/wp --strip-components=1", &[])?)?;
    let mut install = a.command(300, &["php", "-r", &include_str!("../scripts/wordpress/install.php")["<?php".len()..]])?;
    install.current_dir(format!("{}/tmp/wp", a.private()));
    log.line(output(install, Some(wp.to_string().as_bytes()))?.trim());
    log.exec(a.bash("rm -rf \"$RUNLOCAL_PATH\" && mv tmp/wp \"$RUNLOCAL_PATH\"", &[])?)?;
    let _lock = CONFIG.lock(); // whoever saves the app meanwhile writes all of its fields
    db::exec("UPDATE apps SET db_name=? WHERE id=?", params![name, a.id])?;
    // wp-cron run by the system: on time and without slowing down visitors.
    db::exec("INSERT INTO crons (app_id,schedule,command) VALUES (?,?,?)", params![a.id, "*/5 * * * *", "php wp-cron.php"])?;
    apply_crons(a)?;
    log.line("WordPress is ready.");
    Ok(())
}

/// The app as it would be with these changes.
pub fn merge(old: &App, body: &Value) -> Res<App> {
    let mut merged = serde_json::to_value(old).map_err(e)?;
    for key in EDITABLE {
        if let Some(value) = body.get(key) {
            merged[key] = if let Some(b) = value.as_bool() { (b as u8).into() } else { value.clone() };
        }
    }
    serde_json::from_value(merged).map_err(|_| "One of the values is not of the expected type.".into())
}

pub fn patch(name: &str, body: &Value) -> Res<Value> {
    let old = App::get(name)?;
    let mut new = merge(&old, body)?;
    if let Some(user) = body["auth_user"].as_str() {
        set_visitor_password(&mut new, user, &text(body, "auth_password"))?;
    }
    validate(&mut new)?;
    if new.deploy_script != old.deploy_script {
        // A typo shows up now and not halfway through a deployment.
        if let Some(problem) = check::shell(&new, &new.deploy_script)? {
            return Err(format!("Deploy script not saved. {problem}"));
        }
    }
    if new.ssl == "selfsigned" && new.domains != old.domains {
        self_sign(&new)?;
    }
    if new.repo != old.repo {
        new.repo_link.clear();
    }
    commit(&old, &new)?;
    if new.port != old.port || new.php != old.php {
        tasks::restart_workers(&new)?; // they got both when they started
    }
    if new.repo != old.repo {
        git::disconnect(&old);
    }
    Ok(json!({ "warning": (new.ssl == "letsencrypt" && new.domains != old.domains)
        .then_some("The domains have changed: reissue the certificate so it covers all of them.") }))
}

pub fn delete(name: &str, body: &Value) -> Res<Value> {
    let a = App::get(name)?;
    if text(body, "confirm") != a.name {
        return Err("To delete the app, type its exact name.".into());
    }
    let keep = body["backup"].as_bool().unwrap_or(true);
    start_job("delete", &format!("Delete {}", a.name), "", move |log| {
        // Asked twice, the second time could find a new app with that name (SQLite also gives it the same id).
        let a = App::get(&a.name).ok().filter(|now| now.hook_token == a.hook_token).ok_or("That app no longer exists.")?;
        if keep {
            log.line("Saving a final backup…");
            backup(&a, "final", log)?;
        }
        git::disconnect(&a);
        let _lock = CONFIG.lock();
        destroy(&a)?;
        log.line("App deleted. Its database, if it had one, has been kept.");
        Ok(())
    })
}

/// Deletes the app's folders; backups and the database are kept. Can be repeated if it stops halfway.
pub fn destroy(a: &App) -> Res<()> {
    for w in db::q("SELECT id FROM workers WHERE app_id=?", [a.id])? {
        remove_worker(w["id"].as_i64().unwrap_or(0))?;
    }
    for c in db::q("SELECT id FROM crons WHERE app_id=?", [a.id])? {
        let _ = fs::remove_file(format!("/etc/runlocal/scripts/cron-{}.sh", c["id"]));
    }
    for path in [format!("/etc/cron.d/runlocal-{}", a.name), format!("/etc/nginx/sites-enabled/runlocal-{}.conf", a.name),
        format!("/etc/nginx/runlocal/{}.htpasswd", a.name), format!("/etc/runlocal/scripts/deploy-{}.sh", a.id),
        format!("/var/lib/runlocal/ssl/{}.crt", a.name), format!("/var/lib/runlocal/ssl/{}.key", a.name),
        format!("/var/lib/runlocal/ssl/{}.custom.crt", a.name), format!("/var/lib/runlocal/ssl/{}.custom.key", a.name)] {
        let _ = fs::remove_file(path);
    }
    addons::apply_redis(&App { redis: 0, ..a.clone() })?;
    reload_service("nginx")?;
    for v in php_installed() {
        if fs::remove_file(format!("/etc/php/{v}/fpm/pool.d/runlocal-{}.conf", a.name)).is_ok() {
            reload_service(&format!("php{v}-fpm"))?;
        }
    }
    if a.ssl == "letsencrypt" {
        let _ = run(&["certbot", "delete", "--non-interactive", "--cert-name", &a.name]);
    }
    if a.has_own_user() {
        users::remove(&a.owner, a.uid)?;
    } else {
        delete_folders(a)?;
    }
    // Both are in folders of root, and remove_dir_all does not follow symlinks.
    for dir in [a.logs(), format!("/var/cache/runlocal/{}", a.name)] {
        if Path::new(&dir).exists() {
            fs::remove_dir_all(&dir).map_err(e)?;
        }
    }
    // SQLite can give this id to the next app.
    db::exec("UPDATE apps SET staging_of=0 WHERE staging_of=?", [a.id])?;
    db::exec("DELETE FROM apps WHERE id=?", [a.id]).map(|_| ())
}

/// The user keeps its other apps, so only this one's folders and what is running in them.
/// shortcut: a process that has left the app's folder stays; give each app a cgroup if that matters.
pub fn delete_folders(a: &App) -> Res<()> {
    let mut c = a.command(60, &["bash", "-c", "real() { echo \"$(realpath -m \"${1%/*}\")/${1##*/}\"; }; path=$(real \"$RUNLOCAL_PATH\") private=$(real \"$RUNLOCAL_PRIVATE\")
        for p in /proc/[0-9]*; do
          case \"$(readlink \"$p/cwd\" 2>/dev/null)/\" in \"$path\"/*|\"$private\"/*) kill -KILL \"${p#/proc/}\" ;; esac
        done; true"])?;
    c.current_dir("/");
    output(c, None)?;
    remove_in_home(&a.home(), &a.path)?;
    remove_in_home(&a.home(), &a.private())
}

/// Root has to do it, because the folder can hold files of others. The user could swap a folder on the way for a link
/// to someone else's at any time, so it is opened first, and what was opened has to be in its place.
pub fn remove_in_home(home: &str, path: &str) -> Res<()> {
    let (parent, name) = path.rsplit_once('/').ok_or("Invalid path.")?;
    let expected = fs::canonicalize(home).map_err(e)?.join(parent.strip_prefix(home).ok_or("Invalid path.")?.trim_start_matches('/'));
    let folder = match fs::File::open(parent) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        folder => folder.map_err(e)?,
    };
    let opened = format!("/proc/self/fd/{}", folder.as_raw_fd());
    if fs::read_link(&opened).map_err(e)? != expected {
        return Err(format!("{parent} is a link to another place, so nothing in it has been deleted. Remove the link and delete the web app again."));
    }
    let target = format!("{opened}/{name}");
    if fs::symlink_metadata(&target).is_err() {
        return Ok(());
    }
    fs::remove_dir_all(target).map_err(e) // does not follow links
}

/// The user and password that every visitor needs. Without a password it keeps the one it had.
pub fn set_visitor_password(a: &mut App, user: &str, password: &str) -> Res<()> {
    a.auth_user = user.into();
    if user.is_empty() {
        a.auth_hash.clear();
    } else if !user.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return Err("Invalid access username: use letters, numbers, dots, hyphens and underscores.".into());
    } else if !password.is_empty() && !password.contains('\n') {
        a.auth_hash = output(cmd(10, &["openssl", "passwd", "-6", "-stdin"]), Some(password.as_bytes()))?.trim().into();
    } else if a.auth_hash.is_empty() {
        return Err("Enter an access password.".into());
    }
    Ok(())
}

/// Copies a whole app (and its database) into a new one: the classic staging environment. With `backup`,
/// it takes that backup of the app instead of its current state.
pub fn clone(name: &str, body: &Value) -> Res<Value> {
    let source = App::get(name)?;
    let saved = text(body, "backup");
    if !saved.is_empty() && storage::find(name, &saved)?.is_none() {
        return Err("That backup no longer exists.".into());
    }
    let port = if source.kind == "proxy" { body["port"].as_u64().and_then(|p| p.try_into().ok()).unwrap_or(0) } else { 0 };
    if source.kind == "proxy" && port == source.port {
        return Err("Choose another port: with the same one, the clone would show the original app.".into());
    }
    let mut owner = text(body, "owner");
    if owner.is_empty() {
        owner = if users::is_shared(&source.owner)? { source.owner.clone() } else { users::DEFAULT.into() };
    }
    let mut a = App { id: 0, owner, name: text(body, "name"), domains: text(body, "domains"), ssl: "none".into(), force_https: 0, port,
        hook_token: random_hex(), db_name: String::new(), backup_daily: 0,
        staging_of: source.id, repo_link: String::new(), www: String::new(), hsts: 0, maintenance: 0, default_app: 0, ..source.clone() };
    let hide = text(body, "hide_user");
    if !hide.is_empty() {
        // In the panel and not in the files, so copying it to the live site does not take this along.
        a.auth_hash.clear();
        set_visitor_password(&mut a, &hide, &text(body, "hide_password"))?;
        a.headers = a.headers.lines().filter(|l| !l.to_lowercase().starts_with("x-robots-tag:")).chain(["X-Robots-Tag: noindex, nofollow"]).collect::<Vec<_>>().join("\n");
    }
    validate(&mut a)?;
    let db = a.name.replace('-', "_");
    let has_db = !source.db_name.is_empty();
    if has_db && (db_exists(&db)? || db_user_exists(&db)?) {
        return Err(format!("There is already a database or database user named \"{db}\"."));
    }
    insert(&mut a)?;
    let mut password = String::new();
    let mut copied = true;
    let setup = apply(&a).and_then(|_| {
        copied = nginx::copy(&source, &a)?;
        if has_db {
            create_like(&db, &source.db_name)?;
            password = create_db_user(&db, &db)?;
            a.db_name = db.clone();
            a.save()?;
        }
        Ok(())
    });
    if let Err(error) = setup {
        let _ = destroy(&a);
        return Err(error);
    }
    start_job("clone", &format!("Clone {} to {}", source.name, a.name), &a.name.clone(), move |log| {
        let copy = storage::fetch(&source.name, &if saved.is_empty() { backup(&source, "clone", log)? } else { saved.clone() }, log)?;
        let result = restore_file(&a, &source.name, &copy.file, log).and_then(|_| {
            let mut c = a.bash(include_str!("../scripts/copies/adapt-clone.sh"), &[&source.name])?;
            c.envs([("RUNLOCAL_DB", &a.db_name), ("RUNLOCAL_DB_PASS", &password)]);
            log.exec(c)?;
            change_domains(&source, &a, log)
        });
        if saved.is_empty() {
            delete_backup(&source.name, &copy.file)?;
        }
        result?;
        if !copied {
            log.line("Its nginx configs clash with those of the original, so they were copied turned off.");
        }
        log.line("Clone ready. Cron jobs and workers are not copied, so nothing runs twice.");
        if a.kind == "proxy" {
            log.line("Add the worker that starts its program in Supervisor: until then the clone does not answer.");
        }
        Ok(())
    })
}

/// WordPress keeps its own address inside the content, so a copy has to be rewritten for its new domain.
pub fn change_domains(from: &App, to: &App, log: &mut Log) -> Res<()> {
    if to.kind != "php" || to.db_name.is_empty() || to.quick("[ -f \"$RUNLOCAL_PATH/wp-config.php\" ] && echo yes || true", &[], None)?.trim() != "yes" {
        return Ok(());
    }
    let address = format!("{}://{}", if to.ssl == "none" { "http" } else { "https" }, to.domains.split(' ').next().unwrap_or(""));
    let mut argv = vec!["php", "-r", &include_str!("../scripts/wordpress/replace.php")["<?php".len()..], "--", &address];
    argv.extend(from.domains.split(' ').filter(|d| !d.starts_with("*.")));
    let mut c = to.command(3600, &argv)?;
    c.current_dir(&to.path);
    log.exec(c)
}

pub fn purge_cache(name: &str) -> Res<Value> {
    let a = App::get(name)?;
    let dir = format!("/var/cache/runlocal/{}", a.name);
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        fs::remove_dir_all(entry.path()).map_err(e)?;
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_as_root_does_not_follow_links() {
        let base = std::env::temp_dir().join(format!("runlocal-remove-{}", std::process::id()));
        let at = |p: &str| base.join(p).to_string_lossy().into_owned();
        for dir in ["me/webapps/a/x", "me/webapps/b", "other/a"] {
            fs::create_dir_all(at(dir)).unwrap();
        }
        std::os::unix::fs::symlink(at("other/a"), at("me/webapps/a/link")).unwrap();
        std::os::unix::fs::symlink(at("other"), at("me/evil")).unwrap();
        std::os::unix::fs::symlink(at("other/a"), at("me/webapps/release")).unwrap();
        assert!(remove_in_home(&at("me"), &at("me/evil/a")).is_err());
        for gone in ["me/webapps/a", "me/webapps/release", "me/webapps/a", "me/none/a"] {
            remove_in_home(&at("me"), &at(gone)).unwrap();
        }
        assert!(Path::new(&at("other/a")).exists() && Path::new(&at("me/webapps/b")).exists() && !Path::new(&at("me/webapps/a")).exists() && fs::symlink_metadata(at("me/webapps/release")).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}
