use std::collections::BTreeMap;

use crate::error::LookupError;
use crate::rational::Rat;

pub const MAX_JSON_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Int(i128),
    /// Preserved raw JSON float literal so exact fields fail closed.
    RawFloat(String),
    Str(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub fn as_obj(&self) -> Result<&BTreeMap<String, JsonValue>, LookupError> {
        match self {
            JsonValue::Object(m) => Ok(m),
            _ => Err(LookupError("expected JSON object".to_string())),
        }
    }

    pub fn as_arr(&self) -> Result<&[JsonValue], LookupError> {
        match self {
            JsonValue::Array(a) => Ok(a),
            _ => Err(LookupError("expected JSON array".to_string())),
        }
    }

    pub fn as_str(&self) -> Result<&str, LookupError> {
        match self {
            JsonValue::Str(s) => Ok(s),
            _ => Err(LookupError("expected JSON string".to_string())),
        }
    }

    pub fn as_bool(&self) -> Result<bool, LookupError> {
        match self {
            JsonValue::Bool(b) => Ok(*b),
            _ => Err(LookupError("expected JSON boolean".to_string())),
        }
    }

    pub fn as_i128(&self) -> Result<i128, LookupError> {
        match self {
            JsonValue::Int(i) => Ok(*i),
            JsonValue::RawFloat(raw) => Err(LookupError(format!(
                "raw IEEE-754 float '{}' rejected fail-closed; exact integer required",
                raw
            ))),
            _ => Err(LookupError("expected JSON integer".to_string())),
        }
    }

    /// Parses an exact rational scalar (JSON integer or exact string; rejects raw floats fail-closed).
    pub fn as_exact_rat(&self) -> Result<Rat, LookupError> {
        match self {
            JsonValue::Int(i) => Ok(Rat::from_int(*i)),
            JsonValue::Str(s) => Rat::parse(s),
            JsonValue::RawFloat(raw) => Err(LookupError(format!(
                "raw IEEE-754 float '{}' rejected fail-closed; encode exact rationals as strings or integers",
                raw
            ))),
            _ => Err(LookupError(
                "expected exact rational (JSON integer or numeric/fraction string)".to_string(),
            )),
        }
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out);
        out
    }

    fn write_json(&self, out: &mut String) {
        match self {
            JsonValue::Null => out.push_str("null"),
            JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            JsonValue::Int(i) => out.push_str(&i.to_string()),
            JsonValue::RawFloat(s) => out.push_str(s),
            JsonValue::Str(s) => write_escaped_str(s, out),
            JsonValue::Array(arr) => {
                out.push('[');
                for (i, item) in arr.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_json(out);
                }
                out.push(']');
            }
            JsonValue::Object(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_escaped_str(k, out);
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }
}

