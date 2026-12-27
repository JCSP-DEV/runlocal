//! Deployments, releases and going back to a previous one.
use super::*;

pub fn deploy(name: &str, force: bool) -> Res<Value> {
    let a = App::get(name)?;
    if a.repo.is_empty() {
        return Err("No repository is configured. Set one before deploying.".into());
    }
    // A burst of pushes needs only one queued deployment.
    if let Some(waiting) = db::one("SELECT id FROM jobs WHERE app=? AND kind='deploy' AND status='queued'", [name])? {
        return Ok(json!({ "job": waiting["id"] }));
    }
    start_job("deploy", &format!("Deploy {name}"), name, move |log| {
        let a = App::get(&a.name)?; // it may have waited in the queue: read the current data
        let script = write_script(&a, &format!("deploy-{}", a.id), &a.deploy_script)?;
        let run_script = |log: &mut Log, dir: String| -> Res<()> {
            if a.deploy_script.trim().is_empty() { return Ok(()); }
            log.line("--- Deployment script ---");
            let mut c = a.command(1800, &["bash", "-eo", "pipefail", &script])?;
            let commit = a.quick("git -C \"$1\" rev-parse HEAD", &[&dir], None)?;
            c.env("RUNLOCAL_DIR", dir).env("RUNLOCAL_BRANCH", &a.branch).env("RUNLOCAL_COMMIT", commit.trim());
            log.exec(c)
        };
        let private = |log: &mut Log| {
            if a.repo.starts_with("https://") || db::one("SELECT 1 AS x FROM jobs WHERE app=? AND kind='deploy' AND status='ok'", [&a.name]).is_ok_and(|r| r.is_some()) { return; }
            log.line("If the repository is private, add the deploy key shown in Deployment > Repository to it and deploy again.");
        };
        if a.atomic == 1 {
            // Two deployments can start in the same second, and cleaning after the second one would delete the first.
            let (release, dir) = loop {
                let release = timestamp()?;
                let dir = format!("{}/releases/{release}", a.private());
                if fs::symlink_metadata(&dir).is_err() { break (release, dir); }
                std::thread::sleep(Duration::from_millis(200));
            };
            let mut c = a.bash(include_str!("../scripts/deploy/release.sh"), &[&a.repo, &a.branch, &release])?;
            c.env("RUNLOCAL_SHARED", &a.shared);
            log.exec(c).inspect_err(|_| private(log)).and_then(|_| run_script(log, dir)).inspect_err(|_| {
                log.line("The live app was not changed.");
                if let Ok(c) = a.bash("rm -rf \"releases/$1\"", &[&release]) { let _ = log.exec(c); }
            })?;
            let before = answers(&a);
            programs::clear_example(&a)?;
            let live = a.quick(LIVE, &[&release], None)?;
            log.exec(a.bash(include_str!("../scripts/deploy/activate.sh"), &[&release])?)?;
            after_release(&a)?;
            if before && !live.trim().is_empty() && !comes_up(&a, 30) {
                log.line("The site worked before and does not answer with this release: putting back the previous one.");
                tasks::last_words(&a, log);
                log.exec(a.bash(include_str!("../scripts/deploy/activate.sh"), &[live.trim()])?)?;
                after_release(&a)?;
                log.exec(a.bash("rm -rf \"releases/$1\"", &[&release])?)?;
                return Err("The release broke the site, so the previous one is live again. Whatever the deploy script did outside the code, such as migrations, was not undone.".into());
            }
        } else {
            programs::clear_example(&a)?;
            log.exec(a.bash(include_str!("../scripts/deploy/deploy.sh"), &[&a.repo, &a.branch, if force { "1" } else { "0" }])?).inspect_err(|_| private(log))?;
            run_script(log, a.path.clone())?;
            after_release(&a)?;
        }
        if a.kind == "proxy" && tasks::has_workers(&a)? && !comes_up(&a, 30) {
            tasks::last_words(&a, log);
            return Err(format!("The code is there, but the program does not answer correctly on port {}. It gets the port in $PORT. Its log is in Supervisor.", a.port));
        }
        log.line("Deployed.");
        Ok(())
    })
}

/// What is live before publishing release $1, or what `activate.sh` is going to call it. Nothing for an app that has only the example page.
const LIVE: &str = r#"if [ -L "$RUNLOCAL_PATH" ]; then basename "$(readlink "$RUNLOCAL_PATH")"
elif [ -n "$(ls -A "$RUNLOCAL_PATH" 2>/dev/null)" ] && ! grep -qsr --include='index.*' runlocal-placeholder "$RUNLOCAL_PATH"; then
  [ -e releases/0-original ] && echo "0-original-$1" || echo 0-original
fi"#;

/// Whether visitors get an answer that is not a server error. A program is asked directly: what is in front of it answers even if it does not.
pub fn answers(a: &App) -> bool {
    let site = wordpress::address(a);
    let host = site.split("://").nth(1).unwrap_or("");
    let port = if a.ssl == "none" { 80 } else { 443 };
    let (url, how, value) = if a.kind == "proxy" { (format!("http://127.0.0.1:{}", a.port), "-H", format!("Host: {host}")) } else { (site.clone(), "--resolve", format!("{host}:{port}:127.0.0.1")) };
    run(&["curl", "-sk", "--max-time", "60", "--noproxy", "*", "-o", "/dev/null", "-w", "%{http_code}", how, &value, &format!("{url}/?runlocal={}", random_hex())])
        .is_ok_and(|code| code.trim().parse::<u32>().is_ok_and(|c| c < 500))
}

/// The same, waiting for a program that takes a while to start.
pub fn comes_up(a: &App, seconds: u64) -> bool {
    let start = Instant::now();
    loop {
        if answers(a) {
            return true;
        }
        if start.elapsed().as_secs() >= if a.kind == "proxy" { seconds } else { 4 } {
            return false;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Workers keep the old code in memory until they are restarted; the cache is stale too.
pub fn after_release(a: &App) -> Res<()> {
    tasks::restart_workers(a)?;
    purge_cache(&a.name).map(|_| ())
}

pub fn releases(name: &str) -> Res<Value> {
    let a = App::get(name)?;
    let out = a.quick("ls -1r releases 2>/dev/null || true; echo \"=$(basename \"$(readlink \"$RUNLOCAL_PATH\" || true)\")\"", &[], None)?;
    let current = out.lines().find_map(|l| l.strip_prefix('=')).unwrap_or("");
    let list: Vec<&str> = out.lines().filter(|l| !l.starts_with('=')).collect();
    Ok(json!({ "current": current, "releases": list }))
}

pub fn rollback(name: &str, release: &str) -> Res<Value> {
    let a = App::get(name)?;
    if release.is_empty() || !valid_path(release) || release.contains('/') {
        return Err("Invalid release.".into());
    }
    a.quick(include_str!("../scripts/deploy/activate.sh"), &[release], None)?;
    after_release(&a)?;
    Ok(Value::Null)
}

pub fn hook(token: &str, body: &[u8]) -> Res<Value> {
    let row = db::one("SELECT name, branch FROM apps WHERE hook_token=? AND repo<>''", [token])?.ok_or("Not found.")?;
    if !git::wants(body, &text(&row, "branch")) {
        return Ok(Value::Null);
    }
    deploy(&text(&row, "name"), false)
}
