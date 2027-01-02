//! Compile-time errors that point at a place in the source.

/// A 1-based source position. The upper bits of the line are the number of the
/// file, so that positions in different files differ. The main file is number 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

/// Columns from here on belong to copies of code, which are at the same place otherwise.
pub const COPY_COLUMNS: u32 = 1 << 20;

/// How many bits of [`Pos::line`] hold the line itself.
pub const LINE_BITS: u32 = 20;
/// The numbers of library modules start here. Must match the runtime.
pub const LIBRARY_FILES: u32 = 2048;

impl Pos {
    /// The number of the file.
    pub fn file(self) -> u32 {
        self.line >> LINE_BITS
    }

    /// The line within its file.
    pub fn line_in_file(self) -> u32 {
        self.line & ((1 << LINE_BITS) - 1)
    }

    /// Whether this is inside a module that comes with the compiler.
    pub fn in_library(self) -> bool {
        self.file() >= LIBRARY_FILES
    }
}

/// Between a global name and the module it belongs to. Programs cannot contain
/// it. Names of the main file have no such ending.
pub const MODULE_MARK: char = '¦';

/// Follows the name of a function in the names of the classes that it defines, as
/// in `function.<locals>.Class`.
pub const LOCALS: &str = ".<locals>";

/// The class of slices as values, from `src/library/_builtins.py`.
pub const SLICE: &str = "slice¦_builtins";
/// The same for `bytearray`.
pub const BYTEARRAY: &str = "bytearray¦_bytearray";
pub const MEMORYVIEW: &str = "memoryview¦_bytearray";

/// The class of `range(...)` as a value, from `src/library/_range.py`.
pub const RANGE: &str = "_Range¦_range";

/// Between the name of a function or class and its number, if something else in the same
/// scope has that name too, or if the definition is in a block. It counts as a letter,
/// because names also get into code that is parsed.
pub const VERSION_MARK: char = 'ꟷ';

/// Removes the numbers of definitions from all names in a text.
pub fn unversioned(text: &str) -> String {
    let mut parts = text.split(VERSION_MARK);
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        out.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}

/// Removes the modules from all names in a text: `area¦shapes` is `area`.
pub fn plain(text: &str) -> String {
    let text = one_pattern(text);
    let mut parts = text.split(MODULE_MARK);
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let is_module = |c: char| c.is_alphanumeric() || c == '_' || c == '/' || c == crate::copies::COPY_MARK;
        out.push_str(part.trim_start_matches(is_module));
    }
    out.replace(crate::named_tuples::BASE_MARK, "")
}

/// Gives the classes for different patterns the same name, see `patterns.rs`.
/// Those of builtins get the names that Python prints.
fn one_pattern(text: &str) -> String {
    let mut text = unversioned(text).replace(RANGE, "range").replace(SLICE, "slice").replace(BYTEARRAY, "bytearray").replace(MEMORYVIEW, "memoryview");
    for variant in ["", "_tuples", "_gaps", "_tuples_gaps"] {
        text = text.replace(&format!("_Pattern{variant}¦re"), "Pattern¦re");
    }
    text
}

/// The name of a class with its module, as Python shows it.
pub fn qualified(name: &str) -> String {
    with_module(name).replace(MODULE_MARK, ".")
}

/// Moves the module of a class to the start: `Outer¦area.Inner` becomes
/// `area¦Outer.Inner`. The main file is left out.
pub fn with_module(name: &str) -> String {
    let name = &one_pattern(name);
    let Some((outer, rest)) = name.split_once(MODULE_MARK) else { return name.into() };
    let (module, inner) = rest.split_at(rest.find('.').unwrap_or(rest.len()));
    match crate::copies::without_place(module) {
        "__main__" => format!("{outer}{inner}"),
        // Python defines this one in Python, in contrast to the files.
        "_io" if outer == "UnsupportedOperation" => format!("io{MODULE_MARK}{outer}"),
        "asyncio" if outer.starts_with("Queue") && outer.len() > 5 => format!("asyncio.queues{MODULE_MARK}{outer}"),
        "asyncio" if outer.ends_with("Error") => format!("asyncio.exceptions{MODULE_MARK}{outer}"),
        module => format!("{}{MODULE_MARK}{outer}{inner}", module.replace('/', ".")),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompileError {
    pub pos: Pos,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, CompileError>;

/// Shorthand for `Err(CompileError { .. })`.
pub fn err<T>(pos: Pos, message: impl Into<String>) -> Result<T> {
    Err(CompileError { pos, message: plain(&message.into()) })
}

impl CompileError {
    /// Formats the error with the offending source line and a caret.
    pub fn render(&self, file: &str, source: &str) -> String {
        let (line, col) = (self.pos.line_in_file(), self.pos.col % COPY_COLUMNS);
        let mut out = format!("{file}:{line}:{col}: error: {}", self.message);
        if let Some(text) = source.lines().nth(line.saturating_sub(1) as usize) {
            // Keep tabs in the padding so that the caret lines up.
            let pad: String = text
                .chars()
                .take(col.saturating_sub(1) as usize)
                .map(|c| if c == '\t' { '\t' } else { ' ' })
                .collect();
            out.push_str(&format!("\n    {text}\n    {pad}^"));
        }
        out
    }
}
