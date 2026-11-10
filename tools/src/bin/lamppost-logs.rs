//! LAMPPost log reader: the log files of the modules, database instances and apps.
//!
//!   lamppost logs                          the logs there are (same as --list)
//!   lamppost logs <log> [-n N] [-f]        the last N lines (50); -f keeps following
//!   lamppost logs <log> --level error      only errors; "warn": warnings and errors
//!   lamppost logs <log> --grep <text>      only lines with that text (any case)
//!
//! <log> is a name from the list: a module (apache, mariadb, ftp, mail, tomcat),
//! one of its other files (apache-access, php, php-fpm ...), db:<instance> or
//! app:<name>.
//!
//! The control panel's log viewer runs this tool (with --levels) and shows what
//! it prints, so the terminal and the window read logs with the same code. A
//! file is read from its end, never as a whole, and following survives log
//! rotation and truncation. While following it looks for new lines once a
//! second - every three seconds when Config > Power is saving power.
use lamppost_tools::{emit, fail, human_size, power};
use regex::Regex;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime};

const TOOL: &str = "lamppost logs";
/// the tail starts at most this far from the end of a file
const TAIL_BYTES: u64 = 4 * 1024 * 1024;
/// longer lines are cut (a minified file dumped into a log ...)
const LINE_CHARS: usize = 4000;
const FOLLOW: Duration = Duration::from_secs(1);
const FOLLOW_SAVING: Duration = Duration::from_secs(3);
const POWER_CHECK: Duration = Duration::from_secs(30);

static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9-]{1,30}$").unwrap());
static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b[@-_]").unwrap());
/// "GET / HTTP/1.1" 500 1234  - an access log line and its status
static ACCESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"" ([1-5][0-9][0-9]) (?:[0-9]+|-)(?: |$)"#).unwrap());
/// A level the program wrote itself: [core:notice], [ERROR], "WARNING:",
/// "PHP Fatal error:" ... The first one in a line decides.
const LEVELS: &str = "emerg|alert|crit|critical|error|fatal|panic|warn|warning|notice|note|info|log|debug|trace[0-9]?";
static MARKED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?i)\[(?:\w+:)?({LEVELS})\]|\b({LEVELS}):")).unwrap());
/// Without one, words in the line are a fair guess.
static ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(error|errors|fatal|critical|panic|exception|traceback|failed|failure|segfault)\b").unwrap()
});
static WARN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(warn|warning|warnings|deprecated)\b").unwrap());

/// E, W or I: from the level the line names itself, else a guess from its
/// words - good enough to filter by.
fn level(line: &str) -> char {
    if let Some(status) = ACCESS.captures(line) {
        return match status[1].as_bytes()[0] {
            b'5' => 'E',
            b'4' => 'W',
            _ => 'I',
        };
    }
    if let Some(marked) = MARKED.captures(line) {
        let name = marked.get(1).or_else(|| marked.get(2)).map_or(String::new(), |m| m.as_str().to_lowercase());
        return match name.as_str() {
            "warn" | "warning" => 'W',
            "notice" | "note" | "info" | "log" | "debug" => 'I',
            _ if name.starts_with("trace") => 'I',
            _ => 'E',
        };
    }
    if ERROR.is_match(line) {
        'E'
    } else if WARN.is_match(line) {
        'W'
    } else {
        'I'
    }
}

// -------------------------------------------------------------------- sources
struct Source {
    id: String,
    group: &'static str,
    label: String,
    path: PathBuf,
}

fn mtime(path: &Path) -> SystemTime {
    std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// The files in `dir` whose names start with `head` and end with `tail` (a
/// pattern "head*tail"; like a shell, names starting with a dot never match).
fn matching(dir: &Path, head: &str, tail: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let fits = !name.starts_with('.')
                && name.len() >= head.len() + tail.len()
                && name.starts_with(head)
                && name.ends_with(tail);
            fits.then(|| entry.path())
        })
        .collect();
    found.sort();
    found
}

/// The newest of these files (the first one when several are as new).
fn newest(files: &[PathBuf]) -> Option<&PathBuf> {
    files.iter().fold(None, |best: Option<&PathBuf>, file| match best {
        Some(b) if mtime(b) >= mtime(file) => Some(b),
        _ => Some(file),
    })
}

