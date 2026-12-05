//! LAMPPost FTP server.
//!
//! Runs as your normal user. Users, passwords and folders are defined in
//! <prefix>/ftp/lamppost-ftp.ini - its own user list, so these are FTP-only
//! accounts, not your Linux password. Every user is locked into their home
//! folder: no path, "..", or symlink leads outside it.
//!
//! What it speaks: RFC 959 with passive (PASV, EPSV) and active (PORT, EPRT)
//! data connections, REST, SIZE, MDTM, MFMT, MLSD/MLST, SITE CHMOD, UTF-8
//! names - what FileZilla, WinSCP, lftp, curl, IDE plugins and file managers
//! use. No TLS: it listens on this computer only (127.0.0.1) by default.
//!
//! The log (ftp/logs/ftpd.log) uses the line format of pyftpdlib, the server
//! LAMPPost used before, so old and new log lines read alike.
use lamppost_tools::ini::Ini;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOOL: &str = "lamppost-ftpd";
const PERMISSIONS: &str = "elradfmwMT";
const MAX_CONNECTIONS: usize = 32;
const MAX_LOGIN_ATTEMPTS: u32 = 3;
const AUTH_FAILED_DELAY: Duration = Duration::from_secs(3);
const IDLE: Duration = Duration::from_secs(300);
const DATA_CONNECT: Duration = Duration::from_secs(30);
const MAX_LINE: u64 = 8192;
const CHUNK: usize = 64 * 1024;

struct User {
    name: String,
    password: String,
    /// canonical, so a path inside can be recognised as such
    home: PathBuf,
    perms: String,
}

struct Server {
    users: Vec<User>,
    banner: String,
    passive: (u16, u16),
    log: Mutex<Option<File>>,
    connections: AtomicUsize,
}

impl Server {
    fn log(&self, message: &str) {
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S,%3f");
        if let Ok(mut log) = self.log.lock()
            && let Some(file) = log.as_mut()
        {
            let _ = writeln!(file, "{stamp}  {message}");
        }
    }
}

// --------------------------------------------------------------- the sessions
enum Data {
    None,
    Passive(TcpListener),
    Active(SocketAddr),
}

/// A failed command: the reply's code and text.
struct Refusal(u16, String);

type Reply = Result<String, Refusal>;

fn refuse<T>(code: u16, text: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(code, text.into()))
}

/// "550 No such file or directory." and the like, for a failed file operation.
fn io_refusal(error: &std::io::Error) -> Refusal {
    let text = match error.kind() {
        std::io::ErrorKind::NotFound => "No such file or directory".to_string(),
        std::io::ErrorKind::PermissionDenied => "Permission denied".to_string(),
        std::io::ErrorKind::AlreadyExists => "File exists".to_string(),
        _ => {
            let text = error.to_string();
            // "Directory not empty (os error 39)" -> "Directory not empty"
            text.split(" (os error").next().unwrap_or(&text).to_string()
        }
    };
    Refusal(550, format!("{text}."))
}

/// "/a/b": a path as the client sees it, inside the user's home.
fn normalize(cwd: &str, arg: &str) -> String {
    let joined = if arg.starts_with('/') { arg.to_string() } else { format!("{cwd}/{arg}") };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    format!("/{}", parts.join("/"))
}

/// A path with every existing part resolved (symlinks, ".."), like Python's
/// os.path.realpath: the part that does not exist yet is appended as it is.
fn resolve(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(real) = existing.canonicalize() {
            let mut real = real;
            for part in missing.iter().rev() {
                real.push(part);
            }
            return real;
        }
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name);
                existing = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

struct Session<'a> {
    server: &'a Server,
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    peer: SocketAddr,
    local: SocketAddr,
    user: Option<&'a User>,
    pending_user: Option<String>,
    attempts: u32,
    cwd: String,
    ascii: bool,
    rest: u64,
    rename_from: Option<(String, PathBuf)>,
    data: Data,
}

impl<'a> Session<'a> {
    fn log(&self, message: &str) {
        let name = self.user.map_or_else(|| self.pending_user.clone().unwrap_or_default(), |u| u.name.clone());
        self.server.log(&format!("{}:{}-[{name}] {message}", self.peer.ip(), self.peer.port()));
    }

    fn send(&mut self, text: &str) -> bool {
        self.writer.write_all(format!("{text}\r\n").as_bytes()).is_ok()
    }

