//! Processes and ports, the way LAMPPost recognises its servers: a PID file
//! alone can lie (stale file, recycled PID), so the process must also carry
//! LAMPPost's own config path in its command line - which works whatever the
//! distribution calls its binaries (httpd or apache2, mariadbd or mysqld).
use std::path::Path;
use std::process::Command;

/// The digits of a PID file's first line ("" when there are none), like
/// `head -n1 | tr -dc 0-9`.
pub fn read_pid(file: &Path) -> String {
    let Ok(text) = std::fs::read(file) else { return String::new() };
    let first = text.split(|b| *b == b'\n').next().unwrap_or_default();
    first.iter().filter(|b| b.is_ascii_digit()).map(|b| *b as char).collect()
}

/// Is `pid` a process whose command line contains `text`?
pub fn pid_is(pid: &str, text: &str) -> bool {
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Some(line) = cmdline(pid) else { return false };
    let needle = text.as_bytes();
    needle.is_empty() || line.windows(needle.len()).any(|w| w == needle)
}

/// The command line of a process, arguments separated by spaces.
#[cfg(not(target_os = "macos"))]
pub fn cmdline(pid: &str) -> Option<Vec<u8>> {
    let mut raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    for b in &mut raw {
        if *b == 0 {
            *b = b' ';
        }
    }
    Some(raw)
}

/// macOS has no /proc: the kernel hands out the same through sysctl
/// (KERN_PROCARGS2: argc, the program's path, padding, then the arguments),
/// for processes of the same user - which LAMPPost's all are.
#[cfg(target_os = "macos")]
pub fn cmdline(pid: &str) -> Option<Vec<u8>> {
    let pid: libc::c_int = pid.parse().ok()?;
    let mut argmax: libc::c_int = 0;
    let mut length = std::mem::size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: sysctl writes at most `length` bytes into argmax
    let ok = unsafe {
        libc::sysctl(mib.as_mut_ptr(), 2, (&raw mut argmax).cast(), &mut length, std::ptr::null_mut(), 0)
    };
    if ok != 0 || argmax <= 0 {
        return None;
    }
    let mut buffer = vec![0u8; argmax as usize];
    let mut size: libc::size_t = buffer.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // SAFETY: sysctl writes at most `size` bytes into the buffer
    let ok = unsafe {
        libc::sysctl(mib.as_mut_ptr(), 3, buffer.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0)
    };
    if ok != 0 || size < 4 {
        return None;
    }
    buffer.truncate(size);
    let mut line = procargs_arguments(&buffer)?;
    for b in &mut line {
        if *b == 0 {
            *b = b' ';
        }
    }
    Some(line)
}

/// The arguments from a KERN_PROCARGS2 buffer, each followed by a NUL byte.
#[cfg(any(target_os = "macos", test))]
fn procargs_arguments(buffer: &[u8]) -> Option<Vec<u8>> {
    let argc = i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?).max(0) as usize;
    let rest = &buffer[4..];
    // skip the program's path and the NUL bytes after it
    let mut at = rest.iter().position(|b| *b == 0)?;
    while rest.get(at) == Some(&0) {
        at += 1;
    }
    let mut out = Vec::new();
    for arg in rest[at..].split_inclusive(|b| *b == 0).take(argc) {
        out.extend_from_slice(arg);
    }
    Some(out)
}

/// Does the process still exist? A child of this program that has exited is
/// collected first (as the shell does by itself); another program's zombie
/// still counts.
pub fn pid_alive(pid: &str) -> bool {
    if let Ok(number) = pid.parse::<libc::pid_t>()
        && number > 0
    {
        // SAFETY: WNOHANG never blocks; for a process that is not our child
        // waitpid only fails with ECHILD
        unsafe { libc::waitpid(number, std::ptr::null_mut(), libc::WNOHANG) };
    }
    if cfg!(target_os = "macos") {
        let Ok(pid) = pid.parse::<libc::pid_t>() else { return false };
        // SAFETY: signal 0 only checks that the process exists
        let found = unsafe { libc::kill(pid, 0) } == 0;
        found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    } else {
        // a zombie has exited; it only lingers when its parent never reaps it
        // (in a container whose PID 1 is not an init, for example)
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) if !pid.is_empty() => stat.rsplit_once(')').is_none_or(|(_, rest)| !rest.trim_start().starts_with('Z')),
            _ => false,
        }
    }
}

/// Sends a signal; the error text is the one kill(1) prints.
pub fn signal(pid: &str, sig: libc::c_int) -> Result<(), String> {
    let Ok(number) = pid.parse::<libc::pid_t>() else { return Err(format!("({pid}) - No such process")) };
    // SAFETY: kill() has no memory effects
    if unsafe { libc::kill(number, sig) } == 0 {
        Ok(())
    } else {
        let error = std::io::Error::last_os_error();
        let text = error.to_string();
        Err(format!("({pid}) - {}", text.split(" (os error").next().unwrap_or(&text)))
    }
}

