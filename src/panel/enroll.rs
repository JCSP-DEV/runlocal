//! Adding a server: over SSH, where this panel does everything, or with a command to paste on it.
use crate::db::{self, data, e, text, Res};
use crate::host::database::Engine;
use crate::panel::remote;
use crate::system::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const BINARY: &str = "/usr/local/bin/runlocal";
/// Comes with the published versions, for servers with another processor.
const OTHERS: &str = "/usr/local/lib/runlocal";
const INVITE_LIFE: Duration = Duration::from_secs(3600);

struct Invite {
    name: String,
    address: String,
    hub: String,
    engine: Engine,
    created: Instant,
}
static INVITES: Mutex<Option<HashMap<String, Invite>>> = Mutex::new(None);

/// `engine` is only installed where there is none.
pub fn agent_script(engine: Engine) -> String {
    include_str!("../scripts/enroll/agent.sh")
        .replace("@PACKAGES@", &include_str!("../../packages.txt").split_whitespace().collect::<Vec<_>>().join(" "))
        .replace("@ENGINE@", engine.id()).replace("@DATABASE@", engine.package())
        .replace("@PORT@", &PANEL_PORT.to_string())
}

/// The program for a server, from what `uname -m` says there.
fn binary(arch: &str) -> Res<PathBuf> {
    if arch == std::env::consts::ARCH {
        return Ok(BINARY.into());
    }
    let other = ["x86_64", "aarch64"].contains(&arch).then(|| PathBuf::from(format!("{OTHERS}/runlocal-{arch}"))).filter(|p| p.exists());
    other.ok_or(format!("That server is {arch} and this panel only has the program for {}. Install RunLocal there on its own and link it with “Already installed”, or install a published version on this panel, which has both.", std::env::consts::ARCH))
}

/// IP or domain name. It ends up in URLs and in the arguments of ssh.
fn valid_address(s: &str) -> bool {
    s.parse::<std::net::IpAddr>().is_ok() || crate::apps::valid_domain(s)
}

fn new_server(body: &Value) -> Res<(String, String, Engine)> {
    let (name, address) = (text(body, "name").trim().to_string(), text(body, "address").trim().to_lowercase());
    if name.is_empty() || name.len() > 60 {
        return Err("Give the server a name of up to 60 characters.".into());
    }
    if !valid_address(&address) {
        return Err("That address is not valid. Enter an IP or a domain, without https:// or a port.".into());
    }
    if db::one("SELECT 1 AS x FROM servers WHERE name=?", [&name])?.is_some() {
        return Err("A server with that name already exists. Choose another name.".into());
    }
    Ok((name, address, Engine::parse(&text(body, "database"))?))
}

/// The server only knows its own private IP, so the address the admin typed replaces it.
fn link(name: &str, address: &str, code: &str) -> Res<Value> {
    let (_, rest) = code.trim().split_once('#').ok_or("The server returned an invalid link code.")?;
    let host = if address.contains(':') { format!("[{address}]") } else { address.to_string() };
    remote::add(name, &format!("https://{host}:{PANEL_PORT}#{rest}")).map_err(|error| format!(
        "RunLocal is installed on the server, but this panel cannot reach https://{host}:{PANEL_PORT}. Open TCP port {PANEL_PORT} for this panel in your provider's firewall and try again.\n{error}"))
}

// --- Over SSH ------------------------------------------------------------------

struct Ssh {
    host: String,
    port: String,
    user: String,
    /// Answer to the only question ssh can ask: the password or the passphrase of the key.
    secret: String,
    key: Option<remote::Secret>,
    /// Fresh for every job: adding a server is precisely when its identity is accepted.
    known_hosts: remote::Secret,
}

