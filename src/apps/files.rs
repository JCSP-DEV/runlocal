//! File manager. Runs in a separate process as the app's user, never as root:
//! that way a symlink to /etc/shadow grants no more permissions than the user already had.
use crate::apps::App;
use crate::db::{e, text, Res};
use crate::system::start_job;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_EDIT: u64 = 2_000_000;
/// The same number is in ui/pages/files.js, which says when there are more.
const MAX_LIST: usize = 20_000;

pub fn inside(home: &Path, path: &str) -> Res<PathBuf> {
    let mut full = home.to_path_buf();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(p) => full.push(p),
            Component::RootDir | Component::CurDir => {}
            _ => return Err("That path is outside the app's folder.".into()),
        }
    }
    Ok(full)
}

pub fn main(op: &str, args: &str) -> Res<()> {
    let args: Value = serde_json::from_str(args).map_err(e)?;
    let content = std::env::var("RUNLOCAL_PATH").map_err(e)?;
    let home = PathBuf::from(root(&content, &std::env::var("RUNLOCAL_PRIVATE").map_err(e)?));
    let path = inside(&home, args["path"].as_str().unwrap_or(""))?;
    if ["delete", "rename", "chmod"].contains(&op) && (path == home || path == Path::new(&content)) {
        return Err("That is the app's own folder: it cannot be deleted, renamed or given other permissions.".into());
    }
    match op {
        "list" => {
            let mut rows = Vec::new();
            for entry in fs::read_dir(&path).map_err(e)? {
                let entry = entry.map_err(e)?;
                let Ok(meta) = entry.metadata() else { continue };
                let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                rows.push((!entry.path().is_dir(), entry.file_name().to_string_lossy().into_owned(), meta.len(), mtime, meta.mode() & 0o7777));
            }
            rows.sort();
            rows.truncate(MAX_LIST);
            let rows: Vec<Value> = rows.into_iter().map(|(file, name, size, mtime, mode)|
                json!({ "name": name, "dir": !file, "size": size, "mtime": mtime, "mode": format!("{mode:o}") })).collect();
            println!("{}", Value::from(rows));
        }
        "read" => {
            // Read up to the limit instead of trusting the size: /dev/zero says it is 0.
            let mut bytes = Vec::new();
            File::open(&path).map_err(e)?.take(MAX_EDIT + 1).read_to_end(&mut bytes).map_err(e)?;
            if bytes.len() as u64 > MAX_EDIT {
                return Err("The file is too large to edit here. Download it instead.".into());
            }
            let text = String::from_utf8(bytes).map_err(|_| "This is not a text file. Download it instead.")?;
            println!("{}", Value::from(text));
        }
        "download" => {
            io::copy(&mut File::open(&path).map_err(e)?, &mut io::stdout()).map_err(e)?;
        }
        "write" => {
            // Written separately and swapped in at the end, so a half-written file is never left behind.
            let target = fs::canonicalize(&path).unwrap_or(path);
            let tmp = PathBuf::from(format!("{}.runlocal-tmp", target.display()));
            let write = || -> Res<()> {
                let mut f = File::create(&tmp).map_err(e)?;
                let written = io::copy(&mut io::stdin(), &mut f).map_err(e)?;
                f.flush().map_err(e)?;
                if Some(written) != args["size"].as_u64() {
                    return Err("The upload was interrupted and nothing was changed. Try again.".into());
                }
                if let Ok(old) = fs::metadata(&target) {
                    fs::set_permissions(&tmp, old.permissions()).map_err(e)?;
                }
                fs::rename(&tmp, &target).map_err(e)
            };
            write().inspect_err(|_| { let _ = fs::remove_file(&tmp); })?;
        }
        "mkdir" => fs::create_dir(&path).map_err(e)?,
        "delete" if fs::symlink_metadata(&path).map_err(e)?.is_dir() => fs::remove_dir_all(&path).map_err(e)?,
        "delete" => fs::remove_file(&path).map_err(e)?,
        "rename" => {
            let to = inside(&home, args["to"].as_str().unwrap_or(""))?;
            if fs::symlink_metadata(&to).is_ok() {
                return Err("Something with that name already exists. Choose another name.".into());
            }
            fs::rename(&path, &to).map_err(e)?;
        }
        "chmod" => {
            let mode = args["mode"].as_str().filter(|m| m.len() == 3).and_then(|m| u32::from_str_radix(m, 8).ok()).ok_or("Permissions are three digits from 0 to 7, for example 644 or 755.")?;
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).map_err(e)?;
        }
        _ => return Err("Unknown operation.".into()),
    }
    Ok(())
}

/// The folder that the file manager shows: with a user of its own, the whole home; if not, only the app's content.
pub fn root<'a>(path: &'a str, private: &'a str) -> &'a str {
    if path.starts_with(&format!("{private}/")) { private } else { path }
}

/// Packs some items of a folder, or extracts an archive next to where it is.
pub fn archive(app: &str, op: &str, body: &Value) -> Res<Value> {
    let a = App::get(app)?;
    let folder = inside(Path::new(root(&a.path, &a.private())), &text(body, "path"))?.to_string_lossy().into_owned();
    let plain = |n: &str| !n.is_empty() && n != "." && n != ".." && !n.contains(['/', '\0']);
    let name = text(body, "name");
    if !plain(&name) {
        return Err("Write a name without slashes.".into());
    }
    if op == "zip" {
        let items: Vec<String> = body["items"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(String::from)).collect();
        if items.is_empty() || !items.iter().all(|i| plain(i)) {
            return Err("Choose what to compress.".into());
        }
        let name = if name.to_lowercase().ends_with(".zip") { name } else { format!("{name}.zip") };
        return start_job("files", &format!("Compress {name} in {app}"), app, move |log| {
            let mut argv = vec!["bash", "-c", "cd -- \"$1\" && exec php -r \"$2\" -- \"${@:3}\"", "runlocal", &folder, &include_str!("../scripts/files/zip.php")["<?php".len()..], &name];
            argv.extend(items.iter().map(String::as_str));
            log.exec(a.command(1800, &argv)?)
        });
    }
    let lower = name.to_lowercase();
    let replace = body["replace"] == true;
    let (script, option) = if lower.ends_with(".zip") {
        // 1 only means warnings.
        ("cd -- \"$1\" && { unzip -q \"$3\" \"./$2\"; [ $? -le 1 ]; } && echo Done.", if replace { "-o" } else { "-n" })
    } else if [".tar.gz", ".tgz", ".tar"].iter().any(|x| lower.ends_with(x)) {
        ("cd -- \"$1\" && tar --no-same-owner \"$3\" -xf \"./$2\" && echo Done.", if replace { "--overwrite" } else { "--skip-old-files" })
    } else {
        return Err("Only .zip, .tar and .tar.gz files can be extracted.".into());
    };
    start_job("files", &format!("Extract {name} in {app}"), app, move |log| log.exec(a.command(1800, &["bash", "-c", script, "runlocal", &folder, &name, option])?))
}
