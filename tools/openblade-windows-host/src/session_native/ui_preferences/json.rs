//! A JSON tree as `JsonDocument.Parse` admits it, with every string kept as
//! written so each reader decodes it the way its managed reader does.
//!
//! The grammar is `Utf8JsonReader`'s with default options: strict RFC 8259, no
//! comments or trailing commas, at most 64 nested arrays and objects counting
//! the root, and white space limited to space, tab, line feed and carriage
//! return. Like managed, parsing checks escapes but not the UTF-8 or the
//! surrogates of a string; [`Text::decode`] does, when a reader needs one.
use std::borrow::Cow;

use openblade_domain::ordinal_case::same_ordinal_ignoring_case;

/// Managed `JsonDocumentOptions.MaxDepth` and `JsonSerializerOptions.MaxDepth`
/// defaults.
pub(crate) const MAXIMUM_DEPTH: usize = 64;

#[derive(Debug)]
pub(crate) enum Json<'a> {
    Null,
    Bool(bool),
    /// The number exactly as written.
    Number(&'a str),
    String(Text<'a>),
    Array(Vec<Json<'a>>),
    /// Members in document order, repeats included.
    Object(Vec<(Text<'a>, Json<'a>)>),
}

/// A string's bytes between its quotes, escapes as written.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Text<'a>(&'a [u8]);

/// What a string decodes to.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Decoded {
    Text(String),
    /// A `\u` escape of half a surrogate pair: managed's unescape throws.
    LoneSurrogate,
    /// Raw bytes that are not UTF-8.
    InvalidUtf8,
}

impl<'a> Json<'a> {
    /// The last member whose name matches `name` as managed's
    /// case-insensitive binding matches it (`StringComparer.OrdinalIgnoreCase`).
    /// A name that does not decode matches nothing.
    pub(crate) fn member(&self, name: &str) -> Option<&Json<'a>> {
        let Json::Object(members) = self else {
            return None;
        };
        members
            .iter()
            .rfind(|(candidate, _)| candidate.matches(name))
            .map(|(_, value)| value)
    }

    /// Whether a name or string anywhere in this value has a lone surrogate
    /// escape.
    pub(crate) fn has_lone_surrogate(&self) -> bool {
        match self {
            Json::String(text) => text.has_lone_surrogate(),
            Json::Array(elements) => elements.iter().any(Json::has_lone_surrogate),
            Json::Object(members) => members
                .iter()
                .any(|(name, value)| name.has_lone_surrogate() || value.has_lone_surrogate()),
            _ => false,
        }
    }
}

impl Text<'_> {
    /// Whether this name, decoded, equals `name` ignoring ordinal case.
    pub(crate) fn matches(&self, name: &str) -> bool {
        matches!(self.decode(), Decoded::Text(text) if same_ordinal_ignoring_case(&text, name))
    }

    /// `Utf8JsonReader.GetString`: escapes resolved, surrogate escapes paired
    /// and the rest UTF-8. A lone surrogate is reported before invalid UTF-8,
    /// as managed unescapes before it transcodes.
    pub(crate) fn decode(&self) -> Decoded {
        match self.unescape() {
            None => Decoded::LoneSurrogate,
            Some(bytes) => match String::from_utf8(bytes.into_owned()) {
                Ok(text) => Decoded::Text(text),
                Err(_) => Decoded::InvalidUtf8,
            },
        }
    }

    /// The text `Utf8JsonWriter` writes back: invalid UTF-8 replaced with
    /// U+FFFD. A lone surrogate escape is lost too; the writer throws on it.
    pub(crate) fn decode_lossy(&self) -> String {
        self.unescape()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default()
    }

    /// Whether a `\u` escape in this string is half a surrogate pair.
    pub(crate) fn has_lone_surrogate(&self) -> bool {
        self.unescape().is_none()
    }

    /// The bytes with escapes resolved, or `None` for a lone surrogate escape.
    fn unescape(&self) -> Option<Cow<'_, [u8]>> {
        let raw = self.0;
        if !raw.contains(&b'\\') {
            return Some(Cow::Borrowed(raw));
        }
        let mut bytes = Vec::with_capacity(raw.len());
        let mut index = 0;
        while index < raw.len() {
            let byte = raw[index];
            if byte != b'\\' {
                bytes.push(byte);
                index += 1;
                continue;
            }
            // The parser checked every escape, and that a `\u` has four hex
            // digits.
            let escape = raw[index + 1];
            index += 2;
            let simple = match escape {
                b'u' => None,
                b'b' => Some(0x08),
                b'f' => Some(0x0C),
                b'n' => Some(b'\n'),
                b'r' => Some(b'\r'),
                b't' => Some(b'\t'),
                other => Some(other),
            };
            if let Some(simple) = simple {
                bytes.push(simple);
                continue;
            }
            let unit = hex4(&raw[index..index + 4]);
            index += 4;
            let scalar = match unit {
                0xD800..=0xDBFF => {
                    let low = raw[index..]
                        .starts_with(b"\\u")
                        .then(|| hex4(&raw[index + 2..index + 6]))
                        .filter(|low| (0xDC00..=0xDFFF).contains(low))?;
                    index += 6;
                    0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)
                }
                0xDC00..=0xDFFF => return None,
                _ => unit,
            };
            let character = char::from_u32(scalar)?;
            bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        }
        Some(Cow::Owned(bytes))
    }
}

