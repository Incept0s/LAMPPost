//! LAMPPost mail reader: the mails the mail catcher saved in <prefix>/mailoutput.
//!
//!   lamppost mail list                      newest first
//!   lamppost mail show <id> [--text|--html|--raw]
//!   lamppost mail attachment <id> <n> [--out <file>]
//!   lamppost mail delete <id>...
//!   lamppost mail clear                     delete all caught mails
//!   lamppost mail status                    how many, the newest, how often to look
//!
//! <id> is the file name shown by "list" (mail-YYYYMMDD-HHMMSS-....eml); "latest"
//! is the newest mail. --json prints list, show and status for programs: the
//! dashboard's inbox page (dashboard/mail.php) is such a program, so the
//! terminal and the web page read mail with the same code.
//!
//! Mails are untrusted input. This tool only reads them: nothing in a mail is
//! ever executed, and attachment names never become paths.
use chrono::{DateTime, FixedOffset, Local, TimeZone};
use lamppost_tools::json::Value;
use lamppost_tools::{chars, emit, fail, human_size, power, say, squeeze};
use mail_parser::{Address, HeaderValue, Message, MessageParser, MessagePart, MimeHeaders, PartType};
use regex::Regex;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const TOOL: &str = "lamppost mail";
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^mail-[0-9]{8}-[0-9]{6}-[0-9]+(-[0-9]+)?\.eml$").unwrap());
/// enough for any real header block; the list never reads further
const HEADER_BYTES: u64 = 256 * 1024;
/// inline images are embedded into the HTML view up to this size
const INLINE_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const POLL_SECONDS: i64 = 5;
const POLL_SECONDS_SAVING: i64 = 20;
const SIZES: &[&str] = &["B", "kB", "MB"];

// ------------------------------------------------------------------ the files
struct MailBox {
    prefix: PathBuf,
    dir: PathBuf,
}

/// (mtime, name, size)
type Entry = (f64, String, u64);

impl MailBox {
    /// All mails, newest first (the name starts with the arrival time).
    fn ids(&self) -> Vec<Entry> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut found: Vec<Entry> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                if !ID.is_match(&name) {
                    return None;
                }
                let info = std::fs::symlink_metadata(entry.path()).ok()?;
                let mtime = info.mtime() as f64 + info.mtime_nsec() as f64 / 1e9;
                info.file_type().is_file().then_some((mtime, name, info.len()))
            })
            .collect();
        found.sort_by(|a, b| {
            (chars(&b.1, 20), b.0).partial_cmp(&(chars(&a.1, 20), a.0)).unwrap_or(std::cmp::Ordering::Equal).then(b.1.cmp(&a.1))
        });
        found
    }

    /// The file of one mail; only names "list" would show are accepted.
    fn path(&self, wanted: &str) -> (String, PathBuf) {
        let id = if wanted == "latest" {
            match self.ids().into_iter().next() {
                Some((_, name, _)) => name,
                None => fail(TOOL, "no mail has been caught yet", 1),
            }
        } else {
            wanted.to_string()
        };
        if !ID.is_match(&id) {
            fail(TOOL, &format!("'{id}' is not a mail id (see: lamppost mail list)"), 2);
        }
        let path = self.dir.join(&id);
        match std::fs::symlink_metadata(&path) {
            Ok(info) if info.file_type().is_file() => (id, path),
            _ => fail(TOOL, &format!("no such mail: {id}"), 1),
        }
    }
}

