//! Log files, as "lamppost logs" reports and reads them. The panel never
//! opens a log itself: the viewer starts "lamppost logs <log> -f --levels"
//! and shows what it prints, so the window and the terminal use one tool
//! (tailing from the end, log rotation, the level of a line).
use crate::ini::Ini;
use crate::settings::path;
use std::io::{BufRead, BufReader};
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// One log of "lamppost logs --list".
#[derive(Clone)]
pub struct Source {
    /// apache, php-fpm, db:shop ...
    pub id: String,
    /// the module, "Databases" or "Apps"
    pub group: String,
    pub label: String,
    pub path: PathBuf,
    /// written already
    pub exists: bool,
}

/// Parses "lamppost logs --list --ini", in the tool's order.
pub fn parse_list(text: &str) -> Vec<Source> {
    let ini = Ini::parse(text);
    ini.get("logs", "ids")
        .unwrap_or("")
        .split_whitespace()
        .map(|id| {
            let get = |key: &str| ini.get(id, key).unwrap_or("").to_string();
            Source {
                id: id.to_string(),
                group: get("group"),
                label: get("label"),
                path: PathBuf::from(get("path")),
                exists: ini.get_bool(id, "exists", false),
            }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
    Info,
    /// not a line of the log: the tool says the log was rotated, emptied ...
    Note,
}

/// One line of "lamppost logs --levels": "E<tab>text", "W", "I", or "!" for
/// a note about the log itself.
pub fn parse_line(line: &str) -> (Level, String) {
    match line.split_once('\t') {
        Some(("E", text)) => (Level::Error, text.to_string()),
        Some(("W", text)) => (Level::Warn, text.to_string()),
        Some(("I", text)) => (Level::Info, text.to_string()),
        Some(("!", note)) => (
            Level::Note,
            match note {
                "rotated" => "the log was rotated - this is the new file".to_string(),
                "truncated" => "the log was emptied".to_string(),
                "waiting" => "nothing has been written to this log yet".to_string(),
                "created" => "the log was created".to_string(),
                other => other.to_string(),
            },
        ),
        _ => (Level::Info, line.to_string()),
    }
}

/// A running "lamppost logs <log> -f": ends with this value.
pub struct Follower {
    child: Child,
    held: bool,
}

impl Follower {
    /// Starts following; `report` gets the lines as they arrive, on another
    /// thread, in batches.
    pub fn start(id: &str, lines: usize, report: impl Fn(Vec<(Level, String)>) + Send + 'static) -> std::io::Result<Follower> {
        let mut command = Command::new(path("lamppost"));
        command
            .args(["logs", id, "-f", "-n", &lines.to_string(), "--levels"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // SAFETY: prctl is async-signal-safe; it only asks the kernel to end
        // the tool should the panel die without stopping it (macOS has no such
        // thing: there the tool ends when its next write finds the pipe closed)
        #[cfg(target_os = "linux")]
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        let stdout = child.stdout.take().expect("stdout is piped");
        std::thread::Builder::new().name("log-follow".into()).spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut batch = Vec::new();
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => batch.push(parse_line(line.trim_end_matches(['\n', '\r']))),
                }
                // hand over when nothing more is waiting, or the batch is big
                if reader.buffer().is_empty() || batch.len() >= 2000 {
                    report(std::mem::take(&mut batch));
                }
            }
            if !batch.is_empty() {
                report(batch);
            }
        })?;
        Ok(Follower { child, held: false })
    }

    /// Hold: the tool stops looking at the file (Pause, or the window is
    /// minimised) and goes on where it was when released.
    pub fn hold(&mut self, on: bool) {
        if self.held != on {
            self.held = on;
            // SAFETY: a signal to our own child process
            unsafe {
                libc::kill(self.child.id() as i32, if on { libc::SIGSTOP } else { libc::SIGCONT });
            }
        }
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_and_lines() {
        let sources = parse_list(
            "[logs]\nids = apache php db:shop\n\n[apache]\ngroup = Apache\nlabel = Apache error log\n\
             path = /opt/lamppost/apache/logs/error_log\nexists = yes\n\n[php]\ngroup = Apache\nlabel = PHP errors\n\
             path = /opt/lamppost/php/logs/php_error_log\nexists = no\n\n[db:shop]\ngroup = Databases\nlabel = shop\n\
             path = /opt/lamppost/databases/shop/logs/postgresql.log\nexists = yes\n",
        );
        assert_eq!(sources.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["apache", "php", "db:shop"]);
        assert!(sources[0].exists && !sources[1].exists);
        assert_eq!(sources[2].group, "Databases");
        assert!(parse_line("E\t[core:error] broken\twith a tab") == (Level::Error, "[core:error] broken\twith a tab".into()));
        assert!(parse_line("W\tPHP Warning").0 == Level::Warn);
        assert!(parse_line("!\trotated").0 == Level::Note);
        assert!(parse_line("no level at all").0 == Level::Info);
    }
}