    fn user(&self) -> &'a User {
        self.user.expect("only called once logged in")
    }

    fn need(&self, perm: char) -> Result<(), Refusal> {
        if self.user().perms.contains(perm) { Ok(()) } else { refuse(550, "Not enough privileges.") }
    }

    /// The path of an argument: (as the client sees it, on disk). Refused when
    /// it leads outside the home folder.
    fn path(&self, arg: &str) -> Result<(String, PathBuf), Refusal> {
        let shown = normalize(&self.cwd, arg);
        let home = &self.user().home;
        let real = home.join(shown.trim_start_matches('/'));
        let resolved = resolve(&real);
        if resolved != *home && !resolved.starts_with(home) {
            return refuse(550, format!("'{shown}' points to a path which is outside the user's root directory."));
        }
        Ok((shown, real))
    }

    fn run(&mut self) {
        if !self.send(&format!("220 {}", self.server.banner)) {
            return;
        }
        loop {
            let mut line = Vec::new();
            match (&mut self.reader).take(MAX_LINE).read_until(b'\n', &mut line) {
                Ok(0) => break,
                Err(error) => {
                    if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
                        self.send("421 Control connection timed out.");
                    }
                    break;
                }
                Ok(_) if !line.ends_with(b"\n") => {
                    if line.len() as u64 >= MAX_LINE {
                        self.send("500 Command too long.");
                    }
                    break;
                }
                Ok(_) => {}
            }
            let text = String::from_utf8_lossy(&line);
            // Telnet IAC sequences some clients send with ABOR
            let text: String = text.trim_end_matches(['\r', '\n']).chars().filter(|c| !matches!(*c as u32, 0xF0..=0xFF) || c.is_alphabetic()).collect();
            let (verb, arg) = match text.split_once(' ') {
                Some((verb, arg)) => (verb.to_ascii_uppercase(), arg.to_string()),
                None => (text.to_ascii_uppercase(), String::new()),
            };
            if verb == "QUIT" {
                self.send("221 Goodbye.");
                break;
            }
            if !self.command(&verb, &arg) {
                break;
            }
        }
        self.log("FTP session closed (disconnect).");
    }

    /// One command; false ends the session.
    fn command(&mut self, verb: &str, arg: &str) -> bool {
        const OPEN: &[&str] = &["USER", "PASS", "FEAT", "SYST", "OPTS", "HELP", "NOOP", "AUTH", "STAT"];
        if self.user.is_none() && !OPEN.contains(&verb) {
            return self.send("530 Log in with USER and PASS first.");
        }
        let needs_arg = [
            "USER", "CWD", "XCWD", "RETR", "STOR", "APPE", "DELE", "RMD", "XRMD", "MKD", "XMKD", "RNFR", "RNTO", "SIZE",
            "MDTM", "MFMT", "TYPE", "MODE", "STRU", "PORT", "EPRT", "REST", "SITE", "OPTS",
        ];
        if needs_arg.contains(&verb) && arg.trim().is_empty() {
            return self.send("501 Syntax error: command needs an argument.");
        }
        // a REST position counts for the next transfer only
        let rest = std::mem::take(&mut self.rest);
        let reply = match verb {
            "USER" => self.cmd_user(arg),
            "PASS" => return self.cmd_pass(arg),
            "SYST" => Ok("215 UNIX Type: L8".into()),
            "FEAT" => Ok("211-Features supported:\r\n EPRT\r\n EPSV\r\n MDTM\r\n MFMT\r\n MLST type*;perm*;size*;modify*;\r\n \
                          REST STREAM\r\n SIZE\r\n TVFS\r\n UTF8\r\n211 End FEAT."
                .into()),
            "OPTS" => cmd_opts(arg),
            "HELP" => Ok("214-The following commands are recognized:\r\n ABOR ALLO APPE CDUP CWD DELE EPRT EPSV FEAT HELP LIST MDTM MFMT MKD \
                          MLSD MLST MODE NLST NOOP OPTS PASS PASV PORT PWD QUIT REST RETR RMD RNFR RNTO SITE SIZE STAT STOR STRU SYST TYPE \
                          USER XCUP XCWD XMKD XPWD XRMD\r\n214 Help command successful."
                .into()),
            "NOOP" => Ok("200 I successfully done nothin'.".into()),
            "AUTH" => refuse(502, "AUTH is not supported: LAMPPost's FTP server is for this computer only."),
            "STAT" => self.cmd_stat(arg),
            "PWD" | "XPWD" => Ok(format!("257 \"{}\" is the current directory.", self.cwd.replace('"', "\"\""))),
            "CWD" | "XCWD" => self.cmd_cwd(arg),
            "CDUP" | "XCUP" => self.cmd_cwd(".."),
            "TYPE" => self.cmd_type(arg),
            "MODE" => match arg.trim().to_ascii_uppercase().as_str() {
                "S" => Ok("200 Transfer mode set to: S".into()),
                _ => refuse(504, "Unimplemented MODE type."),
            },
            "STRU" => match arg.trim().to_ascii_uppercase().as_str() {
                "F" => Ok("200 File transfer structure set to: F.".into()),
                _ => refuse(504, "Unimplemented STRU type."),
            },
            "ALLO" => Ok("202 No storage allocation necessary.".into()),
            "PASV" => self.cmd_pasv(false),
            "EPSV" => self.cmd_pasv(true),
            "PORT" => self.cmd_port(arg, false),
            "EPRT" => self.cmd_port(arg, true),
            "REST" => match arg.trim().parse::<u64>() {
                Ok(position) => {
                    self.rest = position;
                    Ok(format!("350 Restarting at position {position}."))
                }
                Err(_) => refuse(501, "Invalid parameter."),
            },
            "LIST" | "NLST" | "MLSD" => return self.cmd_list(verb, arg),
            "MLST" => self.cmd_mlst(arg),
            "RETR" => return self.cmd_retr(arg, rest),
            "STOR" => return self.cmd_store(arg, rest, false),
            "APPE" => return self.cmd_store(arg, 0, true),
            "DELE" => self.cmd_dele(arg),
            "RMD" | "XRMD" => self.cmd_rmd(arg),
            "MKD" | "XMKD" => self.cmd_mkd(arg),
            "RNFR" => self.cmd_rnfr(arg),
            "RNTO" => self.cmd_rnto(arg),
            "SIZE" => self.cmd_size(arg),
            "MDTM" => self.cmd_mdtm(arg),
            "MFMT" => self.cmd_mfmt(arg),
            "SITE" => self.cmd_site(arg),
            "ABOR" => {
                self.data = Data::None;
                Ok("225 No transfer to abort.".into())
            }
            _ => refuse(500, format!("Command \"{verb}\" not understood.")),
        };
        match reply {
            Ok(text) => self.send(&text),
            Err(Refusal(code, text)) => self.send(&format!("{code} {text}")),
        }
    }

    // ------------------------------------------------------------- logging in
    fn cmd_user(&mut self, name: &str) -> Reply {
        if self.user.is_some() {
            return refuse(503, "User already authenticated.");
        }
        self.pending_user = Some(name.trim().to_string());
        Ok("331 Username ok, send password.".into())
    }

    fn cmd_pass(&mut self, password: &str) -> bool {
        if self.user.is_some() {
            return self.send("503 User already authenticated.");
        }
        let Some(name) = self.pending_user.clone() else { return self.send("503 Login with USER first.") };
        let found = self.server.users.iter().find(|u| u.name == name && same(&u.password, password));
        match found {
            Some(user) => {
                self.user = Some(user);
                self.cwd = "/".into();
                self.log(&format!("USER '{name}' logged in."));
                self.send("230 Login successful.")
            }
            None => {
                self.attempts += 1;
                self.log(&format!("USER '{name}' failed login."));
                std::thread::sleep(AUTH_FAILED_DELAY);
                if self.attempts >= MAX_LOGIN_ATTEMPTS {
                    self.send("530 Maximum login attempts. Disconnecting.");
                    return false;
                }
                self.pending_user = None;
                self.send("530 Authentication failed.")
            }
        }
    }

    // ------------------------------------------------------------ navigating
    fn cmd_cwd(&mut self, arg: &str) -> Reply {
        self.need('e')?;
        let (shown, real) = self.path(arg)?;
        let info = std::fs::metadata(&real).map_err(|e| io_refusal(&e))?;
        if !info.is_dir() {
            return refuse(550, "Not a directory.");
        }
        self.cwd = shown;
        Ok(format!("250 \"{}\" is the current directory.", self.cwd.replace('"', "\"\"")))
    }

    fn cmd_type(&mut self, arg: &str) -> Reply {
        let kind = arg.trim().to_ascii_uppercase().replace(' ', "");
        match kind.as_str() {
            "A" | "AN" => {
                self.ascii = true;
                Ok("200 Type set to: ASCII.".into())
            }
            "I" | "L8" => {
                self.ascii = false;
                Ok("200 Type set to: Binary.".into())
            }
            _ => refuse(504, format!("Unsupported type \"{}\".", arg.trim())),
        }
    }

    fn cmd_stat(&mut self, arg: &str) -> Reply {
        if arg.trim().is_empty() || self.user.is_none() {
            let who = self.user.map_or("nobody (not logged in)".to_string(), |u| u.name.clone());
            return Ok(format!(
                "211-FTP server status:\r\n Connected to: {}:{}\r\n Logged in as: {who}\r\n TYPE: {}; STRUcture: File; MODE: Stream\r\n \
                 Data connection closed.\r\n211 End of status.",
                self.local.ip(),
                self.local.port(),
                if self.ascii { "ASCII" } else { "Binary" }
            ));
        }
        self.need('l')?;
        let (shown, real) = self.path(arg.trim())?;
        let lines = self.listing(&real, "LIST")?;
        Ok(format!("213-Status of \"{shown}\":\r\n{}213 End of status.", lines))
    }

    // ------------------------------------------------------- data connections
    fn cmd_pasv(&mut self, extended: bool) -> Reply {
        let ip = match self.local.ip() {
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => IpAddr::V4(v4),
                None if !extended => return refuse(425, "PASV is not supported over IPv6; use EPSV."),
                None => IpAddr::V6(v6),
            },
            v4 => v4,
        };
        let listener = self.passive_listener(self.local.ip()).map_err(|e| Refusal(425, format!("Can't open data connection: {e}.")))?;
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        self.data = Data::Passive(listener);
        if extended {
            return Ok(format!("229 Entering extended passive mode (|||{port}|)."));
        }
        let IpAddr::V4(v4) = ip else { return refuse(425, "PASV is not supported over IPv6; use EPSV.") };
        let o = v4.octets();
        Ok(format!("227 Entering passive mode ({},{},{},{},{},{}).", o[0], o[1], o[2], o[3], port >> 8, port & 255))
    }

    /// A free port of passive_ports in random order; any free port when all
    /// of them are taken (and the log says so).
    fn passive_listener(&self, ip: IpAddr) -> std::io::Result<TcpListener> {
        let (low, high) = self.server.passive;
        let count = (high - low) as u32 + 1;
        let start = (SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos())) % count;
        for i in 0..count {
            let port = low + ((start + i) % count) as u16;
            if let Ok(listener) = TcpListener::bind((ip, port)) {
                return Ok(listener);
            }
        }
        self.log(&format!("Can't find a free port within passive_ports {low}-{high}; using an ephemeral one."));
        TcpListener::bind((ip, 0))
    }

    fn cmd_port(&mut self, arg: &str, extended: bool) -> Reply {
        let address = if extended { parse_eprt(arg) } else { parse_port(arg) };
        let Some(address) = address else { return refuse(501, "Invalid parameter.") };
        // the data connection may only go back to the client itself
        if !same_host(address.ip(), self.peer.ip()) {
            return refuse(501, format!("Rejected data connection to foreign address {}:{}.", address.ip(), address.port()));
        }
        if address.port() < 1024 {
            return refuse(501, "Can't connect over a privileged port.");
        }
        self.data = Data::Active(address);
        Ok("200 Active data connection established.".into())
    }

    /// The data connection the last PASV, EPSV, PORT or EPRT prepared.
    fn open_data(&mut self) -> Result<TcpStream, Refusal> {
        let stream = match std::mem::replace(&mut self.data, Data::None) {
            Data::None => return refuse(425, "Use PORT or PASV first."),
            Data::Active(address) => {
                TcpStream::connect_timeout(&address, DATA_CONNECT).map_err(|_| Refusal(425, "Can't open data connection.".into()))?
            }
            Data::Passive(listener) => {
                let deadline = Instant::now() + DATA_CONNECT;
                loop {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() || !readable(&listener, left) {
                        return refuse(425, "Can't open data connection.");
                    }
                    let Ok((stream, from)) = listener.accept() else { continue };
                    if same_host(from.ip(), self.peer.ip()) {
                        break stream;
                    }
                    self.log(&format!("Rejected data connection from foreign address {}:{}.", from.ip(), from.port()));
                }
            }
        };
        let _ = stream.set_read_timeout(Some(IDLE));
        let _ = stream.set_write_timeout(Some(IDLE));
        Ok(stream)
    }

    /// Opens the data connection after "150"; false only when the control
    /// connection is gone.
    fn with_data(&mut self, work: impl FnOnce(&mut Self, &mut TcpStream) -> Reply) -> bool {
        if !self.send("150 File status okay. About to open data connection.") {
            return false;
        }
        let reply = match self.open_data() {
            Ok(mut stream) => {
                let reply = work(self, &mut stream);
                let _ = stream.shutdown(Shutdown::Both);
                reply
            }
            Err(refusal) => Err(refusal),
        };
        match reply {
            Ok(text) => self.send(&text),
            Err(Refusal(code, text)) => self.send(&format!("{code} {text}")),
        }
    }

    // ----------------------------------------------------------------- lists
    fn cmd_list(&mut self, verb: &str, arg: &str) -> bool {
        // "LIST -la" and "LIST -a dir": the options are those of ls; ignored
        let mut target = arg.trim();
        while target.starts_with('-') {
            target = target.split_once(' ').map_or("", |(_, rest)| rest.trim_start());
        }
        let prepared = self.need('l').and_then(|()| self.path(if target.is_empty() { "." } else { target }));
        let (shown, real) = match prepared {
            Ok(found) => found,
            Err(Refusal(code, text)) => {
                self.data = Data::None;
                return self.send(&format!("{code} {text}"));
            }
        };
        if verb == "MLSD" && !real.is_dir() {
            return self.send(&format!("501 No such directory: \"{shown}\"."));
        }
        let listing = match self.listing(&real, verb) {
            Ok(listing) => listing,
            Err(Refusal(code, text)) => {
                self.data = Data::None;
                return self.send(&format!("{code} {text}"));
            }
        };
        self.with_data(|_, stream| {
            stream.write_all(listing.as_bytes()).map_err(|_| Refusal(426, "Connection closed; transfer aborted.".into()))?;
            Ok("226 Transfer complete.".into())
        })
    }

    /// The lines of LIST, NLST or MLSD for a folder (or one file).
    fn listing(&self, real: &Path, verb: &str) -> Result<String, Refusal> {
        let info = std::fs::symlink_metadata(real).map_err(|e| io_refusal(&e))?;
        let entries: Vec<(String, PathBuf)> = if info.is_dir() || (info.file_type().is_symlink() && real.is_dir()) {
            let mut names: Vec<(String, PathBuf)> = std::fs::read_dir(real)
                .map_err(|e| io_refusal(&e))?
                .flatten()
                .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
                .collect();
            names.sort();
            names
        } else {
            vec![(real.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()), real.to_path_buf())]
        };
        let now = SystemTime::now();
        let mut out = String::new();
        for (name, path) in entries {
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            match verb {
                "NLST" => out.push_str(&format!("{name}\r\n")),
                "MLSD" => {
                    let Ok(meta) = std::fs::metadata(&path) else { continue };
                    out.push_str(&format!("{} {name}\r\n", self.facts(&meta)));
                }
                _ => {
                    let mut shown = name;
                    if meta.file_type().is_symlink()
                        && let Ok(target) = std::fs::read_link(&path)
                    {
                        shown = format!("{shown} -> {}", target.display());
                    }
                    out.push_str(&ls_line(&meta, &shown, now));
                }
            }
        }
        Ok(out)
    }

    /// "type=file;size=12;modify=20261107224000;perm=radfw;" for MLSD/MLST.
    fn facts(&self, meta: &std::fs::Metadata) -> String {
        let perms = &self.user().perms;
        let has = |c: char| perms.contains(c);
        let mut perm = String::new();
        if meta.is_dir() {
            for (c, p) in [('e', 'e'), ('l', 'l'), ('w', 'c'), ('m', 'm'), ('d', 'd'), ('f', 'f'), ('d', 'p')] {
                if has(c) {
                    perm.push(p);
                }
            }
        } else {
            for (c, p) in [('r', 'r'), ('a', 'a'), ('w', 'w'), ('d', 'd'), ('f', 'f')] {
                if has(c) {
                    perm.push(p);
                }
            }
        }
        format!(
            "type={};size={};modify={};perm={perm};",
            if meta.is_dir() { "dir" } else { "file" },
            meta.len(),
            utc_stamp(meta.mtime())
        )
    }

    fn cmd_mlst(&mut self, arg: &str) -> Reply {
        self.need('l')?;
        let (shown, real) = self.path(if arg.trim().is_empty() { "." } else { arg.trim() })?;
        let meta = std::fs::metadata(&real).map_err(|e| io_refusal(&e))?;
        Ok(format!("250-Listing \"{shown}\":\r\n {} {shown}\r\n250 End MLST.", self.facts(&meta)))
    }

    // -------------------------------------------------------------- transfers
    fn cmd_retr(&mut self, arg: &str, rest: u64) -> bool {
        let opened = self.need('r').and_then(|()| self.path(arg)).and_then(|(shown, real)| {
            let mut file = File::open(&real).map_err(|e| io_refusal(&e))?;
            let meta = file.metadata().map_err(|e| io_refusal(&e))?;
            if meta.is_dir() {
                return refuse(550, format!("\"{shown}\" is not retrievable."));
            }
            if rest > meta.len() {
                return refuse(554, "Invalid REST parameter.");
            }
            if rest > 0 {
                file.seek(SeekFrom::Start(rest)).map_err(|e| io_refusal(&e))?;
            }
            Ok((shown, file))
        });
        let (shown, mut file) = match opened {
            Ok(found) => found,
            Err(Refusal(code, text)) => {
                self.data = Data::None;
                return self.send(&format!("{code} {text}"));
            }
        };
        let started = Instant::now();
        let ascii = self.ascii;
        self.with_data(|session, stream| {
            let mut buffer = vec![0u8; CHUNK];
            let mut sent: u64 = 0;
            let result = loop {
                let read = match file.read(&mut buffer) {
                    Ok(0) => break Ok(()),
                    Ok(read) => read,
                    Err(e) => break Err(io_refusal(&e)),
                };
                let chunk = &buffer[..read];
                let written = if ascii { stream.write_all(&to_crlf(chunk)) } else { stream.write_all(chunk) };
                if written.is_err() {
                    break Err(Refusal(426, "Connection closed; transfer aborted.".into()));
                }
                sent += read as u64;
            };
            session.log(&format!(
                "RETR {shown} completed={} bytes={sent} seconds={:.3}",
                result.is_ok() as u8,
                started.elapsed().as_secs_f64()
            ));
            result.map(|()| "226 Transfer complete.".to_string())
        })
    }

    fn cmd_store(&mut self, arg: &str, rest: u64, append: bool) -> bool {
        let verb = if append { "APPE" } else { "STOR" };
        let opened = self.need(if append { 'a' } else { 'w' }).and_then(|()| self.path(arg)).and_then(|(shown, real)| {
            if real.is_dir() {
                return refuse(550, format!("\"{shown}\" is a directory."));
            }
            let mut options = OpenOptions::new();
            options.write(true).create(true);
            if append {
                options.append(true);
            } else if rest == 0 {
                options.truncate(true);
            }
            let mut file = options.open(&real).map_err(|e| io_refusal(&e))?;
            if rest > 0 {
                let size = file.metadata().map(|m| m.len()).unwrap_or(0);
                if rest > size {
                    return refuse(554, "Invalid REST parameter.");
                }
                file.seek(SeekFrom::Start(rest)).map_err(|e| io_refusal(&e))?;
            }
            Ok((shown, file))
        });
        let (shown, mut file) = match opened {
            Ok(found) => found,
            Err(Refusal(code, text)) => {
                self.data = Data::None;
                return self.send(&format!("{code} {text}"));
            }
        };
        let started = Instant::now();
        let ascii = self.ascii;
        self.with_data(|session, stream| {
            let mut buffer = vec![0u8; CHUNK];
            let mut received: u64 = 0;
            let mut pending_cr = false;
            let result = loop {
                let read = match stream.read(&mut buffer) {
                    Ok(0) => {
                        if pending_cr && file.write_all(b"\r").is_err() {
                            break Err(Refusal(550, "Could not write the file.".into()));
                        }
                        break Ok(());
                    }
                    Ok(read) => read,
                    Err(_) => break Err(Refusal(426, "Connection closed; transfer aborted.".into())),
                };
                received += read as u64;
                let chunk = &buffer[..read];
                let written = if ascii {
                    let (converted, cr) = from_crlf(chunk, pending_cr);
                    pending_cr = cr;
                    file.write_all(&converted)
                } else {
                    file.write_all(chunk)
                };
                if let Err(e) = written {
                    break Err(io_refusal(&e));
                }
            };
            session.log(&format!(
                "{verb} {shown} completed={} bytes={received} seconds={:.3}",
                result.is_ok() as u8,
                started.elapsed().as_secs_f64()
            ));
            result.map(|()| "226 Transfer complete.".to_string())
        })
    }

    // ---------------------------------------------------------- file changes
    fn cmd_dele(&mut self, arg: &str) -> Reply {
        self.need('d')?;
        let (shown, real) = self.path(arg)?;
        std::fs::remove_file(&real).map_err(|e| io_refusal(&e))?;
        self.log(&format!("DELE {shown}"));
        Ok("250 File removed.".into())
    }

    fn cmd_rmd(&mut self, arg: &str) -> Reply {
        self.need('d')?;
        let (shown, real) = self.path(arg)?;
        if shown == "/" {
            return refuse(550, "Can't remove root directory.");
        }
        std::fs::remove_dir(&real).map_err(|e| io_refusal(&e))?;
        self.log(&format!("RMD {shown}"));
        Ok("250 Directory removed.".into())
    }

    fn cmd_mkd(&mut self, arg: &str) -> Reply {
        self.need('m')?;
        let (shown, real) = self.path(arg)?;
        std::fs::create_dir(&real).map_err(|e| io_refusal(&e))?;
        self.log(&format!("MKD {shown}"));
        Ok(format!("257 \"{}\" directory created.", shown.replace('"', "\"\"")))
    }

    fn cmd_rnfr(&mut self, arg: &str) -> Reply {
        self.need('f')?;
        let (shown, real) = self.path(arg)?;
        if shown == "/" {
            return refuse(550, "Can't rename home directory.");
        }
        std::fs::symlink_metadata(&real).map_err(|e| io_refusal(&e))?;
        self.rename_from = Some((shown, real));
        Ok("350 Ready for destination name.".into())
    }

    fn cmd_rnto(&mut self, arg: &str) -> Reply {
        let Some((from_shown, from)) = self.rename_from.take() else {
            return refuse(503, "Bad sequence of commands: use RNFR first.");
        };
        self.need('f')?;
        let (shown, real) = self.path(arg)?;
        std::fs::rename(&from, &real).map_err(|e| io_refusal(&e))?;
        self.log(&format!("RNFR {from_shown}, RNTO {shown}"));
        Ok("250 Renaming ok.".into())
    }

    fn cmd_size(&mut self, arg: &str) -> Reply {
        self.need('l')?;
        if self.ascii {
            return refuse(550, "SIZE not allowed in ASCII mode.");
        }
        let (shown, real) = self.path(arg)?;
        let meta = std::fs::metadata(&real).map_err(|e| io_refusal(&e))?;
        if meta.is_dir() {
            return refuse(550, format!("\"{shown}\" is not retrievable."));
        }
        Ok(format!("213 {}", meta.len()))
    }

    fn cmd_mdtm(&mut self, arg: &str) -> Reply {
        self.need('l')?;
        let (shown, real) = self.path(arg)?;
        let meta = std::fs::metadata(&real).map_err(|e| io_refusal(&e))?;
        if meta.is_dir() {
            return refuse(550, format!("\"{shown}\" is not retrievable."));
        }
        Ok(format!("213 {}", utc_stamp(meta.mtime())))
    }

    fn cmd_mfmt(&mut self, arg: &str) -> Reply {
        self.need('T')?;
        let Some((stamp, target)) = arg.trim().split_once(' ') else { return refuse(501, "Invalid parameter.") };
        let Some(when) = parse_stamp(stamp) else { return refuse(501, "Invalid time format; expected: YYYYMMDDHHMMSS.") };
        let (shown, real) = self.path(target.trim())?;
        let file = File::open(&real).map_err(|e| io_refusal(&e))?;
        file.set_modified(when).map_err(|e| io_refusal(&e))?;
        Ok(format!("213 Modify={stamp}; {shown}."))
    }

    fn cmd_site(&mut self, arg: &str) -> Reply {
        let (what, rest) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
        match what.to_ascii_uppercase().as_str() {
            "HELP" => Ok("214-The following SITE commands are recognized:\r\n CHMOD\r\n HELP\r\n214 Help SITE command successful.".into()),
            "CHMOD" => {
                self.need('M')?;
                let Some((mode, target)) = rest.trim().split_once(' ') else { return refuse(501, "Syntax error: command needs two arguments.") };
                let Ok(mode) = u32::from_str_radix(mode, 8) else { return refuse(501, "Invalid SITE CHMOD format.") };
                if mode > 0o7777 {
                    return refuse(501, "Invalid SITE CHMOD format.");
                }
                let (_, real) = self.path(target.trim())?;
                std::fs::set_permissions(&real, std::fs::Permissions::from_mode(mode)).map_err(|e| io_refusal(&e))?;
                Ok("200 SITE CHMOD successful.".into())
            }
            _ => refuse(500, format!("Command \"SITE {}\" not understood.", what.to_ascii_uppercase())),
        }
    }
}