// -------------------------------------------------------------------- parsing
/// "Name <a@b.c>, d@e.f" - an address header as people write it.
fn addresses(address: &Address) -> String {
    let one = |name: Option<&str>, email: Option<&str>| -> String {
        match (name.filter(|n| !n.is_empty()), email.filter(|e| !e.is_empty())) {
            (Some(name), Some(email)) => {
                let quoted = name.contains([',', ';', ':', '<', '>', '@', '"', '(', ')', '[', ']', '\\']);
                if quoted {
                    format!("\"{}\" <{email}>", name.replace('\\', "\\\\").replace('"', "\\\""))
                } else {
                    format!("{name} <{email}>")
                }
            }
            (Some(name), None) => name.to_string(),
            (None, Some(email)) => email.to_string(),
            (None, None) => String::new(),
        }
    };
    match address {
        Address::List(list) => {
            list.iter().map(|a| one(a.name(), a.address())).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
        }
        Address::Group(groups) => groups
            .iter()
            .map(|group| {
                let members: Vec<String> = group.addresses.iter().map(|a| one(a.name(), a.address())).collect();
                match &group.name {
                    Some(name) => format!("{name}: {};", members.join(", ")),
                    None => members.join(", "),
                }
            })
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A header as plain text on one line; a broken one never stops the listing.
fn header(message: &Message, name: &str) -> String {
    let value = match message.header(name) {
        Some(HeaderValue::Address(address)) => addresses(address),
        Some(HeaderValue::Text(text)) => text.to_string(),
        Some(HeaderValue::TextList(list)) => list.join(", "),
        Some(HeaderValue::DateTime(date)) => date.to_rfc822(),
        _ => message.header_raw(name).unwrap_or("").to_string(),
    };
    squeeze(&value)
}

/// (ISO 8601 for programs, local text for people); the file's time when the
/// mail has no usable Date header.
fn mail_date(message: &Message, fallback: i64) -> (String, String) {
    let parsed = message.date().filter(|d| d.is_valid()).and_then(|d| {
        let seconds = (d.tz_hour as i32 * 3600 + d.tz_minute as i32 * 60) * if d.tz_before_gmt { -1 } else { 1 };
        let zone = FixedOffset::east_opt(seconds)?;
        zone.with_ymd_and_hms(d.year as i32, d.month as u32, d.day as u32, d.hour as u32, d.minute as u32, d.second as u32)
            .single()
    });
    match parsed {
        Some(when) => dates(when.with_timezone(&Local)),
        None => local_dates(fallback),
    }
}

/// The two forms of a file time (seconds since 1970).
fn local_dates(timestamp: i64) -> (String, String) {
    dates(Local.timestamp_opt(timestamp, 0).single().unwrap_or_else(Local::now))
}

fn dates(local: DateTime<Local>) -> (String, String) {
    (local.format("%Y-%m-%dT%H:%M:%S%:z").to_string(), local.format("%Y-%m-%d %H:%M").to_string())
}

fn content_type(part: &MessagePart) -> String {
    match part.content_type() {
        Some(ct) => match &ct.c_subtype {
            Some(sub) => format!("{}/{}", ct.c_type, sub).to_lowercase(),
            None => ct.c_type.to_lowercase(),
        },
        None => "text/plain".to_string(),
    }
}

/// The decoded content of a part (text as UTF-8).
fn as_bytes<'a>(part: &'a MessagePart) -> &'a [u8] {
    part.contents()
}

