//! LAMPPost mail catcher.
//!
//! A tiny SMTP server on 127.0.0.1:25 that accepts every message and saves it
//! as an .eml file in <prefix>/mailoutput instead of delivering it. Nothing is
//! ever sent to the internet.
//!
//! Runs as your normal user (port 25 is unlocked by
//! /etc/sysctl.d/50-lamppost.conf) and daemonizes itself. If it is ever started
//! as root, it drops privileges to --user before accepting any connection.
//!
//! Any login (AUTH PLAIN or LOGIN) is accepted, so an application configured
//! with an SMTP user and password sends its mail here unchanged.
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

const TOOL: &str = "mail-catcher";
const HOSTNAME: &str = "localhost";
const IDENT: &str = "LAMPPost mail catcher (catches all mail)";
/// what EHLO announces; bigger messages are refused
const MAX_MESSAGE: usize = 32 * 1024 * 1024;
const MAX_LINE: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 64;
const MAX_RECIPIENTS: usize = 1000;
const IDLE: Duration = Duration::from_secs(300);

struct Catcher {
    outdir: PathBuf,
    logfile: PathBuf,
    counter: AtomicU64,
    connections: AtomicUsize,
}

impl Catcher {
    fn log(&self, message: &str) {
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.logfile) {
            let _ = writeln!(file, "{stamp}  {message}");
        }
    }

    /// Saves one message; the reply for the client.
    fn save(&self, from: &str, to: &[String], content: &[u8]) -> String {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let number = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let name = format!("mail-{stamp}-{}-{number}.eml", std::process::id());
        let mut data = format!("X-LAMPPost-Mail-From: {from}\r\nX-LAMPPost-Rcpt-To: {}\r\n", to.join(", ")).into_bytes();
        data.extend_from_slice(content);
        // caught mail often holds password-reset links: only the owner reads it
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.outdir.join(&name))
            .and_then(|mut file| file.write_all(&data));
        match written {
            Ok(()) => {
                self.log(&format!("saved {name}  from={from}  to={}", to.join(",")));
                "250 OK: message saved by LAMPPost (not delivered)".to_string()
            }
            Err(error) => {
                self.log(&format!("could not save {name}: {error}"));
                "451 Requested action aborted: could not save the message".to_string()
            }
        }
    }
}

// ----------------------------------------------------------------- one client
struct Session<'a> {
    catcher: &'a Catcher,
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    greeted: bool,
    from: Option<String>,
    to: Vec<String>,
}

enum Line {
    Text(Vec<u8>),
    TooLong,
    Closed,
}

