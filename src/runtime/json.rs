// ---- The module `json` ----

// The runtime is one file, so this continues `rt.rs`.

/// Reads JSON. Every value in the result is a mixed one, as the type `Json` of the
/// compiler says; null is None.
struct JsonReader<'t> {
    text: &'t str,
    at: usize,
    depth: usize,
    /// Keys that were read before, at a place that their hash says. Records with the
    /// same keys then share them, which saves memory.
    keys: [(u64, *mut PyStr); 64],
    /// Whether texts can have line ends and the like.
    loose: bool,
    /// Which numbers are texts, for functions of the program that make values of them:
    /// 1 stands for integers, 2 for floats and 4 for constants such as NaN. They then have
    /// a zero character and an `i`, `f` or `c` before them. So that they are not mixed up,
    /// texts that start with a zero character have another one and an `s` before them.
    marked: i64,
    /// Whether an object is a dict with the key "", whose value is a list with a key, its
    /// value, the next key and so on.
    pairs: bool,
}

impl Drop for JsonReader<'_> {
    fn drop(&mut self) {
        self.keys.iter().for_each(|(_, key)| unsafe { py_release(*key) });
    }
}

/// What is wrong, and the position in bytes.
type JsonError = (&'static str, usize);

/// CPython needs too much stack for more lists in lists.
const JSON_MAX_DEPTH: usize = 2998;
const JSON_TOO_DEEP: &str = "RecursionError: maximum recursion depth exceeded while decoding a JSON ";
const JSON_SURROGATE: &str = "ValueError: JSON with half of a surrogate pair is not supported";

struct JsonProblem(std::cell::UnsafeCell<(&'static str, i64)>);
// The program has one thread.
unsafe impl Sync for JsonProblem {}
static JSON_PROBLEM: JsonProblem = JsonProblem(std::cell::UnsafeCell::new(("", -1)));

impl JsonReader<'_> {
    fn peek(&self) -> u8 {
        self.text.as_bytes().get(self.at).copied().unwrap_or(0)
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), b' ' | b'\t' | b'\n' | b'\r') {
            self.at += 1;
        }
    }

    fn word(&mut self, word: &str) -> bool {
        let found = self.text.as_bytes()[self.at..].starts_with(word.as_bytes());
        self.at += if found { word.len() } else { 0 };
        found
    }

    /// The value here as a mixed one that the caller owns.
    unsafe fn value(&mut self, line: i64) -> Result<u64, JsonError> {
        let start = self.at;
        let (kind, value) = match self.peek() {
            b'"' => {
                self.at += 1;
                let value = self.string()?;
                if self.marked != 0 && text(value).starts_with('\0') {
                    let marked = new_str(&format!("\0s{}", text(value)));
                    py_release(value as *mut PyStr);
                    (KIND_STR, marked as u64)
                } else {
                    (KIND_STR, value as u64)
                }
            }
            b'{' | b'[' if self.depth == JSON_MAX_DEPTH => {
                return Err((JSON_TOO_DEEP, start));
            }
            b'{' if self.pairs => (KIND_DICT, self.nested(Self::all_pairs, line)?),
            b'{' => (KIND_DICT, self.nested(Self::dict, line)?),
            b'[' => (KIND_LIST, self.nested(Self::list, line)?),
            b'n' if self.word("null") => return Ok(0),
            b't' if self.word("true") => (KIND_BOOL, 1),
            b'f' if self.word("false") => (KIND_BOOL, 0),
            b'N' if self.marked & 4 != 0 && self.word("NaN") => (KIND_STR, new_str("\0cNaN") as u64),
            b'I' if self.marked & 4 != 0 && self.word("Infinity") => (KIND_STR, new_str("\0cInfinity") as u64),
            b'-' if self.marked & 4 != 0 && self.word("-Infinity") => (KIND_STR, new_str("\0c-Infinity") as u64),
            b'N' if self.word("NaN") => (KIND_FLOAT, JSON_NAN),
            b'I' if self.word("Infinity") => (KIND_FLOAT, f64::INFINITY.to_bits()),
            b'-' if self.word("-Infinity") => (KIND_FLOAT, f64::NEG_INFINITY.to_bits()),
            b'-' | b'0'..=b'9' => self.number(line)?,
            _ => return Err(("Expecting value", start)),
        };
        Ok(py_mixed_new(kind, value) as u64)
    }

    unsafe fn nested(&mut self, read: unsafe fn(&mut Self, i64) -> Result<u64, JsonError>, line: i64) -> Result<u64, JsonError> {
        self.depth += 1;
        self.at += 1;
        self.skip_space();
        let result = read(self, line);
        self.depth -= 1;
        result
    }

    unsafe fn list(&mut self, line: i64) -> Result<u64, JsonError> {
        let list = new_list(KIND_MIXED, Vec::new());
        let done = self.list_items(list, line);
        done.map(|()| list as u64).inspect_err(|_| py_list_release(list))
    }

    unsafe fn list_items(&mut self, list: *mut PyList, line: i64) -> Result<(), JsonError> {
        if self.peek() == b']' {
            self.at += 1;
            return Ok(());
        }
        loop {
            let item = self.value(line)?;
            py_list_append(list, item);
            self.skip_space();
            match self.peek() {
                b']' => {
                    self.at += 1;
                    return Ok(());
                }
                b',' => {}
                _ => return Err(("Expecting ',' delimiter", self.at)),
            }
            let comma = self.at;
            self.at += 1;
            self.skip_space();
            if self.peek() == b']' {
                return Err(("Illegal trailing comma before end of array", comma));
            }
        }
    }

    unsafe fn dict(&mut self, line: i64) -> Result<u64, JsonError> {
        let dict = py_dict_new(KIND_STR | KIND_MIXED << 8, 0);
        let done = self.dict_items(dict, line);
        done.map(|()| dict as u64).inspect_err(|_| py_dict_release(dict))
    }

    unsafe fn dict_items(&mut self, dict: *mut PyDict, line: i64) -> Result<(), JsonError> {
        if self.peek() == b'}' {
            self.at += 1;
            return Ok(());
        }
        loop {
            if self.peek() != b'"' {
                return Err(("Expecting property name enclosed in double quotes", self.at));
            }
            self.at += 1;
            let (hash, key) = self.key()?;
            let value = self.member(line).inspect_err(|_| py_release(key as *mut PyStr))?;
            match PyDict::find(dict, hash, key) {
                // The last one counts.
                Some(index) => {
                    let old = std::mem::replace(&mut (&mut (*dict).entries)[index].value, value);
                    py_mixed_release(old as *mut PyMixed);
                    py_release(key as *mut PyStr);
                }
                None => {
                    (*dict).insert(hash, key, value);
                }
            }
            self.skip_space();
            match self.peek() {
                b'}' => {
                    self.at += 1;
                    return Ok(());
                }
                b',' => {}
                _ => return Err(("Expecting ',' delimiter", self.at)),
            }
            let comma = self.at;
            self.at += 1;
            self.skip_space();
            if self.peek() == b'}' {
                return Err(("Illegal trailing comma before end of object", comma));
            }
        }
    }

    unsafe fn all_pairs(&mut self, line: i64) -> Result<u64, JsonError> {
        let list = new_list(KIND_MIXED, Vec::new());
        if let Err(error) = self.pairs_into(list, line) {
            py_list_release(list);
            return Err(error);
        }
        let (dict, key) = (py_dict_new(KIND_STR | KIND_MIXED << 8, 0), new_str("") as u64);
        (*dict).insert(hash_key(KIND_STR, key), key, py_mixed_new(KIND_LIST, list as u64) as u64);
        Ok(dict as u64)
    }

    unsafe fn pairs_into(&mut self, list: *mut PyList, line: i64) -> Result<(), JsonError> {
        if self.peek() == b'}' {
            self.at += 1;
            return Ok(());
        }
        loop {
            if self.peek() != b'"' {
                return Err(("Expecting property name enclosed in double quotes", self.at));
            }
            self.at += 1;
            let (_, key) = self.key()?;
            py_list_append(list, py_mixed_new(KIND_STR, key) as u64);
            py_list_append(list, self.member(line)?);
            if self.goes_on()? {
                continue;
            }
            return Ok(());
        }
    }

    /// Whether there is a comma after a member, and not the end of the object.
    fn goes_on(&mut self) -> Result<bool, JsonError> {
        self.skip_space();
        match self.peek() {
            b'}' => {
                self.at += 1;
                return Ok(false);
            }
            b',' => {}
            _ => return Err(("Expecting ',' delimiter", self.at)),
        }
        let comma = self.at;
        self.at += 1;
        self.skip_space();
        if self.peek() == b'}' { Err(("Illegal trailing comma before end of object", comma)) } else { Ok(true) }
    }

    /// What follows a key.
    unsafe fn member(&mut self, line: i64) -> Result<u64, JsonError> {
        self.skip_space();
        if self.peek() != b':' {
            return Err(("Expecting ':' delimiter", self.at));
        }
        self.at += 1;
        self.skip_space();
        self.value(line)
    }

    unsafe fn number(&mut self, line: i64) -> Result<(i64, u64), JsonError> {
        let bytes = self.text.as_bytes();
        let start = self.at;
        let digits = |mut at: usize| {
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            at
        };
        let first = start + (bytes[start] == b'-') as usize;
        let mut end = if bytes.get(first) == Some(&b'0') { first + 1 } else { digits(first) };
        if end == first {
            return Err(("Expecting value", start));
        }
        let whole = end;
        if bytes.get(end) == Some(&b'.') && digits(end + 1) > end + 1 {
            end = digits(end + 1);
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let exponent = end + 1 + matches!(bytes.get(end + 1), Some(b'+' | b'-')) as usize;
            if digits(exponent) > exponent {
                end = digits(exponent);
            }
        }
        self.at = end;
        let text = &self.text[start..end];
        if self.marked & if end > whole { 2 } else { 1 } != 0 {
            return Ok((KIND_STR, new_str(&format!("\0{}{text}", if end > whole { 'f' } else { 'i' })) as u64));
        }
        if end > whole {
            return Ok((KIND_FLOAT, text.parse::<f64>().expect("checked").to_bits()));
        }
        if let Ok(value) = text.parse::<i64>() {
            return Ok((KIND_INT, value as u64));
        }
        if whole - first > most_digits() {
            return Err(("too many digits", whole - first));
        }
        let text = new_str(text) as *mut PyStr;
        let value = py_str_to_big(text, 10, line);
        py_release(text);
        Ok((KIND_BIG, value))
    }

    /// The text of a key after its quote, which the caller owns, and its hash.
    unsafe fn key(&mut self) -> Result<(u64, u64), JsonError> {
        let rest = &self.text.as_bytes()[self.at..];
        let len = rest.iter().position(|byte| matches!(byte, b'"' | b'\\' | 0..=0x1f)).unwrap_or(0);
        if rest.get(len) != Some(&b'"') {
            let key = self.string()? as u64;
            return Ok((hash_key(KIND_STR, key), key));
        }
        let plain = &self.text[self.at..self.at + len];
        self.at += len + 1;
        let hash = hash_bytes(plain.as_bytes());
        let known = &mut self.keys[hash as usize % 64];
        if known.0 != hash || text(known.1) != plain {
            py_release(known.1);
            *known = (hash, new_str(plain) as *mut PyStr);
        }
        py_retain(known.1);
        Ok((hash, known.1 as u64))
    }

    /// The text after a quote, which the caller owns.
    fn string(&mut self) -> Result<*const PyStr, JsonError> {
        let bytes = self.text.as_bytes();
        let start = self.at;
        let unterminated = Err(("Unterminated string starting at", start - 1));
        let mut out = String::new();
        loop {
            let from = self.at;
            while bytes.get(self.at).is_some_and(|byte| !matches!(byte, b'"' | b'\\' | 0..=0x1f)) {
                self.at += 1;
            }
            let plain = &self.text[from..self.at];
            match bytes.get(self.at) {
                None => return unterminated,
                Some(b'"') => {
                    self.at += 1;
                    if out.is_empty() {
                        return Ok(new_str(plain));
                    }
                    out.push_str(plain);
                    return Ok(new_str(&out));
                }
                Some(b'\\') => out.push_str(plain),
                Some(control) if self.loose => {
                    out.push_str(plain);
                    out.push(*control as char);
                    self.at += 1;
                    continue;
                }
                Some(_) => return Err(("Invalid control character at", self.at)),
            }
            let Some(escape) = bytes.get(self.at + 1) else { return unterminated };
            self.at += 2;
            out.push(match escape {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => {
                    let mut code = self.code()?;
                    if (0xD800..0xDC00).contains(&code) && bytes[self.at..].starts_with(b"\\u") {
                        self.at += 2;
                        let second = self.code()?;
                        if !(0xDC00..0xE000).contains(&second) {
                            return Err((JSON_SURROGATE, 0));
                        }
                        code = 0x10000 + ((code - 0xD800) << 10) + (second - 0xDC00);
                    }
                    match char::from_u32(code) {
                        Some(c) => c,
                        None => return Err((JSON_SURROGATE, 0)),
                    }
                }
                _ => return Err(("Invalid \\escape", self.at - 2)),
            });
        }
    }

    /// Four hexadecimal digits.
    fn code(&mut self) -> Result<u32, JsonError> {
        let digits = self.text.as_bytes().get(self.at..self.at + 4).filter(|digits| digits.iter().all(u8::is_ascii_hexdigit));
        let Some(digits) = digits else { return Err(("Invalid \\uXXXX escape", self.at - 1)) };
        self.at += 4;
        Ok(digits.iter().fold(0, |code, digit| code << 4 | (*digit as char).to_digit(16).expect("checked")))
    }
}