/// What Python's str.isprintable() would refuse in a name.
fn printable(ch: char) -> bool {
    ch == ' '
        || !(ch.is_control()
            || ch.is_whitespace()
            || matches!(ch, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
}

/// An attachment's name without anything that could act as a path.
fn safe_name(name: Option<&str>, number: usize, kind: &str) -> String {
    let name = name.unwrap_or("").replace('\\', "/");
    let base = name.rsplit('/').next().unwrap_or("");
    let cleaned: String = base.chars().filter(|&ch| printable(ch) && !"/\\:*?\"<>|".contains(ch)).collect();
    let cleaned = cleaned.trim_matches([' ', '.']);
    let name = if cleaned.is_empty() { format!("attachment-{number}{}", extension(kind)) } else { cleaned.to_string() };
    chars(&name, 150).to_string()
}

/// The usual file name extension of a content type (Python's mimetypes).
fn extension(kind: &str) -> &'static str {
    match kind {
        "image/png" => ".png",
        "image/jpeg" | "image/jpg" => ".jpg",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "image/svg+xml" => ".svg",
        "image/bmp" => ".bmp",
        "image/tiff" => ".tiff",
        "image/x-icon" | "image/vnd.microsoft.icon" => ".ico",
        "application/pdf" => ".pdf",
        "application/zip" => ".zip",
        "application/gzip" => ".gz",
        "application/json" => ".json",
        "application/xml" | "text/xml" => ".xml",
        "application/javascript" | "text/javascript" => ".js",
        "application/octet-stream" => ".bin",
        "application/msword" => ".doc",
        "application/vnd.ms-excel" => ".xls",
        "application/vnd.ms-powerpoint" => ".ppt",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => ".docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => ".xlsx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => ".pptx",
        "text/plain" => ".txt",
        "text/html" => ".html",
        "text/css" => ".css",
        "text/csv" => ".csv",
        "text/calendar" => ".ics",
        "message/rfc822" => ".eml",
        "audio/mpeg" => ".mp3",
        "audio/wav" | "audio/x-wav" => ".wav",
        "video/mp4" => ".mp4",
        "video/mpeg" => ".mpeg",
        _ => "",
    }
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// One row of the list: headers only, the body is not read.
fn summary(id: &str, path: &Path, mtime: f64, size: u64) -> Value {
    let mut head = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.take(HEADER_BYTES).read_to_end(&mut head);
    }
    let parsed = MessageParser::default().parse_headers(&head);
    let (from, to, subject, date, attachments) = match &parsed {
        Some(message) => {
            let from = Some(header(message, "From")).filter(|s| !s.is_empty()).unwrap_or_else(|| header(message, "X-LAMPPost-Mail-From"));
            let to = Some(header(message, "To")).filter(|s| !s.is_empty()).unwrap_or_else(|| header(message, "X-LAMPPost-Rcpt-To"));
            let mixed = message.content_type().is_some_and(|ct| {
                ct.c_type.eq_ignore_ascii_case("multipart") && ct.c_subtype.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("mixed"))
            });
            (from, to, squeeze(message.subject().unwrap_or("")), mail_date(message, mtime as i64), mixed)
        }
        None => (String::new(), String::new(), String::new(), local_dates(mtime as i64), false),
    };
    Value::Object(vec![
        ("id", Value::str(id)),
        ("from", Value::str(from)),
        ("to", Value::str(to)),
        ("subject", Value::str(subject)),
        ("date", Value::str(date.0)),
        ("date_text", Value::str(date.1)),
        ("size", Value::Int(size as i64)),
        ("attachments", Value::Bool(attachments)),
    ])
}

/// A whole mail: its two bodies, and everything else as downloadable parts.
struct Mail<'a> {
    id: String,
    path: PathBuf,
    message: Message<'a>,
    plain: Option<usize>,
    html: Option<usize>,
    /// the indexes of message.parts that can be downloaded, in order
    parts: Vec<usize>,
}

impl<'a> Mail<'a> {
    fn parse(id: String, path: PathBuf, raw: &'a [u8]) -> Mail<'a> {
        let message = MessageParser::default().parse(raw).unwrap_or_else(|| {
            // no headers at all: the whole file is the text
            MessageParser::default().parse(b"\r\n").unwrap_or_default()
        });
        let is = |index: usize, html: bool| {
            message.parts.get(index).is_some_and(|part| match &part.body {
                PartType::Html(_) => html,
                PartType::Text(_) => !html && content_type(part) == "text/plain",
                _ => false,
            })
        };
        let plain = message.text_body.iter().map(|&i| i as usize).find(|&i| is(i, false));
        let html = message.html_body.iter().map(|&i| i as usize).find(|&i| is(i, true));
        let parts = (0..message.parts.len())
            .filter(|&i| Some(i) != plain && Some(i) != html)
            .filter(|&i| !matches!(message.parts[i].body, PartType::Multipart(_)))
            .collect();
        Mail { id, path, message, plain, html, parts }
    }

    fn part(&self, index: usize) -> &MessagePart<'a> {
        &self.message.parts[index]
    }

