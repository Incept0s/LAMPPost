//! What LAMPPost's servers and command line tools share: INI files,
//! Config > Power, JSON for programs, where the distribution keeps its
//! programs, recognising processes and ports, more PHP versions ("lamppost
//! php"), what the addons share, and leaving quietly when the reader of the output goes away.
//!
//! The programs themselves are in src/bin/: lamppost (the command line tool),
//! lamppost-ftpd (the FTP server), mail-catcher (the SMTP server that saves
//! mail instead of sending it), lamppost-mail ("lamppost mail") and
//! lamppost-logs ("lamppost logs").
pub mod addon;
pub mod distro;
pub mod ini;
pub mod json;
pub mod php_versions;
pub mod power;
pub mod process;

use std::io::Write;

/// Prints "<tool>: <message>" to stderr and ends with this exit code.
pub fn fail(tool: &str, message: &str, code: i32) -> ! {
    eprintln!("{tool}: {message}");
    std::process::exit(code);
}

/// Writes to stdout; a reader that went away (head, a closed viewer, PHP that
/// stopped reading) ends the program quietly - that is not an error.
pub fn emit(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    if out.write_all(bytes).and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

/// emit() for text.
pub fn say(text: &str) {
    emit(text.as_bytes());
}

/// "12 B", "3.4 kB", "1.2 MB" (largest unit: `units`' last one).
pub fn human_size(size: u64, units: &[&str]) -> String {
    let mut value = size as f64;
    for (i, unit) in units.iter().enumerate() {
        if value < 1000.0 || i == units.len() - 1 {
            return if i == 0 { format!("{value:.0} {unit}") } else { format!("{value:.1} {unit}") };
        }
        value /= 1000.0;
    }
    String::new()
}

/// The first `count` characters of a text.
pub fn chars(text: &str, count: usize) -> &str {
    match text.char_indices().nth(count) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// Whitespace runs as one space, none at the ends (Python's " ".join(s.split())).
pub fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(999, &["B", "kB", "MB"]), "999 B");
        assert_eq!(human_size(1234, &["B", "kB", "MB"]), "1.2 kB");
        assert_eq!(human_size(5_000_000_000, &["B", "kB", "MB"]), "5000.0 MB");
    }

    #[test]
    fn text() {
        assert_eq!(chars("Grüße", 3), "Grü");
        assert_eq!(chars("ab", 5), "ab");
        assert_eq!(squeeze("  a \t b\n c "), "a b c");
    }
}