/// The value in a text. If there is none, the result is None, and the functions
/// below say what is wrong.
#[no_mangle]
pub unsafe extern "C" fn py_json_read(source: *const PyStr, line: i64) -> *mut PyMixed {
    json_read(source, false, 0, false, line)
}

/// None, which the compiler takes for any JSON value.
#[no_mangle]
pub extern "C" fn py_json_null(_line: i64) -> *mut PyMixed {
    std::ptr::null_mut()
}

/// The dict in a value that the reader made.
#[no_mangle]
pub unsafe extern "C" fn py_json_members(value: *const PyMixed, _line: i64) -> *mut PyDict {
    assert!(!value.is_null() && (*value).kind as i64 == KIND_DICT);
    let dict = (*value).value as *mut PyDict;
    (*dict).refs += 1;
    dict
}

#[no_mangle]
pub unsafe extern "C" fn py_json_read_loosely(source: *const PyStr, line: i64) -> *mut PyMixed {
    json_read(source, true, 0, false, line)
}

#[no_mangle]
pub unsafe extern "C" fn py_json_read_marked(source: *const PyStr, loose: u8, marked: i64, pairs: u8, line: i64) -> *mut PyMixed {
    json_read(source, loose != 0, marked, pairs != 0, line)
}

unsafe fn json_read(source: *const PyStr, loose: bool, marked: i64, pairs: bool, line: i64) -> *mut PyMixed {
    let mut reader = JsonReader { text: text(source), at: 0, depth: 0, keys: [(0, std::ptr::null_mut()); 64], loose, marked, pairs };
    *JSON_PROBLEM.0.get() = ("", -1);
    reader.skip_space();
    let result = reader.value(line).and_then(|value| {
        reader.skip_space();
        if reader.at == reader.text.len() {
            return Ok(value);
        }
        py_mixed_release(value as *mut PyMixed);
        Err(("Extra data", reader.at))
    });
    match result {
        Ok(value) => value as *mut PyMixed,
        Err((JSON_TOO_DEEP, at)) => {
            let what = if reader.text.as_bytes()[at] == b'{' { "object" } else { "array" };
            raise(line, &format!("{JSON_TOO_DEEP}{what} from a unicode string"))
        }
        Err((JSON_SURROGATE, _)) => raise(line, JSON_SURROGATE),
        Err(("too many digits", count)) => {
            let most = most_digits();
            raise(line, &format!("ValueError: Exceeds the limit ({most} digits) for integer string conversion: value has {count} digits; {LIMIT_ADVICE}"))
        }
        Err((message, at)) => {
            *JSON_PROBLEM.0.get() = (message, reader.text[..at].chars().count() as i64);
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_json_problem(_line: i64) -> *const PyStr {
    new_str((*JSON_PROBLEM.0.get()).0)
}

/// The position of the problem, or -1.
#[no_mangle]
pub unsafe extern "C" fn py_json_problem_place(_line: i64) -> i64 {
    (*JSON_PROBLEM.0.get()).1
}

/// What each call of `dumps` has written so far. The function for `default` can call
/// it as well.
static JSON_OUT: Single<Vec<String>> = Single(std::cell::UnsafeCell::new(Vec::new()));

unsafe fn json_out() -> &'static mut String {
    (*JSON_OUT.0.get()).last_mut().expect("`dumps` begins")
}

#[no_mangle]
pub unsafe extern "C" fn py_json_begin(_line: i64) {
    (*JSON_OUT.0.get()).push(String::new());
}

#[no_mangle]
pub unsafe extern "C" fn py_json_result(_line: i64) -> *const PyStr {
    new_str(json_out())
}

#[no_mangle]
pub unsafe extern "C" fn py_json_end(_line: i64) {
    (*JSON_OUT.0.get()).pop();
}

#[no_mangle]
pub unsafe extern "C" fn py_json_put(value: *const PyStr, _line: i64) {
    json_out().push_str(text(value));
}

#[no_mangle]
pub unsafe extern "C" fn py_json_put_int(value: i64, _line: i64) {
    json_out().push_str(int_repr(value, &mut [0; 20]));
}

#[no_mangle]
pub unsafe extern "C" fn py_json_put_int_big(value: u64, _line: i64) {
    guard(|| big_repr(value, json_out()))
}

/// Only for finite ones.
#[no_mangle]
pub unsafe extern "C" fn py_json_put_float(value: f64, _line: i64) {
    json_out().push_str(float_repr(value, &mut [0; 32]));
}

/// Writes a text as JSON has it.
#[no_mangle]
pub unsafe extern "C" fn py_json_put_quoted(value: *const PyStr, ascii: u8, _line: i64) {
    json_quote(text(value), ascii != 0, json_out());
}

fn json_quote(text: &str, ascii: bool, out: &mut String) {
    out.push('"');
    let mut rest = text;
    // Most characters stay as they are.
    while let Some(at) = rest.bytes().position(|byte| !matches!(byte, b' '..=b'~') || matches!(byte, b'"' | b'\\')) {
        out.push_str(&rest[..at]);
        let c = rest[at..].chars().next().expect("found one");
        rest = &rest[at + c.len_utf8()..];
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            _ if ascii && c > '~' || c < ' ' => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            _ => out.push(c),
        }
    }
    out.push_str(rest);
    out.push('"');
}

/// Writes the usual values. Everything else is left to `_write` in the library.
struct JsonWriter<'t> {
    out: &'t mut String,
    item_separator: &'t str,
    key_separator: &'t str,
    indent: Option<&'t str>,
    ascii: bool,
    allow_nan: bool,
    sort_keys: bool,
}