/// Four hex digits the parser has already checked.
fn hex4(digits: &[u8]) -> u32 {
    digits.iter().fold(0, |value, &digit| {
        value * 16 + char::from(digit).to_digit(16).unwrap_or(0)
    })
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Malformed;

/// `JsonDocument.Parse` with default options.
pub(crate) fn parse(bytes: &[u8]) -> Result<Json<'_>, Malformed> {
    let mut parser = Parser { bytes, index: 0 };
    parser.white_space();
    let root = parser.value(0)?;
    parser.white_space();
    if parser.index != bytes.len() {
        return Err(Malformed);
    }
    Ok(root)
}

struct Parser<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn white_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.index += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), Malformed> {
        if self.peek() == Some(byte) {
            self.index += 1;
            Ok(())
        } else {
            Err(Malformed)
        }
    }

    /// A value; `depth` counts the arrays and objects that hold it.
    fn value(&mut self, depth: usize) -> Result<Json<'a>, Malformed> {
        match self.peek().ok_or(Malformed)? {
            b'{' => self.object(depth + 1),
            b'[' => self.array(depth + 1),
            b'"' => self.string().map(Json::String),
            b't' => self.literal(b"true", Json::Bool(true)),
            b'f' => self.literal(b"false", Json::Bool(false)),
            b'n' => self.literal(b"null", Json::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(Malformed),
        }
    }

    fn literal(&mut self, text: &[u8], value: Json<'a>) -> Result<Json<'a>, Malformed> {
        if self.bytes[self.index..].starts_with(text) {
            self.index += text.len();
            Ok(value)
        } else {
            Err(Malformed)
        }
    }

    fn digits(&mut self) -> Result<(), Malformed> {
        let start = self.index;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.index += 1;
        }
        if self.index == start {
            Err(Malformed)
        } else {
            Ok(())
        }
    }

    fn number(&mut self) -> Result<Json<'a>, Malformed> {
        let start = self.index;
        if self.peek() == Some(b'-') {
            self.index += 1;
        }
        if self.peek() == Some(b'0') {
            self.index += 1;
        } else {
            self.digits()?;
        }
        if self.peek() == Some(b'.') {
            self.index += 1;
            self.digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.index += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.index += 1;
            }
            self.digits()?;
        }
        // The number grammar admits only ASCII.
        let text = std::str::from_utf8(&self.bytes[start..self.index]).map_err(|_| Malformed)?;
        Ok(Json::Number(text))
    }

    fn string(&mut self) -> Result<Text<'a>, Malformed> {
        self.expect(b'"')?;
        let start = self.index;
        loop {
            let byte = self.peek().ok_or(Malformed)?;
            self.index += 1;
            match byte {
                b'"' => return Ok(Text(&self.bytes[start..self.index - 1])),
                0x00..=0x1F => return Err(Malformed),
                b'\\' => match self.peek().ok_or(Malformed)? {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.index += 1,
                    b'u' => {
                        let digits = self
                            .bytes
                            .get(self.index + 1..self.index + 5)
                            .ok_or(Malformed)?;
                        if !digits.iter().all(u8::is_ascii_hexdigit) {
                            return Err(Malformed);
                        }
                        self.index += 5;
                    }
                    _ => return Err(Malformed),
                },
                _ => (),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json<'a>, Malformed> {
        if depth > MAXIMUM_DEPTH {
            return Err(Malformed);
        }
        self.expect(b'[')?;
        let mut elements = Vec::new();
        self.white_space();
        if self.peek() == Some(b']') {
            self.index += 1;
            return Ok(Json::Array(elements));
        }
        loop {
            self.white_space();
            elements.push(self.value(depth)?);
            self.white_space();
            match self.peek() {
                Some(b',') => self.index += 1,
                Some(b']') => {
                    self.index += 1;
                    return Ok(Json::Array(elements));
                }
                _ => return Err(Malformed),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json<'a>, Malformed> {
        if depth > MAXIMUM_DEPTH {
            return Err(Malformed);
        }
        self.expect(b'{')?;
        let mut members = Vec::new();
        self.white_space();
        if self.peek() == Some(b'}') {
            self.index += 1;
            return Ok(Json::Object(members));
        }
        loop {
            self.white_space();
            let name = self.string()?;
            self.white_space();
            self.expect(b':')?;
            self.white_space();
            members.push((name, self.value(depth)?));
            self.white_space();
            match self.peek() {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    return Ok(Json::Object(members));
                }
                _ => return Err(Malformed),
            }
        }
    }
}
