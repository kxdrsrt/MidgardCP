//! Just enough Lua to read the client's `itemInfo*.lua`: `tbl = { [501] = { key = "value", … }, … }`.
//! Strings stay bytes (the client writes resource names in CP949). Compiled `.lub` files (Lua bytecode) are not
//! read; decompile them first (e.g. `rgrf lua`).

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(Vec<u8>),
    Num(f64),
    Bool(bool),
    Nil,
    Table(Vec<(Key, Value)>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Name(String),
    Num(f64),
    Str(Vec<u8>),
    /// Positional entry `{ "a", "b" }`.
    Index(usize),
}

#[derive(Debug, thiserror::Error)]
#[error("lua: {0} at byte {1}")]
pub struct LuaError(pub &'static str, pub usize);

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> P<'a> {
    fn err<T>(&self, m: &'static str) -> Result<T, LuaError> {
        Err(LuaError(m, self.i))
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    /// Level of a long bracket `[==[` starting at `i`, if there is one.
    fn long_open(&self, i: usize) -> Option<usize> {
        if self.s.get(i) != Some(&b'[') {
            return None;
        }
        let mut j = i + 1;
        while self.s.get(j) == Some(&b'=') {
            j += 1;
        }
        (self.s.get(j) == Some(&b'[')).then_some(j - i - 1)
    }

    fn long_body(&mut self, level: usize) -> Result<Vec<u8>, LuaError> {
        self.i += level + 2;
        let close: Vec<u8> = std::iter::once(b']')
            .chain(std::iter::repeat_n(b'=', level))
            .chain(std::iter::once(b']'))
            .collect();
        let start = self.i;
        while self.i + close.len() <= self.s.len() {
            if self.s[self.i..].starts_with(&close) {
                let body = self.s[start..self.i].to_vec();
                self.i += close.len();
                return Ok(body);
            }
            self.i += 1;
        }
        self.err("unclosed long bracket")
    }

    fn skip_ws(&mut self) -> Result<(), LuaError> {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => self.i += 1,
                Some(b'-') if self.s.get(self.i + 1) == Some(&b'-') => {
                    self.i += 2;
                    if let Some(level) = self.long_open(self.i) {
                        self.long_body(level)?;
                    } else {
                        while self.peek().is_some_and(|c| c != b'\n') {
                            self.i += 1;
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn string(&mut self, q: u8) -> Result<Vec<u8>, LuaError> {
        self.i += 1;
        let mut out = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return self.err("unclosed string");
            };
            self.i += 1;
            match c {
                c if c == q => return Ok(out),
                b'\\' => {
                    let Some(e) = self.peek() else {
                        return self.err("bad escape");
                    };
                    self.i += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'0'..=b'9' => {
                            let mut v = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.peek() {
                                    Some(d @ b'0'..=b'9') => {
                                        v = v * 10 + u32::from(d - b'0');
                                        self.i += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(v.min(255) as u8);
                        }
                        b'\n' => out.push(b'\n'),
                        other => out.push(other),
                    }
                }
                b'\n' => return self.err("newline in string"),
                c => out.push(c),
            }
        }
    }

    fn name(&mut self) -> String {
        let start = self.i;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.i]).into_owned()
    }

    fn number(&mut self) -> Result<f64, LuaError> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        if self.s[self.i..].starts_with(b"0x") || self.s[self.i..].starts_with(b"0X") {
            self.i += 2;
            let h = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                self.i += 1;
            }
            let v = i64::from_str_radix(std::str::from_utf8(&self.s[h..self.i]).unwrap_or("0"), 16)
                .map_err(|_| LuaError("bad hex number", start))?;
            return Ok(if self.s[start] == b'-' {
                -(v as f64)
            } else {
                v as f64
            });
        }
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-'))
        {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()
            .and_then(|t| t.parse().ok())
            .ok_or(LuaError("bad number", start))
    }

    fn value(&mut self) -> Result<Value, LuaError> {
        self.skip_ws()?;
        match self.peek() {
            Some(b'{') => self.table(),
            Some(q @ (b'"' | b'\'')) => Ok(Value::Str(self.string(q)?)),
            Some(b'[') if self.long_open(self.i).is_some() => {
                let level = self.long_open(self.i).unwrap_or(0);
                Ok(Value::Str(self.long_body(level)?))
            }
            Some(c) if c.is_ascii_digit() || c == b'-' || c == b'.' => {
                Ok(Value::Num(self.number()?))
            }
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => Ok(match self.name().as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => Value::Nil, // a variable or call we do not evaluate
            }),
            _ => self.err("unexpected value"),
        }
    }

    fn table(&mut self) -> Result<Value, LuaError> {
        self.i += 1;
        let mut out = Vec::new();
        let mut index = 0;
        loop {
            self.skip_ws()?;
            match self.peek() {
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Value::Table(out));
                }
                Some(b',' | b';') => self.i += 1,
                Some(b'[') if self.long_open(self.i).is_none() => {
                    self.i += 1;
                    let key = match self.value()? {
                        Value::Num(n) => Key::Num(n),
                        Value::Str(s) => Key::Str(s),
                        _ => return self.err("unsupported key"),
                    };
                    self.skip_ws()?;
                    if self.peek() != Some(b']') {
                        return self.err("expected ]");
                    }
                    self.i += 1;
                    self.expect_eq()?;
                    let v = self.value()?;
                    out.push((key, v));
                }
                Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                    let save = self.i;
                    let name = self.name();
                    self.skip_ws()?;
                    if self.peek() == Some(b'=') && self.s.get(self.i + 1) != Some(&b'=') {
                        self.i += 1;
                        let v = self.value()?;
                        out.push((Key::Name(name), v));
                    } else {
                        self.i = save;
                        index += 1;
                        let v = self.value()?;
                        out.push((Key::Index(index), v));
                    }
                }
                Some(_) => {
                    index += 1;
                    let v = self.value()?;
                    out.push((Key::Index(index), v));
                }
                None => return self.err("unclosed table"),
            }
        }
    }

    fn expect_eq(&mut self) -> Result<(), LuaError> {
        self.skip_ws()?;
        if self.peek() != Some(b'=') {
            return self.err("expected =");
        }
        self.i += 1;
        Ok(())
    }
}

