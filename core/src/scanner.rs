//! Byte-level JSON walker over X responses.
//!
//! It never builds a tree: values of keys the engine does not need are skipped
//! at memory speed, and the few fields a decision needs are copied out as
//! borrowed `&str` slices when they contain no escape sequence (the common
//! case), or unescaped into a small buffer when they do.
//!
//! Only two object shapes matter to the engine, and both carry an `entryId`:
//! a timeline entry (`entryId` + `content`) and a module item
//! (`entryId` + `item`). Everything else is descended into or skipped whole,
//! so the cost of a response is one pass over its bytes.

use memchr::{memchr2, memmem::find as find_sub};

/// A borrowed string straight out of the response, or an unescaped copy.
#[derive(Debug)]
pub enum JStr<'a> {
    Raw(&'a str),
    Unescaped(Vec<u8>),
}

impl JStr<'_> {
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            JStr::Raw(s) => s.as_bytes(),
            JStr::Unescaped(v) => v,
        }
    }
    pub fn to_str_lossy(&self) -> String {
        String::from_utf8_lossy(self.as_bytes()).into_owned()
    }
}

/// A value seen while walking: the only kinds the engine asks about.
#[derive(Debug)]
pub enum Value<'a> {
    Str(JStr<'a>),
    Num(&'a str),
    Bool(bool),
    Null,
    /// An object the walker was told to consume itself.
    Object,
    Array,
}

pub struct Walker<'a> {
    pub b: &'a [u8],
    pub pos: usize,
}