fn cmd_opts(arg: &str) -> Reply {
    let (what, value) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
    match what.to_ascii_uppercase().as_str() {
        "UTF8" | "UTF-8" if value.trim().eq_ignore_ascii_case("on") => Ok("200 Always in UTF8 mode.".into()),
        "MLST" => Ok(format!("200 MLST OPTS {}", value.trim())),
        _ => refuse(501, "Invalid argument."),
    }
}

/// Compares two passwords in the same time, however much of them matches.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut differ = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        differ |= (*a.get(i).unwrap_or(&0) ^ *b.get(i).unwrap_or(&1)) as usize;
    }
    differ == 0
}

fn same_host(a: IpAddr, b: IpAddr) -> bool {
    let plain = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    plain(a) == plain(b)
}

/// Waits until a connection is waiting on the listener.
fn readable(listener: &TcpListener, timeout: Duration) -> bool {
    let mut poll = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: one valid pollfd for the duration of the call
    unsafe { libc::poll(&mut poll, 1, millis) > 0 }
}

/// "PORT 127,0,0,1,195,80"
fn parse_port(arg: &str) -> Option<SocketAddr> {
    let numbers: Vec<u8> = arg.trim().split(',').map(|n| n.trim().parse().ok()).collect::<Option<_>>()?;
    let [a, b, c, d, high, low] = numbers[..] else { return None };
    Some(SocketAddr::new(IpAddr::from([a, b, c, d]), u16::from(high) << 8 | u16::from(low)))
}

