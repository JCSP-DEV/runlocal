//! Node.js and Python apps: a proxy app that comes with its program, which runs as a worker of the app.
use crate::host::addons;
use crate::apps::{self, App};
use crate::db::{self, text, Res};
use crate::apps::tasks;
use serde_json::{json, Value};
use std::net::TcpListener;

const NODE_DEPLOY: &str = "npm install --no-audit --no-fund\nnpm run build --if-present\n";
const PYTHON_DEPLOY: &str = "if [ -f requirements.txt ]; then
  [ -d .venv ] || python3 -m venv .venv
  .venv/bin/pip install -r requirements.txt
fi
";

/// So that a new app answers before it has any code: (program, file, content).
const EXAMPLES: [(&str, &str, &str); 3] = [
    ("node", "package.json", "{\n  \"private\": true,\n  \"scripts\": { \"start\": \"node server.js\" }\n}\n"),
    ("node", "server.js", "// Example of RunLocal: replace it with your app. The first deployment from Git deletes it.
require('http').createServer((request, response) => {
  response.setHeader('Content-Type', 'text/html');
  response.end('<h1>This app is up and running</h1><p>Upload your files or deploy from Git.</p>');
}).listen(process.env.PORT, process.env.HOST);
"),
    ("python", "app.py", "# Example of RunLocal: replace it with your app. The first deployment from Git deletes it.
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

class App(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header('Content-Type', 'text/html')
        self.end_headers()
        self.wfile.write(b'<h1>This app is up and running</h1><p>Upload your files or deploy from Git.</p>')

ThreadingHTTPServer((os.environ['HOST'], int(os.environ['PORT'])), App).serve_forever()
"),
];

/// The first port from 3000 that no web app has and nobody is using.
fn free_port() -> Res<u16> {
    let taken: Vec<i64> = db::q("SELECT port FROM apps", [])?.iter().filter_map(|a| a["port"].as_i64()).collect();
    (3000..10000).find(|p| *p != crate::system::PANEL_PORT && !taken.contains(&(*p).into()) && TcpListener::bind(("127.0.0.1", *p)).is_ok()).ok_or("There are no free ports from 3000 to 9999.".into())
}

pub fn prepare(a: &mut App, program: &str, body: &Value) -> Res<()> {
    if program == "node" && !addons::has_node() {
        return Err("Node.js is not installed. Run this on the server first: sudo runlocal install node 24".into());
    }
    if a.port == 0 {
        a.port = free_port()?;
    }
    a.repo = text(body, "repo").trim().into();
    if !text(body, "branch").is_empty() {
        a.branch = text(body, "branch");
    }
    a.deploy_script = body["deploy_script"].as_str().unwrap_or(if program == "node" { NODE_DEPLOY } else { PYTHON_DEPLOY }).into();
    Ok(())
}

/// Adds the worker and, if there is a repository, deploys it. Without one, it starts the example.
pub fn start(a: &App, program: &str, body: &Value) -> Res<Value> {
    let git = !a.repo.is_empty();
    let command = Some(text(body, "command")).filter(|c| !c.trim().is_empty()).unwrap_or(if program == "node" { "npm start" } else { "python3 app.py" }.into());
    let added = || -> Res<()> {
        if !git {
            for (_, file, content) in EXAMPLES.iter().filter(|(p, ..)| *p == program) {
                a.quick("cd \"$RUNLOCAL_PATH\"; mkdir -p \"./$2\"; cat > \"./$2/$1\"", &[file, &tasks::valid_directory(&text(body, "directory"))?], Some(content))?;
            }
        }
        // With a repository there is nothing to run yet: the deployment starts it.
        tasks::insert_worker(a, &json!({ "command": command, "directory": body["directory"] }), !git)
    };
    added().inspect_err(|_| { let _ = apps::destroy(a); })?;
    if git {
        return apps::deploy(&a.name, false);
    }
    let warning = (!apps::comes_up(a, 8)).then(|| format!("Created, but its program does not answer on port {}. Look at its log in Supervisor.", a.port));
    Ok(json!({ "name": a.name, "warning": warning }))
}

/// Git does not write over files it did not bring, so the example makes way, unless somebody changed it.
pub fn clear_example(a: &App) -> Res<()> {
    if a.kind != "proxy" {
        return Ok(());
    }
    let mut args = vec![];
    EXAMPLES.iter().for_each(|(_, file, content)| args.extend([*file, content.trim_end()]));
    a.quick("cd \"$RUNLOCAL_PATH\" 2>/dev/null && [ ! -L \"$RUNLOCAL_PATH\" ] && [ ! -e .git ] || exit 0
        while [ $# -gt 0 ]; do
          find . -maxdepth 4 -name node_modules -prune -o -type f -name \"$1\" -print0 | while IFS= read -r -d '' f; do [ \"$(cat \"$f\")\" != \"$2\" ] || rm -f \"$f\"; done
          shift 2
        done", &args, None).map(|_| ())
}