/// The newest file matching "dir/head*tail", or the pattern itself.
fn newest_or_pattern(dir: &Path, head: &str, tail: &str) -> PathBuf {
    let files: Vec<PathBuf> = matching(dir, head, tail).into_iter().filter(|f| f.is_file()).collect();
    newest(&files).cloned().unwrap_or_else(|| dir.join(format!("{head}*{tail}")))
}

/// Every log. The first id of a module is the module's own name.
fn sources(prefix: &Path) -> Vec<Source> {
    let p = |rel: &str| prefix.join(rel);
    let source = |id: &str, group: &'static str, label: &str, path: PathBuf| Source {
        id: id.to_string(),
        group,
        label: label.to_string(),
        path,
    };
    let mut found = vec![
        source("apache", "Apache", "Apache error log", p("apache/logs/error_log")),
        source("apache-access", "Apache", "Apache access log", p("apache/logs/access_log")),
        source("apache-ssl", "Apache", "Apache HTTPS error log", p("apache/logs/ssl_error_log")),
        source("php", "Apache", "PHP errors", p("php/logs/php_error_log")),
        source("php-fpm", "Apache", "PHP-FPM", p("php/logs/php-fpm.log")),
    ];
    for path in matching(&p("php/logs"), "php-fpm-", ".log") {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let version = &name["php-fpm-".len()..name.len() - ".log".len()];
        let b = version.as_bytes();
        if b.len() == 3 && b[0].is_ascii_digit() && b[1] == b'.' && b[2].is_ascii_digit() {
            found.push(source(&format!("php-fpm-{version}"), "Apache", &format!("PHP-FPM {version}"), path.clone()));
        }
    }
    found.extend([
        source("mariadb", "MariaDB", "MariaDB error log", p("mariadb/data/mariadb_error.log")),
        source("ftp", "FTP Server", "FTP server log", p("ftp/logs/ftpd.log")),
        source("ftp-out", "FTP Server", "FTP server output", p("ftp/logs/ftpd.out")),
        source("mail", "Mail Catcher", "Mail catcher log", p("mail/mail.log")),
        source("tomcat", "Tomcat", "Tomcat output (catalina.out)", p("tomcat/logs/catalina.out")),
        source("tomcat-catalina", "Tomcat", "Tomcat log of today", newest_or_pattern(&p("tomcat/logs"), "catalina.", ".log")),
        source(
            "tomcat-access",
            "Tomcat",
            "Tomcat access log",
            newest_or_pattern(&p("tomcat/logs"), "localhost_access_log.", ".txt"),
        ),
    ]);
    // the addons' instances: a folder each, with logs/ inside
    for (root, group, kind) in [("databases", "Databases", "db"), ("apps", "Apps", "app")] {
        let mut names: Vec<String> = std::fs::read_dir(p(root))
            .map(|entries| entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.sort();
        for name in names {
            let folder = p(root).join(&name);
            if !NAME.is_match(&name) || !folder.join("instance.ini").is_file() {
                continue;
            }
            let logs: Vec<PathBuf> = matching(&folder.join("logs"), "", ".log")
                .into_iter()
                .filter(|f| f.file_name().is_some_and(|n| n != "initdb.log"))
                .collect();
            // an engine writes one server log; the newest is the one in use
            if let Some(log) = newest(&logs) {
                found.push(source(&format!("{kind}:{name}"), group, &name, log.clone()));
            }
        }
    }
    found
}

fn cmd_list(prefix: &Path, as_ini: bool) {
    let rows = sources(prefix);
    let mut out = String::new();
    if as_ini {
        // for the control panel: one section per log, in this order
        out.push_str("[logs]\nids = ");
        out.push_str(&rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>().join(" "));
        out.push('\n');
        for row in &rows {
            out.push_str(&format!(
                "\n[{}]\ngroup = {}\nlabel = {}\npath = {}\nexists = {}\n",
                row.id,
                row.group,
                row.label,
                row.path.display(),
                if row.path.is_file() { "yes" } else { "no" }
            ));
        }
    } else {
        let width = rows.iter().map(|r| r.id.chars().count()).max().unwrap_or(0);
        for row in &rows {
            let size = match std::fs::metadata(&row.path) {
                Ok(meta) if meta.is_file() => human_size(meta.len(), &["B", "kB", "MB", "GB"]),
                _ => "not written yet".to_string(),
            };
            out.push_str(&format!("{:width$}  {}  ({size})\n{:width$}  {}\n", row.id, row.label, "", row.path.display()));
        }
    }
    emit(out.as_bytes());
}