impl<'a> Walker<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Walker { b, pos: 0 }
    }

    /// A walker over the same bytes, positioned anywhere.
    pub fn new_at(b: &'a [u8], pos: usize) -> Walker<'a> {
        Walker { b, pos }
    }

    /// Whether the bytes mention a timeline at all: a cheap rejection test
    /// for responses that cannot contain entries.
    pub fn mentions_entries(b: &[u8]) -> bool {
        find_sub(b, b"\"entryId\"").is_some() || find_sub(b, b"\"entry_id\"").is_some() || find_sub(b, b"\"instructions\"").is_some()
    }

    fn skip_ws(&mut self) {
        while self.pos < self.b.len() && matches!(self.b[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }

    /// The next non-space byte, without consuming it.
    pub fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.b.get(self.pos).copied()
    }

    /// Reads one value. `on_object`/`on_array` get the walker positioned just
    /// past the opening brace/bracket; they consume the whole value or return
    /// `None` to have `skip_value` do it.
    pub fn value<F, G>(&mut self, mut on_object: F, mut on_array: G) -> Option<Value<'a>>
    where
        F: FnMut(&mut Walker<'a>) -> Option<Value<'a>>,
        G: FnMut(&mut Walker<'a>) -> Option<Value<'a>>,
    {
        match self.peek()? {
            b'{' => {
                self.pos += 1;
                on_object(self)
            }
            b'[' => {
                self.pos += 1;
                on_array(self)
            }
            b'"' => {
                self.pos += 1;
                self.string_value().map(Value::Str)
            }
            b't' => {
                self.pos += 4;
                Some(Value::Bool(true))
            }
            b'f' => {
                self.pos += 5;
                Some(Value::Bool(false))
            }
            b'n' => {
                self.pos += 4;
                Some(Value::Null)
            }
            c if c == b'-' || c.is_ascii_digit() => {
                let start = self.pos;
                while self.pos < self.b.len() {
                    let c = self.b[self.pos];
                    let num = c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E');
                    if !num {
                        break;
                    }
                    self.pos += 1;
                }
                Some(Value::Num(std::str::from_utf8(&self.b[start..self.pos]).ok()?))
            }
            _ => None,
        }
    }

    /// Skips one whole value, wherever the walker is positioned on it.
    /// Consumes exactly that value: a container through its closing token, a
    /// scalar through the end of its token.
    pub fn skip_value(&mut self) {
        match self.b.get(self.pos) {
            Some(b'{') | Some(b'[') => {
                let opener = self.b[self.pos];
                self.pos += 1;
                let mut depth = 1usize;
                let mut in_str = false;
                let mut escaped = false;
                while self.pos < self.b.len() {
                    let c = self.b[self.pos];
                    self.pos += 1;
                    if in_str {
                        if escaped {
                            escaped = false;
                        } else if c == b'\\' {
                            escaped = true;
                        } else if c == b'"' {
                            in_str = false;
                        }
                        continue;
                    }
                    match c {
                        b'"' => in_str = true,
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth -= 1;
                            if depth == 0 {
                                if (c == b'}') != (opener == b'{') {
                                    // Mismatched: leave it for the caller to see.
                                    self.pos -= 1;
                                }
                                return;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some(b'"') => {
                self.pos += 1;
                self.skip_string_rest();
            }
            Some(b't') => self.pos += 4,
            Some(b'f') => self.pos += 5,
            Some(b'n') => self.pos += 4,
            Some(&c) if c == b'-' || c.is_ascii_digit() => {
                while self.pos < self.b.len() {
                    let c = self.b[self.pos];
                    let num = c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E');
                    if !num {
                        break;
                    }
                    self.pos += 1;
                }
            }
            // Anything else (the caller is somewhere unexpected): one byte of
            // progress so loops cannot spin.
            _ => {
                if self.pos < self.b.len() {
                    self.pos += 1;
                }
            }
        }
    }

    /// With the opening quote consumed, positions after the closing quote.
    fn skip_string_rest(&mut self) {
        let mut escaped = false;
        while self.pos < self.b.len() {
            let c = self.b[self.pos];
            self.pos += 1;
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                return;
            }
        }
    }

    /// Reads a string whose opening quote was consumed: returns the content,
    /// with the walker positioned after the closing quote.
    fn string_value(&mut self) -> Option<JStr<'a>> {
        // Fast path: the next quote (with no backslash before it) closes the
        // string, and the bytes borrow straight out of the response.
        let from = self.pos;
        loop {
            let hit = memchr2(b'"', b'\\', &self.b[self.pos..])?;
            self.pos += hit;
            if self.b[self.pos] == b'"' {
                let raw = &self.b[from..self.pos];
                self.pos += 1;
                return Some(JStr::Raw(std::str::from_utf8(raw).ok()?));
            }
            // An escape: finish the string in one careful pass.
            let mut out = Vec::from(&self.b[from..self.pos]);
            self.pos += 1; // past the backslash
            let mut escaped = true;
            while self.pos < self.b.len() {
                let c = self.b[self.pos];
                self.pos += 1;
                if escaped {
                    escaped = false;
                    match c {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let hex = self
                                .b
                                .get(self.pos..self.pos + 4)
                                .and_then(|h| u32::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
                            self.pos += 4;
                            let mut cp = hex.unwrap_or(0xfffd);
                            if (0xd800..0xdc00).contains(&cp) {
                                // A surrogate pair, or a lone surrogate replaced.
                                let mut low = None;
                                if self.b.get(self.pos) == Some(&b'\\')
                                    && self.b.get(self.pos + 1) == Some(&b'u')
                                {
                                    low = self
                                        .b
                                        .get(self.pos + 2..self.pos + 6)
                                        .and_then(|h| u32::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
                                }
                                match low {
                                    Some(lo) if (0xdc00..0xe000).contains(&lo) => {
                                        cp = 0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00);
                                        self.pos += 6;
                                    }
                                    _ => cp = 0xfffd,
                                }
                            } else if (0xdc00..0xe000).contains(&cp) {
                                cp = 0xfffd;
                            }
                            let ch = char::from_u32(cp).unwrap_or('\u{fffd}');
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => out.push(c),
                    }
                } else if c == b'\\' {
                    escaped = true;
                } else if c == b'"' {
                    return Some(JStr::Unescaped(out));
                } else {
                    out.push(c);
                }
            }
            return None; // Unterminated: fail the parse.
        }
    }

    /// Iterates an object's members (tolerating being positioned at its
    /// opening brace). Per member: the key, then `:`, then the value at
    /// `member`, which returns `Some` when it consumed the value, or `None`
    /// to have it skipped.
    pub fn object_members<F>(&mut self, mut member: F) -> Option<()>
    where
        F: FnMut(&mut Walker<'a>, &JStr<'a>) -> Option<Value<'a>>,
    {
        if self.peek() == Some(b'{') {
            self.pos += 1;
        }
        loop {
            match self.peek()? {
                b'}' => {
                    self.pos += 1;
                    return Some(());
                }
                b',' => {
                    self.pos += 1;
                }
                b'"' => {
                    self.pos += 1;
                    let key = self.string_value()?;
                    self.skip_ws();
                    if self.b.get(self.pos) == Some(&b':') {
                        self.pos += 1;
                        self.skip_ws();
                    }
                    let before = self.pos;
                    if member(self, &key).is_none() {
                        self.skip_value();
                    } else if self.pos == before {
                        // A callback that claimed the value without consuming
                        // it: skip it, so iteration always makes progress.
                        self.skip_value();
                    }
                }
                _ => return None,
            }
        }
    }

    /// Iterates an array's elements (tolerating being positioned at its
    /// opening bracket) until its closing bracket.
    pub fn array_items<F>(&mut self, mut item: F) -> Option<()>
    where
        F: FnMut(&mut Walker<'a>) -> Option<()>,
    {
        if self.peek() == Some(b'[') {
            self.pos += 1;
        }
        loop {
            match self.peek()? {
                b']' => {
                    self.pos += 1;
                    return Some(());
                }
                b',' => {
                    self.pos += 1;
                }
                _ => {
                    let before = self.pos;
                    item(self)?;
                    if self.pos == before {
                        // The item consumed nothing: skip one value so the
                        // loop cannot spin in place.
                        self.skip_value();
                    }
                }
            }
        }
    }

    /// Reads the current member's value as a borrowed string, if it is one.
    pub fn member_str(&mut self) -> Option<JStr<'a>> {
        match self.value(|_| None, |_| None)? {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Reads the current member's value as a bool, if it is one.
    pub fn member_bool(&mut self) -> Option<bool> {
        match self.value(|_| None, |_| None)? {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// Reads the current member's value as an integer (JSON number or string).
    pub fn member_i64(&mut self) -> Option<i64> {
        match self.value(|_| None, |_| None)? {
            Value::Num(n) => n.parse::<i64>().ok(),
            Value::Str(s) => s.to_str_lossy().trim().parse::<i64>().ok(),
            _ => None,
        }
    }
}

/// Java's `String.split(separator, 0)` with the default limit:
/// trailing empty pieces removed; `""` yields `[""]`; an input that is nothing
/// but separators yields an empty array. Verified against the JVM.
pub fn java_split<'a>(s: &'a str, sep: u8) -> Vec<&'a str> {
    if s.is_empty() {
        return vec![s];
    }
    let mut parts: Vec<&str> = s.split(sep as char).collect();
    while parts.last() == Some(&"") {
        parts.pop();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_java() {
        // Verified with `"-".split("-")` etc. on a JVM.
        assert_eq!(java_split("tweet-123", b'-'), vec!["tweet", "123"]);
        assert_eq!(java_split("a-b-", b'-'), vec!["a", "b"]);
        assert!(java_split("-", b'-').is_empty());
        assert_eq!(java_split("", b'-'), vec![""]);
        assert_eq!(java_split("x--y", b'-'), vec!["x", "", "y"]);
        assert_eq!(java_split("tweet-", b'-'), vec!["tweet"]);
    }

    #[test]
    fn reads_strings_and_escapes() {
        let mut w = Walker::new(br#""plain""#);
        assert!(matches!(w.value(|_| None, |_| None), Some(Value::Str(JStr::Raw("plain")))));

        let mut w = Walker::new(br#""a\"b\u00e9\n""#);
        match w.value(|_| None, |_| None) {
            Some(Value::Str(s)) => assert_eq!(s.to_str_lossy(), "a\"bé\n"),
            v => panic!("{v:?}"),
        }

        // Surrogate pair.
        let mut w = Walker::new(r#""a😀b""#.as_bytes());
        match w.value(|_| None, |_| None) {
            Some(Value::Str(s)) => assert_eq!(s.to_str_lossy(), "a😀b"),
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn skips_nested_values() {
        let body = br#"{"a":{"x":[1,{"y":"z"}]},"b":"c","d":true}"#;
        let mut w = Walker::new(body);
        let mut seen = Vec::new();
        w.value(
            |w| {
                w.object_members(|_w, key| {
                    seen.push(key.to_str_lossy());
                    None
                })
                .unwrap();
                Some(Value::Object)
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(seen, vec!["a", "b", "d"]);
        assert_eq!(w.pos, body.len());
    }
}