    /// A body as text, with "\n" line ends (mail arrives with "\r\n").
    fn body_text(&self, index: usize) -> String {
        let text = match &self.part(index).body {
            PartType::Text(text) | PartType::Html(text) => text.to_string(),
            _ => String::from_utf8_lossy(self.part(index).contents()).into_owned(),
        };
        text.replace("\r\n", "\n")
    }

    fn text(&self) -> String {
        if let Some(plain) = self.plain {
            return self.body_text(plain);
        }
        if let Some(html) = self.html {
            return html_to_text(&self.body_text(html));
        }
        String::new()
    }

    /// The HTML body with its inline images embedded and nothing that makes
    /// the page move on by itself. Safe display is the viewer's job
    /// (dashboard/mail.php: sandboxed frame, strict Content-Security-Policy).
    fn html_document(&self) -> Option<String> {
        static CID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)cid:([^"'\s>)]+)"#).unwrap());
        static REFRESH: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)<meta\b[^>]*http-equiv\s*=\s*["']?\s*refresh[^>]*>"#).unwrap());
        let document = self.body_text(self.html?);
        let mut images: Vec<(String, String)> = Vec::new();
        for &index in &self.parts {
            let part = self.part(index);
            let cid = part.content_id().unwrap_or("").trim().trim_matches(['<', '>']).to_string();
            let kind = content_type(part);
            if !cid.is_empty() && kind.starts_with("image/") {
                let data = as_bytes(part);
                if data.len() <= INLINE_IMAGE_BYTES {
                    images.push((cid, format!("data:{kind};base64,{}", base64(data))));
                }
            }
        }
        let document = if images.is_empty() {
            document
        } else {
            CID.replace_all(&document, |found: &regex::Captures| {
                images.iter().find(|(cid, _)| *cid == found[1]).map_or_else(|| found[0].to_string(), |(_, url)| url.clone())
            })
            .into_owned()
        };
        // <meta http-equiv="refresh"> would send the frame to another site
        Some(REFRESH.replace_all(&document, "").into_owned())
    }

    fn attachments(&self) -> Vec<Value> {
        self.parts
            .iter()
            .enumerate()
            .map(|(i, &index)| {
                let part = self.part(index);
                let kind = content_type(part);
                Value::Object(vec![
                    ("n", Value::Int(i as i64 + 1)),
                    ("name", Value::str(safe_name(part.attachment_name(), i + 1, &kind))),
                    ("type", Value::str(kind)),
                    ("size", Value::Int(as_bytes(part).len() as i64)),
                    ("inline", Value::Bool(part.content_id().is_some_and(|c| !c.is_empty()))),
                ])
            })
            .collect()
    }

    fn details(&self) -> Vec<(&'static str, Value)> {
        let info = std::fs::metadata(&self.path).ok();
        let (iso, text) = mail_date(&self.message, info.as_ref().map_or(0, |i| i.mtime()));
        let m = &self.message;
        let from = Some(header(m, "From")).filter(|s| !s.is_empty()).unwrap_or_else(|| header(m, "X-LAMPPost-Mail-From"));
        vec![
            ("id", Value::str(&self.id)),
            ("from", Value::str(from)),
            ("to", Value::str(header(m, "To"))),
            ("cc", Value::str(header(m, "Cc"))),
            ("reply_to", Value::str(header(m, "Reply-To"))),
            // what the SMTP client really said (Bcc recipients show up here)
            ("envelope_from", Value::str(header(m, "X-LAMPPost-Mail-From"))),
            ("envelope_to", Value::str(header(m, "X-LAMPPost-Rcpt-To"))),
            ("subject", Value::str(squeeze(m.subject().unwrap_or("")))),
            ("date", Value::str(iso)),
            ("date_text", Value::str(text)),
            ("size", Value::Int(info.map_or(0, |i| i.len() as i64))),
            ("text", Value::str(self.text())),
            ("has_html", Value::Bool(self.html.is_some())),
            ("attachments", Value::List(self.attachments())),
        ]
    }
}

/// A readable text version of an HTML-only mail.
fn html_to_text(document: &str) -> String {
    let mut out = String::new();
    let mut rest = document;
    while let Some(at) = rest.find('<') {
        out.push_str(&unescape(&rest[..at]));
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let end = tag_end(rest);
        let tag = &rest[1..end.saturating_sub(1).max(1)];
        rest = &rest[end..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if closing {
            continue;
        }
        match name.as_str() {
            // their content is no text: skip to the end tag
            "script" | "style" | "head" => {
                let close = format!("</{name}");
                let lower = rest.to_ascii_lowercase();
                rest = match lower.find(&close) {
                    Some(at) => {
                        let after = &rest[at..];
                        &after[tag_end(after)..]
                    }
                    None => "",
                };
            }
            "br" | "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" => out.push('\n'),
            _ => {}
        }
    }
    out.push_str(&unescape(rest));
    let lines: Vec<String> = out.lines().map(squeeze).collect();
    let joined = lines.join("\n");
    static BLANKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());
    BLANKS.replace_all(&joined, "\n\n").trim().to_string()
}

/// Where a tag that starts at text[0] ends (after its ">"; quotes respected).
fn tag_end(text: &str) -> usize {
    let mut quote: Option<char> = None;
    for (at, ch) in text.char_indices().skip(1) {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '>') => return at + 1,
            _ => {}
        }
    }
    text.len()
}