/// "EPRT |1|127.0.0.1|50000|" or "|2|::1|50000|"
fn parse_eprt(arg: &str) -> Option<SocketAddr> {
    let arg = arg.trim();
    let delimiter = arg.chars().next()?;
    let parts: Vec<&str> = arg.split(delimiter).collect();
    let [_, family, address, port, _] = parts[..] else { return None };
    let ip: IpAddr = address.parse().ok()?;
    match (family, ip) {
        ("1", IpAddr::V4(_)) | ("2", IpAddr::V6(_)) => Some(SocketAddr::new(ip, port.parse().ok()?)),
        _ => None,
    }
}

/// "\n" -> "\r\n" for ASCII downloads.
fn to_crlf(chunk: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(chunk.len() + chunk.len() / 32);
    for &b in chunk {
        if b == b'\n' {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

/// "\r\n" -> "\n" for ASCII uploads; a "\r" at the end of a chunk waits for
/// the next one. -> (bytes to write, a "\r" is pending)
fn from_crlf(chunk: &[u8], pending_cr: bool) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(chunk.len() + 1);
    let mut cr = pending_cr;
    for &b in chunk {
        if cr && b != b'\n' {
            out.push(b'\r');
        }
        cr = b == b'\r';
        if !cr {
            out.push(b);
        }
    }
    (out, cr)
}

/// YYYYMMDDHHMMSS in UTC.
fn utc_stamp(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0).map_or_else(|| "19700101000000".into(), |t| t.format("%Y%m%d%H%M%S").to_string())
}

fn parse_stamp(stamp: &str) -> Option<SystemTime> {
    let time = chrono::NaiveDateTime::parse_from_str(stamp.get(..14)?, "%Y%m%d%H%M%S").ok()?;
    let seconds = time.and_utc().timestamp();
    if seconds >= 0 { Some(UNIX_EPOCH + Duration::from_secs(seconds as u64)) } else { None }
}

/// "-rw-r--r--"
fn mode_string(meta: &std::fs::Metadata) -> String {
    let mode = meta.mode();
    let t = meta.file_type();
    let kind = if t.is_dir() {
        'd'
    } else if t.is_symlink() {
        'l'
    } else if t.is_fifo() {
        'p'
    } else if t.is_socket() {
        's'
    } else if t.is_char_device() {
        'c'
    } else if t.is_block_device() {
        'b'
    } else {
        '-'
    };
    let mut out = String::from(kind);
    for (shift, special, set, unset) in [(6, 0o4000, 's', 'S'), (3, 0o2000, 's', 'S'), (0, 0o1000, 't', 'T')] {
        let bits = (mode >> shift) & 7;
        out.push(if bits & 4 != 0 { 'r' } else { '-' });
        out.push(if bits & 2 != 0 { 'w' } else { '-' });
        out.push(match (bits & 1 != 0, mode & special != 0) {
            (true, true) => set,
            (false, true) => unset,
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    out
}

fn user_name(uid: u32) -> String {
    // SAFETY: getpwuid's result is read right away (this program does not
    // call it from two threads at once for different users in a way that
    // matters: a wrong name in one line would be the worst case)
    unsafe {
        let pw = libc::getpwuid(uid);
        if pw.is_null() { uid.to_string() } else { std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned() }
    }
}

fn group_name(gid: u32) -> String {
    // SAFETY: as in user_name
    unsafe {
        let gr = libc::getgrgid(gid);
        if gr.is_null() { gid.to_string() } else { std::ffi::CStr::from_ptr((*gr).gr_name).to_string_lossy().into_owned() }
    }
}

/// One line of LIST, as "ls -l" (and pyftpdlib) write it; times in UTC.
fn ls_line(meta: &std::fs::Metadata, name: &str, now: SystemTime) -> String {
    let mtime = chrono::DateTime::from_timestamp(meta.mtime(), 0).unwrap_or_default();
    let age = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) - meta.mtime();
    let when = if age > 180 * 24 * 3600 { mtime.format("%b %d  %Y") } else { mtime.format("%b %d %H:%M") };
    format!(
        "{} {:>3} {:<8} {:<8} {:>8} {when} {name}\r\n",
        mode_string(meta),
        meta.nlink().max(1),
        user_name(meta.uid()),
        group_name(meta.gid()),
        meta.len()
    )
}

// -------------------------------------------------------------- the process
fn load(prefix: &Path) -> (Server, String, u16) {
    let base = prefix.join("ftp");
    let Some(ini) = Ini::load(&base.join("lamppost-ftp.ini")) else {
        lamppost_tools::fail(TOOL, "cannot read lamppost-ftp.ini", 1)
    };
    let get = |key: &str, default: &str| ini.get("server", key).unwrap_or(default).to_string();
    let address = get("address", "127.0.0.1");
    let port_text = get("port", "21");
    let Ok(port) = port_text.trim().parse::<u16>() else {
        lamppost_tools::fail(TOOL, &format!("port in lamppost-ftp.ini is not a port number: {port_text}"), 1)
    };
    let passive_text = get("passive_ports", "50000-50050");
    let (low, high) = passive_text.split_once('-').unwrap_or((&passive_text, &passive_text));
    let passive = match (low.trim().parse::<u16>(), high.trim().parse::<u16>()) {
        (Ok(low), Ok(high)) if low > 0 && low <= high => (low, high),
        _ => lamppost_tools::fail(TOOL, &format!("passive_ports in lamppost-ftp.ini is not a range: {passive_text}"), 1),
    };
    let mut users = Vec::new();
    for section in ini.sections() {
        let Some(name) = section.strip_prefix("user:") else { continue };
        let Some(password) = ini.get(section, "password") else {
            lamppost_tools::fail(TOOL, &format!("[{section}] has no password"), 1)
        };
        let home = ini.get(section, "home").map_or_else(|| prefix.join("htdocs"), PathBuf::from);
        let Ok(home) = home.canonicalize() else {
            lamppost_tools::fail(TOOL, &format!("the home folder of user {name} does not exist: {}", home.display()), 1)
        };
        let perms = ini.get(section, "permissions").unwrap_or(PERMISSIONS).to_string();
        if let Some(bad) = perms.chars().find(|c| !PERMISSIONS.contains(*c)) {
            lamppost_tools::fail(TOOL, &format!("user {name}: no such permission '{bad}' (use {PERMISSIONS})"), 1);
        }
        users.push(User { name: name.to_string(), password: password.to_string(), home, perms });
    }
    if users.is_empty() {
        lamppost_tools::fail(TOOL, "no [user:...] section in lamppost-ftp.ini", 1);
    }
    let logfile = OpenOptions::new().create(true).append(true).open(base.join("logs").join("ftpd.log")).ok();
    let server = Server {
        users,
        banner: get("banner", "LAMPPost FTP Server ready"),
        passive,
        log: Mutex::new(logfile),
        connections: AtomicUsize::new(0),
    };
    (server, address, port)
}

/// SIGTERM and SIGINT go to one thread that writes the last log line and
/// removes the PID file.
fn handle_stop_signals(server: Arc<Server>, pidfile: PathBuf) {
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
        server.log("LAMPPost FTP server stopped");
        let _ = std::fs::remove_file(&pidfile);
        std::process::exit(0);
    });
}

fn serve(server: &Server, stream: TcpStream) {
    let (Ok(peer), Ok(local)) = (stream.peer_addr(), stream.local_addr()) else { return };
    let _ = stream.set_read_timeout(Some(IDLE));
    let _ = stream.set_write_timeout(Some(IDLE));
    let Ok(writer) = stream.try_clone() else { return };
    let mut session = Session {
        server,
        reader: BufReader::new(stream),
        writer,
        peer,
        local,
        user: None,
        pending_user: None,
        attempts: 0,
        cwd: "/".into(),
        ascii: true,
        rest: 0,
        rename_from: None,
        data: Data::None,
    };
    session.log("FTP session opened (connect)");
    session.run();
}

fn main() {
    let usage = "usage: lamppost-ftpd [-h] --prefix PREFIX";
    let mut prefix: Option<PathBuf> = None;
    let mut given = std::env::args().skip(1);
    while let Some(arg) = given.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{usage}");
                return;
            }
            "--prefix" => prefix = given.next().map(PathBuf::from),
            _ if arg.starts_with("--prefix=") => prefix = Some(PathBuf::from(&arg["--prefix=".len()..])),
            _ => {
                eprintln!("{usage}\n{TOOL}: error: unrecognized arguments: {arg}");
                std::process::exit(2);
            }
        }
    }
    let Some(prefix) = prefix else {
        eprintln!("{usage}\n{TOOL}: error: the following arguments are required: --prefix");
        std::process::exit(2);
    };
    let (server, address, port) = load(&prefix);
    let host = address.trim_start_matches('[').trim_end_matches(']');
    let (listener, local_only) = lamppost_tools::process::listen(host, port)
        .unwrap_or_else(|error| lamppost_tools::fail(TOOL, &format!("cannot listen on {address}:{port}: {error}"), 1));
    let pidfile = prefix.join("ftp").join("ftpd.pid");
    let _ = std::fs::write(&pidfile, format!("{}\n", std::process::id()));
    let server = Arc::new(server);
    if local_only {
        server.log(&format!("LAMPPost FTP server listening on all interfaces, port {port} (macOS), for this computer only"));
    } else {
        server.log(&format!("LAMPPost FTP server listening on {address}:{port}"));
    }
    handle_stop_signals(server.clone(), pidfile);

    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        if local_only && !stream.peer_addr().is_ok_and(|peer| lamppost_tools::process::is_local(peer.ip())) {
            continue;
        }
        if server.connections.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            let _ = stream.write_all(b"421 Too many connections. Service temporarily unavailable.\r\n");
            continue;
        }
        server.connections.fetch_add(1, Ordering::Relaxed);
        let server = server.clone();
        std::thread::spawn(move || {
            serve(&server, stream);
            server.connections.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside() {
        assert_eq!(normalize("/", "a/b"), "/a/b");
        assert_eq!(normalize("/a/b", "../../../../etc"), "/etc");
        assert_eq!(normalize("/a", "/x/./y//z/.."), "/x/y");
        assert_eq!(normalize("/a", ".."), "/");
        assert_eq!(normalize("/", ""), "/");
    }

    #[test]
    fn data_addresses() {
        assert_eq!(parse_port("127,0,0,1,195,80"), Some("127.0.0.1:50000".parse().unwrap()));
        assert_eq!(parse_port("127,0,0,1,300,1"), None);
        assert_eq!(parse_eprt("|1|127.0.0.1|50000|"), Some("127.0.0.1:50000".parse().unwrap()));
        assert_eq!(parse_eprt("|2|::1|50001|"), Some("[::1]:50001".parse().unwrap()));
        assert_eq!(parse_eprt("|1|::1|50001|"), None);
        assert!(same_host("::ffff:127.0.0.1".parse().unwrap(), "127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn line_ends() {
        assert_eq!(to_crlf(b"a\nb\n"), b"a\r\nb\r\n");
        let (first, cr) = from_crlf(b"a\r\nb\r", false);
        assert_eq!((first.as_slice(), cr), (&b"a\nb"[..], true));
        let (second, cr) = from_crlf(b"\nc\rd", cr);
        assert_eq!((second.as_slice(), cr), (&b"\nc\rd"[..], false));
    }

    #[test]
    fn passwords() {
        assert!(same("secret", "secret"));
        assert!(!same("secret", "secreT"));
        assert!(!same("secret", "secret1"));
        assert!(!same("", "x"));
        assert!(same("", ""));
    }

    #[test]
    fn missing_parts_are_kept() {
        let base = std::env::temp_dir().canonicalize().unwrap();
        let wanted = base.join("lamppost-ftpd-test-missing").join("file");
        assert_eq!(resolve(&wanted), wanted);
    }
}