/// Every TCP port something listens on right now, sorted.
#[cfg(not(target_os = "macos"))]
pub fn listening_ports() -> Vec<u16> {
    let mut ports = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(text) = std::fs::read_to_string(table) else { continue };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // local address "0100007F:0050", state 0A = LISTEN
            if fields.len() > 3
                && fields[3] == "0A"
                && let Some(port) = fields[1].rsplit(':').next().and_then(|p| u16::from_str_radix(p, 16).ok())
            {
                ports.push(port);
            }
        }
    }
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// netstat sees every user's sockets (lsof only your own): "127.0.0.1.80".
#[cfg(target_os = "macos")]
pub fn listening_ports() -> Vec<u16> {
    let Ok(out) = Command::new("netstat").args(["-an", "-p", "tcp"]).stderr(std::process::Stdio::null()).output()
    else {
        return Vec::new();
    };
    let mut ports: Vec<u16> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields.last() == Some(&"LISTEN") && fields.len() > 3)
                .then(|| fields[3].rsplit('.').next().and_then(|p| p.parse().ok()))
                .flatten()
        })
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

pub fn port_listening(port: u16) -> bool {
    listening_ports().contains(&port)
}

/// Runs the program in a session of its own (no terminal, no hang-up when the
/// terminal closes), as `setsid program &` does: its PID stays the child's.
pub fn detach(command: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid() is async-signal-safe; a failure leaves the session as it is
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    }
}

/// The exit code a shell would report for a finished program (128 + signal).
pub fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// The name of a user ID (`id -un`), "" when it has none.
pub fn user_name(uid: libc::uid_t) -> String {
    // SAFETY: getpwuid returns a pointer into static storage or NULL; the name
    // is copied before anything else could call it again
    unsafe {
        let entry = libc::getpwuid(uid);
        if entry.is_null() {
            return String::new();
        }
        std::ffi::CStr::from_ptr((*entry).pw_name).to_string_lossy().into_owned()
    }
}

/// Does this user exist (`id <user>`: a name, or a numeric ID)?
pub fn user_exists(user: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(user) else { return false };
    // SAFETY: c is a valid NUL-terminated string; only the pointer is checked
    if !unsafe { libc::getpwnam(c.as_ptr()) }.is_null() {
        return true;
    }
    // SAFETY: as above
    user.parse::<libc::uid_t>().is_ok_and(|uid| !unsafe { libc::getpwuid(uid) }.is_null())
}

/// Listens on `host:port`. macOS lets normal programs open a port below 1024
/// only on all interfaces, not on one address such as 127.0.0.1: there the
/// server listens on all of them, and the `true` this returns means it must
/// turn away every client that is not this computer (see `is_local`).
pub fn listen(host: &str, port: u16) -> std::io::Result<(std::net::TcpListener, bool)> {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener};
    match TcpListener::bind((host, port)) {
        Err(error) if cfg!(target_os = "macos") && error.kind() == std::io::ErrorKind::PermissionDenied => {
            let any = match host.parse::<IpAddr>() {
                Ok(ip @ IpAddr::V4(_)) if ip.is_loopback() => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                Ok(ip @ IpAddr::V6(_)) if ip.is_loopback() => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
                _ => return Err(error),
            };
            TcpListener::bind((any, port)).map(|listener| (listener, true))
        }
        bound => bound.map(|listener| (listener, false)),
    }
}

/// Is this client on this computer (a loopback address, also IPv4 as IPv6)?
pub fn is_local(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(v6.is_loopback(), |v4| v4.is_loopback()),
        v4 => v4.is_loopback(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pid_files() {
        let dir = std::env::temp_dir().join(format!("lamppost-pid-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x.pid");
        std::fs::write(&file, " 12a3\n456\n").unwrap();
        assert_eq!(read_pid(&file), "123");
        std::fs::write(&file, "").unwrap();
        assert_eq!(read_pid(&file), "");
        assert_eq!(read_pid(&dir.join("missing.pid")), "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn own_process() {
        let me = std::process::id().to_string();
        assert!(pid_alive(&me));
        assert!(pid_is(&me, ""));
        assert!(!pid_is(&me, "no such text in a command line"));
        assert!(!pid_is("", ""));
        assert!(!pid_is("12x", ""));
    }

    #[test]
    fn procargs() {
        let mut buffer = 2i32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/usr/bin/x\0\0\0x\0--flag\0ENV=1\0");
        assert_eq!(procargs_arguments(&buffer).unwrap(), b"x\0--flag\0");
    }

    #[test]
    fn local_clients() {
        for ip in ["127.0.0.1", "127.8.9.1", "::1", "::ffff:127.0.0.1"] {
            assert!(is_local(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["192.168.1.5", "0.0.0.0", "::ffff:10.0.0.1", "fe80::1"] {
            assert!(!is_local(ip.parse().unwrap()), "{ip}");
        }
        // where binding is allowed, nothing changes: no fallback, no peer check
        let (listener, local_only) = listen("127.0.0.1", 0).unwrap();
        assert!(!local_only);
        assert!(listener.local_addr().unwrap().ip().is_loopback());
    }
}