/// &amp; &#228; &#xE4; and the usual named entities.
fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).map_or(rest.len(), |e| e + 1);
        let name = &rest[1..end];
        let decoded = if let Some(number) = name.strip_prefix('#') {
            let value = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => number.parse::<u32>().ok(),
            };
            value.and_then(char::from_u32).map(String::from)
        } else {
            named_entity(name).map(String::from)
        };
        match decoded {
            Some(text) => {
                out.push_str(&text);
                rest = &rest[end..];
                rest = rest.strip_prefix(';').unwrap_or(rest);
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "shy" => "",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "euro" => "€",
        "pound" => "£",
        "yen" => "¥",
        "cent" => "¢",
        "sect" => "§",
        "deg" => "°",
        "plusmn" => "±",
        "times" => "×",
        "divide" => "÷",
        "middot" => "·",
        "bull" => "•",
        "hellip" => "…",
        "ndash" => "–",
        "mdash" => "—",
        "lsquo" => "‘",
        "rsquo" => "’",
        "sbquo" => "‚",
        "ldquo" => "“",
        "rdquo" => "”",
        "bdquo" => "„",
        "laquo" => "«",
        "raquo" => "»",
        "auml" => "ä",
        "ouml" => "ö",
        "uuml" => "ü",
        "Auml" => "Ä",
        "Ouml" => "Ö",
        "Uuml" => "Ü",
        "szlig" => "ß",
        "eacute" => "é",
        "egrave" => "è",
        "agrave" => "à",
        "aacute" => "á",
        "ccedil" => "ç",
        "ntilde" => "ñ",
        "zwnj" | "zwj" => "",
        _ => return None,
    })
}

// ------------------------------------------------------------------- commands
fn poll_seconds(prefix: &Path) -> i64 {
    if power::saving(prefix) { POLL_SECONDS_SAVING } else { POLL_SECONDS }
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn read_mail(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| fail(TOOL, &format!("{}: {error}", path.display()), 1))
}