impl Ssh {
    fn command(&self, seconds: u32, script: &str) -> Command {
        let hosts = format!("UserKnownHostsFile={}", self.known_hosts.path());
        let mut c = cmd(seconds, &["ssh", "-F", "/dev/null", "-p", &self.port, "-l", &self.user, "-o", &hosts,
            "-o", "GlobalKnownHostsFile=/dev/null", "-o", "StrictHostKeyChecking=accept-new", "-o", "HashKnownHosts=no",
            "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=15", "-o", "NumberOfPasswordPrompts=1", "-o", "LogLevel=ERROR", "-o", "IdentityAgent=none"]);
        match &self.key {
            Some(key) => c.args(["-o", "PreferredAuthentications=publickey", "-o", "IdentitiesOnly=yes", "-i", key.path()]),
            None => c.args(["-o", "PubkeyAuthentication=no", "-o", "PreferredAuthentications=password,keyboard-interactive"]),
        };
        // ssh runs this same binary to ask for the secret; that way it is never an argument (see main.rs).
        c.env("SSH_ASKPASS", BINARY).env("SSH_ASKPASS_REQUIRE", "force").env("RUNLOCAL_ASKPASS", &self.secret);
        c.args(["--", &self.host, script]);
        c
    }
}

pub fn over_ssh(body: &Value) -> Res<Value> {
    let (name, address, engine) = new_server(body)?;
    let user = text(body, "user").trim().to_string();
    if user.is_empty() || user.starts_with('-') || !user.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return Err("SSH user not valid.".into());
    }
    let port = body["port"].as_u64().filter(|p| (1..=65535).contains(p)).ok_or("The SSH port must be between 1 and 65535.")?;
    let (key, password) = (text(body, "key").replace("\r\n", "\n"), text(body, "password"));
    let by_key = text(body, "method") == "key";
    if by_key && key.starts_with("PuTTY-User-Key-File") {
        return Err("That is a PuTTY key. Convert it first: in PuTTYgen, Conversions, Export OpenSSH key.".into());
    }
    if by_key && !key.trim_start().starts_with("-----BEGIN") {
        return Err("Paste the whole private key, including the BEGIN and END lines.".into());
    }
    if !by_key && password.is_empty() {
        return Err("The password is missing.".into());
    }
    let ssh = Ssh {
        host: address.clone(), port: port.to_string(), user,
        secret: if by_key { text(body, "passphrase") } else { password.clone() },
        key: if by_key { Some(remote::Secret::new(&format!("{}\n", key.trim()))?) } else { None },
        known_hosts: remote::Secret::new("")?,
    };
    let sudo_password = if by_key { text(body, "sudo_password") } else { password };
    if ssh.secret.contains('\n') || sudo_password.contains('\n') {
        return Err("Passwords cannot contain line breaks.".into());
    }
    // The credentials live in this closure and in files that disappear with it: they are never saved.
    start_job("server", &format!("Add server {name}"), "", move |log| install(&ssh, &sudo_password, &name, &address, engine, log))
}

fn install(ssh: &Ssh, sudo_password: &str, name: &str, address: &str, engine: Engine, log: &mut Log) -> Res<()> {
    log.line(&format!("Connecting to {address} as {}...", ssh.user));
    let facts = output(ssh.command(40, "uname -m; . /etc/os-release; echo \"$PRETTY_NAME\""), None)
        .map_err(|error| format!("Could not sign in over SSH. Check the address, port, user and password or key.\n{error}"))?;
    log.line(&format!("Connected: {}", facts.trim().replace('\n', ", ")));
    if let Ok(fingerprint) = run(&["ssh-keygen", "-l", "-f", ssh.known_hosts.path()]) {
        log.line(&format!("Server identity: {}", fingerprint.lines().next().unwrap_or("")));
    }

    let program = binary(facts.lines().next().unwrap_or("").trim())?;
    log.line("Copying the agent...");
    output(ssh.command(60, "umask 077; mkdir -p ~/.runlocal-install && cat > ~/.runlocal-install/agent.sh"), Some(agent_script(engine).as_bytes()))?;
    let mut copy = ssh.command(600, "cat > ~/.runlocal-install/runlocal");
    copy.stdin(File::open(program).map_err(e)?);
    log.exec(copy)?;

    let result = (|| {
        let as_root = |seconds: u32, script: &str| -> Res<Command> {
            if ssh.user == "root" {
                return Ok(ssh.command(seconds, script));
            }
            // sudo reads the password from the first line of its input.
            let input = remote::Secret::new(&format!("{sudo_password}\n"))?;
            let mut c = ssh.command(seconds, &format!("sudo -S -p '' {script}"));
            c.stdin(File::open(input.path()).map_err(e)?);
            Ok(c)
        };
        output(as_root(40, "true")?, None).map_err(|error| format!("{} cannot use sudo with that password.\n{error}", ssh.user))?;
        log.line("Installing. It takes a few minutes...");
        log.exec(as_root(3600, "bash .runlocal-install/agent.sh .runlocal-install/runlocal")?)?;
        log.line("Linking...");
        let code = output(as_root(60, "/usr/local/bin/runlocal link")?, None)?;
        link(name, address, code.trim().lines().last().unwrap_or(""))
    })();
    let _ = output(ssh.command(40, "rm -rf ~/.runlocal-install"), None);
    result?;
    log.line("Server added.");
    Ok(())
}