impl JsonWriter<'_> {
    /// Returns false for a value that this cannot write.
    unsafe fn value(&mut self, kind: i64, value: u64, level: usize) -> bool {
        if level > JSON_MAX_DEPTH {
            return false;
        }
        match resolve(kind, value) {
            (KIND_NONE, _) | (KIND_OBJECT, 0) => self.out.push_str("null"),
            (KIND_STR, value) => json_quote(text(value as *const PyStr), self.ascii, self.out),
            (KIND_BOOL, value) => self.out.push_str(if value != 0 { "true" } else { "false" }),
            (KIND_INT, value) => self.out.push_str(int_repr(value as i64, &mut [0; 20])),
            (KIND_FLOAT, value) => match f64::from_bits(value) {
                value if value.is_finite() => self.out.push_str(float_repr(value, &mut [0; 32])),
                _ if !self.allow_nan => return false,
                value if value.is_nan() => self.out.push_str("NaN"),
                value => self.out.push_str(if value > 0.0 { "Infinity" } else { "-Infinity" }),
            },
            (KIND_LIST, value) => {
                let list = value as *const PyList;
                return self.items((*list).len, level, |s, i| s.value((*list).kind, items(list)[i], level + 1));
            }
            (KIND_TUPLE, value) => {
                let tuple = value as *const PyTuple;
                return self.items((*tuple).len, level, |s, i| s.value(tuple_kind(tuple, i), tuple_items(tuple)[i], level + 1));
            }
            (KIND_DICT, value) => return self.dict(dict(value as *const PyDict), level),
            _ => return false,
        }
        true
    }

    fn newline(&mut self, level: usize) {
        if let Some(indent) = self.indent {
            self.out.push('\n');
            (0..level).for_each(|_| self.out.push_str(indent));
        }
    }

    unsafe fn items(&mut self, count: usize, level: usize, mut item: impl FnMut(&mut Self, usize) -> bool) -> bool {
        if count == 0 {
            self.out.push_str("[]");
            return true;
        }
        self.out.push('[');
        for i in 0..count {
            if i > 0 {
                self.out.push_str(self.item_separator);
            }
            self.newline(level + 1);
            if !item(self, i) {
                return false;
            }
        }
        self.newline(level);
        self.out.push(']');
        true
    }

    unsafe fn dict(&mut self, dict: &PyDict, level: usize) -> bool {
        if dict.len == 0 {
            self.out.push_str("{}");
            return true;
        }
        self.out.push('{');
        if self.sort_keys {
            let mut entries: Vec<&Entry> = dict.live().collect();
            if entries.iter().any(|entry| resolve(dict.kind, entry.key).0 != KIND_STR) {
                return false;
            }
            entries.sort_by_key(|entry| text(resolve(dict.kind, entry.key).1 as *const PyStr));
            if !self.entries(entries.into_iter(), dict, level) {
                return false;
            }
        } else if !self.entries(dict.live(), dict, level) {
            return false;
        }
        self.newline(level);
        self.out.push('}');
        true
    }

    unsafe fn entries<'e>(&mut self, entries: impl Iterator<Item = &'e Entry>, dict: &PyDict, level: usize) -> bool {
        for (i, entry) in entries.enumerate() {
            if i > 0 {
                self.out.push_str(self.item_separator);
            }
            self.newline(level + 1);
            match resolve(dict.kind, entry.key) {
                (KIND_STR, key) => json_quote(text(key as *const PyStr), self.ascii, self.out),
                (kind @ (KIND_INT | KIND_BOOL | KIND_NONE), key) => {
                    self.out.push('"');
                    self.value(kind, key, 0);
                    self.out.push('"');
                }
                _ => return false,
            }
            self.out.push_str(self.key_separator);
            if !self.value(dict.value_kind(), entry.value, level + 1) {
                return false;
            }
        }
        true
    }
}