fn cmd_list(mailbox: &MailBox, json: bool) {
    let rows: Vec<(String, Value)> = mailbox
        .ids()
        .into_iter()
        .map(|(mtime, name, size)| {
            let row = summary(&name, &mailbox.dir.join(&name), mtime, size);
            (name, row)
        })
        .collect();
    if json {
        say(&Value::List(rows.into_iter().map(|(_, row)| row).collect()).to_json());
        return;
    }
    if rows.is_empty() {
        say("No mail has been caught yet.\n");
        return;
    }
    let mut out = String::new();
    for (_, row) in &rows {
        let Value::Object(fields) = row else { continue };
        let get = |key: &str| match fields.iter().find(|(k, _)| *k == key) {
            Some((_, Value::Str(s))) => s.as_str(),
            _ => "",
        };
        let clip = matches!(fields.iter().find(|(k, _)| *k == "attachments"), Some((_, Value::Bool(true))));
        out.push_str(&format!(
            "{}  {}  {:32}  {}{}\n",
            get("id"),
            get("date_text"),
            chars(get("from"), 32),
            chars(get("subject"), 60),
            if clip { " +" } else { "" }
        ));
    }
    say(&out);
}

#[derive(PartialEq)]
enum Show {
    People,
    Text,
    Html,
    Raw,
    Json,
}

fn cmd_show(mailbox: &MailBox, wanted: &str, kind: Show) {
    let (id, path) = mailbox.path(wanted);
    let raw = read_mail(&path);
    if kind == Show::Raw {
        emit(&raw);
        return;
    }
    let mail = Mail::parse(id, path, &raw);
    if kind == Show::Html {
        match mail.html_document() {
            Some(document) => say(&document),
            None => fail(TOOL, "this mail has no HTML part", 1),
        }
        return;
    }
    let details = mail.details();
    if kind == Show::Json {
        say(&Value::Object(details).to_json());
        return;
    }
    let get = |key: &str| match details.iter().find(|(k, _)| *k == key) {
        Some((_, Value::Str(s))) => s.clone(),
        _ => String::new(),
    };
    if kind == Show::Text {
        say(&format!("{}\n", get("text")));
        return;
    }
    let mut out = String::new();
    for (label, key) in [("From", "from"), ("To", "to"), ("Cc", "cc"), ("Subject", "subject"), ("Date", "date_text")] {
        let value = get(key);
        if !value.is_empty() {
            out.push_str(&format!("{:9}{value}\n", format!("{label}:")));
        }
    }
    let (envelope_to, to) = (get("envelope_to"), get("to"));
    if !envelope_to.is_empty() && envelope_to != to {
        out.push_str(&format!("{:9}{envelope_to}\n", "Sent to:"));
    }
    for (i, &index) in mail.parts.iter().enumerate() {
        let part = mail.part(index);
        let kind = content_type(part);
        out.push_str(&format!(
            "{:9}{}  {}  ({kind}, {})\n",
            "File:",
            i + 1,
            safe_name(part.attachment_name(), i + 1, &kind),
            human_size(as_bytes(part).len() as u64, SIZES)
        ));
    }
    out.push('\n');
    out.push_str(&get("text"));
    out.push('\n');
    say(&out);
}

fn cmd_attachment(mailbox: &MailBox, wanted: &str, number: i64, out: Option<&str>) {
    let (id, path) = mailbox.path(wanted);
    let raw = read_mail(&path);
    let mail = Mail::parse(id.clone(), path, &raw);
    if number < 1 || number as usize > mail.parts.len() {
        fail(TOOL, &format!("{id} has no attachment {number}"), 1);
    }
    let data = as_bytes(mail.part(mail.parts[number as usize - 1]));
    match out {
        // the name comes from the user, never from the mail
        Some(file) => {
            if let Err(error) = std::fs::write(file, data) {
                fail(TOOL, &format!("{file}: {error}"), 1);
            }
            say(&format!("Saved {file} ({})\n", human_size(data.len() as u64, SIZES)));
        }
        None => emit(data),
    }
}