pub fn write_escaped_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn parse_json(input: &str) -> Result<JsonValue, LookupError> {
    let mut p = Parser {
        bytes: input.as_bytes(),
        pos: 0,
        depth: 0,
    };
    p.skip_ws();
    let v = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(LookupError(format!(
            "JSON error: trailing input at byte {}",
            p.pos
        )));
    }
    Ok(v)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, LookupError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonValue::Str),
            Some(b't') => self.expect_lit(b"true", JsonValue::Bool(true)),
            Some(b'f') => self.expect_lit(b"false", JsonValue::Bool(false)),
            Some(b'n') => self.expect_lit(b"null", JsonValue::Null),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(b) => Err(LookupError(format!(
                "JSON error: unexpected byte '{}' at {}",
                b as char, self.pos
            ))),
            None => Err(LookupError(
                "JSON error: unexpected end of input".to_string(),
            )),
        }
    }

    fn expect_lit(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue, LookupError> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(LookupError(format!(
                "JSON error: invalid literal at byte {}",
                self.pos
            )))
        }
    }

    fn enter_container(&mut self) -> Result<(), LookupError> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(LookupError(format!(
                "JSON error: nesting depth exceeds MAX_JSON_DEPTH ({})",
                MAX_JSON_DEPTH
            )));
        }
        self.depth += 1;
        Ok(())
    }

    fn parse_object(&mut self) -> Result<JsonValue, LookupError> {
        self.enter_container()?;
        self.pos += 1;
        self.skip_ws();
        let mut map = BTreeMap::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(LookupError(format!(
                    "JSON error: expected string key at {}",
                    self.pos
                )));
            }
            let k = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(LookupError(format!(
                    "JSON error: expected ':' at {}",
                    self.pos
                )));
            }
            self.pos += 1;
            let v = self.parse_value()?;
            map.insert(k, v);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => {
                    return Err(LookupError(format!(
                        "JSON error: expected ',' or '}}' at {}",
                        self.pos
                    )))
                }
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, LookupError> {
        self.enter_container()?;
        self.pos += 1;
        self.skip_ws();
        let mut arr = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Array(arr));
        }
        loop {
            arr.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Array(arr));
                }
                _ => {
                    return Err(LookupError(format!(
                        "JSON error: expected ',' or ']' at {}",
                        self.pos
                    )))
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, LookupError> {
        let hex = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| LookupError("JSON error: short \\u".to_string()))?;
        let hex_str = std::str::from_utf8(hex)
            .map_err(|_| LookupError("JSON error: invalid \\u".to_string()))?;
        let code = u32::from_str_radix(hex_str, 16)
            .map_err(|_| LookupError("JSON error: invalid \\u hex".to_string()))?;
        self.pos += 4;
        Ok(code)
    }

    fn parse_string(&mut self) -> Result<String, LookupError> {
        let mut out = String::new();
        self.parse_string_into(&mut out)?;
        Ok(out)
    }

    fn parse_string_into(&mut self, out: &mut String) -> Result<(), LookupError> {
        out.clear();
        if self.peek() != Some(b'"') {
            return Err(LookupError(format!(
                "JSON error: expected '\"' at {}",
                self.pos
            )));
        }
        self.pos += 1;
        let mut seg_start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b'"' {
                let seg = std::str::from_utf8(&self.bytes[seg_start..self.pos])
                    .map_err(|_| LookupError("JSON error: invalid UTF-8".to_string()))?;
                out.push_str(seg);
                self.pos += 1;
                return Ok(());
            }
            if b < 0x20 {
                return Err(LookupError(format!(
                    "JSON error: unescaped control byte 0x{:02x} at {}",
                    b, self.pos
                )));
            }
            if b == b'\\' {
                let seg = std::str::from_utf8(&self.bytes[seg_start..self.pos])
                    .map_err(|_| LookupError("JSON error: invalid UTF-8".to_string()))?;
                out.push_str(seg);
                self.pos += 1;
                let esc = self
                    .peek()
                    .ok_or_else(|| LookupError("JSON error: unterminated escape".to_string()))?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err(LookupError(
                                    "JSON error: lone high UTF-16 surrogate".to_string(),
                                ));
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(LookupError(
                                    "JSON error: invalid low UTF-16 surrogate".to_string(),
                                ));
                            }
                            let cp = 0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00));
                            let ch = char::from_u32(cp).ok_or_else(|| {
                                LookupError("JSON error: invalid surrogate pair".to_string())
                            })?;
                            out.push(ch);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err(LookupError(
                                "JSON error: lone low UTF-16 surrogate".to_string(),
                            ));
                        } else {
                            let ch = char::from_u32(code).ok_or_else(|| {
                                LookupError("JSON error: invalid unicode scalar".to_string())
                            })?;
                            out.push(ch);
                        }
                    }
                    _ => {
                        return Err(LookupError(format!(
                            "JSON error: unknown escape \\{}",
                            esc as char
                        )))
                    }
                }
                seg_start = self.pos;
            } else {
                self.pos += 1;
            }
        }
        Err(LookupError("JSON error: unterminated string".to_string()))
    }

    fn scan_number_token(&mut self) -> Result<(&'a str, bool), LookupError> {
        let start = self.pos;
        let mut is_float = false;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| LookupError("JSON error: invalid number bytes".to_string()))?;
        Ok((raw, is_float))
    }

    fn parse_number(&mut self) -> Result<JsonValue, LookupError> {
        let (raw, is_float) = self.scan_number_token()?;
        if is_float {
            Ok(JsonValue::RawFloat(raw.to_string()))
        } else {
            let v = raw
                .parse::<i128>()
                .map_err(|_| LookupError(format!("JSON error: invalid integer '{}'", raw)))?;
            Ok(JsonValue::Int(v))
        }
    }

    fn skip_lit(&mut self, lit: &[u8]) -> Result<(), LookupError> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(LookupError(format!(
                "JSON error: invalid literal at byte {}",
                self.pos
            )))
        }
    }

    fn skip_value(&mut self, scratch: &mut String) -> Result<(), LookupError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => {
                self.enter_container()?;
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(());
                }
                loop {
                    self.skip_ws();
                    if self.peek() != Some(b'"') {
                        return Err(LookupError(format!(
                            "JSON error: expected string key at {}",
                            self.pos
                        )));
                    }
                    self.parse_string_into(scratch)?;
                    self.skip_ws();
                    if self.peek() != Some(b':') {
                        return Err(LookupError(format!(
                            "JSON error: expected ':' at {}",
                            self.pos
                        )));
                    }
                    self.pos += 1;
                    self.skip_value(scratch)?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            self.depth -= 1;
                            return Ok(());
                        }
                        _ => {
                            return Err(LookupError(format!(
                                "JSON error: expected ',' or '}}' at {}",
                                self.pos
                            )))
                        }
                    }
                }
            }
            Some(b'[') => {
                self.enter_container()?;
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(());
                }
                loop {
                    self.skip_value(scratch)?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            self.depth -= 1;
                            return Ok(());
                        }
                        _ => {
                            return Err(LookupError(format!(
                                "JSON error: expected ',' or ']' at {}",
                                self.pos
                            )))
                        }
                    }
                }
            }
            Some(b'"') => self.parse_string_into(scratch),
            Some(b't') => self.skip_lit(b"true"),
            Some(b'f') => self.skip_lit(b"false"),
            Some(b'n') => self.skip_lit(b"null"),
            Some(b'-') | Some(b'0'..=b'9') => {
                let (raw, is_float) = self.scan_number_token()?;
                if !is_float {
                    let _ = raw.parse::<i128>().map_err(|_| {
                        LookupError(format!("JSON error: invalid integer '{}'", raw))
                    })?;
                }
                Ok(())
            }
            Some(b) => Err(LookupError(format!(
                "JSON error: unexpected byte '{}' at {}",
                b as char, self.pos
            ))),
            None => Err(LookupError(
                "JSON error: unexpected end of input".to_string(),
            )),
        }
    }
}

