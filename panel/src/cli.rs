//! Running things: the "lamppost" command line tool, editors, browsers, terminals.
use crate::settings::{path, which};
use std::process::{Command, Stdio};

/// Result of a "lamppost start/stop" run, sent back to the UI thread.
pub struct Done {
    pub action: &'static str,
    pub keys: Vec<String>,
    pub output: String,
    pub code: i32,
}

/// Start or stop modules in the background; the UI keeps repainting meanwhile.
pub fn run(action: &'static str, keys: Vec<String>, reply: impl FnOnce(Done) + Send + 'static) {
    std::thread::spawn(move || {
        let output = Command::new(path("lamppost"))
            .arg(action)
            .args(&keys)
            .stdin(Stdio::null())
            .output();
        let done = match output {
            Ok(out) => Done {
                action,
                keys,
                output: String::from_utf8_lossy(&out.stdout).to_string()
                    + &String::from_utf8_lossy(&out.stderr),
                code: out.status.code().unwrap_or(-1),
            },
            Err(e) => Done {
                action,
                keys,
                output: format!("could not run {}: {e}", path("lamppost").display()),
                code: -1,
            },
        };
        reply(done);
    });
}

/// Any "lamppost" command in the background, e.g. ["db", "backup", "shop"].
/// The reply gets the exit code and stdout followed by stderr.
pub fn run_lamppost(args: Vec<String>, reply: impl FnOnce(i32, String) + Send + 'static) {
    std::thread::spawn(move || {
        match Command::new(path("lamppost")).args(&args).stdin(Stdio::null()).output() {
            Ok(out) => reply(
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr),
            ),
            Err(e) => reply(-1, format!("could not run {}: {e}", path("lamppost").display())),
        }
    });
}

pub fn detached(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// The desktop's "open this": xdg-open, or open on macOS.
pub const OPENER: &str = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };

pub fn open_url(url: &str) -> bool {
    detached(OPENER, &[url])
}

pub fn open_path(target: &std::path::Path) -> bool {
    detached(OPENER, &[&target.to_string_lossy()])
}

pub fn open_in_editor(editor: &str, target: &std::path::Path) -> bool {
    let mut parts = editor.split_whitespace();
    let Some(program) = parts.next() else { return false };
    let mut args: Vec<String> = parts.map(str::to_string).collect();
    args.push(target.to_string_lossy().to_string());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    detached(program, &args)
}

pub fn open_terminal(dir: &std::path::Path) -> bool {
    let dir = dir.to_string_lossy().to_string();
    if cfg!(target_os = "macos") {
        return detached("open", &["-a", "Terminal", &dir]);
    }
    let candidates: [(&str, Vec<String>); 4] = [
        ("ptyxis", vec!["--new-window".into(), "--working-directory".into(), dir.clone()]),
        ("gnome-terminal", vec![format!("--working-directory={dir}")]),
        ("konsole", vec!["--workdir".into(), dir.clone()]),
        ("xterm", vec![]),
    ];
    for (program, args) in candidates {
        if which(program).is_some() {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            if detached(program, &args) {
                return true;
            }
        }
    }
    false
}

/// A terminal window running a command, e.g. "lamppost db shell shop". If
/// the command fails, the window stays open until Enter so its message can
/// be read.
pub fn open_terminal_running(command: &[String]) -> bool {
    let mut script = vec![
        "bash".to_string(),
        "-c".to_string(),
        r#""$@" || { echo; read -r -p "Press Enter to close this window. " _; }"#.to_string(),
        "lamppost".to_string(),
    ];
    script.extend(command.iter().cloned());
    if cfg!(target_os = "macos") {
        return open_terminal_macos(&script);
    }
    let candidates: [(&str, &[&str]); 6] = [
        ("ptyxis", &["--new-window", "--"]),
        ("kgx", &["--"]),
        ("gnome-terminal", &["--"]),
        ("konsole", &["-e"]),
        ("xfce4-terminal", &["-x"]),
        ("xterm", &["-e"]),
    ];
    for (program, lead) in candidates {
        if which(program).is_some() {
            let mut args: Vec<&str> = lead.to_vec();
            args.extend(script.iter().map(String::as_str));
            if detached(program, &args) {
                return true;
            }
        }
    }
    false
}

/// macOS: Terminal runs a ".command" file it is given, without asking for
/// permission to be controlled - the file removes itself first thing.
fn open_terminal_macos(script: &[String]) -> bool {
    let quote = |word: &String| format!("'{}'", word.replace('\'', r"'\''"));
    let file = std::env::temp_dir().join(format!(
        "lamppost-{}-{}.command",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
    ));
    let text = format!(
        "#!/bin/bash\nrm -f \"$0\"\nexec {}\n",
        script.iter().map(quote).collect::<Vec<_>>().join(" ")
    );
    let written = std::fs::write(&file, text).and_then(|_| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700))
    });
    written.is_ok() && detached("open", &["-a", "Terminal", &file.to_string_lossy()])
}

/// Newest file matching a pattern that may contain "*".
pub fn resolve_glob(pattern: &std::path::Path) -> Option<std::path::PathBuf> {
    let text = pattern.to_string_lossy().to_string();
    if !text.contains('*') {
        return pattern.exists().then(|| pattern.to_path_buf());
    }
    let (dir, name) = (pattern.parent()?, pattern.file_name()?.to_string_lossy().to_string());
    let (before, after) = name.split_once('*')?;
    let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let file = entry.file_name().to_string_lossy().to_string();
        if file.starts_with(before) && file.ends_with(after) {
            let time = entry.metadata().and_then(|m| m.modified()).ok()?;
            if best.as_ref().map(|(t, _)| time > *t).unwrap_or(true) {
                best = Some((time, entry.path()));
            }
        }
    }
    best.map(|(_, p)| p)
}
