//! A terminal of the server in the browser, as root or as one of its system users. Only for admins.
//! It runs outside the agent, which cannot touch the system's programs, and closes when the page does.
use crate::db::{e, text, Res};
use crate::host::users;
use crate::panel::access::Who;
use crate::system::{random_hex, run};
use axum::body::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio_util::io::ReaderStream;

const MOST: usize = 10;

struct Console {
    who: String,
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    output: Option<ChildStdout>, // until the browser asks for it
}
static OPEN: Mutex<Option<HashMap<String, Console>>> = Mutex::new(None);

fn open_ones() -> MutexGuard<'static, Option<HashMap<String, Console>>> {
    OPEN.lock().unwrap_or_else(|p| p.into_inner())
}

/// The console writes here which terminal it has, to be able to change its size.
fn terminal(id: &str) -> String {
    format!("/run/runlocal/console-{id}")
}

fn size(body: &Value) -> Res<[String; 4]> {
    let side = |key: &str| body[key].as_u64().filter(|n| (1..=1000).contains(n)).map(|n| n.to_string()).ok_or("Invalid terminal size.");
    Ok(["cols".into(), side("cols")?, "rows".into(), side("rows")?])
}

pub fn open(who: &Who, body: &Value) -> Res<Value> {
    let (user, size) = (text(body, "user"), size(body)?);
    if user != "root" && !users::list()?.iter().any(|u| u["name"] == user.as_str()) {
        return Err("Choose root or one of the system users of this server.".into());
    }
    let mut guard = open_ones();
    let all = guard.get_or_insert_default();
    if all.len() >= MOST {
        return Err(format!("There are already {MOST} consoles open on this server. Close one first."));
    }
    let id = random_hex();
    let shell = format!("tty > {}; stty {}; exec runuser -l {user}", terminal(&id), size.join(" "));
    let mut child = Command::new("systemd-run").args(["--quiet", "--pipe", "--wait", "--collect", "--unit", &format!("runlocal-console-{id}"), "-p", "RuntimeMaxSec=12h",
        "-p", "BindsTo=runlocal.service", "-p", &format!("ExecStopPost=/bin/rm -f {}", terminal(&id)), // also if the agent stops first
        "--setenv=TERM=xterm-256color", "--setenv=SHELL=/bin/sh", "script", "-qec", &shell, "/dev/null"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(e)?;
    let (input, output) = (child.stdin.take().expect("piped"), child.stdout.take());
    all.insert(id.clone(), Console { who: who.name.clone(), child, input: Arc::new(Mutex::new(input)), output });
    let unused = id.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        let forgotten = open_ones().as_ref().and_then(|all| all.get(&unused)).is_some_and(|c| c.output.is_some());
        if forgotten {
            close(&unused);
        }
    });
    Ok(json!({ "id": id }))
}

/// Whoever did not open it cannot use it.
fn own<T>(who: &Who, id: &str, take: impl FnOnce(&mut Console) -> T) -> Res<T> {
    open_ones().as_mut().and_then(|all| all.get_mut(id)).filter(|c| c.who == who.name).map(take).ok_or("That console is closed.".into())
}

/// What was typed, or a new size.
pub fn input(who: &Who, id: &str, body: &Value) -> Res<()> {
    let pipe = own(who, id, |c| c.input.clone())?;
    if let Some(typed) = body["data"].as_str() {
        return pipe.lock().unwrap_or_else(|p| p.into_inner()).write_all(typed.as_bytes()).map_err(|_| "That console is closed.".into());
    }
    let tty = std::fs::read_to_string(terminal(id)).map_err(|_| "That console is still opening.")?;
    let size = size(body)?;
    let mut argv = vec!["stty", "-F", tty.trim()];
    argv.extend(size.iter().map(String::as_str));
    run(&argv).map(|_| ())
}

struct Closer(String);

impl Drop for Closer {
    fn drop(&mut self) {
        let id = std::mem::take(&mut self.0);
        std::thread::spawn(move || close(&id));
    }
}

/// Everything it writes, while someone is reading: when the browser leaves, it closes.
pub fn output(who: &Who, id: &str) -> Res<impl Stream<Item = std::io::Result<Bytes>>> {
    let pipe = own(who, id, |c| c.output.take())?.ok_or("That console is already open somewhere else.")?;
    let closer = Closer(id.into());
    let pipe = tokio::process::ChildStdout::from_std(pipe).map_err(e)?;
    Ok(ReaderStream::new(pipe).map(move |bytes| { let _ = &closer; bytes }))
}

fn close(id: &str) {
    let Some(mut console) = open_ones().as_mut().and_then(|all| all.remove(id)) else { return };
    let _ = run(&["systemctl", "stop", &format!("runlocal-console-{id}")]); // it may have ended by itself
    let _ = console.child.wait();
}