impl Session<'_> {
    fn reply(&mut self, text: &str) -> bool {
        self.writer.write_all(format!("{text}\r\n").as_bytes()).is_ok()
    }

    /// One line without its line ending ("\r\n", or a bare "\n").
    fn read_line(&mut self) -> Line {
        let mut line = Vec::new();
        match (&mut self.reader).take(MAX_LINE as u64 + 2).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => Line::Closed,
            Ok(_) if !line.ends_with(b"\n") => {
                if line.len() > MAX_LINE {
                    // skip the rest of it
                    let mut rest = Vec::new();
                    let _ = self.reader.read_until(b'\n', &mut rest);
                    Line::TooLong
                } else {
                    Line::Closed
                }
            }
            Ok(_) => {
                line.pop();
                if line.ends_with(b"\r") {
                    line.pop();
                }
                Line::Text(line)
            }
        }
    }

    fn reset(&mut self) {
        self.from = None;
        self.to.clear();
    }

    fn run(&mut self) {
        if !self.reply(&format!("220 {HOSTNAME} {IDENT}")) {
            return;
        }
        loop {
            let line = match self.read_line() {
                Line::Closed => return,
                Line::TooLong => {
                    if !self.reply("500 Error: line too long") {
                        return;
                    }
                    continue;
                }
                Line::Text(line) => String::from_utf8_lossy(&line).into_owned(),
            };
            let (verb, arg) = match line.split_once(' ') {
                Some((verb, arg)) => (verb.to_ascii_uppercase(), arg.trim().to_string()),
                None => (line.trim().to_ascii_uppercase(), String::new()),
            };
            let keep_going = match verb.as_str() {
                "HELO" | "EHLO" if arg.is_empty() => self.reply(&format!("501 Syntax: {verb} hostname")),
                "HELO" => {
                    self.greeted = true;
                    self.reset();
                    self.reply(&format!("250 {HOSTNAME}"))
                }
                "EHLO" => {
                    self.greeted = true;
                    self.reset();
                    self.writer
                        .write_all(
                            format!(
                                "250-{HOSTNAME}\r\n250-SIZE {MAX_MESSAGE}\r\n250-8BITMIME\r\n250-SMTPUTF8\r\n\
                                 250-AUTH PLAIN LOGIN\r\n250 HELP\r\n"
                            )
                            .as_bytes(),
                        )
                        .is_ok()
                }
                "AUTH" => self.auth(&arg),
                "MAIL" => self.mail(&arg),
                "RCPT" => self.rcpt(&arg),
                "DATA" => self.data(),
                "RSET" => {
                    self.reset();
                    self.reply("250 OK")
                }
                "NOOP" => self.reply("250 OK"),
                "VRFY" => self.reply("252 Cannot VRFY user, but will accept message and attempt delivery"),
                "HELP" => self.reply("250 Supported commands: AUTH DATA EHLO HELO HELP MAIL NOOP QUIT RCPT RSET VRFY"),
                "QUIT" => {
                    self.reply("221 Bye");
                    return;
                }
                "" => self.reply("500 Error: bad syntax"),
                _ => self.reply(&format!("500 Error: command \"{verb}\" not recognized")),
            };
            if !keep_going {
                return;
            }
        }
    }

    /// Every login is fine: nothing is ever delivered anyway.
    fn auth(&mut self, arg: &str) -> bool {
        if !self.greeted {
            return self.reply("503 Error: send HELO first");
        }
        let mut words = arg.split_whitespace();
        let method = words.next().unwrap_or("").to_ascii_uppercase();
        let initial = words.next();
        let questions: &[&str] = match (method.as_str(), initial) {
            ("PLAIN", Some(_)) => &[],
            ("PLAIN", None) => &[""],
            ("LOGIN", Some(_)) => &["UGFzc3dvcmQ6"],
            ("LOGIN", None) => &["VXNlcm5hbWU6", "UGFzc3dvcmQ6"],
            _ => return self.reply("504 5.5.4 Unrecognized authentication type"),
        };
        for question in questions {
            if !self.reply(&format!("334 {question}")) {
                return false;
            }
            match self.read_line() {
                Line::Closed => return false,
                Line::Text(answer) if answer == b"*" => return self.reply("501 5.7.0 Auth aborted"),
                _ => {}
            }
        }
        self.reply("235 2.7.0 Authentication successful")
    }

    fn mail(&mut self, arg: &str) -> bool {
        if !self.greeted {
            return self.reply("503 Error: send HELO first");
        }
        if self.from.is_some() {
            return self.reply("503 Error: nested MAIL command");
        }
        let Some(address) = address_after(arg, "FROM:") else {
            return self.reply("501 Syntax: MAIL FROM: <address>");
        };
        if let Some(size) = parameter(arg, "SIZE").and_then(|s| s.parse::<usize>().ok())
            && size > MAX_MESSAGE
        {
            return self.reply("552 Error: message size exceeds fixed maximum message size");
        }
        self.from = Some(address);
        self.reply("250 OK")
    }

    fn rcpt(&mut self, arg: &str) -> bool {
        if !self.greeted {
            return self.reply("503 Error: send HELO first");
        }
        if self.from.is_none() {
            return self.reply("503 Error: need MAIL command");
        }
        let Some(address) = address_after(arg, "TO:") else {
            return self.reply("501 Syntax: RCPT TO: <address>");
        };
        if self.to.len() >= MAX_RECIPIENTS {
            return self.reply("452 Error: too many recipients");
        }
        self.to.push(address);
        self.reply("250 OK")
    }

    fn data(&mut self) -> bool {
        if !self.greeted {
            return self.reply("503 Error: send HELO first");
        }
        if self.to.is_empty() {
            return self.reply("503 Error: need RCPT command");
        }
        if !self.reply("354 End data with <CR><LF>.<CR><LF>") {
            return false;
        }
        let mut content = Vec::new();
        let mut too_big = false;
        // a very long line arrives in pieces; only the start of a line can
        // end the message or carry an extra dot
        let mut line_start = true;
        loop {
            let mut piece = Vec::new();
            match (&mut self.reader).take(MAX_LINE as u64).read_until(b'\n', &mut piece) {
                Ok(0) | Err(_) => return false,
                Ok(_) => {}
            }
            let starts = line_start;
            line_start = piece.ends_with(b"\n");
            if starts && (piece == b".\r\n" || piece == b".\n") {
                break;
            }
            // a line that starts with a dot was sent with one more
            let piece = if starts && piece.starts_with(b"..") { &piece[1..] } else { &piece[..] };
            if content.len() + piece.len() > MAX_MESSAGE {
                too_big = true;
                content = Vec::new();
            }
            if !too_big {
                content.extend_from_slice(piece);
            }
        }
        let reply = if too_big {
            "552 Error: Too much mail data".to_string()
        } else {
            let from = self.from.clone().unwrap_or_default();
            self.catcher.save(&from, &self.to, &content)
        };
        self.reset();
        self.reply(&reply)
    }
}