/// Zero-DOM streaming single-object scanner sharing exact parser semantics with `parse_json`.
pub(crate) struct JsonObjectCursor<'a> {
    parser: Parser<'a>,
    scratch: String,
}

impl<'a> JsonObjectCursor<'a> {
    pub(crate) fn new_object(input: &'a str) -> Result<Self, LookupError> {
        let mut parser = Parser {
            bytes: input.as_bytes(),
            pos: 0,
            depth: 0,
        };
        parser.skip_ws();
        if parser.peek() != Some(b'{') {
            return Err(LookupError("expected JSON object".to_string()));
        }
        parser.enter_container()?;
        parser.pos += 1;
        Ok(Self {
            parser,
            scratch: String::with_capacity(64),
        })
    }

    pub(crate) fn next_field(
        &mut self,
        key_out: &mut String,
        first: &mut bool,
    ) -> Result<bool, LookupError> {
        self.parser.skip_ws();
        if *first {
            *first = false;
            if self.parser.peek() == Some(b'}') {
                self.parser.pos += 1;
                self.parser.depth -= 1;
                self.finish_eof()?;
                return Ok(false);
            }
        } else {
            match self.parser.peek() {
                Some(b',') => {
                    self.parser.pos += 1;
                    self.parser.skip_ws();
                }
                Some(b'}') => {
                    self.parser.pos += 1;
                    self.parser.depth -= 1;
                    self.finish_eof()?;
                    return Ok(false);
                }
                _ => {
                    return Err(LookupError(format!(
                        "JSON error: expected ',' or '}}' at {}",
                        self.parser.pos
                    )))
                }
            }
        }
        if self.parser.peek() != Some(b'"') {
            return Err(LookupError(format!(
                "JSON error: expected string key at {}",
                self.parser.pos
            )));
        }
        self.parser.parse_string_into(key_out)?;
        self.parser.skip_ws();
        if self.parser.peek() != Some(b':') {
            return Err(LookupError(format!(
                "JSON error: expected ':' at {}",
                self.parser.pos
            )));
        }
        self.parser.pos += 1;
        self.parser.skip_ws();
        Ok(true)
    }