// -------------------------------------------------------------------- reading
/// One log file: its last lines, then whatever is appended.
struct Tail {
    path: PathBuf,
    file: Option<File>,
    inode: (u64, u64),
    rest: Vec<u8>,
}

impl Tail {
    fn new(path: PathBuf) -> Tail {
        Tail { path, file: None, inode: (0, 0), rest: Vec::new() }
    }

    /// Opens the file; from_end: start that many bytes before its end.
    /// False when it does not exist (yet).
    fn open(&mut self, from_end: Option<u64>) -> bool {
        self.file = None;
        let Ok(mut file) = File::open(&self.path) else { return false };
        let Ok(info) = file.metadata() else { return false };
        self.inode = (info.dev(), info.ino());
        self.rest.clear();
        if let Some(from_end) = from_end
            && info.len() > from_end
        {
            if file.seek(SeekFrom::Start(info.len() - from_end)).is_err() {
                return false;
            }
            // the rest of a line that started earlier
            let mut reader = BufReader::new(&mut file);
            let mut skipped = Vec::new();
            let _ = reader.read_until(b'\n', &mut skipped);
            let unread = reader.buffer().len() as i64;
            drop(reader);
            let _ = file.seek(SeekFrom::Current(-unread));
        }
        self.file = Some(file);
        true
    }

    fn position(&mut self) -> u64 {
        self.file.as_mut().and_then(|f| f.stream_position().ok()).unwrap_or(0)
    }

    /// The complete lines written since the last call.
    fn lines(&mut self) -> Vec<String> {
        let Some(file) = self.file.as_mut() else { return Vec::new() };
        let mut data = Vec::new();
        if file.read_to_end(&mut data).is_err() || data.is_empty() {
            return Vec::new();
        }
        let mut all = std::mem::take(&mut self.rest);
        all.extend_from_slice(&data);
        // complete lines end with "\n"; what follows the last one waits
        let cut = all.iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1);
        let mut rest = all.split_off(cut);
        let mut lines: Vec<String> =
            if cut == 0 { Vec::new() } else { all[..cut - 1].split(|&b| b == b'\n').map(clean).collect() };
        if rest.len() > 4 * LINE_CHARS {
            // an endless line: do not collect it forever
            lines.push(clean(&rest));
            rest.clear();
        }
        self.rest = rest;
        lines
    }

    /// The last `count` lines of the file as it is now.
    fn last_lines(&mut self, count: usize) -> Vec<String> {
        let mut size: u64 = 64 * 1024;
        loop {
            if !self.open(Some(size)) {
                return Vec::new();
            }
            let whole = self.position() == 0;
            let found = self.lines();
            if found.len() > count || whole || size >= TAIL_BYTES {
                let skip = found.len().saturating_sub(count);
                return found.into_iter().skip(skip).collect();
            }
            size = (size * 4).min(TAIL_BYTES);
        }
    }

    /// "rotated", "truncated" or None: is the open file still the log?
    fn changed(&mut self) -> Option<&'static str> {
        let info = std::fs::metadata(&self.path).ok()?; // none between a rotation's rename and the new file
        if self.file.is_none() || (info.dev(), info.ino()) != self.inode {
            return Some("rotated");
        }
        if info.len() < self.position() {
            return Some("truncated");
        }
        None
    }
}

/// What Python's str.isprintable() would refuse: control and format
/// characters, separators other than the space, private use.
fn printable(ch: char) -> bool {
    if ch == ' ' {
        return true;
    }
    if ch.is_control() || ch.is_whitespace() {
        return false;
    }
    !matches!(ch,
        '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{180e}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        | '\u{fff9}'..='\u{fffb}' | '\u{e000}'..='\u{f8ff}' | '\u{e0000}'..='\u{e007f}'
        | '\u{f0000}'..='\u{10ffff}')
}

