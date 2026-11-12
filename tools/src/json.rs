//! JSON for programs (the dashboard's inbox page reads "lamppost mail ...
//! --json"): values are built with `Value` and printed the way Python's
//! json.dump printed them (", " and ": " between items, everything outside
//! ASCII as \u escapes). `Parsed` reads JSON (nodejs.org's release list).

pub enum Value {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<Value>),
    /// keys in the order given
    Object(Vec<(&'static str, Value)>),
}

impl Value {
    pub fn str(text: impl Into<String>) -> Value {
        Value::Str(text.into())
    }

    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Value::Str(text) => string(text, out),
            Value::Int(n) => out.push_str(&n.to_string()),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Value::Object(fields) => {
                out.push('{');
                for (i, (key, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    string(key, out);
                    out.push_str(": ");
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ' '..='~' => out.push(ch),
            _ => {
                let mut units = [0u16; 2];
                for unit in ch.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// JSON as read.
#[derive(Debug, PartialEq)]
pub enum Parsed {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Parsed>),
    Object(Vec<(String, Parsed)>),
}

impl Parsed {
    pub fn parse(text: &str) -> Option<Parsed> {
        let mut reader = Reader { b: text.as_bytes(), at: 0 };
        let value = reader.value()?;
        reader.space();
        (reader.at == reader.b.len()).then_some(value)
    }

    pub fn get(&self, key: &str) -> Option<&Parsed> {
        match self {
            Parsed::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Parsed::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_list(&self) -> &[Parsed] {
        match self {
            Parsed::List(items) => items,
            _ => &[],
        }
    }

    /// Python's truth: false, null, 0 and "" are false.
    pub fn truthy(&self) -> bool {
        match self {
            Parsed::Null => false,
            Parsed::Bool(b) => *b,
            Parsed::Num(n) => *n != 0.0,
            Parsed::Str(s) => !s.is_empty(),
            Parsed::List(l) => !l.is_empty(),
            Parsed::Object(o) => !o.is_empty(),
        }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn space(&mut self) {
        while self.b.get(self.at).is_some_and(|c| c.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    fn eat(&mut self, word: &str) -> bool {
        if self.b[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            true
        } else {
            false
        }
    }

    fn value(&mut self) -> Option<Parsed> {
        self.space();
        match *self.b.get(self.at)? {
            b'{' => {
                self.at += 1;
                let mut fields = Vec::new();
                self.space();
                if self.eat("}") {
                    return Some(Parsed::Object(fields));
                }
                loop {
                    self.space();
                    let key = self.string()?;
                    self.space();
                    if !self.eat(":") {
                        return None;
                    }
                    fields.push((key, self.value()?));
                    self.space();
                    if self.eat("}") {
                        return Some(Parsed::Object(fields));
                    }
                    if !self.eat(",") {
                        return None;
                    }
                }
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                self.space();
                if self.eat("]") {
                    return Some(Parsed::List(items));
                }
                loop {
                    items.push(self.value()?);
                    self.space();
                    if self.eat("]") {
                        return Some(Parsed::List(items));
                    }
                    if !self.eat(",") {
                        return None;
                    }
                }
            }
            b'"' => self.string().map(Parsed::Str),
            b't' if self.eat("true") => Some(Parsed::Bool(true)),
            b'f' if self.eat("false") => Some(Parsed::Bool(false)),
            b'n' if self.eat("null") => Some(Parsed::Null),
            _ => {
                let start = self.at;
                while self.b.get(self.at).is_some_and(|c| c.is_ascii_digit() || b"+-.eE".contains(c)) {
                    self.at += 1;
                }
                std::str::from_utf8(&self.b[start..self.at]).ok()?.parse().ok().map(Parsed::Num)
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        if !self.eat("\"") {
            return None;
        }
        let mut out: Vec<u16> = Vec::new();
        let mut text = String::new();
        let flush = |out: &mut Vec<u16>, text: &mut String| {
            if !out.is_empty() {
                text.push_str(&String::from_utf16_lossy(out));
                out.clear();
            }
        };
        loop {
            let c = *self.b.get(self.at)?;
            self.at += 1;
            match c {
                b'"' => {
                    flush(&mut out, &mut text);
                    return Some(text);
                }
                b'\\' => {
                    let e = *self.b.get(self.at)?;
                    self.at += 1;
                    let simple = match e {
                        b'n' => Some('\n'),
                        b't' => Some('\t'),
                        b'r' => Some('\r'),
                        b'b' => Some('\u{08}'),
                        b'f' => Some('\u{0c}'),
                        b'u' => None,
                        other => Some(other as char),
                    };
                    if let Some(ch) = simple {
                        flush(&mut out, &mut text);
                        text.push(ch);
                    } else {
                        let hex = std::str::from_utf8(self.b.get(self.at..self.at + 4)?).ok()?;
                        out.push(u16::from_str_radix(hex, 16).ok()?);
                        self.at += 4;
                    }
                }
                _ => {
                    flush(&mut out, &mut text);
                    // the bytes of one UTF-8 character
                    let start = self.at - 1;
                    let mut end = self.at;
                    while self.b.get(end).is_some_and(|b| (b & 0xC0) == 0x80) {
                        end += 1;
                    }
                    text.push_str(&String::from_utf8_lossy(&self.b[start..end]));
                    self.at = end;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_python() {
        let value = Value::Object(vec![
            ("subject", Value::str("Grüße \"x\"\n😀")),
            ("count", Value::Int(4)),
            ("list", Value::List(vec![Value::Bool(true), Value::Bool(false)])),
        ]);
        assert_eq!(
            value.to_json(),
            "{\"subject\": \"Gr\\u00fc\\u00dfe \\\"x\\\"\\n\\ud83d\\ude00\", \"count\": 4, \"list\": [true, false]}"
        );
    }

    #[test]
    fn reads() {
        let v = Parsed::parse(r#"[{"version":"v26.1.0","date":"2026-10-01","lts":false,"files":["a"]},{"version":"v24.11.0","lts":"Krypton","n":-1.5e2,"x":null,"u":"\u00fc\ud83d\ude00 ä"}]"#).unwrap();
        let list = v.as_list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].get("version").and_then(Parsed::as_str), Some("v26.1.0"));
        assert!(!list[0].get("lts").unwrap().truthy());
        assert_eq!(list[1].get("lts").and_then(Parsed::as_str), Some("Krypton"));
        assert_eq!(list[1].get("n"), Some(&Parsed::Num(-150.0)));
        assert_eq!(list[1].get("u").and_then(Parsed::as_str), Some("ü😀 ä"));
        assert!(Parsed::parse("[1,").is_none());
    }
}