/// "FROM:<a@b.c> SIZE=100" -> "a@b.c"; "<>" (a bounce) is an empty address.
fn address_after(arg: &str, keyword: &str) -> Option<String> {
    if arg.len() < keyword.len() || !arg[..keyword.len()].eq_ignore_ascii_case(keyword) {
        return None;
    }
    let rest = arg[keyword.len()..].trim_start();
    if let Some(inner) = rest.strip_prefix('<') {
        let end = inner.find('>')?;
        return Some(inner[..end].to_string());
    }
    let address = rest.split_whitespace().next()?;
    Some(address.to_string())
}

/// The value of a MAIL parameter such as SIZE=1234.
fn parameter<'a>(arg: &'a str, name: &str) -> Option<&'a str> {
    let after = arg.rsplit_once('>').map_or(arg, |(_, rest)| rest);
    after.split_whitespace().find_map(|word| {
        let (key, value) = word.split_once('=')?;
        key.eq_ignore_ascii_case(name).then_some(value)
    })
}

fn serve(catcher: Arc<Catcher>, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(IDLE));
    let _ = stream.set_write_timeout(Some(IDLE));
    let Ok(writer) = stream.try_clone() else { return };
    let mut session = Session {
        catcher: &catcher,
        reader: BufReader::new(stream),
        writer,
        greeted: false,
        from: None,
        to: Vec::new(),
    };
    session.run();
}

// -------------------------------------------------------------- the process
fn drop_privileges(user: &str) {
    let Ok(name) = std::ffi::CString::new(user) else { lamppost_tools::fail(TOOL, "bad user name", 1) };
    // SAFETY: getpwnam returns a pointer to static storage or null; it is read
    // right away, before anything else could call it again
    let (uid, gid) = unsafe {
        let pw = libc::getpwnam(name.as_ptr());
        if pw.is_null() {
            lamppost_tools::fail(TOOL, &format!("unknown user {user}"), 1);
        }
        ((*pw).pw_uid, (*pw).pw_gid)
    };
    if uid == 0 {
        lamppost_tools::fail(TOOL, "refusing to run as root", 1);
    }
    // SAFETY: plain system calls; any failure stops the program before it serves
    let ok = unsafe { libc::setgroups(0, std::ptr::null()) == 0 && libc::setgid(gid) == 0 && libc::setuid(uid) == 0 };
    if !ok {
        lamppost_tools::fail(TOOL, &format!("could not switch to user {user}"), 1);
    }
}

/// The classic double fork: no terminal, a session of its own, the folder "/".
fn daemonize() {
    // SAFETY: called before any thread exists, so fork() copies one thread only
    unsafe {
        if libc::fork() != 0 {
            libc::_exit(0);
        }
        libc::setsid();
        if libc::fork() != 0 {
            libc::_exit(0);
        }
        libc::chdir(c"/".as_ptr());
        let devnull = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
        if devnull >= 0 {
            for fd in 0..3 {
                libc::dup2(devnull, fd);
            }
        }
    }
}

/// SIGTERM and SIGINT go to one thread that writes the last log line and
/// removes the PID file; every other thread never sees them.
fn handle_stop_signals(catcher: Arc<Catcher>, pidfile: PathBuf) {
    // SAFETY: a signal set on the stack, initialised by sigemptyset
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    std::thread::spawn(move || {
        let mut signal = 0;
        // SAFETY: waits for the signals blocked above
        unsafe { libc::sigwait(&set, &mut signal) };
        catcher.log("Mail catcher stopped");
        let _ = std::fs::remove_file(&pidfile);
        std::process::exit(0);
    });
}

