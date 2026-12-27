mod apps;
mod db;
mod host;
mod monitor;
mod panel;
mod system;

use apps::files;
use db::Res;
use host::{addons, database, php, setup, users};
use monitor::{uptime, usage};
use panel::{access, enroll, mcp, remote, server, web};

const HELP: &str = "RunLocal: a panel for managing web apps and servers

  runlocal serve         start the agent, which does the work (systemd does this)
  runlocal web           start the web server, which has no privileges (systemd does this)
  runlocal passwd [user] set a new random password for admin or another user; with '-', read it from standard input
  runlocal php 8.4       install another PHP version (from Ondřej Surý's repository)
  runlocal install redis    install Redis, for the apps that turn it on
  runlocal install node 24  install Node.js and npm (from deb.nodesource.com)
  runlocal install python   install what Python apps need for their packages (venv and pip)
  runlocal mcp           MCP server on standard input and output, for an AI assistant (see the README)
  runlocal allow-any     let any address reach the panel again
  runlocal link          print a code to control this server from another panel
  runlocal agent-script [mariadb|mysql|postgresql]  print the script that installs a built binary
  runlocal setup         configure nginx, fail2ban, cron and systemd (used by the installer)
  runlocal sync          rebuild users and configuration from the database
  runlocal backup-all    run the scheduled backups (used by cron)";

fn main() {
    // Run by ssh (SSH_ASKPASS) to obtain a password while adding a server.
    if let Ok(secret) = std::env::var("RUNLOCAL_ASKPASS") {
        println!("{secret}");
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(error) = run(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run(args: &[&str]) -> Res<()> {
    if let ["files", op, json] = args {
        return files::main(op, json); // runs as the app's user: never touches the database
    }
    if args == ["web"] {
        return tokio::runtime::Runtime::new().map_err(db::e)?.block_on(web::serve()); // unprivileged: no database either
    }
    if let ["agent-script", rest @ ..] = args {
        print!("{}", enroll::agent_script(database::Engine::parse(rest.first().unwrap_or(&""))?));
        return Ok(());
    }
    if !matches!(args, ["serve" | "passwd" | "link" | "setup" | "sync" | "backup-all" | "allow-any" | "mcp" | "php" | "install", ..]) {
        println!("{HELP}");
        return Ok(());
    }
    db::init()?;
    match args {
        ["serve"] => serve(),
        ["passwd", rest @ ..] => {
            let name = rest.iter().find(|a| **a != "-").copied().unwrap_or("admin");
            if rest.contains(&"-") {
                let mut password = String::new();
                std::io::stdin().read_line(&mut password).map_err(db::e)?;
                return access::reset_from_console(name, password.trim_end_matches(['\n', '\r']));
            }
            let password = &system::random_hex()[..20];
            access::reset_from_console(name, password)?;
            println!("Panel user: {name}\nPanel password: {password}");
            Ok(())
        }
        ["link"] => {
            println!("Paste this into the other panel, under Servers. It gives full control over this machine:\n\n{}", remote::join_code()?);
            Ok(())
        }
        ["mcp"] => mcp::stdio(),
        ["setup"] => setup::setup(true),
        ["setup", "--boot"] => setup::setup(false), // systemd starts the services right after
        ["allow-any"] => db::set_setting("allowed_ips", ""),
        ["install", rest @ ..] => addons::install(rest),
        ["php", version] => php::install_now(version),
        ["php"] => Err(format!("Available versions: {}", system::PHP_VERSIONS.join(", "))),
        ["sync"] => sync(),
        _ => apps::backup_all().inspect_err(|error| monitor::notify(error)),
    }
}

/// A failure in one app does not stop the others from being fixed.
fn sync() -> Res<()> {
    users::ensure_all()?;
    let mut failed = false;
    for a in apps::App::all()? {
        if let Err(error) = apps::apply(&a) {
            eprintln!("{}: {error}", a.name);
            failed = true;
        }
    }
    if failed { Err("Some apps could not be rebuilt. Check the errors above, fix them and run `runlocal sync` again.".into()) } else { Ok(()) }
}

fn serve() -> Res<()> {
    setup::panel_certificate()?;
    // Recreated container: the data is there, but the users and the /etc configuration are not.
    if apps::App::all()?.iter().any(|a| !users::exists(&a.owner) || !apps::is_configured(a)) {
        let _ = sync().inspect_err(|error| eprintln!("runlocal: {error}"));
    }
    enroll::clean_secrets();
    system::start_queue()?;
    database::recover()?;
    addons::reinstall_lost()?;
    php::reinstall_lost()?;
    std::thread::spawn(monitor::run_forever);
    std::thread::spawn(usage::run_forever);
    std::thread::spawn(uptime::watch_sites);
    std::thread::spawn(uptime::watch_servers);
    tokio::runtime::Runtime::new().map_err(db::e)?.block_on(server::serve())
}