fn clean(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let text = ANSI.replace_all(&text, "");
    let text = text.trim_end_matches('\r');
    let mut out = String::with_capacity(text.len());
    for (count, ch) in text.chars().enumerate() {
        if count == LINE_CHARS {
            out.push_str(" ...");
            break;
        }
        out.push(if ch == '\t' || printable(ch) { ch } else { ' ' });
    }
    out
}

struct Printer {
    wanted: &'static str,
    grep: String,
    levels: bool,
    buffer: String,
}

impl Printer {
    fn line(&mut self, text: &str) {
        let mark = level(text);
        if !self.wanted.contains(mark) || (!self.grep.is_empty() && !text.to_lowercase().contains(&self.grep)) {
            return;
        }
        if self.levels {
            self.buffer.push(mark);
            self.buffer.push('\t');
        }
        self.buffer.push_str(text);
        self.buffer.push('\n');
    }

    /// Something about the log itself: only told to programs (--levels).
    fn note(&mut self, text: &str) {
        if self.levels {
            self.buffer.push_str("!\t");
            self.buffer.push_str(text);
            self.buffer.push('\n');
        }
    }

    fn flush(&mut self) {
        if !self.buffer.is_empty() {
            emit(self.buffer.as_bytes());
            self.buffer.clear();
        }
    }
}

fn follow_wait(prefix: &Path) -> Duration {
    if power::saving(prefix) { FOLLOW_SAVING } else { FOLLOW }
}

fn cmd_show(prefix: &Path, args: &Args) {
    let wanted = args.log.as_deref().unwrap_or_default();
    let Some(source) = sources(prefix).into_iter().find(|s| s.id == wanted) else {
        fail(TOOL, &format!("there is no log '{wanted}' (see: lamppost logs --list)"), 2)
    };
    let mut out = Printer {
        wanted: match args.level.as_deref() {
            Some("error") => "E",
            Some("warn") => "EW",
            _ => "EWI",
        },
        grep: args.grep.to_lowercase(),
        levels: args.levels,
        buffer: String::new(),
    };
    let exists = source.path.is_file();
    if !exists && !args.follow {
        fail(TOOL, &format!("{} has not been written yet", source.path.display()), 1);
    }
    let mut tail = Tail::new(source.path);
    if exists {
        for text in tail.last_lines(args.lines) {
            out.line(&text);
        }
    }
    out.flush();
    if !args.follow {
        return;
    }
    if !exists {
        out.note("waiting");
        out.flush();
    }
    let mut wait = follow_wait(prefix);
    let mut checked = Instant::now();
    loop {
        std::thread::sleep(wait);
        if checked.elapsed() >= POWER_CHECK {
            wait = follow_wait(prefix);
            checked = Instant::now();
        }
        if let Some(what) = tail.changed() {
            let created = tail.file.is_none();
            // what the old file still got before it was moved away
            for text in tail.lines() {
                out.line(&text);
            }
            if tail.open(None) {
                out.note(if created { "created" } else { what });
            }
        }
        for text in tail.lines() {
            out.line(&text);
        }
        out.flush();
    }
}

// ------------------------------------------------------------------ arguments
struct Args {
    prefix: PathBuf,
    log: Option<String>,
    list: bool,
    ini: bool,
    lines: usize,
    follow: bool,
    level: Option<String>,
    grep: String,
    levels: bool,
}

const USAGE: &str = "usage: lamppost logs [-h] [--list] [-n N] [-f] [--level {error,warn}] [--grep TEXT] [--levels] [log]";

fn usage_error(message: &str) -> ! {
    eprintln!("{USAGE}\n{TOOL}: error: {message}");
    std::process::exit(2);
}

fn help() -> ! {
    emit(
        format!(
            "{USAGE}\n\nThe log files of LAMPPost's modules, databases and apps.\n\n\
             positional arguments:\n  log                   a name from --list\n\n\
             options:\n  -h, --help            show this help message and exit\n\
             \x20 --list                the logs there are\n\
             \x20 -n, --lines N         the last N lines (default 50)\n\
             \x20 -f, --follow          keep printing what is appended\n\
             \x20 --level {{error,warn}}  only errors, or warnings and errors\n\
             \x20 --grep TEXT           only lines that contain TEXT\n\
             \x20 --levels              start every line with its level (E, W or I) and a tab; for programs\n"
        )
        .as_bytes(),
    );
    std::process::exit(0);
}