struct Args {
    user: Option<String>,
    prefix: PathBuf,
    port: u16,
}

fn parse_args() -> Args {
    let usage = "usage: mail-catcher [-h] [--user USER] --prefix PREFIX [--port PORT]";
    let bad = |message: &str| -> ! {
        eprintln!("{usage}\nmail-catcher: error: {message}");
        std::process::exit(2)
    };
    let (mut user, mut prefix, mut port) = (None, None, 25u16);
    let mut given = std::env::args().skip(1);
    while let Some(arg) = given.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = || inline.clone().or_else(|| given.next()).unwrap_or_else(|| bad(&format!("argument {name}: expected one argument")));
        match name.as_str() {
            "-h" | "--help" => {
                println!("{usage}");
                std::process::exit(0);
            }
            "--user" => user = Some(value()),
            "--prefix" => prefix = Some(PathBuf::from(value())),
            "--port" => {
                let text = value();
                port = text.parse().unwrap_or_else(|_| bad(&format!("argument --port: invalid int value: '{text}'")));
            }
            _ => bad(&format!("unrecognized arguments: {arg}")),
        }
    }
    let prefix = prefix.unwrap_or_else(|| bad("the following arguments are required: --prefix"));
    Args { user, prefix, port }
}

fn main() {
    let args = parse_args();
    let outdir = args.prefix.join("mailoutput");
    let maildir = args.prefix.join("mail");
    let pidfile = maildir.join("mail.pid");
    let logfile = maildir.join("mail.log");

    let (listener, local_only) = lamppost_tools::process::listen("127.0.0.1", args.port).unwrap_or_else(|error| {
        lamppost_tools::fail(TOOL, &format!("cannot listen on 127.0.0.1:{}: {error}", args.port), 1)
    });

    // SAFETY: getuid and umask cannot fail
    if unsafe { libc::getuid() } == 0 {
        let Some(user) = &args.user else { lamppost_tools::fail(TOOL, "running as root requires --user", 1) };
        drop_privileges(user);
    }
    unsafe { libc::umask(0o022) };
    if let Err(error) = create_private_dir(&outdir) {
        lamppost_tools::fail(TOOL, &format!("cannot create {}: {error}", outdir.display()), 1);
    }

    daemonize();
    let _ = std::fs::write(&pidfile, format!("{}\n", std::process::id()));

    let catcher = Arc::new(Catcher {
        outdir: outdir.clone(),
        logfile,
        counter: AtomicU64::new(0),
        connections: AtomicUsize::new(0),
    });
    let address = if local_only { "all interfaces (macOS), for this computer only, port " } else { "127.0.0.1:" };
    catcher.log(&format!("Mail catcher started on {address}{}, saving to {}", args.port, outdir.display()));
    handle_stop_signals(catcher.clone(), pidfile);

    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        if local_only && !stream.peer_addr().is_ok_and(|peer| lamppost_tools::process::is_local(peer.ip())) {
            continue;
        }
        if catcher.connections.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            let _ = stream.write_all(b"421 Too many connections, try again later\r\n");
            continue;
        }
        catcher.connections.fetch_add(1, Ordering::Relaxed);
        let catcher = catcher.clone();
        std::thread::spawn(move || {
            serve(catcher.clone(), stream);
            catcher.connections.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

/// mkdir -p with mode 0700 for the folders it creates.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(address_after("FROM:<shop@example.test> SIZE=12", "FROM:").as_deref(), Some("shop@example.test"));
        assert_eq!(address_after("from: <a@b>", "FROM:").as_deref(), Some("a@b"));
        assert_eq!(address_after("FROM:<>", "FROM:").as_deref(), Some(""));
        assert_eq!(address_after("TO:plain@x.test", "TO:").as_deref(), Some("plain@x.test"));
        assert_eq!(address_after("TO <x>", "TO:"), None);
        assert_eq!(parameter("FROM:<a@b> SIZE=1234 BODY=8BITMIME", "size"), Some("1234"));
        assert_eq!(parameter("FROM:<size=9@b>", "SIZE"), None);
    }
}