// --- With a command ----------------------------------------------------------------

/// `hub` is the address the browser uses for this panel, which the new server has to be able to reach.
pub fn invite(body: &Value) -> Res<Value> {
    let (name, address, engine) = new_server(body)?;
    let hub = text(body, "hub");
    if hub.is_empty() || !hub.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)) {
        return Err("The address of this panel is not valid.".into());
    }
    let (token, pin) = (random_hex(), remote::panel_pin()?);
    let command = format!("curl -fsSk --pinnedpubkey '{pin}' https://{hub}/install/{token} | sudo bash");
    let mut guard = INVITES.lock().unwrap_or_else(|p| p.into_inner());
    let invites = guard.get_or_insert_default();
    invites.retain(|_, i| i.created.elapsed() < INVITE_LIFE);
    invites.insert(token, Invite { name, address, hub, engine, created: Instant::now() });
    Ok(json!({ "command": command }))
}

pub enum Reply {
    Text(String),
    Binary(PathBuf),
}

/// What the new server asks for, identified only by the token in its command.
pub fn answer(path: &str, body: &[u8]) -> Res<Reply> {
    let (token, what) = path.split_once('/').unwrap_or((path, ""));
    let (name, address, hub, engine) = {
        let guard = INVITES.lock().unwrap_or_else(|p| p.into_inner());
        let invite = guard.as_ref().and_then(|i| i.get(token)).filter(|i| i.created.elapsed() < INVITE_LIFE)
            .ok_or("This command has expired or has already been used. Create a new one in the panel.")?;
        (invite.name.clone(), invite.address.clone(), invite.hub.clone(), invite.engine)
    };
    match what {
        "" => Ok(Reply::Text(include_str!("../scripts/enroll/join.sh").replace("@PIN@", &remote::panel_pin()?)
            .replace("@URL@", &format!("https://{hub}/install/{token}")))),
        "agent" => Ok(Reply::Text(agent_script(engine))),
        "done" => {
            // The invitation is only spent when it works, so the command can be repeated.
            link(&name, &address, &String::from_utf8_lossy(body))?;
            INVITES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_default().remove(token);
            Ok(Reply::Text(format!("Done: this server is now in the panel as \"{name}\".\n")))
        }
        _ => match what.strip_prefix("binary-") {
            Some(arch) => binary(arch).map(Reply::Binary),
            None => Err("Not found.".into()),
        },
    }
}

/// Leftovers of a job cut short by a restart.
pub fn clean_secrets() {
    for entry in std::fs::read_dir(data("")).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with("secret-") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert!(valid_address("203.0.113.5") && valid_address("2001:db8::1") && valid_address("web.example.com"));
        assert!(!valid_address("-oProxyCommand=id") && !valid_address("a b") && !valid_address("https://x") && !valid_address("1.2.3.4:22") && !valid_address(""));
    }

    #[test]
    fn only_known_processors() {
        assert_eq!(binary(std::env::consts::ARCH).unwrap(), PathBuf::from(BINARY));
        assert!(binary("../../../etc/passwd").is_err() && binary("riscv64").is_err() && binary("").is_err());
    }

    #[test]
    fn scripts_have_no_gaps() {
        let script = agent_script(Engine::MySql);
        assert!(!["@PORT@", "@PACKAGES@", "@ENGINE@", "@DATABASE@"].iter().any(|gap| script.contains(gap)));
        assert!(script.contains("nginx certbot") && script.contains("mysql-server") && !script.contains("mariadb-server"));
    }
}