fn parse_args() -> Args {
    let mut args = Args {
        prefix: PathBuf::from("/opt/lamppost"),
        log: None,
        list: false,
        ini: false,
        lines: 50,
        follow: false,
        level: None,
        grep: String::new(),
        levels: false,
    };
    let mut given = std::env::args().skip(1);
    let mut only_positional = false;
    while let Some(arg) = given.next() {
        if only_positional || !arg.starts_with('-') || arg == "-" {
            if args.log.is_some() {
                usage_error(&format!("unrecognized arguments: {arg}"));
            }
            args.log = Some(arg);
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ if arg.starts_with("-n") && arg.len() > 2 && !arg.starts_with("--") => ("-n".to_string(), Some(arg[2..].to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = |what: &str| -> String {
            inline.clone().or_else(|| given.next()).unwrap_or_else(|| usage_error(&format!("argument {what}: expected one argument")))
        };
        match name.as_str() {
            "--" => only_positional = true,
            "-h" | "--help" => help(),
            "--list" => args.list = true,
            "--ini" => args.ini = true,
            "-f" | "--follow" => args.follow = true,
            "--levels" => args.levels = true,
            "--prefix" => args.prefix = PathBuf::from(value("--prefix")),
            "-n" | "--lines" => {
                let text = value("-n/--lines");
                args.lines = match text.trim().parse::<i64>() {
                    Ok(n) if n < 0 => fail(TOOL, "-n needs a number from 0 upwards", 2),
                    Ok(n) => n as usize,
                    Err(_) => usage_error(&format!("argument -n/--lines: invalid int value: '{text}'")),
                };
            }
            "--level" => {
                let text = value("--level");
                if text != "error" && text != "warn" {
                    usage_error(&format!("argument --level: invalid choice: '{text}' (choose from 'error', 'warn')"));
                }
                args.level = Some(text);
            }
            "--grep" => args.grep = value("--grep"),
            _ => usage_error(&format!("unrecognized arguments: {arg}")),
        }
    }
    args
}

fn main() {
    let args = parse_args();
    if args.list || args.log.is_none() {
        cmd_list(&args.prefix, args.ini);
    } else {
        cmd_show(&args.prefix, &args);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(level("[php:warn] PHP Warning:  Undefined variable"), 'W');
        assert_eq!(level("[php:error] PHP Fatal error:  Uncaught Exception"), 'E');
        assert_eq!(level("[core:notice] the last line"), 'I');
        assert_eq!(level(r#"127.0.0.1 - - [05/Oct/2026] "GET /missing HTTP/1.1" 404 196"#), 'W');
        assert_eq!(level(r#"127.0.0.1 - - [05/Oct/2026] "POST /buy HTTP/1.1" 500 0"#), 'E');
        assert_eq!(level(r#"127.0.0.1 - - [05/Oct/2026] "GET / HTTP/1.1" 200 512"#), 'I');
        assert_eq!(level("LOG:  database system is ready"), 'I');
        assert_eq!(level("2026-10-05 [Warning] Aborted connection"), 'W');
        assert_eq!(level("something failed badly"), 'E');
        assert_eq!(level("this is deprecated"), 'W');
        assert_eq!(level("all good"), 'I');
        assert_eq!(level("[Note] InnoDB: errors were fixed"), 'I');
    }

    #[test]
    fn cleaning() {
        assert_eq!(clean(b"\x1b[32m  VITE v7.1.0\x1b[0m  ready\r"), "  VITE v7.1.0  ready");
        assert_eq!(clean("a\u{202e}b\tc\x07".as_bytes()), "a b\tc ");
        let long = "x".repeat(LINE_CHARS + 10);
        assert_eq!(clean(long.as_bytes()).chars().count(), LINE_CHARS + 4);
        assert_eq!(clean(b"bad \xff byte"), "bad \u{fffd} byte");
    }
}