fn cmd_delete(mailbox: &MailBox, ids: &[String]) {
    let paths: Vec<(String, PathBuf)> = ids.iter().map(|id| mailbox.path(id)).collect();
    for (id, path) in paths {
        if let Err(error) = std::fs::remove_file(&path) {
            fail(TOOL, &format!("{id}: {error}"), 1);
        }
        say(&format!("Deleted {id}\n"));
    }
}

fn cmd_clear(mailbox: &MailBox) {
    let mut count = 0;
    for (_, name, _) in mailbox.ids() {
        match std::fs::remove_file(mailbox.dir.join(&name)) {
            Ok(()) => count += 1,
            Err(error) => eprintln!("{TOOL}: {name}: {error}"),
        }
    }
    say(&format!("Deleted {count} mail{}\n", plural(count)));
}

fn cmd_status(mailbox: &MailBox, json: bool) {
    let ids = mailbox.ids();
    let newest = ids.first().map(|(_, name, _)| name.clone()).unwrap_or_default();
    if json {
        say(&Value::Object(vec![
            ("count", Value::Int(ids.len() as i64)),
            ("newest", Value::str(newest)),
            ("interval", Value::Int(poll_seconds(&mailbox.prefix))),
        ])
        .to_json());
    } else {
        let newest = if ids.is_empty() { String::new() } else { format!(", newest {newest}") };
        say(&format!("{} mail{}{newest}\n", ids.len(), plural(ids.len())));
    }
}

// ------------------------------------------------------------------ arguments
const USAGE: &str = "usage: lamppost mail [-h] command ...";
const HELP: &str = "usage: lamppost mail [-h] command ...

The mails the LAMPPost mail catcher saved.

positional arguments:
  command
    list      all caught mails, newest first
    show      one mail: headers and text
    attachment
              write an attachment to a file or to the terminal
    delete    delete mails
    clear     delete all caught mails
    status    how many mails there are

options:
  -h, --help  show this help message and exit
";

fn usage_error(command: &str, message: &str) -> ! {
    let usage = match command {
        "list" => "usage: lamppost mail list [-h] [--json]",
        "show" => "usage: lamppost mail show [-h] [--text | --html | --raw | --json] id",
        "attachment" => "usage: lamppost mail attachment [-h] [--out FILE] id n",
        "delete" => "usage: lamppost mail delete [-h] id [id ...]",
        "clear" => "usage: lamppost mail clear [-h]",
        "status" => "usage: lamppost mail status [-h] [--json]",
        _ => USAGE,
    };
    let prog = if command.is_empty() { TOOL.to_string() } else { format!("{TOOL} {command}") };
    eprintln!("{usage}\n{prog}: error: {message}");
    std::process::exit(2);
}