/// The table assigned to the global `name` (e.g. `tbl = { … }`), the first one in the file.
pub fn global_table(src: &[u8], name: &str) -> Result<Option<Value>, LuaError> {
    let mut p = P { s: src, i: 0 };
    while p.i < src.len() {
        p.skip_ws()?;
        match p.peek() {
            None => break,
            Some(q @ (b'"' | b'\'')) => {
                p.string(q)?;
            }
            Some(b'[') if p.long_open(p.i).is_some() => {
                let level = p.long_open(p.i).unwrap_or(0);
                p.long_body(level)?;
            }
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                let start = p.i;
                let word = p.name();
                let boundary = start == 0 || !matches!(src[start - 1], b'.' | b':');
                if word == name && boundary {
                    p.skip_ws()?;
                    if p.peek() == Some(b'=') && src.get(p.i + 1) != Some(&b'=') {
                        p.i += 1;
                        p.skip_ws()?;
                        if p.peek() == Some(b'{') {
                            return p.table().map(Some);
                        }
                    }
                }
            }
            Some(_) => p.i += 1,
        }
    }
    Ok(None)
}

impl Value {
    pub fn get(&self, name: &str) -> Option<&Value> {
        match self {
            // In a Lua table constructor a repeated field is assigned again, so the last one counts (the kRO
            // itemInfo has `identifiedDescriptionName = { "..." }` before the real one).
            Value::Table(t) => t
                .iter()
                .rev()
                .find(|(k, _)| matches!(k, Key::Name(n) if n == name))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_num(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_info_shapes() {
        let src = br#"
-- comment with "quotes" and { braces }
--[[ block
   tbl = { [1] = {} } ]]
local x = "tbl = not this"
tbl = {
	[501] = {
		unidentifiedDisplayName = "Red Potion",
		identifiedResourceName = "\187\161\176\163\198\247\188\199",
		identifiedDescriptionName = { "A ^ff0000red^000000 one", [[long
line]] },
		slotCount = 0,
		ClassNum = 0x10,
		costume = false,
	};
	[ 1201 ] = { identifiedResourceName = 'knife', slotCount = 3 }
}
"#;
        let t = global_table(src, "tbl").unwrap().unwrap();
        let Value::Table(items) = &t else { panic!() };
        assert_eq!(items.len(), 2);
        let (k, potion) = &items[0];
        assert_eq!(k, &Key::Num(501.0));
        let res = potion
            .get("identifiedResourceName")
            .unwrap()
            .as_bytes()
            .unwrap();
        assert_eq!(encoding_rs::EUC_KR.decode(res).0, "빨간포션");
        assert_eq!(potion.get("ClassNum").unwrap().as_num(), Some(16.0));
        assert_eq!(potion.get("costume"), Some(&Value::Bool(false)));
        assert_eq!(items[1].1.get("slotCount").unwrap().as_num(), Some(3.0));
    }
}