/// Writes the only item of a list, or nothing if the library has to do it.
#[no_mangle]
pub unsafe extern "C" fn py_json_write(
    values: *const PyList,
    item_separator: *const PyStr,
    key_separator: *const PyStr,
    indent: *const PyStr,
    is_split: u8,
    ascii: u8,
    allow_nan: u8,
    sort_keys: u8,
    _line: i64,
) -> u8 {
    let mut writer = JsonWriter {
        out: json_out(),
        item_separator: text(item_separator),
        key_separator: text(key_separator),
        indent: (is_split != 0).then(|| text(indent)),
        ascii: ascii != 0,
        allow_nan: allow_nan != 0,
        sort_keys: sort_keys != 0,
    };
    let done = writer.value((*values).kind, items(values)[0], 0);
    if !done {
        writer.out.clear();
    }
    done as u8
}

/// A list or dict whose items are being shown or compared. Loaded data can contain
/// itself, or be too deep for the stack.
struct Inside {
    /// Others need no protection.
    counts: bool,
}

static INSIDE: Single<Vec<usize>> = Single(std::cell::UnsafeCell::new(Vec::new()));

impl Inside {
    const PLAIN: Inside = Inside { counts: false };

    /// Nothing if it is being shown already.
    fn show(container: usize) -> Option<Inside> {
        let inside = unsafe { &mut *INSIDE.0.get() };
        if inside.contains(&container) {
            return None;
        }
        Some(Self::enter(container, "while getting the repr of an object"))
    }

    fn compare() -> Inside {
        Self::enter(0, "in comparison")
    }

    fn enter(container: usize, what: &str) -> Inside {
        let inside = unsafe { &mut *INSIDE.0.get() };
        if inside.len() == JSON_MAX_DEPTH {
            fail(0, &format!("RecursionError: maximum recursion depth exceeded {what}"));
        }
        inside.push(container);
        Inside { counts: true }
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        if self.counts {
            unsafe { (*INSIDE.0.get()).pop() };
        }
    }
}