fn main() {
    let mut given: Vec<String> = std::env::args().skip(1).collect();
    let mut prefix = PathBuf::from("/opt/lamppost");
    // options before the command: --prefix (for LAMPPost itself) and -h
    while let Some(first) = given.first().cloned() {
        if first == "--prefix" && given.len() > 1 {
            prefix = PathBuf::from(&given[1]);
            given.drain(..2);
        } else if let Some(value) = first.strip_prefix("--prefix=") {
            prefix = PathBuf::from(value);
            given.remove(0);
        } else if first == "-h" || first == "--help" {
            say(HELP);
            return;
        } else if first.starts_with('-') {
            usage_error("", &format!("unrecognized arguments: {first}"));
        } else {
            break;
        }
    }
    if given.is_empty() {
        say(HELP);
        std::process::exit(2);
    }
    let command = given.remove(0);
    let mut flags: Vec<String> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut out: Option<String> = None;
    let mut iter = given.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "-h" || arg == "--help" {
            say(&format!("{}\n", USAGE.replace("[-h] command ...", &format!("{command} [-h] ..."))));
            return;
        } else if arg == "--out" {
            out = Some(iter.next().unwrap_or_else(|| usage_error(&command, "argument --out: expected one argument")));
        } else if let Some(value) = arg.strip_prefix("--out=") {
            out = Some(value.to_string());
        } else if arg.starts_with("--") {
            flags.push(arg);
        } else {
            words.push(arg);
        }
    }
    let allowed: &[&str] = match command.as_str() {
        "list" | "status" => &["--json"],
        "show" => &["--text", "--html", "--raw", "--json"],
        "attachment" | "delete" | "clear" => &[],
        _ => usage_error(
            "",
            &format!(
                "argument command: invalid choice: '{command}' (choose from 'list', 'show', 'attachment', 'delete', 'clear', 'status')"
            ),
        ),
    };
    if let Some(bad) = flags.iter().find(|f| !allowed.contains(&f.as_str())) {
        usage_error(&command, &format!("unrecognized arguments: {bad}"));
    }
    if out.is_some() && command != "attachment" {
        usage_error(&command, "unrecognized arguments: --out");
    }
    if command == "show" && flags.len() > 1 {
        usage_error(&command, &format!("argument {}: not allowed with argument {}", flags[1], flags[0]));
    }
    let json = flags.iter().any(|f| f == "--json");
    let mailbox = MailBox { dir: prefix.join("mailoutput"), prefix };
    let positional = |count: usize, names: &str| {
        if words.len() < count {
            usage_error(&command, &format!("the following arguments are required: {names}"));
        }
        if words.len() > count && command != "delete" {
            usage_error(&command, &format!("unrecognized arguments: {}", words[count..].join(" ")));
        }
    };
    match command.as_str() {
        "list" => {
            positional(0, "");
            cmd_list(&mailbox, json);
        }
        "show" => {
            positional(1, "id");
            let kind = match flags.first().map(String::as_str) {
                Some("--text") => Show::Text,
                Some("--html") => Show::Html,
                Some("--raw") => Show::Raw,
                Some("--json") => Show::Json,
                _ => Show::People,
            };
            cmd_show(&mailbox, &words[0], kind);
        }
        "attachment" => {
            positional(2, if words.is_empty() { "id, n" } else { "n" });
            let number = words[1]
                .parse::<i64>()
                .unwrap_or_else(|_| usage_error(&command, &format!("argument n: invalid int value: '{}'", words[1])));
            cmd_attachment(&mailbox, &words[0], number, out.as_deref());
        }
        "delete" => {
            positional(1, "id");
            cmd_delete(&mailbox, &words);
        }
        "clear" => {
            positional(0, "");
            cmd_clear(&mailbox);
        }
        _ => {
            positional(0, "");
            cmd_status(&mailbox, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_never_paths() {
        assert_eq!(safe_name(Some("../../../etc/passwd"), 3, "application/octet-stream"), "passwd");
        assert_eq!(safe_name(Some("C:\\Users\\x\\a.pdf"), 1, "application/pdf"), "a.pdf");
        assert_eq!(safe_name(None, 1, "image/png"), "attachment-1.png");
        assert_eq!(safe_name(Some(" .. "), 2, "text/x-unknown"), "attachment-2");
        assert_eq!(safe_name(Some("a<b>|c?.txt"), 1, "text/plain"), "abc.txt");
    }

    #[test]
    fn base64_like_python() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"\x89PNG-not-really"), "iVBORy1ub3QtcmVhbGx5");
    }

    #[test]
    fn html_as_text() {
        let html = "<html><head><title>T</title><style>p{}</style></head><body><h1>Hello</h1>\
                    <script>if (a < b) alert(1)</script><p>Caf&eacute; &amp; more&nbsp;text</p>\
                    <div>line<br/>two</div><!-- <p>hidden</p> --></body></html>";
        assert_eq!(html_to_text(html), "Hello\nCafé & more text\nline\ntwo");
    }
}