    pub(crate) fn read_string_into(&mut self, out: &mut String) -> Result<(), LookupError> {
        self.parser.skip_ws();
        if self.parser.peek() != Some(b'"') {
            self.parser.skip_value(&mut self.scratch)?;
            return Err(LookupError("expected JSON string".to_string()));
        }
        self.parser.parse_string_into(out)
    }

    pub(crate) fn read_exact_rat(&mut self) -> Result<Rat, LookupError> {
        self.parser.skip_ws();
        match self.parser.peek() {
            Some(b'"') => {
                self.parser.parse_string_into(&mut self.scratch)?;
                Rat::parse(&self.scratch)
            }
            Some(b'-') | Some(b'0'..=b'9') => {
                let (raw, is_float) = self.parser.scan_number_token()?;
                if is_float {
                    return Err(LookupError(format!(
                        "raw IEEE-754 float '{}' rejected fail-closed; encode exact rationals as strings or integers",
                        raw
                    )));
                }
                let v = raw
                    .parse::<i128>()
                    .map_err(|_| LookupError(format!("JSON error: invalid integer '{}'", raw)))?;
                if v == i128::MIN {
                    return Err(LookupError("rational numerator overflows i128".to_string()));
                }
                Ok(Rat::from_int(v))
            }
            Some(_) => {
                self.parser.skip_value(&mut self.scratch)?;
                Err(LookupError(
                    "expected exact rational (JSON integer or numeric/fraction string)".to_string(),
                ))
            }
            None => Err(LookupError(
                "JSON error: unexpected end of input".to_string(),
            )),
        }
    }

    pub(crate) fn expect_string_array(&mut self) -> Result<(), LookupError> {
        self.parser.skip_ws();
        if self.parser.peek() != Some(b'[') {
            self.parser.skip_value(&mut self.scratch)?;
            return Err(LookupError("expected JSON array".to_string()));
        }
        self.parser.enter_container()?;
        self.parser.pos += 1;
        self.parser.skip_ws();
        if self.parser.peek() == Some(b']') {
            self.parser.pos += 1;
            self.parser.depth -= 1;
            return Ok(());
        }
        loop {
            self.parser.skip_ws();
            if self.parser.peek() != Some(b'"') {
                return Err(LookupError("expected JSON string".to_string()));
            }
            self.parser.parse_string_into(&mut self.scratch)?;
            self.parser.skip_ws();
            match self.parser.peek() {
                Some(b',') => self.parser.pos += 1,
                Some(b']') => {
                    self.parser.pos += 1;
                    self.parser.depth -= 1;
                    return Ok(());
                }
                _ => {
                    return Err(LookupError(format!(
                        "JSON error: expected ',' or ']' at {}",
                        self.parser.pos
                    )))
                }
            }
        }
    }

    pub(crate) fn skip_value(&mut self) -> Result<(), LookupError> {
        self.parser.skip_value(&mut self.scratch)
    }

    fn finish_eof(&mut self) -> Result<(), LookupError> {
        self.parser.skip_ws();
        if self.parser.pos != self.parser.bytes.len() {
            return Err(LookupError(format!(
                "JSON error: trailing input at byte {}",
                self.parser.pos
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_rejects_excessive_nesting_depth() {
        let deep = format!("{}{}", "[".repeat(500), "]".repeat(500));
        let err = parse_json(&deep).unwrap_err();
        assert!(err.to_string().contains("MAX_JSON_DEPTH"), "{}", err);
    }

    #[test]
    fn json_parses_large_string_linearly_and_handles_escapes() {
        let big = "a".repeat(200_000);
        let parsed = parse_json(&format!(r#""{}""#, big)).unwrap();
        assert_eq!(parsed.as_str().unwrap().len(), 200_000);

        let esc = parse_json(r#""a\b\f\n\r\t\uD83D\uDE80""#).unwrap();
        assert_eq!(esc.as_str().unwrap(), "a\x08\x0c\n\r\t\u{1F680}");

        assert!(parse_json(r#""\uD800""#).is_err());
        assert!(parse_json(r#""\uDC00""#).is_err());
    }
}
