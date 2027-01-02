//! Imports: finds the modules of a program and joins them into one.
//!
//! The rest of the compiler only knows single programs. So the global names of
//! an imported module get an ending, such as `area¦shapes` for `area` in the
//! module `shapes`, and its statements go where it is imported for the first
//! time. Names that refer to a module or to something in it are replaced by what
//! they stand for.
//!
//! Library modules are small Python files too, see `src/library`. They call
//! functions of the runtime, whose names start with two underscores.

use crate::powers;
use crate::copies::{is_copied, original, Copies};
use crate::error::{err, unversioned, CompileError, Pos, Result, BYTEARRAY, LIBRARY_FILES, LINE_BITS, LOCALS, MEMORYVIEW, MODULE_MARK, RANGE, SLICE, VERSION_MARK};
use crate::lexer::{self, token::{Token, TokenKind}};
use crate::formats;
use crate::dispatch;
use crate::enum_calls;
use crate::getters;
use crate::made_classes::{self, Registry};
use crate::missing;
use crate::module_names;
use crate::named_tuples;
use crate::parser::{self, ast::*, matching};
use crate::patterns::{self, Texts};
use crate::rebinding::{self, is_builtin, Flow, Meaning};
use crate::testcases;
use crate::typing;
use crate::semantic::{attributes::ATTRIBUTES, assigned_names, global_names, local_classes, name_inner_classes, named_names, target_names};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const LIBRARY: &[(&str, &str)] = &[
    ("_builtins", include_str!("library/_builtins.py")),
    ("_format", include_str!("library/_format.py")),
    ("_io", include_str!("library/_io.py")),
    ("_bytearray", include_str!("library/_bytearray.py")),
    ("_groups", include_str!("library/_groups.py")),
    ("_maketrans", include_str!("library/_maketrans.py")),
    ("_mappingproxy", include_str!("library/_mappingproxy.py")),
    ("_python", include_str!("library/_python.py")),
    ("_object", include_str!("library/_object.py")),
    ("_range", include_str!("library/_range.py")),
    ("abc", include_str!("library/abc.py")),
    ("argparse", include_str!("library/argparse.py")),
    ("asyncio", include_str!("library/asyncio.py")),
    ("base64", include_str!("library/base64.py")),
    ("binascii", include_str!("library/binascii.py")),
    ("bisect", include_str!("library/bisect.py")),
    ("cmath", include_str!("library/cmath.py")),
    ("collections", include_str!("library/collections.py")),
    ("contextlib", include_str!("library/contextlib.py")),
    ("copy", include_str!("library/copy.py")),
    ("csv", include_str!("library/csv.py")),
    ("dataclasses", include_str!("library/dataclasses.py")),
    ("datetime", include_str!("library/datetime.py")),
    ("decimal", include_str!("library/decimal.py")),
    ("difflib", include_str!("library/difflib.py")),
    ("enum", include_str!("library/enum.py")),
    ("fnmatch", include_str!("library/fnmatch.py")),
    ("fractions", include_str!("library/fractions.py")),
    ("functools", include_str!("library/functools.py")),
    ("gc", include_str!("library/gc.py")),
    ("glob", include_str!("library/glob.py")),
    ("hashlib", include_str!("library/hashlib.py")),
    ("heapq", include_str!("library/heapq.py")),
    ("importlib", include_str!("library/importlib.py")),
    ("io", include_str!("library/io.py")),
    ("itertools", include_str!("library/itertools.py")),
    ("json", include_str!("library/json.py")),
    ("logging", include_str!("library/logging.py")),
    ("math", include_str!("library/math.py")),
    ("operator", include_str!("library/operator.py")),
    ("os", include_str!("library/os.py")),
    ("os.path", include_str!("library/os_path.py")),
    ("pathlib", include_str!("library/pathlib.py")),
    ("pprint", include_str!("library/pprint.py")),
    ("queue", include_str!("library/queue.py")),
    ("random", include_str!("library/random.py")),
    ("re", include_str!("library/re.py")),
    ("secrets", include_str!("library/secrets.py")),
    ("shutil", include_str!("library/shutil.py")),
    ("statistics", include_str!("library/statistics.py")),
    ("string", include_str!("library/string.py")),
    ("struct", include_str!("library/struct.py")),
    ("subprocess", include_str!("library/subprocess.py")),
    ("sys", include_str!("library/sys.py")),
    ("tempfile", include_str!("library/tempfile.py")),
    ("textwrap", include_str!("library/textwrap.py")),
    ("time", include_str!("library/time.py")),
    ("traceback", include_str!("library/traceback.py")),
    ("unittest", include_str!("library/unittest.py")),
    ("uuid", include_str!("library/uuid.py")),
    ("warnings", include_str!("library/warnings.py")),
    ("weakref", include_str!("library/weakref.py")),
    ("zoneinfo", include_str!("library/zoneinfo.py")),
];

/// Modules that a compiled program cannot have, and why.
const IMPOSSIBLE: &[(&str, &str)] = &[
    ("threading", "compiled programs have only one thread, because their objects cannot be used by two at a time; asyncio works, and subprocess can run programs at the same time"),
    ("_thread", "compiled programs have only one thread"),
    ("multiprocessing", "it starts other processes with functions of the program, which needs CPython; subprocess can run programs at the same time"),
    ("concurrent", "compiled programs have only one thread; asyncio works, and subprocess can run programs at the same time"),
    ("ctypes", "it calls functions whose types are only known when the program runs"),
    ("inspect", "compiled programs do not contain their source"),
    ("ast", "compiled programs do not contain a parser for Python"),
];

/// Python finds these before files next to the program.
const BUILT_IN: &[&str] = &["_builtins", "_bytearray", "_format", "_io", "_maketrans", "_mappingproxy", "_object", "_range", "cmath", "itertools", "math", "sys", "time"];

/// Modules that only say something to other tools. Their names stay as they are.
const TYPING: &[&str] = &["typing", "__future__", "collections.abc"];

/// Classes that take the items of a dict as named arguments, and how many other
/// arguments there can be before them.
const DICT_CLASSES: &[(&str, usize)] = &[("Counter¦collections", 0), ("OrderedDict¦collections", 0), ("defaultdict¦collections", 1)];

/// Builtins that accept unpacked arguments, and the functions of `_builtins` that
/// take their place. Those without one need exactly one value.
const UNPACKING: &[(&str, Option<&str>)] = &[
    ("str", Some("_str_values")),
    ("pow", Some("_pow_values")),
    ("divmod", Some("_divmod_values")),
    ("sum", Some("_sum_values")),
    ("enumerate", Some("_enumerate_values")),
    ("list", Some("_list_values")),
    ("tuple", Some("_tuple_values")),
    ("set", Some("_set_values")),
    ("frozenset", Some("_frozenset_values")),
    ("sorted", None),
    ("reversed", None),
    ("len", None),
    ("any", None),
    ("all", None),
    ("abs", None),
    ("dict", Some("_dict_values")),
    ("round", Some("_round_values")),
    ("ord", None),
    ("chr", None),
    ("hash", None),
    ("repr", None),
    ("hex", None),
    ("oct", None),
    ("bin", None),
    ("callable", None),
    ("id", None),
    ("ascii", None),
];

/// The files of a program.
pub struct Sources {
    /// Where to look for modules. Without it, only library modules exist.
    folder: Option<PathBuf>,
    files: Vec<SourceFile>,
    /// Whether errors show a traceback even if the program never catches one.
    pub traceback: bool,
}

struct SourceFile {
    number: u32,
    /// The path for compile-time errors, and a shorter one for the program.
    path: String,
    name: String,
    text: String,
}

impl Sources {
    /// A program in one file at `path`.
    pub fn new(path: &str, text: &str) -> Sources {
        let folder = Path::new(path).parent().unwrap_or(Path::new("")).to_path_buf();
        Sources { folder: Some(folder), ..Sources::from_text(path, text) }
    }

    /// A program that has no place, and so no other files.
    pub fn from_text(path: &str, text: &str) -> Sources {
        let main = SourceFile { number: 0, path: path.into(), name: String::new(), text: text.into() };
        Sources { folder: None, files: vec![main], traceback: false }
    }

    fn file(&self, number: u32) -> &SourceFile {
        self.files.iter().find(|file| file.number == number).unwrap_or(&self.files[0])
    }

    /// Formats an error with the source line.
    pub fn render(&self, error: &CompileError) -> String {
        let file = self.file(error.pos.file());
        error.render(&file.path, &file.text)
    }

    /// The numbers and names of the imported files that the program can name in
    /// its errors.
    pub fn imported(&self) -> Vec<(u32, String)> {
        let own = self.files.iter().filter(|file| (1..LIBRARY_FILES).contains(&file.number));
        own.map(|file| (file.number, file.name.clone())).collect()
    }

    /// The numbers, paths and hashes of the program's own files. Tracebacks show lines
    /// of a file if it is still the same.
    pub fn own(&self) -> Vec<(u32, String, i64)> {
        // Must match the function of the runtime.
        let hash = |text: &str| text.bytes().fold(0xCBF2_9CE4_8422_2325u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01B3));
        let own = self.files.iter().filter(|file| file.number < LIBRARY_FILES && !file.path.is_empty());
        // Python keeps the path of the main file as it was given.
        let shown = |file: &SourceFile| match file.number {
            0 => file.path.clone(),
            _ => file.path.replace('/', std::path::MAIN_SEPARATOR_STR),
        };
        own.map(|file| (file.number, shown(file), hash(&file.text) as i64)).collect()
    }
}

/// What an imported name stands for.
#[derive(Clone, Debug, PartialEq)]
enum Binding {
    Module(usize),
    Name(String),
    /// The module `typing`.
    Typing,
    /// One of several things, which only the running program knows.
    Unclear,
}

struct Unit {
    /// With dots; empty for the main file.
    name: String,
    /// Whether submodules belong to it.
    package: bool,
    library: bool,
    body: Vec<Stmt>,
    /// Functions and classes, and variables.
    definitions: HashSet<String>,
    variables: HashSet<String>,
    /// Its own classes with their bases, if it can have tests.
    classes: HashMap<String, Vec<String>>,
    texts: Texts,
    /// What its names mean in annotations.
    types: typing::Names,
    /// What imported names stand for at the end, if that is not in `variables`.
    imports: HashMap<String, Binding>,
    /// Names of which only the running program knows what they are at the end, so that
    /// they are variables.
    unsure: HashSet<String>,
    /// What names stand for while the module runs, if an import or several definitions
    /// give them a meaning.
    flow: Option<Flow<Binding>>,
    resolved: Vec<Piece>,
    /// Whether its statements are part of the program already.
    placed: bool,
}

/// A part of a module's top-level code.
enum Piece {
    Stmt(Stmt),
    /// The first import of a module runs it here.
    Run(usize),
}

struct Loader<'a> {
    sources: &'a mut Sources,
    units: Vec<Unit>,
    /// Library units in the order in which they can run.
    library: Vec<usize>,
    /// Builtin names that imported modules use. If the main file uses one for
    /// something else, that gets an ending as well.
    builtins: HashSet<String>,
    /// Modules imported in a function or block.
    inner: HashSet<usize>,
    /// Those of them that run where they are imported, see [`Loader::prepare_inner`].
    dynamic: HashSet<usize>,
    /// Classes that every place gets a copy of, with the number of the module,
    /// and the copies that are needed.
    originals: HashMap<String, (usize, Stmt)>,
    copies: &'a Copies,
    wanted: Vec<String>,
    /// What dataclasses, enums and abstract classes derive from.
    registry: Registry,
    /// Whether the program has a text that can be the mode of a binary file, and is
    /// not written in a call of `open`.
    binary_modes: bool,
}

/// Parses a program and everything it imports, and joins it all.
pub fn load(sources: &mut Sources, copies: &Copies) -> Result<Module> {
    sources.files.truncate(1);
    let text = sources.files[0].text.clone();
    let mut loader = Loader {
        sources,
        units: Vec::new(),
        library: Vec::new(),
        builtins: HashSet::new(),
        inner: HashSet::new(),
        dynamic: HashSet::new(),
        originals: HashMap::new(),
        registry: Registry::default(),
        copies,
        wanted: Vec::new(),
        binary_modes: false,
    };
    let main = loader.parse(String::new(), 0, &text, false, false)?;
    // The main file is last, when it is known which builtins others use.
    for unit in (main + 1..loader.units.len()).chain([main]) {
        loader.resolve(unit)?;
    }
    loader.make_copies()?;
    let mut body = Vec::new();
    for unit in std::mem::take(&mut loader.library) {
        loader.place(unit, &mut body);
    }
    loader.prepare_inner(main, &mut body)?;
    loader.place(main, &mut body);
    loader.finish_calls(&mut body);
    powers::expand(&mut body);
    Ok(Module { body })
}

/// Rejects a name that can be several things, one of them imported.
fn unclear<T>(name: &str, pos: Pos) -> Result<T> {
    err(pos, format!("'{name}' can be one of several things here, and only running the program shows which one; give one of them another name"))
}

fn is_public(name: &str) -> bool {
    !name.starts_with('_')
}

/// Collects the names that functions and classes declare as `global`.
fn declared(body: &[Stmt], out: &mut HashSet<String>) {
    for stmt in body {
        if let StmtKind::FunctionDef(FunctionDef { body, .. }) | StmtKind::ClassDef(ClassDef { body, .. }) = &stmt.kind {
            global_names(body, out);
            declared(body, out);
        }
        stmt.parts().1.into_iter().for_each(|block| declared(block, out));
    }
}

/// Collects the names of functions and classes, also in blocks.
fn defined(body: &[Stmt], out: &mut HashSet<String>) {
    for stmt in body {
        if let StmtKind::FunctionDef(FunctionDef { name, .. }) | StmtKind::ClassDef(ClassDef { name, .. }) = &stmt.kind {
            out.insert(name.clone());
        }
        stmt.parts().1.into_iter().for_each(|block| defined(block, out));
    }
}

/// The functions and classes at the top level of a module, and its variables.
fn globals(body: &[Stmt]) -> (HashSet<String>, HashSet<String>) {
    let (mut definitions, mut variables) = (HashSet::new(), HashSet::new());
    assigned_names(body, &mut variables);
    declared(body, &mut variables);
    for stmt in body {
        if let StmtKind::FunctionDef(FunctionDef { name, .. }) | StmtKind::ClassDef(ClassDef { name, .. }) = &stmt.kind {
            definitions.insert(name.clone());
        }
    }
    (definitions, variables)
}

/// The arguments of a call that ends the program.
fn exit_arguments(expr: &Expr) -> Option<Vec<Expr>> {
    match &expr.kind {
        ExprKind::Call { function, args, keywords }
            if ["exit¦sys", "exit", "quit"].contains(&function.as_str())
                && args.len() <= 1
                && keywords.is_empty()
                && !args.iter().any(|arg| matches!(arg.kind, ExprKind::Starred(_))) =>
        {
            Some(args.clone())
        }
        _ => None,
    }
}

/// Whether a text is outside of the calls of `open` and could be a mode such as
/// "rb".
fn has_binary_mode(tokens: &[Token]) -> bool {
    let is_mode = |text: &String| {
        let count = |wanted: &str| text.matches(|c| wanted.contains(c)).count();
        text.len() == count("rwaxb+") && count("b") == 1 && count("rwax") == 1 && count("+") < 2
    };
    // For each bracket around, whether it belongs to such a call.
    let mut around = Vec::new();
    let mut before: Option<&TokenKind> = None;
    for token in tokens {
        match &token.kind {
            TokenKind::LeftParen | TokenKind::LeftBracket | TokenKind::LeftBrace => {
                around.push(matches!(before, Some(TokenKind::Identifier(name)) if name == "open"));
            }
            TokenKind::RightParen | TokenKind::RightBracket | TokenKind::RightBrace => {
                around.pop();
            }
            TokenKind::Str(text) if is_mode(text) && around.last() != Some(&true) => return true,
            _ => {}
        }
        before = Some(&token.kind);
    }
    false
}

/// Whether a condition is `__name__ == "__main__"`.
fn asks_for_main(condition: &Expr) -> bool {
    let is_name = |e: &Expr| matches!(&e.kind, ExprKind::Name(name) if name == "__name__");
    let is_main = |e: &Expr| matches!(&e.kind, ExprKind::Str(text) if text == "__main__");
    match &condition.kind {
        ExprKind::Compare { first, rest } => match &rest[..] {
            [(CompareOp::Eq, second)] => is_name(first) && is_main(second) || is_main(first) && is_name(second),
            _ => false,
        },
        _ => false,
    }
}

impl Loader<'_> {
    /// Parses a module and what it imports.
    fn parse(&mut self, name: String, file: u32, text: &str, package: bool, library: bool) -> Result<usize> {
        if text.lines().count() >= 1 << LINE_BITS {
            return err(Pos { line: file << LINE_BITS | 1, col: 1 }, "the file has too many lines");
        }
        let tokens = lexer::tokenize_file(text, file)?;
        self.binary_modes |= !library && has_binary_mode(&tokens);
        let mut body = parser::parse(&tokens)?.body;
        // Decides which code there is, so it cannot wait for the analysis.
        let is_main = name.is_empty();
        let mut index = 0;
        while index < body.len() {
            let StmtKind::If { condition, .. } = &body[index].kind else {
                index += 1;
                continue;
            };
            if !asks_for_main(condition) {
                index += 1;
                continue;
            }
            let StmtKind::If { body: then_body, else_body, .. } = body.remove(index).kind else { unreachable!("just checked") };
            body.splice(index..index, if is_main { then_body } else { else_body });
        }

        typing::strip(&mut body);
        if !library {
            module_names::expand(&mut body);
        }
        named_tuples::expand(&mut body)?;
        if !library {
            dispatch::expand(&mut body)?;
            enum_calls::expand(&mut body)?;
        }

        let (definitions, variables) = globals(&body);
        let unit = self.units.len();
        self.units.push(Unit {
            name,
            package,
            library,
            body: Vec::new(),
            definitions,
            variables,
            classes: HashMap::new(),
            texts: Texts::new(),
            types: typing::Names::new(),
            imports: HashMap::new(),
            unsure: HashSet::new(),
            flow: None,
            resolved: Vec::new(),
            placed: false,
        });
        // Builtins that are written in Python.
        for (builtin, module) in [("open", "_io"), ("maketrans", "_maketrans")] {
            if tokens.iter().any(|token| matches!(&token.kind, TokenKind::Identifier(name) if name == builtin)) {
                self.find(module, Pos::default())?;
            }
        }
        // `except*` needs it too.
        let has_star = tokens.windows(2).any(|pair| (&pair[0].kind, &pair[1].kind) == (&TokenKind::Except, &TokenKind::Star));
        let is_group = |token: &Token| matches!(&token.kind, TokenKind::Identifier(name) if name == "ExceptionGroup" || name == "BaseExceptionGroup");
        if self.units[unit].name != "_groups" && (has_star || tokens.iter().any(is_group)) {
            self.find("_groups", Pos::default())?;
        }
        for (word, module) in [("range", "_range"), ("bytearray", "_bytearray"), ("memoryview", "_bytearray"), ("groupindex", "_mappingproxy"), ("format", "_format"), ("format_map", "_format")] {
            if (!library || self.units[unit].name == "_bytearray" && word == "range") && tokens.iter().any(|token| matches!(&token.kind, TokenKind::Identifier(name) if name == word)) {
                self.find(module, Pos::default())?;
            }
        }
        let is_object = |tokens: &[Token]| matches!(&tokens[0].kind, TokenKind::Identifier(name) if name == "object")
            && tokens[1].kind == TokenKind::LeftParen && tokens[2].kind == TokenKind::RightParen;
        if !library && tokens.windows(3).any(is_object) {
            self.find("_object", Pos::default())?;
        }
        if self.units[unit].name != "_builtins" {
            self.find("_builtins", Pos::default())?;
        }
        if !library {
            missing::choose_blocks(&mut body);
            let has_marks = tokens.iter().any(|token| matches!(&token.kind, TokenKind::Identifier(name) if name == "unittest"));
            let Unit { name, classes, .. } = &mut self.units[unit];
            *classes = testcases::prepare(&mut body, if name.is_empty() { "__main__" } else { name }, has_marks)?;
            missing::replace(&mut body, &mut |stmt| self.failure(unit, stmt))?;
            let Unit { definitions, variables, .. } = &mut self.units[unit];
            (*definitions, *variables) = globals(&body);
        }
        let mut imports = self.load_imports(unit, &body)?;
        if !library {
            let absolute = |level: usize, module: &str| self.absolute(unit, level, module, Pos::default()).ok();
            let names = |name: &str| self.units.iter().find(|unit| !unit.library && unit.name == name && !name.is_empty()).map(|unit| &unit.types);
            let types = typing::expand(&mut body, &typing::Modules { absolute: &absolute, names: &names })?;
            imports.retain(|(name, ..)| !types.get(name).is_some_and(typing::Meaning::is_erased));
            let Unit { definitions, variables, types: known, .. } = &mut self.units[unit];
            (*definitions, *variables) = globals(&body);
            *known = types;
        }
        // What a module assigns itself is a variable, also if a function or class is
        // imported with that name.
        let copied = imports.into_iter().filter_map(|(name, _, copied)| copied.then_some(name));
        self.units[unit].variables.extend(copied);
        let variables = self.units[unit].variables.clone();
        self.number_definitions(unit, &mut body, &variables, false)?;
        let mut names = HashSet::new();
        defined(&body, &mut names);
        let numbered = names.iter().filter(|name| name.contains(VERSION_MARK));
        let numbered: Vec<String> = numbered.cloned().collect();
        self.units[unit].definitions = names;
        let definitions = numbered.into_iter().map(|name| {
            let binding = Binding::Name(self.mangled(unit, &name));
            (name.clone(), (unversioned(&name), binding))
        });
        let definitions = definitions.collect();
        let mut shared = HashSet::new();
        declared(&body, &mut shared);
        let mut imports = rebinding::Imports::new();
        self.meanings(unit, &body, &variables, &mut imports)?;
        let flow = Flow::new(&body, imports, definitions, shared, std::iter::empty());
        for (name, meanings) in flow.at_end() {
            match found(&meanings, true) {
                Found::One(binding) => {
                    self.units[unit].imports.insert(name.clone(), binding);
                }
                Found::Several => {
                    let variable = Binding::Name(self.variable_of(unit, name));
                    self.units[unit].imports.insert(name.clone(), variable);
                    self.units[unit].unsure.insert(name.clone());
                }
                Found::Unclear => {
                    self.units[unit].imports.insert(name.clone(), Binding::Unclear);
                }
                Found::Own | Found::Nothing => {}
            }
        }
        let mut types = std::mem::take(&mut self.units[unit].types);
        typing::qualify(&mut types, &|name| self.full_name(unit, name));
        self.units[unit].types = types;
        let mut registry = std::mem::take(&mut self.registry);
        let made = made_classes::expand(&mut body, &mut registry, &|name, place| {
            if name == named_tuples::DATACLASS {
                return Some(name.into());
            }
            let (first, rest) = name.split_once('.').map_or((name, None), |(first, rest)| (first, Some(rest)));
            match flow.at(first, place).map(|meanings| found(&meanings, false)) {
                Some(Found::One(Binding::Name(full))) => Some(rest.map_or(full.clone(), |rest| format!("{full}.{rest}"))),
                Some(Found::One(Binding::Module(module))) => self.full_name(module, rest?),
                _ => self.full_name(unit, name),
            }
        });
        self.registry = registry;
        made?;
        self.units[unit].flow = Some(flow);
        patterns::collect(&body, &mut self.units[unit].texts);
        self.units[unit].body = body;
        if library {
            self.library.push(unit);
        }
        Ok(unit)
    }

    /// Loads the modules that some statements import, also inside functions.
    /// Returns the names for those outside of functions.
    fn load_imports(&mut self, unit: usize, body: &[Stmt]) -> Result<Vec<(String, Binding, bool)>> {
        let mut names = Vec::new();
        for stmt in body {
            if let StmtKind::FunctionDef(FunctionDef { body, .. }) | StmtKind::ClassDef(ClassDef { body, .. }) = &stmt.kind {
                self.load_imports(unit, body)?;
            }
            for block in stmt.parts().1 {
                names.extend(self.load_imports(unit, block)?);
            }
            names.extend(self.imported(unit, stmt)?);
        }
        Ok(names)
    }

    /// Numbers the functions and classes whose name alone does not say which they are:
    /// those in blocks, and those with a name that something else in the scope has too.
    /// The functions in a function are variables already, so there it is only classes.
    /// `others` are the variables of the scope.
    fn number_definitions(&mut self, unit: usize, body: &mut [Stmt], others: &HashSet<String>, in_function: bool) -> Result<()> {
        let mut others = others.clone();
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut in_blocks = HashSet::new();
        let mut definitions = Vec::new();
        definitions_of(body, false, false, &mut definitions);
        for (kind, in_block, in_loop) in definitions {
            let (StmtKind::FunctionDef(FunctionDef { name, .. }) | StmtKind::ClassDef(ClassDef { name, .. })) = kind else { continue };
            if !is_numbered(kind, in_loop, in_function) {
                others.insert(name.clone());
                continue;
            }
            *counts.entry(name.clone()).or_default() += 1;
            if in_block {
                in_blocks.insert(name.clone());
            }
        }
        if !counts.is_empty() {
            self.imported_names(unit, body, &mut others)?;
            counts.retain(|name, count| *count > 1 || in_blocks.contains(name) || others.contains(name));
            if in_function {
                let mut globals = HashSet::new();
                global_names(body, &mut globals);
                counts.retain(|name, _| !globals.contains(name));
            }
        }
        counts.values_mut().for_each(|count| *count = 0);
        self.number(unit, body, &mut counts, false, in_function)
    }

    fn number(&mut self, unit: usize, body: &mut [Stmt], counts: &mut HashMap<String, usize>, in_loop: bool, in_function: bool) -> Result<()> {
        for stmt in body {
            let numbered = is_numbered(&stmt.kind, in_loop, in_function);
            match &mut stmt.kind {
                StmtKind::FunctionDef(def) => {
                    self.number_inside(unit, def)?;
                    number_name(&mut def.name, numbered, counts);
                }
                StmtKind::ClassDef(def) => {
                    self.number_methods(unit, def)?;
                    number_name(&mut def.name, numbered, counts);
                }
                kind => {
                    let in_loop = in_loop || matches!(kind, StmtKind::For { .. } | StmtKind::While { .. });
                    for block in kind.blocks_mut() {
                        self.number(unit, block, counts, in_loop, in_function)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn number_inside(&mut self, unit: usize, def: &mut FunctionDef) -> Result<()> {
        let mut variables: HashSet<String> = def.params.iter().map(|param| param.name.clone()).collect();
        assigned_names(&def.body, &mut variables);
        self.number_definitions(unit, &mut def.body, &variables, true)
    }

    fn number_methods(&mut self, unit: usize, class: &mut ClassDef) -> Result<()> {
        for stmt in &mut class.body {
            match &mut stmt.kind {
                StmtKind::FunctionDef(method) => self.number_inside(unit, method)?,
                StmtKind::ClassDef(inner) => self.number_methods(unit, inner)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Collects the names that the import statements of a scope give.
    fn imported_names(&mut self, unit: usize, body: &[Stmt], out: &mut HashSet<String>) -> Result<()> {
        for stmt in body {
            out.extend(self.imported(unit, stmt)?.into_iter().map(|(name, ..)| name));
            for block in stmt.parts().1 {
                self.imported_names(unit, block, out)?;
            }
        }
        Ok(())
    }

    /// The variable of a module that holds what a name stands for, if only the running
    /// program knows that.
    fn variable_of(&self, unit: usize, name: &str) -> String {
        if self.is_global(unit, name) { self.mangled(unit, name) } else { self.mangled(unit, &variable_name(name)) }
    }

    /// Finds what the import statements of a scope give the names in it. Functions and
    /// classes can also be values of a variable. `variables` are those of the scope.
    fn meanings(&mut self, unit: usize, body: &[Stmt], variables: &HashSet<String>, out: &mut rebinding::Imports<Binding>) -> Result<()> {
        for stmt in body {
            let names = self.imported(unit, stmt)?.into_iter().map(|(name, binding, copied)| {
                let is_own = copied || matches!(binding, Binding::Name(_)) && variables.contains(&name);
                (name, if is_own { Meaning::Own } else { Meaning::Is(binding) })
            });
            let names: Vec<_> = names.collect();
            if !names.is_empty() {
                out.insert(rebinding::key(stmt.pos), names);
            }
            for block in stmt.parts().1 {
                self.meanings(unit, block, variables, out)?;
            }
        }
        Ok(())
    }

    fn is_global(&self, unit: usize, name: &str) -> bool {
        let unit = &self.units[unit];
        unit.definitions.contains(name) || unit.variables.contains(name)
    }

    /// The full name of a global of a module.
    fn mangled(&self, unit: usize, name: &str) -> String {
        match self.units[unit].name.as_str() {
            "" if self.builtins.contains(name) => format!("{name}{MODULE_MARK}__main__"),
            "" => name.into(),
            // Dots separate the names of classes and methods.
            module => format!("{name}{MODULE_MARK}{}", module.replace('.', "/")),
        }
    }

    /// The full name of what a name with dots means at the top level of a module.
    fn full_name(&self, unit: usize, name: &str) -> Option<String> {
        let (first, rest) = name.split_once('.').map_or((name, None), |(first, rest)| (first, Some(rest)));
        let full = match self.units[unit].imports.get(first) {
            Some(Binding::Name(full)) => full.clone(),
            Some(Binding::Module(other)) => return self.full_name(*other, rest?),
            None if self.is_global(unit, first) => self.mangled(unit, first),
            _ => return None,
        };
        Some(rest.map_or(full.clone(), |rest| format!("{full}.{rest}")))
    }

    /// Whether a class with a full name has tests for `unittest`.
    fn is_test_case(&self, full: &str) -> bool {
        full == format!("TestCase{MODULE_MARK}unittest") || self.units.iter().enumerate().any(|(unit, data)| {
            let bases = data.classes.iter().filter(|(name, _)| self.mangled(unit, name) == full).flat_map(|(_, bases)| bases);
            let found = bases.filter_map(|base| self.full_name(unit, base)).any(|base| base != full && self.is_test_case(&base));
            found
        })
    }

    /// The names of the classes with tests in the main file, as `dir` sorts them.
    fn test_cases(&self) -> Vec<String> {
        let main = &self.units[0];
        let own = main.classes.keys().map(|name| (name.clone(), self.mangled(0, name)));
        let imported = main.imports.iter().filter_map(|(name, binding)| match binding {
            Binding::Name(full) => Some((name.clone(), full.clone())),
            _ => None,
        });
        let mut found: Vec<_> = own.chain(imported).filter(|(_, full)| !full.ends_with("unittest") && self.is_test_case(full)).collect();
        found.sort();
        found.into_iter().map(|(_, full)| full).collect()
    }

    /// The module with a full name, which is loaded if necessary.
    fn find(&mut self, name: &str, pos: Pos) -> Result<usize> {
        if let Some((parent, _)) = name.rsplit_once('.') {
            self.find(parent, pos)?;
        }
        if let Some(unit) = self.units.iter().skip(1).position(|unit| unit.name == name) {
            return Ok(unit + 1);
        }
        if !BUILT_IN.contains(&name) {
            if let Some(unit) = self.find_file(name, pos)? {
                return Ok(unit);
            }
        }
        if let Some((at, (_, text))) = LIBRARY.iter().enumerate().find(|(_, (known, _))| *known == name) {
            let number = LIBRARY_FILES + at as u32;
            let label = format!("<library>/{name}.py");
            self.sources.files.push(SourceFile { number, path: label.clone(), name: label, text: (*text).into() });
            return self.parse(name.into(), number, text, name == "os", true);
        }
        if let Some((_, reason)) = IMPOSSIBLE.iter().find(|(known, _)| *known == name.split('.').next().unwrap_or(name)) {
            return err(pos, format!("there is no module '{name}': {reason}"));
        }
        let public: Vec<&str> = LIBRARY.iter().map(|(name, _)| *name).filter(|name| is_public(name)).collect();
        let public = public.join(", ");
        err(pos, format!("there is no module '{name}': neither a file next to the program, nor one of the supported library modules ({public})"))
    }

    /// Whether there is a module, which does not have to be loaded for that.
    fn exists(&self, name: &str) -> bool {
        let mut parts = name.split('.');
        if TYPING.contains(&name) {
            return true;
        }
        let is_file = |name: &str| {
            let Some(folder) = &self.sources.folder else { return false };
            let place = folder.join(name.replace('.', "/"));
            place.is_dir() || place.with_extension("py").is_file()
        };
        let mut so_far = String::new();
        parts.all(|part| {
            so_far = if so_far.is_empty() { part.into() } else { format!("{so_far}.{part}") };
            LIBRARY.iter().any(|(known, _)| *known == so_far && is_public(known)) || is_file(&so_far)
        })
    }

    /// Why an import statement fails, if it does because something does not exist.
    fn failure(&mut self, unit: usize, stmt: &Stmt) -> Result<Option<missing::Failure>> {
        let module = |name: &str| {
            // The first part that is missing, as in Python.
            let ends = name.match_indices('.').map(|(at, _)| at).chain([name.len()]);
            let known = ends.map(|end| &name[..end]).find(|part| !self.exists(part));
            known.map(|part| match part.rsplit_once('.') {
                Some((parent, _)) if !self.is_package(parent) => format!("No module named '{part}'; '{parent}' is not a package"),
                _ => format!("No module named '{part}'"),
            })
        };
        let given = |item: &ImportedName, is_from: bool| match &item.alias {
            Some(alias) => alias.clone(),
            None if is_from => item.name.clone(),
            None => item.name.split('.').next().expect("never empty").into(),
        };
        match &stmt.kind {
            StmtKind::Import(names) => {
                for (at, item) in names.iter().enumerate() {
                    if let Some(message) = module(&item.name) {
                        let before = (at > 0).then(|| StmtKind::Import(names[..at].to_vec()));
                        let names = names[at..].iter().map(|item| given(item, false)).collect();
                        return Ok(Some(missing::Failure { before, is_module: true, message, names }));
                    }
                }
                Ok(None)
            }
            StmtKind::ImportFrom { level, module: source, names } => {
                let full = self.absolute(unit, *level, source, stmt.pos)?;
                if let Some(message) = module(&full) {
                    let names = names.iter().map(|item| given(item, true)).collect();
                    return Ok(Some(missing::Failure { before: None, is_module: true, message, names }));
                }
                if TYPING.contains(&full.as_str()) || names.iter().any(|item| item.name == "*") {
                    return Ok(None);
                }
                for (at, item) in names.iter().enumerate() {
                    let found = self.find(&full, stmt.pos)?;
                    let exists = self.units[found].package && self.exists(&format!("{full}.{}", item.name)) || self.member(found, &item.name, item.pos).is_ok();
                    if exists {
                        continue;
                    }
                    let path = self.units.iter().find(|unit| unit.name == full && !unit.library).and_then(|_| self.path_of(&full));
                    let message = format!("cannot import name '{}' from '{full}' ({})", item.name, path.unwrap_or("unknown location".into()));
                    let kind = |names: &[ImportedName]| StmtKind::ImportFrom { level: *level, module: source.clone(), names: names.to_vec() };
                    let before = (at > 0).then(|| kind(&names[..at]));
                    let names = names[at..].iter().map(|item| given(item, true)).collect();
                    return Ok(Some(missing::Failure { before, is_module: false, message, names }));
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn is_package(&self, name: &str) -> bool {
        let own = self.sources.folder.as_ref().is_some_and(|folder| folder.join(name.replace('.', "/")).is_dir());
        own
    }

    /// The path of a file of the program, as Python shows it.
    fn path_of(&self, name: &str) -> Option<String> {
        let place = self.sources.folder.as_ref()?.join(name.replace('.', "/"));
        let file = if place.is_dir() { place.join("__init__.py") } else { place.with_extension("py") };
        file.is_file().then_some(())?;
        Some(std::path::absolute(file).ok()?.to_string_lossy().into_owned())
    }

    /// Looks for a module among the files of the program.
    fn find_file(&mut self, name: &str, pos: Pos) -> Result<Option<usize>> {
        let Some(folder) = &self.sources.folder else { return Ok(None) };
        let relative = name.replace('.', "/");
        let place = folder.join(&relative);
        let candidates = [(format!("{relative}/__init__.py"), true), (format!("{relative}.py"), false)];
        for (file, package) in candidates {
            let path = folder.join(&file);
            if !path.is_file() {
                continue;
            }
            let same = |other: &Path| matches!((path.canonicalize(), other.canonicalize()), (Ok(a), Ok(b)) if a == b);
            if same(Path::new(&self.sources.files[0].path)) {
                return err(pos, format!("'{name}' is the main file of this program, which cannot be imported"));
            }
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) => return err(pos, format!("cannot read '{}': {error}", path.display())),
            };
            let number = self.sources.files.iter().filter(|file| file.number < LIBRARY_FILES).count() as u32;
            if number == LIBRARY_FILES {
                return err(pos, "the program has too many files");
            }
            let path = path.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
            self.sources.files.push(SourceFile { number, path, name: file, text: text.clone() });
            return self.parse(name.into(), number, &text, package, false).map(Some);
        }
        // A folder without `__init__.py` still has submodules.
        if place.is_dir() {
            return self.parse(name.into(), 0, "", true, false).map(Some);
        }
        Ok(None)
    }

    /// What `name` is in a module. Loads a submodule if there is one.
    fn member(&mut self, unit: usize, name: &str, pos: Pos) -> Result<Binding> {
        // `re.error` is an older name of the class.
        let is_old = name == "error" && self.units[unit].library && self.units[unit].name == "re";
        let name = if is_old { "PatternError" } else { name };
        if name == "TimeoutError" && self.units[unit].library && self.units[unit].name == "asyncio" {
            return Ok(Binding::Name(name.into()));
        }
        if let Some(binding) = self.units[unit].imports.get(name) {
            return Ok(binding.clone());
        }
        if self.is_global(unit, name) {
            return Ok(Binding::Name(self.mangled(unit, name)));
        }
        let Unit { name: module, package, .. } = &self.units[unit];
        let full = format!("{module}.{name}");
        if *package {
            if let Some(unit) = self.units.iter().position(|unit| unit.name == full) {
                return Ok(Binding::Module(unit));
            }
        }
        if self.units[unit].types.get(name).is_some_and(typing::Meaning::is_erased) {
            // What imports it does not need it when it runs.
            return Ok(Binding::Name(name.into()));
        }
        let what = if self.units[unit].library { "is not supported yet, or does not exist" } else { "does not exist" };
        err(pos, format!("'{full}' {what}"))
    }

    /// The names that an import statement gives, and whether each is a copy of a
    /// variable. Nothing for other statements.
    fn imported(&mut self, unit: usize, stmt: &Stmt) -> Result<Vec<(String, Binding, bool)>> {
        let mut found = Vec::new();
        match &stmt.kind {
            StmtKind::Import(names) => {
                for ImportedName { name, alias, pos } in names {
                    if TYPING.contains(&name.as_str()) && (alias.is_some() || !name.contains('.')) {
                        found.push((alias.clone().unwrap_or(name.clone()), Binding::Typing, false));
                        continue;
                    }
                    let module = self.find(name, *pos)?;
                    found.push(match alias {
                        Some(alias) => (alias.clone(), Binding::Module(module), false),
                        None => {
                            let first = name.split('.').next().expect("never empty");
                            (first.into(), Binding::Module(self.find(first, *pos)?), false)
                        }
                    });
                }
            }
            StmtKind::ImportFrom { level: 0, module, names } if TYPING.contains(&module.as_str()) => {
                for ImportedName { name, alias, .. } in names {
                    found.push((alias.clone().unwrap_or(name.clone()), Binding::Name(name.clone()), false));
                }
            }
            StmtKind::ImportFrom { level, module, names } => {
                let full = self.absolute(unit, *level, module, stmt.pos)?;
                let source = self.find(&full, stmt.pos)?;
                for ImportedName { name, alias, pos } in names {
                    if name == "*" {
                        let Unit { definitions, variables, imports, .. } = &self.units[source];
                        let all = definitions.iter().chain(variables).filter(|name| !name.contains(VERSION_MARK)).chain(imports.keys());
                        let mut all: Vec<String> = all.filter(|name| is_public(name)).cloned().collect();
                        all.sort();
                        all.dedup();
                        for name in all {
                            let binding = self.member(source, &name, *pos)?;
                            let copied = self.is_copied(source, &name);
                            found.push((name, binding, copied));
                        }
                        continue;
                    }
                    let is_known = self.is_global(source, name) || self.units[source].imports.contains_key(name);
                    if !is_known && self.units[source].package {
                        // It can only be a submodule.
                        let submodule = format!("{full}.{name}");
                        let file = self.sources.folder.as_ref().map(|folder| folder.join(submodule.replace('.', "/")));
                        let exists = file.is_some_and(|file| file.is_dir() || file.with_extension("py").is_file());
                        if exists || LIBRARY.iter().any(|(known, _)| *known == submodule) {
                            self.find(&submodule, *pos)?;
                        }
                    }
                    let binding = self.member(source, name, *pos)?;
                    let copied = self.is_copied(source, name);
                    found.push((alias.clone().unwrap_or(name.clone()), binding, copied));
                }
            }
            _ => {}
        }
        Ok(found)
    }

    /// Whether `from module import name` makes a new variable. Functions and
    /// classes, and the variables of library modules, never change.
    fn is_copied(&self, unit: usize, name: &str) -> bool {
        let Unit { library, variables, imports, unsure, .. } = &self.units[unit];
        !library && (variables.contains(name) && !imports.contains_key(name) || unsure.contains(name))
    }

    /// The full name of the module in `from ..module import`.
    fn absolute(&self, unit: usize, level: usize, module: &str, pos: Pos) -> Result<String> {
        if level == 0 {
            return Ok(module.into());
        }
        let Unit { name, package, .. } = &self.units[unit];
        let mut parts: Vec<&str> = name.split('.').filter(|part| !part.is_empty()).collect();
        let up = level - *package as usize;
        if up > parts.len() || (parts.len() == up && module.is_empty()) || parts.is_empty() {
            return err(pos, "this import goes beyond the package of the file");
        }
        parts.truncate(parts.len() - up);
        parts.extend((!module.is_empty()).then_some(module));
        Ok(parts.join("."))
    }

    /// Replaces the names in a module by what they stand for.
    fn resolve(&mut self, unit: usize) -> Result<()> {
        let body = std::mem::take(&mut self.units[unit].body);
        let mut pieces = Vec::new();
        let unsure = self.units[unit].unsure.clone();
        let flow = self.units[unit].flow.take();
        let mut resolver = Resolver::new(self, unit, None);
        resolver.flows = vec![flow.expect("only resolved once")];
        resolver.needed = vec![unsure];
        for (index, mut stmt) in body.into_iter().enumerate() {
            let after = resolver.flow().enter(&stmt, Some(index));
            if let StmtKind::ClassDef(def) = &stmt.kind {
                let name = resolver.loader.mangled(unit, &def.name);
                if is_copied(&name) {
                    resolver.loader.originals.insert(name, (unit, stmt));
                    resolver.flow().leave(after);
                    continue;
                }
            }
            if matches!(stmt.kind, StmtKind::Import(_) | StmtKind::ImportFrom { .. }) {
                let runs = resolver.loader.run_by(unit, &stmt)?;
                pieces.extend(runs.into_iter().map(Piece::Run));
                pieces.extend(resolver.copies(&stmt)?.into_iter().map(Piece::Stmt));
                pieces.extend(resolver.variables(&stmt).into_iter().map(Piece::Stmt));
            } else {
                let variables = resolver.variables(&stmt);
                resolver.stmt(&mut stmt)?;
                pieces.extend(resolver.checks().into_iter().map(Piece::Stmt));
                pieces.push(Piece::Stmt(stmt));
                pieces.extend(variables.into_iter().map(Piece::Stmt));
            }
            resolver.flow().leave(after);
        }
        let mut finished = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Stmt(stmt) => {
                    let mut body = vec![stmt];
                    resolver.finish_variables(&mut body)?;
                    finished.extend(body.into_iter().map(Piece::Stmt));
                }
                piece => finished.push(piece),
            }
        }
        let pieces = finished;
        self.units[unit].resolved = pieces;
        Ok(())
    }

    /// Adds the copies of classes to their modules. A copy can need others.
    fn make_copies(&mut self) -> Result<()> {
        let mut done = HashSet::new();
        let mut made = Vec::new();
        while let Some(copy) = self.wanted.pop() {
            if !done.insert(copy.clone()) {
                continue;
            }
            let (unit, mut stmt) = self.originals[original(&copy).expect("a copy")].clone();
            let StmtKind::ClassDef(def) = &mut stmt.kind else { unreachable!("only classes are copied") };
            def.name = copy.clone();
            Resolver::new(self, unit, Some(copy)).class(def, None)?;
            made.push((unit, stmt));
        }
        // Base classes come first, also if several classes share one.
        while let Some(last) = made.len().checked_sub(1) {
            let StmtKind::ClassDef(def) = &made[last].1.kind else { unreachable!("only classes are copied") };
            let is_needed = |stmt: &Stmt| matches!(&stmt.kind, StmtKind::ClassDef(other) if other.name != def.name && def.bases.iter().any(|(base, _)| *base == other.name));
            if let Some(base) = made.iter().position(|(_, stmt)| is_needed(stmt)) {
                let base = made.remove(base);
                made.push(base);
                continue;
            }
            let (unit, stmt) = made.pop().expect("there is a last one");
            self.units[unit].resolved.push(Piece::Stmt(stmt));
        }
        Ok(())
    }

    /// The modules that an import statement runs, in order.
    fn run_by(&mut self, unit: usize, stmt: &Stmt) -> Result<Vec<usize>> {
        let mut names = Vec::new();
        match &stmt.kind {
            StmtKind::Import(list) => names.extend(list.iter().map(|item| item.name.clone())),
            StmtKind::ImportFrom { level, module, names: list } => {
                let full = self.absolute(unit, *level, module, stmt.pos)?;
                names.push(full.clone());
                names.extend(list.iter().map(|item| format!("{full}.{}", item.name)));
            }
            _ => {}
        }
        let mut runs = Vec::new();
        for name in names {
            // A package runs before its submodules.
            for end in name.match_indices('.').map(|(at, _)| at).chain([name.len()]) {
                runs.extend(self.units.iter().position(|unit| !unit.name.is_empty() && unit.name == name[..end]));
            }
        }
        Ok(runs)
    }

    /// Adds the statements of a module to the program, unless they are there.
    fn place(&mut self, unit: usize, out: &mut Vec<Stmt>) {
        if std::mem::replace(&mut self.units[unit].placed, true) {
            return;
        }
        for piece in std::mem::take(&mut self.units[unit].resolved) {
            match piece {
                Piece::Stmt(stmt) => out.push(stmt),
                Piece::Run(unit) if self.dynamic.contains(&unit) => out.push(self.run_call(unit, Pos::default())),
                Piece::Run(unit) => self.place(unit, out),
            }
        }
    }

    /// A call of the function that runs a module when it is called for the first time.
    fn run_call(&self, unit: usize, pos: Pos) -> Stmt {
        let call = ExprKind::Call { function: self.mangled(unit, RUN), args: Vec::new(), keywords: Vec::new() };
        Stmt { kind: StmtKind::Expr(Expr { kind: call, pos }), pos }
    }

    /// Decides when the modules run that functions and blocks import. If nobody can tell
    /// whether a module has run, because it only defines things, it runs at the start.
    /// If it is certainly imported at the top level before, it runs there. For others
    /// there is a function.
    fn prepare_inner(&mut self, main: usize, out: &mut Vec<Stmt>) -> Result<()> {
        if self.inner.is_empty() {
            return Ok(());
        }
        // Those that the others import at their top level come with them.
        let mut all = self.inner.clone();
        loop {
            let runs = all.iter().flat_map(|unit| &self.units[*unit].resolved);
            let more: HashSet<usize> = runs.filter_map(|piece| if let Piece::Run(unit) = piece { Some(*unit) } else { None }).collect();
            let more: Vec<usize> = more.into_iter().filter(|unit| !self.units[*unit].library && *unit != main && !all.contains(unit)).collect();
            if more.is_empty() {
                break;
            }
            all.extend(more);
        }
        let (library, definitions) = self.known_names();
        let known = Known { library: &library, definitions: &definitions, making: None };
        let quiet = |unit: usize| {
            self.units[unit].resolved.iter().all(|piece| match piece {
                Piece::Stmt(stmt) => is_quiet(stmt, &known),
                Piece::Run(_) => true,
            })
        };
        let mut pure: HashSet<usize> = all.iter().copied().filter(|unit| quiet(*unit)).collect();
        loop {
            let runs_others = |unit: &usize| {
                self.units[*unit].resolved.iter().any(|piece| matches!(piece, Piece::Run(other) if all.contains(other) && !pure.contains(other)))
            };
            let Some(unit) = pure.iter().copied().find(runs_others) else { break };
            pure.remove(&unit);
        }
        let mut dynamic: HashSet<usize> = all.difference(&pure).copied().collect();
        // What the main file imports before it does anything else.
        let mut first = Vec::new();
        for piece in &self.units[main].resolved {
            match piece {
                Piece::Stmt(stmt) if is_quiet(stmt, &known) => {}
                Piece::Stmt(_) => break,
                Piece::Run(unit) => first.push(*unit),
            }
        }
        while let Some(unit) = first.first().copied() {
            first.remove(0);
            let runs = |unit: usize| self.units[unit].resolved.iter().filter_map(|piece| if let Piece::Run(unit) = piece { Some(*unit) } else { None });
            let mut inside = vec![unit];
            let mut at = 0;
            while at < inside.len() {
                let more: Vec<usize> = runs(inside[at]).filter(|unit| !inside.contains(unit)).collect();
                inside.extend(more);
                at += 1;
            }
            inside.retain(|unit| !self.units[*unit].library);
            inside.iter().for_each(|unit| {
                dynamic.remove(unit);
            });
            // While it runs, it can import others in functions.
            if inside.iter().any(|unit| !quiet(*unit) && self.imports_inside(*unit)) {
                break;
            }
        }
        let mut units: Vec<usize> = pure.into_iter().collect();
        units.sort();
        for unit in units {
            self.place(unit, out);
        }
        let mut units: Vec<usize> = dynamic.iter().copied().collect();
        units.sort();
        self.dynamic = dynamic;
        for unit in units {
            self.make_runner(unit, out)?;
        }
        Ok(())
    }

    /// Whether functions or blocks of a module import files of the program.
    fn imports_inside(&self, unit: usize) -> bool {
        let ending = format!("{RUN}{MODULE_MARK}");
        fn calls(body: &[Stmt], ending: &str) -> bool {
            body.iter().any(|stmt| {
                matches!(&stmt.kind, StmtKind::Expr(Expr { kind: ExprKind::Call { function, .. }, .. }) if function.starts_with(ending))
                    || match &stmt.kind {
                        StmtKind::FunctionDef(FunctionDef { body, .. }) | StmtKind::ClassDef(ClassDef { body, .. }) => calls(body, ending),
                        _ => stmt.parts().1.into_iter().any(|block| calls(block, ending)),
                    }
            })
        }
        self.units[unit].resolved.iter().any(|piece| matches!(piece, Piece::Stmt(stmt) if calls(std::slice::from_ref(stmt), &ending)))
    }

    /// What [`Known`] refers to.
    fn known_names(&self) -> (HashSet<String>, HashSet<String>) {
        let module = |unit: &Unit| unit.name.replace('.', "/");
        let library = self.units.iter().filter(|unit| unit.library).map(module).collect();
        let numbers = (0..self.units.len()).filter(|unit| !self.units[*unit].library);
        let definitions = numbers.flat_map(|unit| {
            let Unit { definitions, variables, .. } = &self.units[unit];
            definitions.iter().filter(|name| !variables.contains(*name)).map(move |name| self.mangled(unit, name))
        });
        (library, definitions.collect())
    }

    /// Makes the function that runs a module. Functions and classes stay outside of it.
    fn make_runner(&mut self, unit: usize, out: &mut Vec<Stmt>) -> Result<()> {
        self.units[unit].placed = true;
        let (library, definitions) = self.known_names();
        let known = Known { library: &library, definitions: &definitions, making: None };
        let done = self.mangled(unit, "if");
        let mut inside = Vec::new();
        for piece in std::mem::take(&mut self.units[unit].resolved) {
            match piece {
                Piece::Stmt(stmt) => match &stmt.kind {
                    StmtKind::FunctionDef(_) | StmtKind::ClassDef(_) if is_quiet(&stmt, &known) => out.push(stmt),
                    StmtKind::ClassDef(_) => {
                        return err(stmt.pos, "this class needs something that runs with its file, which a function or block imports; import the file at the top level of the program");
                    }
                    _ => inside.push(stmt),
                },
                Piece::Run(other) if self.dynamic.contains(&other) => inside.push(self.run_call(other, Pos::default())),
                Piece::Run(other) => self.place(other, out),
            }
        }
        let pos = Pos::default();
        let mut names = HashSet::new();
        assigned_names(&inside, &mut names);
        defined(&inside, &mut names);
        let mut names: Vec<String> = names.into_iter().collect();
        names.push(done.clone());
        names.sort();
        let flag = |value| StmtKind::Assign { name: done.clone(), annotation: None, value: Expr { kind: ExprKind::Bool(value), pos } };
        out.push(Stmt { kind: flag(false), pos });
        inside.insert(0, Stmt { kind: flag(true), pos });
        let is_new = ExprKind::Unary { op: UnaryOp::Not, operand: Box::new(Expr { kind: ExprKind::Name(done.clone()), pos }) };
        let body = vec![
            Stmt { kind: StmtKind::Global(names), pos },
            Stmt { kind: StmtKind::If { condition: Expr { kind: is_new, pos }, body: inside, else_body: Vec::new() }, pos },
        ];
        let def = FunctionDef { name: self.mangled(unit, RUN), params: Vec::new(), body, is_async: false, decorators: Vec::new() };
        out.push(Stmt { kind: StmtKind::FunctionDef(def), pos });
        Ok(())
    }

    /// Removes the calls for modules that have run before.
    fn finish_calls(&self, body: &mut [Stmt]) {
        if self.inner.is_empty() {
            return;
        }
        let kept: HashSet<String> = self.dynamic.iter().map(|unit| self.mangled(*unit, RUN)).collect();
        fn walk(body: &mut [Stmt], start: &str, kept: &HashSet<String>) {
            for stmt in body {
                match &mut stmt.kind {
                    StmtKind::Expr(Expr { kind: ExprKind::Call { function, .. }, .. }) if function.starts_with(start) && !kept.contains(function) => {
                        stmt.kind = StmtKind::Pass;
                    }
                    StmtKind::FunctionDef(FunctionDef { body, .. }) | StmtKind::ClassDef(ClassDef { body, .. }) => walk(body, start, kept),
                    kind => kind.blocks_mut().into_iter().for_each(|block| walk(block, start, kept)),
                }
            }
        }
        walk(body, &format!("{RUN}{MODULE_MARK}"), &kept);
    }
}

/// The function that runs a module, and with `if` the variable that says whether it did.
/// No program can use these names.
const RUN: &str = "import";

/// The functions and classes that are the same all the time.
#[derive(Clone, Copy)]
struct Known<'a> {
    /// The names of library modules.
    library: &'a HashSet<String>,
    /// Those of the program's own files.
    definitions: &'a HashSet<String>,
    /// The class that is being defined, if nobody can see how its objects are made.
    making: Option<&'a str>,
}

impl Known<'_> {
    /// Whether calling it does nothing that anyone can see. That is true for what a module
    /// of the library offers for the top level of a file.
    fn is_library(&self, name: &str) -> bool {
        name.split_once(MODULE_MARK).is_some_and(|(_, module)| self.library.contains(module))
    }

    fn is_known(&self, name: &str) -> bool {
        self.is_library(name) || self.definitions.contains(name) || is_builtin(name)
    }
}

/// Whether nobody can tell when a statement runs: a definition, or an assignment of
/// something that does not change.
fn is_quiet(stmt: &Stmt, known: &Known) -> bool {
    fn value(e: &Expr, known: &Known) -> bool {
        let is_allowed = match &e.kind {
            ExprKind::Call { function, .. } => known.is_library(function) || known.making.is_some_and(|class| class == function),
            ExprKind::Lambda(def) => return def.params.iter().filter_map(|param| param.default.as_ref()).all(|e| value(e, known)),
            ExprKind::Name(name) => known.is_known(name),
            ExprKind::MethodCall { .. } | ExprKind::CallValue { .. } | ExprKind::Attribute { .. } | ExprKind::Index { .. } | ExprKind::Slice { .. }
            | ExprKind::Named { .. } | ExprKind::Comprehension { .. } | ExprKind::Generator { .. } => false,
            ExprKind::Binary { op, .. } => !matches!(op, BinaryOp::Div | BinaryOp::FloorDiv | BinaryOp::Mod),
            _ => true,
        };
        is_allowed && e.children().into_iter().all(|child| value(child, known))
    }
    match &stmt.kind {
        StmtKind::FunctionDef(def) => {
            def.decorators.is_empty() && def.params.iter().filter_map(|param| param.default.as_ref()).all(|e| value(e, known))
        }
        // What the loader has added to a class has its position.
        StmtKind::ClassDef(def) => {
            // The members of an enumeration are objects of it.
            let makes = |inner: &Stmt| inner.pos != stmt.pos && matches!(&inner.kind, StmtKind::FunctionDef(def) if ["__init__", "__new__"].contains(&&*def.name));
            let making = if def.body.iter().any(makes) { None } else { Some(def.name.as_str()) };
            let known = &Known { making, ..*known };
            def.decorators.iter().all(|e| matches!(&e.kind, ExprKind::Name(name) | ExprKind::Call { function: name, .. } if known.is_library(name)) && value(e, known))
                && def.body.iter().all(|inner| match &inner.kind {
                    StmtKind::FunctionDef(method) => {
                        method.params.iter().filter_map(|param| param.default.as_ref()).all(|e| value(e, known))
                    }
                    _ => inner.pos == stmt.pos || is_quiet(inner, known),
                })
        }
        StmtKind::Assign { value: e, .. } | StmtKind::Expr(e) => value(e, known),
        StmtKind::Pass | StmtKind::Import(_) | StmtKind::ImportFrom { .. } | StmtKind::Global(_) => true,
        _ => false,
    }
}

/// The functions and classes in the blocks of a scope, whether each is in a block, and
/// whether in a loop.
fn definitions_of<'s>(body: &'s [Stmt], in_block: bool, in_loop: bool, out: &mut Vec<(&'s StmtKind, bool, bool)>) {
    for stmt in body {
        if let StmtKind::FunctionDef(_) | StmtKind::ClassDef(_) = &stmt.kind {
            out.push((&stmt.kind, in_block, in_loop));
        }
        let in_loop = in_loop || matches!(stmt.kind, StmtKind::For { .. } | StmtKind::While { .. });
        stmt.parts().1.into_iter().for_each(|block| definitions_of(block, true, in_loop, out));
    }
}

/// Whether a definition can have a number. Otherwise its name is a variable: decorators
/// can return anything, and in a loop each function has its own defaults.
fn is_numbered(definition: &StmtKind, in_loop: bool, in_function: bool) -> bool {
    match definition {
        StmtKind::FunctionDef(def) => {
            let is_constant = |e: &Expr| rebinding::is_plain(e) && !matches!(e.kind, ExprKind::Name(_) | ExprKind::Lambda(_));
            let has_own = || def.params.iter().any(|param| param.default.as_ref().is_some_and(|e| !is_constant(e)));
            !in_function && def.decorators.is_empty() && !(in_loop && has_own())
        }
        StmtKind::ClassDef(_) => true,
        _ => false,
    }
}

fn number_name(name: &mut String, numbered: bool, counts: &mut HashMap<String, usize>) {
    if let (true, Some(count)) = (numbered, counts.get_mut(name)) {
        *count += 1;
        *name = format!("{name}{VERSION_MARK}{count}");
    }
}

/// The variable for a name of which only the running program knows what it is.
fn variable_name(name: &str) -> String {
    format!("{name}{VERSION_MARK}0")
}

/// What a name stands for at a place, if an import or definition gives it a meaning.
enum Found {
    /// Nothing yet, or a builtin.
    Nothing,
    /// The variable of the scope.
    Own,
    One(Binding),
    /// One of several, which can be the values of a variable.
    Several,
    /// The same, but one of them is no value.
    Unclear,
}

/// `is_unsure` says whether it matters that the name can also have no meaning.
fn found(meanings: &[Meaning<Binding>], is_unsure: bool) -> Found {
    // Functions and classes. The names of `typing` have no mark.
    let is_value = |binding: &Binding| matches!(binding, Binding::Name(name) if name.contains([MODULE_MARK, VERSION_MARK]));
    let is_definition = |binding: &Binding| matches!(binding, Binding::Name(name) if name.contains(VERSION_MARK));
    let known: Vec<_> = meanings.iter().filter(|meaning| **meaning != Meaning::Unbound).collect();
    match known[..] {
        [] => Found::Nothing,
        [Meaning::Own] => Found::Own,
        [Meaning::Is(binding)] if is_unsure && known.len() < meanings.len() && is_definition(binding) => Found::Several,
        [Meaning::Is(binding)] => Found::One(binding.clone()),
        _ if known.iter().all(|meaning| if let Meaning::Is(binding) = meaning { is_value(binding) } else { true }) => Found::Several,
        _ => Found::Unclear,
    }
}

/// What a name is in a function or comprehension.
enum Local {
    Variable,
    Bound(Binding),
    /// An import or one of several classes in the function with this number, or else a
    /// variable there.
    Changing(usize),
    /// Declared with `global`.
    Global,
}

struct Resolver<'l, 'a> {
    loader: &'l mut Loader<'a>,
    unit: usize,
    /// The functions and comprehensions around, from the outermost.
    scopes: Vec<HashMap<String, Local>>,
    /// What imported names stand for in the module and in each function around.
    flows: Vec<Flow<Binding>>,
    /// The names in the module and in each function around that have to be variables,
    /// because only the running program knows what they stand for.
    needed: Vec<HashSet<String>>,
    /// Whether this is a place where a variable cannot stand for a class.
    no_variables: bool,
    /// Variables that must have a value before the current class, which derives from the
    /// only class that they can hold.
    checks: Vec<Expr>,
    /// Whether this is in a generator expression, which can run later.
    later: bool,
    /// For each function around, the variables of modules that it assigns.
    assigned: Vec<Vec<String>>,
    /// For each function around, its variables that no other function assigns.
    own: Vec<HashSet<String>>,
    /// For each function around, its variables with constant texts. Only for
    /// programs that use `re`.
    texts: Vec<Texts>,
    /// The copy of a class that this is in.
    copy: Option<String>,
    /// Whether a name only asks for a class, as in `isinstance(x, deque)`. That
    /// means all copies.
    asks: bool,
    /// The name of the class or function that this is in, as `__qualname__`
    /// gives it. After a function follows `.<locals>`.
    path: String,
}

impl<'l, 'a> Resolver<'l, 'a> {
    /// For what runs after the module, as a start.
    fn new(loader: &'l mut Loader<'a>, unit: usize, copy: Option<String>) -> Resolver<'l, 'a> {
        let flow = Flow::ended(&loader.units[unit].imports);
        Resolver { loader, unit, scopes: Vec::new(), flows: vec![flow], needed: vec![HashSet::new()], no_variables: false, checks: Vec::new(), later: false, assigned: Vec::new(), own: Vec::new(), texts: Vec::new(), copy, asks: false, path: String::new() }
    }

    /// Replaces the name of a class by the one of the copy for this place.
    fn choose_copy(&mut self, name: &mut String, pos: Pos) {
        if self.asks || !is_copied(name) {
            return;
        }
        // A class that creates objects of itself means the same copy.
        *name = match &self.copy {
            Some(copy) if original(copy) == Some(name) => copy.clone(),
            copy => self.loader.copies.name(name, pos, copy.as_deref()),
        };
        self.loader.wanted.push(name.clone());
    }

    /// The names in the function that this is in, or in the module.
    fn flow(&mut self) -> &mut Flow<Binding> {
        self.flows.last_mut().expect("never empty")
    }

    /// What a name stands for that an import or definition gives in a module or function.
    /// `None` if it is the variable of that scope. Notes which names have to be variables.
    fn changing(&mut self, scope: usize, name: &str, pos: Pos) -> Result<Option<Binding>> {
        let later = self.later || scope + 1 < self.flows.len();
        let flow = &self.flows[scope];
        let meanings = flow.meanings(name, later);
        let is_builtin = scope == 0 && is_builtin(name);
        match found(&meanings, !later || flow.is_unsure(name)) {
            Found::One(_) | Found::Several if is_builtin && meanings.contains(&Meaning::Unbound) => unclear(name, pos),
            Found::One(Binding::Unclear) | Found::Unclear => unclear(name, pos),
            Found::Several if self.no_variables => {
                let Found::One(binding) = found(&meanings, false) else { return unclear(name, pos) };
                if !self.asks {
                    self.needed[scope].insert(name.into());
                    self.checks.push(Expr { kind: ExprKind::Name(self.variable_in(scope, name)), pos });
                }
                Ok(Some(binding))
            }
            Found::Several => {
                self.needed[scope].insert(name.into());
                Ok(Some(Binding::Name(self.variable_in(scope, name))))
            }
            Found::One(binding) => Ok(Some(binding)),
            Found::Nothing if scope > 0 && !self.flows[scope].is_variable(name) => err(pos, format!("'{name}' is used before it is imported or defined")),
            // The builtin of that name.
            Found::Nothing if is_builtin && !self.loader.units[self.unit].variables.contains(name) => Ok(self.builtin(name)),
            Found::Nothing | Found::Own if scope == 0 => Ok(self.own(name)),
            Found::Nothing | Found::Own => Ok(None),
        }
    }

    /// The variable that holds what a name stands for in a module or function.
    fn variable_in(&self, scope: usize, name: &str) -> String {
        match scope {
            0 => self.loader.variable_of(self.unit, name),
            _ if self.flows[scope].is_variable(name) => name.into(),
            _ => variable_name(name),
        }
    }

    /// Statements that assign what an import or definition gives to variables, before it
    /// is known which are needed.
    fn variables(&mut self, stmt: &Stmt) -> Vec<Stmt> {
        if self.flow().in_class {
            return Vec::new();
        }
        let scope = self.flows.len() - 1;
        let given = self.flows[scope].given(stmt).into_iter();
        let assignments = given.filter_map(|(name, binding)| {
            let Binding::Name(full) = binding else { return None };
            let value = Expr { kind: ExprKind::Name(full), pos: stmt.pos };
            Some(Stmt { kind: StmtKind::Assign { name: variable_name(&name), annotation: None, value }, pos: stmt.pos })
        });
        assignments.collect()
    }

    /// Statements that fail if a base class does not exist.
    fn checks(&mut self) -> Vec<Stmt> {
        std::mem::take(&mut self.checks).into_iter().map(|e| Stmt { pos: e.pos, kind: StmtKind::Expr(e) }).collect()
    }

    /// Removes those that are not needed at the end of a module or function.
    fn finish_variables(&mut self, body: &mut Vec<Stmt>) -> Result<()> {
        let scope = self.flows.len() - 1;
        let ending = variable_name("");
        for mut stmt in std::mem::take(body) {
            let pos = stmt.pos;
            if let StmtKind::Assign { name, value: Expr { kind: ExprKind::Name(full), .. }, .. } = &mut stmt.kind {
                if let Some(visible) = name.strip_suffix(&ending) {
                    if !self.needed[scope].contains(visible) {
                        continue;
                    }
                    *name = self.variable_in(scope, visible);
                    let binding = Some(Binding::Name(full.clone()));
                    self.replace(full, binding, pos)?;
                }
            }
            if let StmtKind::Delete(targets) = &mut stmt.kind {
                let mut kept = Vec::new();
                for mut target in std::mem::take(targets) {
                    if let ExprKind::Name(name) = &mut target.kind {
                        if let Some(visible) = name.strip_suffix(&ending) {
                            if !self.needed[scope].contains(visible) {
                                continue;
                            }
                            *name = self.variable_in(scope, visible);
                        }
                    }
                    kept.push(target);
                }
                if kept.is_empty() {
                    continue;
                }
                *targets = kept;
            }
            for block in stmt.kind.blocks_mut() {
                let was_empty = block.is_empty();
                self.finish_variables(block)?;
                if block.is_empty() && !was_empty {
                    block.push(Stmt { kind: StmtKind::Pass, pos });
                }
            }
            body.push(stmt);
        }
        Ok(())
    }

    /// `None` for variables of functions and for builtins, which stay as they are.
    fn lookup(&mut self, name: &str, pos: Pos) -> Result<Option<Binding>> {
        for scope in self.scopes.iter().rev() {
            match scope.get(name) {
                Some(Local::Variable) => return Ok(None),
                Some(Local::Bound(binding)) => return Ok(Some(binding.clone())),
                Some(Local::Changing(scope)) => {
                    let scope = *scope;
                    return self.changing(scope, name, pos);
                }
                Some(Local::Global) => break,
                None => {}
            }
        }
        if self.flows[0].is_tracked(name) {
            return self.changing(0, name, pos);
        }
        Ok(self.own(name))
    }

    /// What a name of this module stands for without its imports. The same as a builtin if
    /// the module has none of that name.
    fn own(&mut self, name: &str) -> Option<Binding> {
        if self.loader.is_global(self.unit, name) {
            return Some(Binding::Name(self.loader.mangled(self.unit, name)));
        }
        self.builtin(name)
    }

    fn builtin(&mut self, name: &str) -> Option<Binding> {
        if name == "open" {
            return Some(Binding::Name(format!("open{MODULE_MARK}_io")));
        }
        if matches!(name, "IOError" | "EnvironmentError") || name == "WindowsError" && cfg!(windows) {
            return Some(Binding::Name("OSError".into()));
        }
        if let ("ExceptionGroup" | "BaseExceptionGroup", true) = (name, self.loader.units.iter().any(|unit| unit.name == "_groups")) {
            return Some(Binding::Name(format!("{name}{MODULE_MARK}_groups")));
        }
        if name == "slice" && self.loader.units[self.unit].name != "_builtins" {
            return Some(Binding::Name(SLICE.into()));
        }
        if let ("bytearray" | "memoryview", true) = (name, self.loader.units.iter().any(|unit| unit.name == "_bytearray")) {
            return Some(Binding::Name(if name == "bytearray" { BYTEARRAY } else { MEMORYVIEW }.into()));
        }
        if name == "mappingproxy" && self.loader.units[self.unit].name == "re" {
            return Some(Binding::Name(format!("mappingproxy{MODULE_MARK}_mappingproxy")));
        }
        if self.unit != 0 {
            self.loader.builtins.insert(name.into());
        }
        None
    }

    fn name(&mut self, name: &mut String, pos: Pos) -> Result<()> {
        let binding = self.lookup(name, pos)?;
        self.replace(name, binding, pos)
    }

    /// Like [`Self::name`], for a name that a statement gives a meaning.
    fn bound_name(&mut self, name: &mut String, pos: Pos) -> Result<()> {
        let local = self.scopes.iter().rev().find_map(|scope| scope.get(name));
        let binding = match local {
            Some(Local::Variable | Local::Changing(_)) => None,
            Some(Local::Bound(own)) => Some(own.clone()),
            Some(Local::Global) | None => self.own(name),
        };
        self.replace(name, binding, pos)
    }

    fn replace(&mut self, name: &mut String, binding: Option<Binding>, pos: Pos) -> Result<()> {
        match binding {
            Some(Binding::Name(new)) => {
                *name = new;
                named_tuples::check(name, pos)?;
                dispatch::check(name, pos)?;
                made_classes::check(name, pos)?;
                self.choose_copy(name, pos);
            }
            // The loader has put the full name there.
            None if name.contains(MODULE_MARK) => self.choose_copy(name, pos),
            Some(Binding::Unclear) => return unclear(name, pos),
            Some(_) => return err(pos, format!("'{name}' is a module, which can only be used as in '{name}.something'")),
            None => {}
        }
        Ok(())
    }

    /// The module that an expression such as `a.b` stands for.
    fn module(&mut self, expr: &Expr) -> Result<Option<Binding>> {
        let binding = match &expr.kind {
            ExprKind::Name(name) => self.lookup(name, expr.pos)?,
            ExprKind::Attribute { object, name } => match self.module(object)? {
                Some(Binding::Module(unit)) => Some(self.loader.member(unit, name, expr.pos)?),
                _ => None,
            },
            _ => None,
        };
        Ok(binding.filter(|binding| !matches!(binding, Binding::Name(_))))
    }

    /// The function that `chain.from_iterable` and the like stand for. A library
    /// module calls it `_chain_from_iterable`.
    fn library_attribute(&mut self, object: &Expr, name: &str) -> Result<Option<String>> {
        let binding = match &object.kind {
            ExprKind::Name(name) => self.lookup(name, object.pos)?,
            ExprKind::Attribute { object: module, name } => match self.module(module)? {
                Some(Binding::Module(unit)) => Some(self.loader.member(unit, name, object.pos)?),
                _ => None,
            },
            _ => None,
        };
        let Some(Binding::Name(full)) = binding else { return Ok(None) };
        let Some((function, module)) = full.split_once(MODULE_MARK) else { return Ok(None) };
        let known = |unit: &Unit| unit.library && unit.name.replace('.', "/") == module;
        let Some(unit) = self.loader.units.iter().position(known) else { return Ok(None) };
        let name = format!("_{function}_{name}");
        Ok(self.loader.is_global(unit, &name).then(|| self.loader.mangled(unit, &name)))
    }

    /// The full name of `object.name` if the object is a module.
    fn member(&mut self, object: &Expr, name: &str, pos: Pos) -> Result<Option<String>> {
        if let Some(function) = self.library_attribute(object, name)? {
            return Ok(Some(function));
        }
        match self.module(object)? {
            None | Some(Binding::Name(_)) => Ok(None),
            Some(Binding::Unclear) => unclear(name, pos),
            Some(Binding::Typing) => Ok(Some(name.into())),
            Some(Binding::Module(unit)) if name == "__name__" => Ok(Some(format!("'{}", self.loader.units[unit].name))),
            Some(Binding::Module(unit)) => match self.loader.member(unit, name, pos)? {
                Binding::Name(mut name) => {
                    named_tuples::check(&name, pos)?;
                    dispatch::check(&name, pos)?;
                    made_classes::check(&name, pos)?;
                    self.choose_copy(&mut name, pos);
                    Ok(Some(name))
                }
                Binding::Unclear => unclear(name, pos),
                _ => err(pos, format!("'{name}' is a module, which can only be used as in '{name}.something'")),
            },
        }
    }

    /// Replaces a name with dots, of a class.
    fn dotted(&mut self, name: &mut String, pos: Pos) -> Result<()> {
        let mut parts = name.split('.');
        let mut expr = Expr { kind: ExprKind::Name(parts.next().expect("never empty").into()), pos };
        let mut rest = String::new();
        for part in parts {
            match self.module(&expr)? {
                Some(_) => {
                    expr = Expr { kind: ExprKind::Attribute { object: Box::new(expr), name: part.into() }, pos };
                }
                None => rest.extend([".", part]),
            }
        }
        self.expr(&mut expr)?;
        if let ExprKind::Name(new) = expr.kind {
            *name = new + &rest;
        }
        Ok(())
    }

    fn annotation(&mut self, annotation: &mut Annotation) {
        let name = &mut annotation.name;
        // Annotations can contain anything, so mistakes do not matter.
        let asks = std::mem::replace(&mut self.asks, true);
        let no_variables = std::mem::replace(&mut self.no_variables, true);
        if !name.is_empty() && self.dotted(name, Pos::default()).is_err() || is_copied(name) {
            name.clear();
        }
        (self.asks, self.no_variables) = (asks, no_variables);
        annotation.args.iter_mut().for_each(|arg| self.annotation(arg));
    }

    /// The assignments that `from module import variable` consists of.
    fn copies(&mut self, stmt: &Stmt) -> Result<Vec<Stmt>> {
        let mut out = Vec::new();
        for (name, binding, copied) in self.loader.imported(self.unit, stmt)? {
            if binding == Binding::Unclear {
                return unclear(&name, stmt.pos);
            }
            // The importer can also use the name for a variable of its own.
            let (Binding::Name(from), true) = (binding, copied || self.is_variable(&name)) else { continue };
            let mut target = name;
            self.bound_name(&mut target, stmt.pos)?;
            if target != from {
                let value = Expr { kind: ExprKind::Name(from), pos: stmt.pos };
                out.push(Stmt { kind: StmtKind::Assign { name: target, annotation: None, value }, pos: stmt.pos });
            }
        }
        Ok(out)
    }

    /// Puts a function in place of a builtin that gets its first arguments from `partial`.
    fn bind_builtin(&self, function: &str, args: &mut Vec<Expr>, keywords: &mut Vec<(String, Expr)>, pos: Pos) {
        if function != format!("partial{MODULE_MARK}functools") {
            return;
        }
        if let Some(Expr { kind: ExprKind::Name(name), .. }) = args.first() {
            if self.is_builtin(name) {
                getters::bind(args, keywords, pos);
            }
        }
    }

    /// Chooses the variant of a function of `re` that fits its pattern, and does the same
    /// for the formats of `struct`.
    fn choose_variant(&mut self, function: &mut String, args: &[Expr], keywords: &mut Vec<(String, Expr)>, pos: Pos) {
        if *function == format!("BaseExceptionGroup{MODULE_MARK}_groups") && self.loader.units[self.unit].name != "_groups" {
            // It makes an ExceptionGroup if it can.
            *function = format!("_make_group{MODULE_MARK}_groups");
        }
        if testcases::COLLECTING.contains(&function.as_str()) && !keywords.iter().any(|(name, _)| name == "_cases") {
            let name = |name: String| Expr { kind: ExprKind::Name(name), pos };
            let cases = self.loader.test_cases();
            if !cases.is_empty() {
                keywords.insert(0, ("_cases".into(), Expr { kind: ExprKind::List(cases.into_iter().map(name).collect()), pos }));
            }
            for (argument, function) in [("_before", "setUpModule"), ("_after", "tearDownModule")] {
                if self.loader.is_global(0, function) {
                    keywords.insert(0, (argument.into(), name(self.loader.mangled(0, function))));
                }
            }
        }
        if let Some(name @ ("loads" | "load" | "dumps" | "dump")) = function.strip_suffix(&format!("{MODULE_MARK}json")) {
            let is_none = |value: &Expr| value.kind == ExprKind::None;
            keywords.retain(|(option, value)| option != "cls" || !is_none(value));
            const HOOKS: &[&str] = &["object_hook", "object_pairs_hook", "parse_float", "parse_int", "parse_constant", "strict", "**"];
            let ending = match keywords.iter().any(|(option, _)| option == "cls") {
                true => "class",
                false if name.starts_with("load") && keywords.iter().any(|(option, _)| HOOKS.contains(&option.as_str())) => "with",
                false => "",
            };
            if !ending.is_empty() {
                *function = format!("_{name}_{ending}{MODULE_MARK}json");
            }
        }
        if *function == format!("gather{MODULE_MARK}asyncio") {
            // Only with this option, exceptions can be among the results.
            match &keywords[..] {
                [(name, Expr { kind: ExprKind::Bool(false), .. })] if name == "return_exceptions" => keywords.clear(),
                [(name, _)] if name == "return_exceptions" => *function = format!("_gather_all{MODULE_MARK}asyncio"),
                _ => {}
            }
        }
        let name = original(function).unwrap_or(function);
        formats::choose(name, args, keywords, pos, &mut |name| patterns::constant(name, &mut |name| self.constant(name, 0)));
        if patterns::has_variants(function) {
            patterns::choose(function, args, keywords, &mut |name| self.constant(name, 0));
        }
    }

    /// Code that takes the place of some calls.
    fn replace_call(&self, function: &str, args: &[Expr], keywords: &[(String, Expr)], pos: Pos) -> Result<Option<ExprKind>> {
        let found = formats::replace(function, args, keywords, pos).or_else(|| formats::decimal(function, args, keywords, pos));
        if found.is_some() {
            return Ok(found);
        }
        getters::replace(function, args, keywords, pos)
    }

    /// Whether a mode for `open` can be one for text, and one for bytes.
    fn possible_modes(&self, mode: &Expr) -> (bool, bool) {
        let join = |a: (bool, bool), b: (bool, bool)| (a.0 && b.0, a.1 || b.1);
        match &mode.kind {
            ExprKind::Str(text) => (!text.contains('b'), text.contains('b')),
            ExprKind::Conditional { then_value, else_value, .. } => {
                let (a, b) = (self.possible_modes(then_value), self.possible_modes(else_value));
                (a.0 || b.0, a.1 || b.1)
            }
            ExprKind::Binary { op: BinaryOp::Add, left, right } => join(self.possible_modes(left), self.possible_modes(right)),
            ExprKind::FString(parts) => parts.iter().fold((true, false), |known, part| match part {
                FStringPart::Text(text) => join(known, (!text.contains('b'), text.contains('b'))),
                FStringPart::Value { value, .. } => join(known, self.possible_modes(value)),
            }),
            _ => (true, self.loader.binary_modes),
        }
    }

    /// Chooses the variant of `open` that fits its mode.
    fn choose_open(&self, function: &mut String, args: &[Expr], keywords: &[(String, Expr)]) {
        let is_temporary = function == "NamedTemporaryFile¦tempfile";
        if function != "open¦_io" && !is_temporary {
            return;
        }
        let place = if is_temporary { 0 } else { 1 };
        let mode = args.get(place).or(keywords.iter().find(|(name, _)| name == "mode").map(|(_, mode)| mode));
        if is_temporary {
            // Only a mode that is clearly for text makes a file for text.
            if !matches!(mode.map(|mode| self.possible_modes(mode)), Some((true, false))) {
                *function = "_BinaryTemporaryFile¦tempfile".into();
            }
            return;
        }
        match mode.map(|mode| self.possible_modes(mode)) {
            Some((true, true)) => *function = "_open_any¦_io".into(),
            Some((false, _)) => *function = "_open_binary¦_io".into(),
            _ => {}
        }
    }

    /// The text of a variable that seems to be a constant.
    fn constant(&mut self, expr: &Expr, depth: usize) -> Option<String> {
        if depth > 20 {
            return None;
        }
        if let ExprKind::Name(name) = &expr.kind {
            if let Some(values) = self.texts.iter().rev().find_map(|texts| texts.get(name)) {
                let value = values.as_ref()?.first()?.clone();
                return patterns::constant(&value, &mut |name| self.constant(name, depth + 1));
            }
        }
        let binding = match &expr.kind {
            ExprKind::Name(name) => self.lookup(name, expr.pos).ok()??,
            ExprKind::Attribute { object, name } => match self.module(object).ok()?? {
                Binding::Module(unit) => self.loader.member(unit, name, expr.pos).ok()?,
                _ => return None,
            },
            _ => return None,
        };
        let Binding::Name(full) = binding else { return None };
        let (name, module) = full.split_once(MODULE_MARK).unwrap_or((&full, ""));
        let known = |unit: &Unit| unit.name.replace('.', "/") == if module == "__main__" { "" } else { module };
        let unit = self.loader.units.iter().position(known)?;
        let value = self.loader.units[unit].texts.get(name)?.as_ref()?.first()?.clone();
        // Names in there are those of the other module.
        let mut other = Resolver::new(self.loader, unit, None);
        patterns::constant(&value, &mut |name| other.constant(name, depth + 1))
    }

    /// Whether an import or one of several definitions gives a name its meaning here.
    fn is_changing(&self, name: &str) -> bool {
        match self.scopes.iter().rev().find_map(|scope| scope.get(name)) {
            Some(Local::Changing(_)) => true,
            Some(Local::Variable | Local::Bound(_)) => false,
            Some(Local::Global) | None => self.flows[0].is_tracked(name),
        }
    }

    /// The variable that a name would be here.
    fn variable_at(&self, name: &str) -> String {
        match self.scopes.iter().rev().find_map(|scope| scope.get(name)) {
            Some(Local::Changing(scope)) => self.variable_in(*scope, name),
            _ => self.variable_in(0, name),
        }
    }

    fn is_variable(&self, name: &str) -> bool {
        for scope in self.scopes.iter().rev() {
            match scope.get(name) {
                Some(Local::Variable) => return true,
                Some(Local::Changing(scope)) => return self.flows[*scope].has_variable(name),
                Some(Local::Bound(_)) => return false,
                Some(Local::Global) => break,
                None => {}
            }
        }
        self.loader.units[self.unit].variables.contains(name)
    }

    fn block(&mut self, body: &mut Vec<Stmt>) -> Result<()> {
        let outer = self.flow().enter_block();
        self.stmts(body, false)?;
        self.flow().leave_block(outer);
        Ok(())
    }

    /// The statements of a block, or of a whole function.
    fn stmts(&mut self, body: &mut Vec<Stmt>, whole: bool) -> Result<()> {
        let mut out = Vec::new();
        for (index, mut stmt) in std::mem::take(body).into_iter().enumerate() {
            let pos = stmt.pos;
            let after = self.flow().enter(&stmt, whole.then_some(index));
            if !matches!(stmt.kind, StmtKind::Import(_) | StmtKind::ImportFrom { .. }) {
                let variables = self.variables(&stmt);
                self.stmt(&mut stmt)?;
                out.extend(self.checks());
                out.push(stmt);
                out.extend(variables);
                self.flow().leave(after);
                continue;
            }
            for unit in self.loader.run_by(self.unit, &stmt)? {
                if !self.loader.units[unit].library {
                    self.loader.inner.insert(unit);
                    out.push(self.loader.run_call(unit, pos));
                }
            }
            out.push(Stmt { kind: StmtKind::Pass, pos });
            out.extend(self.copies(&stmt)?);
            out.extend(self.variables(&stmt));
            self.flow().leave(after);
        }
        *body = out;
        Ok(())
    }

    fn stmt(&mut self, stmt: &mut Stmt) -> Result<()> {
        let pos = stmt.pos;
        if let StmtKind::Expr(e) = &mut stmt.kind {
            self.computed_attribute(e)?;
            if let Some((object, name, Some(value))) = self.named_attribute(e)? {
                stmt.kind = self.set_attribute(object, name, value, pos);
            }
        }
        match &mut stmt.kind {
            StmtKind::Expr(e) => {
                self.expr(e)?;
                let is_builtin = |name: &str| name != "exit" && name != "quit" || !self.is_defined(name);
                let called = matches!(&e.kind, ExprKind::Call { function, .. } if is_builtin(function));
                if let (Some(mut args), true) = (exit_arguments(e), called) {
                    args.retain(|arg| !matches!(arg.kind, ExprKind::None));
                    // So that the compiler knows that nothing follows.
                    let kind = ExprKind::Call { function: "SystemExit".into(), args, keywords: Vec::new() };
                    self.loader.builtins.insert("SystemExit".into());
                    stmt.kind = StmtKind::Raise { value: Some(Expr { kind, pos }), cause: None };
                }
            }
            StmtKind::Return(value) => value.iter_mut().try_for_each(|e| self.expr(e))?,
            StmtKind::Assign { name, annotation, value } => {
                self.bound_name(name, pos)?;
                annotation.iter_mut().for_each(|a| self.annotation(a));
                self.expr(value)?;
            }
            StmtKind::AugAssign { name, value, .. } => {
                self.bound_name(name, pos)?;
                self.expr(value)?;
            }
            StmtKind::AssignIndex { base, index, value } | StmtKind::AugAssignIndex { base, index, value, .. } => {
                self.expr(base)?;
                self.expr(index)?;
                self.expr(value)?;
            }
            StmtKind::AssignAttribute { object, name, annotation, value } => {
                self.expr(value)?;
                annotation.iter_mut().for_each(|a| self.annotation(a));
                if let Some(name) = self.assigned_member(object, name, pos)? {
                    let value = std::mem::replace(value, Expr { kind: ExprKind::None, pos });
                    stmt.kind = StmtKind::Assign { name, annotation: annotation.take(), value };
                    return Ok(());
                }
                self.expr(object)?;
            }
            StmtKind::AugAssignAttribute { object, name, op, value } => {
                self.expr(value)?;
                if let Some(name) = self.assigned_member(object, name, pos)? {
                    let value = std::mem::replace(value, Expr { kind: ExprKind::None, pos });
                    stmt.kind = StmtKind::AugAssign { name, op: *op, value };
                    return Ok(());
                }
                self.expr(object)?;
            }
            StmtKind::If { condition, body, else_body } | StmtKind::While { condition, body, else_body } => {
                // That of a loop is evaluated again after the body.
                self.flow().next_block();
                self.expr(condition)?;
                self.block(body)?;
                self.block(else_body)?;
            }
            StmtKind::Delete(targets) => {
                // What is no variable only loses its name, which the loader does. If it turns
                // out to need a variable, that is deleted, see `finish_variables`.
                let mut kept = Vec::new();
                for mut target in std::mem::take(targets) {
                    if let ExprKind::Name(name) = &target.kind {
                        let before = self.lookup(name, pos)?;
                        let is_direct = matches!(&before, Some(Binding::Name(full)) if *full != self.variable_at(name));
                        if is_direct && self.is_changing(name) {
                            target.kind = ExprKind::Name(variable_name(name));
                            kept.push(target);
                            continue;
                        }
                        if matches!(before, Some(Binding::Module(_) | Binding::Typing)) {
                            continue;
                        }
                        if let (Some(Binding::Name(full)), true) = (before, self.is_changing(name)) {
                            target.kind = ExprKind::Name(full);
                            kept.push(target);
                            continue;
                        }
                    }
                    self.target(&mut target)?;
                    kept.push(target);
                }
                *targets = kept;
                if targets.is_empty() {
                    stmt.kind = StmtKind::Pass;
                }
            }
            StmtKind::Unpack { target, value } => {
                self.expr(value)?;
                if let ExprKind::Await(inner) = &mut value.kind {
                    if let ExprKind::Call { function, args, .. } = &mut inner.kind {
                        let is_gather = ["gather", "_gather_all"].iter().any(|name| *function == format!("{name}{MODULE_MARK}asyncio"));
                        if is_gather && !args.iter().any(|arg| matches!(arg.kind, ExprKind::Starred(_))) {
                            *function = function.replace(MODULE_MARK, &format!("_tuple{MODULE_MARK}"));
                            if !function.starts_with('_') {
                                function.insert(0, '_');
                            }
                        }
                    }
                }
                self.target(target)?;
            }
            StmtKind::For { target, iterable, body, else_body } => {
                self.mark_vars(iterable);
                self.expr(iterable)?;
                self.target(target)?;
                self.block(body)?;
                self.block(else_body)?;
            }
            StmtKind::FunctionDef(def) => {
                self.bound_name(&mut def.name, pos)?;
                def.decorators.iter_mut().try_for_each(|e| self.expr(e))?;
                self.function(def)?;
            }
            StmtKind::ClassDef(def) => {
                self.bound_name(&mut def.name, pos)?;
                self.class(def, None)?;
                if def.name.contains(LOCALS) {
                    name_inner_classes(def);
                }
            }
            StmtKind::Raise { value, cause } => value.iter_mut().chain(cause).try_for_each(|e| self.expr(e))?,
            StmtKind::Assert { condition, message } => {
                self.expr(condition)?;
                message.iter_mut().try_for_each(|e| self.expr(e))?;
            }
            StmtKind::Try { body, handlers, else_body, finally_body } => {
                self.block(body)?;
                for handler in handlers {
                    self.flow().next_block();
                    handler.classes.iter_mut().flatten().try_for_each(|class| self.expr(class))?;
                    // The name only exists inside the handler.
                    self.scopes.push(handler.name.iter().map(|name| (name.clone(), Local::Variable)).collect());
                    let done = self.block(&mut handler.body);
                    self.scopes.pop();
                    done?;
                }
                self.block(else_body)?;
                self.block(finally_body)?;
            }
            StmtKind::With { manager, target, body } => {
                self.expr(manager)?;
                target.iter_mut().try_for_each(|target| self.target(target))?;
                self.block(body)?;
            }
            StmtKind::Global(names) => {
                for name in names {
                    self.bound_name(name, pos)?;
                }
            }
            StmtKind::Import(_) | StmtKind::ImportFrom { .. } => unreachable!("handled by `block`"),
            StmtKind::Nonlocal(_) | StmtKind::Break | StmtKind::Continue | StmtKind::Pass | StmtKind::Declare { .. } | StmtKind::TypeAlias { .. } => {}
        }
        Ok(())
    }

    /// Resolves a class, except for its name. `around` are the names in the body
    /// of the class around it.
    fn class(&mut self, def: &mut ClassDef, around: Option<&HashSet<String>>) -> Result<()> {
        let own = def.name.split(MODULE_MARK).next().unwrap_or_default();
        let path = if around.is_some() { format!("{}.{own}", self.path) } else { own.to_string() };
        let outer = std::mem::replace(&mut self.path, path);
        let done = self.class_parts(def, around);
        self.path = outer;
        done
    }

    fn class_parts(&mut self, def: &mut ClassDef, around: Option<&HashSet<String>>) -> Result<()> {
        self.scopes.push(around.into_iter().flatten().map(|name| (name.clone(), Local::Variable)).collect());
        let mut done = def.decorators.iter_mut().chain(def.options.iter_mut().map(|(_, value)| value)).try_for_each(|e| self.expr(e));
        for (base, pos) in &mut def.bases {
            let no_variables = std::mem::replace(&mut self.no_variables, true);
            let prefix = if base.starts_with(METACLASS) { METACLASS } else { "" };
            let mut class = base[prefix.len()..].to_string();
            done = done.and_then(|()| self.dotted(&mut class, *pos));
            *base = format!("{prefix}{class}");
            self.no_variables = no_variables;
        }
        self.scopes.pop();
        done?;
        // Methods do not see the names in the class body, but other statements
        // of the body do.
        let mut names = HashSet::new();
        assigned_names(&def.body, &mut names);
        for stmt in &def.body {
            if let StmtKind::FunctionDef(FunctionDef { name, .. }) | StmtKind::ClassDef(ClassDef { name, .. }) = &stmt.kind {
                names.insert(name.clone());
            }
        }
        if def.bases.iter().any(|(base, _)| *base == format!("Random{MODULE_MARK}random")) && !self.loader.units[self.unit].library {
            // The other methods would not use them.
            if let Some(name) = ["random", "getrandbits"].iter().find(|name| names.contains(**name)) {
                return err(def.bases[0].1, format!("a class that derives from random.Random cannot have its own method '{name}'"));
            }
        }
        let scope = || names.iter().map(|name| (name.clone(), Local::Variable)).collect();
        for stmt in &mut def.body {
            match &mut stmt.kind {
                StmtKind::FunctionDef(method) => {
                    self.scopes.push(scope());
                    let done = method.decorators.iter_mut().try_for_each(|e| self.expr(e));
                    self.scopes.pop();
                    done?;
                    self.function(method)?;
                }
                StmtKind::ClassDef(inner) => self.class(inner, Some(&names))?,
                StmtKind::Import(_) | StmtKind::ImportFrom { .. } => {
                    return err(stmt.pos, "imports in a class body are not supported");
                }
                _ => {
                    self.scopes.push(scope());
                    let in_class = std::mem::replace(&mut self.flow().in_class, true);
                    let done = self.stmt(stmt);
                    self.flow().in_class = in_class;
                    self.scopes.pop();
                    done?;
                }
            }
        }
        Ok(())
    }

    fn is_defined(&self, name: &str) -> bool {
        self.loader.is_global(self.unit, name) || self.scopes.iter().any(|scope| scope.contains_key(name))
    }

    /// Like [`Self::member`], for something that is assigned.
    fn assigned_member(&mut self, object: &Expr, name: &str, pos: Pos) -> Result<Option<String>> {
        if let Some(Binding::Module(unit)) = self.module(object)? {
            let Unit { library, name: module, .. } = &self.loader.units[unit];
            if *library {
                return err(pos, format!("'{module}.{name}' cannot be changed"));
            }
        }
        let member = self.member(object, name, pos)?;
        if let (Some(name), Some(assigned)) = (&member, self.assigned.last_mut()) {
            assigned.push(name.clone());
        }
        Ok(member)
    }

    /// Resolves the target of an assignment.
    fn target(&mut self, target: &mut Expr) -> Result<()> {
        let pos = target.pos;
        match &mut target.kind {
            ExprKind::Tuple(items) | ExprKind::Chain(items) => items.iter_mut().try_for_each(|item| self.target(item)),
            ExprKind::Starred(inner) => self.target(inner),
            ExprKind::Name(name) => self.bound_name(name, pos),
            ExprKind::Attribute { object, name } => {
                match self.assigned_member(object, name, pos)? {
                    Some(name) => target.kind = ExprKind::Name(name),
                    None => self.expr(object)?,
                }
                Ok(())
            }
            _ => self.expr(target),
        }
    }

    /// Resolves a function, except for its name and decorators.
    fn function(&mut self, def: &mut FunctionDef) -> Result<()> {
        for param in &mut def.params {
            param.default.iter_mut().try_for_each(|e| self.expr(e))?;
            param.annotation.iter_mut().for_each(|a| self.annotation(a));
        }
        let mut names: HashSet<String> = def.params.iter().map(|param| param.name.clone()).collect();
        assigned_names(&def.body, &mut names);
        fn nested(body: &[Stmt], names: &mut HashSet<String>) {
            for stmt in body {
                if let StmtKind::FunctionDef(def) = &stmt.kind {
                    names.insert(def.name.clone());
                }
                stmt.parts().1.into_iter().for_each(|block| nested(block, names));
            }
        }
        nested(&def.body, &mut names);
        let mut globals = HashSet::new();
        global_names(&def.body, &mut globals);
        fn remove_shared(body: &[Stmt], own: &mut HashSet<String>) {
            for stmt in body {
                match &stmt.kind {
                    StmtKind::Global(names) | StmtKind::Nonlocal(names) => own.retain(|name| !names.contains(name)),
                    StmtKind::FunctionDef(FunctionDef { body, .. }) | StmtKind::ClassDef(ClassDef { body, .. }) => remove_shared(body, own),
                    _ => stmt.parts().1.into_iter().for_each(|block| remove_shared(block, own)),
                }
            }
        }
        let mut own = names.clone();
        remove_shared(&def.body, &mut own);
        let dot = if self.path.is_empty() { "" } else { "." };
        let path = format!("{}{dot}{}{LOCALS}", self.path, def.name.split(MODULE_MARK).next().unwrap_or_default());
        let mut classes = Vec::new();
        local_classes(&def.body, &mut classes);
        let classes: Vec<_> = classes.into_iter().map(|(def, pos)| (def.name.clone(), pos)).collect();
        for (class, pos) in &classes {
            if names.contains(class) || globals.contains(class) || classes.iter().filter(|(name, _)| name == class).count() > 1 {
                return err(*pos, format!("'{class}' is the name of a class and of something else in this function, which is not supported"));
            }
        }
        let mut imports = rebinding::Imports::new();
        self.loader.meanings(self.unit, &def.body, &names, &mut imports)?;
        imports.values_mut().for_each(|found| found.retain(|(name, _)| !globals.contains(name)));
        let mut given: Vec<String> = imports.values().flatten().map(|(name, _)| name.clone()).collect();
        let numbered = classes.iter().filter(|(class, _)| class.contains(VERSION_MARK));
        let definitions: rebinding::Definitions<Binding> = numbered.map(|(class, _)| {
            let full = self.loader.mangled(self.unit, &format!("{path}.{class}"));
            (class.clone(), (unversioned(class), Binding::Name(full)))
        }).collect();
        given.extend(definitions.values().map(|(name, _)| name.clone()));
        let shared = names.difference(&own).cloned().collect();
        let flow = Flow::new(&def.body, imports, definitions, shared, def.params.iter().map(|param| &param.name));
        let mut scope: HashMap<String, Local> = names.into_iter().chain(given).map(|name| (name, Local::Variable)).collect();
        scope.extend(globals.into_iter().map(|name| (name, Local::Global)));
        scope.extend(classes.into_iter().map(|(class, _)| {
            let full = self.loader.mangled(self.unit, &format!("{path}.{class}"));
            (class, Local::Bound(Binding::Name(full)))
        }));
        for (name, local) in &mut scope {
            if flow.is_tracked(name) {
                *local = Local::Changing(self.flows.len());
            }
        }

        let mut texts = Texts::new();
        if self.loader.units.iter().any(|unit| unit.name == "re") {
            patterns::collect(&def.body, &mut texts);
            scope.keys().for_each(|name| {
                texts.entry(name.clone()).or_default();
            });
        }
        self.texts.push(texts);
        self.own.push(own);
        self.scopes.push(scope);
        self.flows.push(flow);
        self.needed.push(HashSet::new());
        let later = std::mem::replace(&mut self.later, false);
        self.assigned.push(Vec::new());
        let outer = std::mem::replace(&mut self.path, path);
        let done = self.stmts(&mut def.body, true).and_then(|()| self.finish_variables(&mut def.body));
        self.path = outer;
        self.later = later;
        self.flows.pop();
        self.needed.pop();
        self.scopes.pop();
        self.texts.pop();
        self.own.pop();
        let assigned = self.assigned.pop().expect("just pushed");
        done?;
        if !assigned.is_empty() {
            let pos = def.body.first().map_or(Pos::default(), |stmt| stmt.pos);
            def.body.insert(0, Stmt { kind: StmtKind::Global(assigned), pos });
        }
        Ok(())
    }

    fn exprs(&mut self, exprs: &mut [Expr]) -> Result<()> {
        exprs.iter_mut().try_for_each(|e| self.expr(e))
    }

    fn is_builtin(&self, name: &str) -> bool {
        !self.is_defined(name) && !self.loader.units[self.unit].imports.contains_key(name)
    }

    /// Whether there can be an `argparse.Namespace`.
    fn has_namespaces(&self) -> bool {
        self.loader.units.iter().any(|unit| unit.library && unit.name == "argparse")
    }

    /// The parts of `getattr(object, "name")` or `setattr(object, "name", value)`.
    fn named_attribute(&self, expr: &Expr) -> Result<Option<(Expr, String, Option<Expr>)>> {
        let ExprKind::Call { function, args, keywords } = &expr.kind else { return Ok(None) };
        let (count, form) = match &function[..] {
            "getattr" => (2, "getattr(object, \"name\")"),
            "setattr" => (3, "setattr(object, \"name\", value)"),
            _ => return Ok(None),
        };
        let is_notes = args.get(1).is_some_and(|name| matches!(&name.kind, ExprKind::Str(name) if name == "__notes__"));
        if !self.is_builtin(function) || is_notes && function != "setattr" {
            return Ok(None);
        }
        if args.len() != count || !keywords.is_empty() || args.iter().any(|arg| matches!(arg.kind, ExprKind::Starred(_))) {
            if count == 2 && args.len() == 3 && keywords.is_empty() {
                return Ok(None);
            }
            return err(expr.pos, format!("{function}() is only supported as in {form}"));
        }
        let ExprKind::Str(name) = &args[1].kind else {
            if count == 3 && self.has_namespaces() {
                return Ok(None);
            }
            return err(args[1].pos, format!("the name of the attribute must be written out, as in {form}"));
        };
        // Python changes some other letters in names, but not in this text.
        let is_name = |token: &Token| matches!(&token.kind, TokenKind::Identifier(word) if word == name);
        let is_special = count == 3 && name.starts_with("__") && name.ends_with("__");
        if !name.is_ascii() || is_special || !lexer::tokenize(name).is_ok_and(|tokens| tokens.first().is_some_and(is_name)) {
            return err(args[1].pos, format!("{function}() does not support the name {name:?}"));
        }
        Ok(Some((args[0].clone(), name.clone(), args.get(2).cloned())))
    }

    /// Marks a call of `getattr` and the like with a name that is not written out, for
    /// `semantic/attributes.rs`.
    fn computed_attribute(&self, expr: &mut Expr) -> Result<()> {
        let ExprKind::Call { function, args, keywords } = &mut expr.kind else { return Ok(()) };
        let counts = match &function[..] {
            "getattr" => 2..=3,
            "hasattr" => 2..=2,
            "setattr" => 3..=3,
            "delattr" => 2..=2,
            _ => return Ok(()),
        };
        if !self.is_builtin(function) || matches!(args.get(1), Some(Expr { kind: ExprKind::Str(_), .. })) && function != "delattr" {
            return Ok(());
        }
        if !counts.contains(&args.len()) || !keywords.is_empty() || args.iter().any(|arg| matches!(arg.kind, ExprKind::Starred(_))) {
            return err(expr.pos, format!("TypeError: {function}() does not accept these arguments"));
        }
        *function = format!("{ATTRIBUTES}{function}");
        Ok(())
    }

    /// `hasattr(object, "name")`, or `getattr(object, "name", default)`. The answer is known
    /// here for modules. Otherwise this only checks the form.
    fn asked_attribute(&mut self, expr: &mut Expr) -> Result<()> {
        let pos = expr.pos;
        let ExprKind::Call { function, args, keywords } = &mut expr.kind else { return Ok(()) };
        let has_default = match &function[..] {
            "hasattr" => false,
            "getattr" if args.len() == 3 => true,
            _ => return Ok(()),
        };
        if !self.is_builtin(function) {
            return Ok(());
        }
        let form = if has_default { "getattr(object, \"name\", default)" } else { "hasattr(object, \"name\")" };
        if args.len() != 2 + has_default as usize || !keywords.is_empty() || args.iter().any(|arg| matches!(arg.kind, ExprKind::Starred(_))) {
            return err(pos, format!("{function}() is only supported as in {form}"));
        }
        let ExprKind::Str(name) = &args[1].kind else {
            return err(args[1].pos, format!("the name of the attribute must be written out, as in {form}"));
        };
        let Some(binding) = self.module(&args[0])? else { return Ok(()) };
        let Binding::Module(unit) = binding else { return Ok(()) };
        let exists = self.loader.member(unit, name, pos).is_ok();
        if !exists && self.loader.units[unit].library {
            return err(pos, format!("whether the module '{}' has '{name}' is not known here", self.loader.units[unit].name));
        }
        expr.kind = match (has_default, exists) {
            (false, exists) => ExprKind::Bool(exists),
            (true, true) => ExprKind::Attribute { object: Box::new(args[0].clone()), name: name.clone() },
            (true, false) => args.remove(2).kind,
        };
        Ok(())
    }

    /// Marks `vars(object)` in places that only look at the dict, and do not keep it.
    /// Python gives the dict of the object itself, but here it is a new one.
    fn mark_vars(&self, expr: &mut Expr) {
        if let ExprKind::Call { function, args, keywords } = &mut expr.kind {
            if function == "vars" && args.len() == 1 && keywords.is_empty() && self.is_builtin("vars") {
                *function = "vars@now".into();
            }
        }
    }

    /// Does that for the parts of an expression.
    fn mark_parts(&self, expr: &mut Expr) {
        const READERS: &[&str] = &["print", "len", "dict", "list", "tuple", "set", "sorted", "str", "repr", "bool", "ascii", "format", "enumerate", "max", "min", "any", "all"];
        match &mut expr.kind {
            ExprKind::Index { base, .. } => self.mark_vars(base),
            ExprKind::MethodCall { object, method, args, .. } => {
                if ["items", "keys", "values", "get", "copy"].contains(&method.as_str()) {
                    self.mark_vars(object);
                }
                if ["dumps", "dump", "join", "update", "pprint", "format_map"].contains(&method.as_str()) {
                    args.iter_mut().for_each(|arg| self.mark_vars(arg));
                }
            }
            ExprKind::Call { function, args, .. } if READERS.contains(&function.as_str()) && self.is_builtin(function) => {
                args.iter_mut().for_each(|arg| self.mark_vars(arg));
            }
            ExprKind::Compare { first, rest } => {
                self.mark_vars(first);
                rest.iter_mut().for_each(|(_, value)| self.mark_vars(value));
            }
            ExprKind::Contains { container, .. } => self.mark_vars(container),
            ExprKind::Binary { left, right, op: BinaryOp::BitOr } => {
                self.mark_vars(left);
                self.mark_vars(right);
            }
            ExprKind::FString(parts) => parts.iter_mut().for_each(|part| {
                if let FStringPart::Value { value, .. } = part {
                    self.mark_vars(value);
                }
            }),
            ExprKind::Dict(items) => items.iter_mut().for_each(|(key, _)| {
                if let ExprKind::Starred(dict) = &mut key.kind {
                    self.mark_vars(dict);
                }
            }),
            _ => {}
        }
        if let ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } | ExprKind::CallValue { args, .. } | ExprKind::List(args) | ExprKind::Tuple(args) | ExprKind::Set(args) = &mut expr.kind {
            for arg in args {
                if let ExprKind::Starred(value) = &mut arg.kind {
                    self.mark_vars(value);
                }
            }
        }
        if let ExprKind::Call { keywords, .. } | ExprKind::MethodCall { keywords, .. } | ExprKind::CallValue { keywords, .. } = &mut expr.kind {
            keywords.iter_mut().filter(|(name, _)| name == "**").for_each(|(_, dict)| self.mark_vars(dict));
        }
    }

    /// `object.name = value`, but with the object evaluated first.
    fn set_attribute(&self, object: Expr, name: String, value: Expr, pos: Pos) -> StmtKind {
        use ExprKind::{BigInteger, Bool, Bytes, Float, Integer, Name, None as Nothing, Str};
        let is_constant = matches!(value.kind, Integer(_) | BigInteger(_) | Float(_) | Str(_) | Bytes(_) | Bool(_) | Nothing);
        // Nothing can change what the name of a class, function or module means.
        if is_constant || matches!(&object.kind, Name(name) if !self.is_variable(name)) {
            return StmtKind::AssignAttribute { object, name, annotation: None, value };
        }
        // Whether the value cannot give the name another object.
        let is_stable = |name: &String| {
            let mut named = HashSet::new();
            named_names(&value, &mut named);
            matches!(value.kind, Name(_)) || !named.contains(name) && self.own.last().is_some_and(|own| own.contains(name))
        };
        let assign = |object| StmtKind::AssignAttribute { object, name, annotation: None, value: value.clone() };
        let steps = if matches!(&object.kind, Name(name) if is_stable(name)) {
            [StmtKind::Expr(object.clone()), assign(object)]
        } else {
            let hidden = format!("setattr@{}:{}", pos.line, pos.col);
            let variable = Expr { kind: Name(hidden.clone()), pos };
            let body = vec![Stmt { kind: assign(variable.clone()), pos }];
            // Nothing keeps the object after the statement, also if the value raises an error.
            let finally_body = vec![Stmt { kind: StmtKind::Delete(vec![variable]), pos }];
            [
                StmtKind::Assign { name: hidden, annotation: None, value: object },
                StmtKind::Try { body, handlers: Vec::new(), else_body: Vec::new(), finally_body },
            ]
        };
        let condition = Expr { kind: Bool(true), pos };
        StmtKind::If { condition, body: steps.map(|kind| Stmt { kind, pos }).into(), else_body: Vec::new() }
    }

    /// Replaces uses of builtins and operators that are written in Python, see
    /// `src/library/_builtins.py`.
    fn replace_builtin(&self, expr: &mut Expr) {
        if self.loader.units[self.unit].name == "_builtins" {
            return;
        }
        let pos = expr.pos;
        let is_builtin = |function: &str, name: &str| function == name && self.is_builtin(name);
        let call = |name: &str, args| {
            ExprKind::Call { function: format!("{name}{MODULE_MARK}_builtins"), args, keywords: Vec::new() }
        };
        let is_plain = |args: &[Expr]| !args.iter().any(|arg| matches!(arg.kind, ExprKind::Starred(_)));
        let is_list = |e: &Expr| matches!(e.kind, ExprKind::List(_) | ExprKind::Tuple(_));
        if let ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } | ExprKind::CallValue { args, .. } = &mut expr.kind {
            // `f(*[a, b])` is `f(a, b)`.
            if args.iter().any(|arg| matches!(&arg.kind, ExprKind::Starred(list) if is_list(list))) {
                *args = std::mem::take(args).into_iter().flat_map(|arg| match arg.kind {
                    ExprKind::Starred(list) if is_list(&list) => match list.kind {
                        ExprKind::List(items) | ExprKind::Tuple(items) => items,
                        _ => unreachable!("checked before"),
                    },
                    kind => vec![Expr { kind, pos: arg.pos }],
                }).collect();
            }
        }
        if let ExprKind::Call { function, args, keywords } = &mut expr.kind {
            let count = args.len();
            // Exceptions only have this if there is a note.
            let helper = match (function.as_str(), count) {
                ("hasattr", 2) => "_has_notes",
                ("getattr", 3) => "_notes_or",
                _ => "",
            };
            if !helper.is_empty() && self.is_builtin(function) && matches!(&args[1].kind, ExprKind::Str(name) if name == "__notes__") {
                args.remove(1);
                *function = format!("{helper}{MODULE_MARK}_builtins");
            }
            // For the objects that keep their attributes in a dict.
            let method = match function.as_str() {
                "setattr" if count == 3 => "_set_attribute",
                "vars" if count == 1 => "_vars",
                _ => "",
            };
            if !method.is_empty() && self.is_builtin(function) && self.has_namespaces() && keywords.is_empty() && is_plain(args) {
                let object = Box::new(args.remove(0));
                expr.kind = ExprKind::MethodCall { object, method: method.into(), args: std::mem::take(args), keywords: Vec::new() };
            }
        }
        // Where only one unpacked value is possible, what follows it joins it.
        let joins = match &expr.kind {
            ExprKind::Call { function, .. } => !["print", "zip", "max", "min"].iter().any(|name| is_builtin(function, name)),
            ExprKind::MethodCall { method, .. } => method != "format",
            _ => true,
        };
        if let (ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } | ExprKind::CallValue { args, .. }, true) = (&mut expr.kind, joins) {
            let first = args.iter().position(|arg| matches!(arg.kind, ExprKind::Starred(_)));
            if let Some(first) = first.filter(|first| first + 1 < args.len()) {
                let pos = args[first].pos;
                let all = Box::new(Expr { kind: ExprKind::Tuple(args.split_off(first)), pos });
                args.push(Expr { kind: ExprKind::Starred(all), pos });
            }
        }
        match &mut expr.kind {
            ExprKind::List(items) if !is_plain(items) => *expr = joined_list(std::mem::take(items), pos),
            ExprKind::Set(items) if !is_plain(items) => {
                expr.kind = ExprKind::SetOf(Box::new(joined_list(std::mem::take(items), pos)));
            }
            ExprKind::Tuple(items) if !is_plain(items) && !self.is_defined("tuple") => {
                let all = |value| ExprKind::Call { function: "tuple".into(), args: vec![value], keywords: Vec::new() };
                *expr = joined(std::mem::take(items), pos, ExprKind::Tuple, all);
            }
            ExprKind::Dict(items) if items.iter().any(|(key, _)| matches!(key.kind, ExprKind::Starred(_))) => {
                let mut parts: Vec<Expr> = Vec::new();
                let mut plain = false;
                for (key, value) in std::mem::take(items) {
                    if let ExprKind::Starred(dict) = key.kind {
                        parts.push(*dict);
                        plain = false;
                        continue;
                    }
                    match parts.last_mut() {
                        Some(Expr { kind: ExprKind::Dict(items), .. }) if plain => items.push((key, value)),
                        _ => parts.push(Expr { kind: ExprKind::Dict(vec![(key, value)]), pos }),
                    }
                    plain = true;
                }
                let first = parts.remove(0);
                expr.kind = match parts.is_empty() {
                    true => call("_copy_dict", vec![first]),
                    false => parts.into_iter().fold(first, |all, part| Expr { kind: call("_merge", vec![all, part]), pos }).kind,
                };
            }
            ExprKind::Call { function, args, keywords } if is_builtin(function, "zip") && keywords.is_empty() && matches!(&args[..], [Expr { kind: ExprKind::Starred(_), .. }]) => {
                let Some(Expr { kind: ExprKind::Starred(rows), .. }) = args.pop() else { unreachable!("checked before") };
                expr.kind = call("_zip_rows", vec![*rows]);
            }
            ExprKind::Call { function, args, keywords } if is_builtin(function, "zip") && matches!(&args[..], [Expr { kind: ExprKind::Starred(_), .. }]) && matches!(&keywords[..], [(name, _)] if name == "strict") => {
                let Some(Expr { kind: ExprKind::Starred(rows), .. }) = args.pop() else { unreachable!("checked before") };
                let strict = keywords.remove(0).1;
                expr.kind = call("_zip_rows_strict", vec![*rows, strict]);
            }
            ExprKind::Call { function, args, keywords } if is_builtin(function, "zip") && is_plain(args) && matches!(&keywords[..], [(name, _)] if name == "strict") => {
                match (args.len(), &keywords[0].1.kind) {
                    (0 | 1, _) | (_, ExprKind::Bool(false)) => keywords.clear(),
                    (2 | 3, _) => {
                        let name = if args.len() == 2 { "_zip_two" } else { "_zip_three" };
                        args.extend(keywords.pop().map(|(_, strict)| strict));
                        expr.kind = call(name, std::mem::take(args));
                    }
                    _ => {}
                }
            }
            ExprKind::Call { function, args, keywords } if is_builtin(function, "object") && args.is_empty() && keywords.is_empty() => {
                expr.kind = ExprKind::Call { function: format!("object{MODULE_MARK}_object"), args: Vec::new(), keywords: Vec::new() };
            }
            ExprKind::Call { function, args, keywords } if is_builtin(function, "iter") && keywords.is_empty() && args.len() == 2 && is_plain(args) => {
                expr.kind = call("_call_until", std::mem::take(args));
            }
            ExprKind::Call { function, args, keywords } if is_builtin(function, "map") && keywords.is_empty() && args.len() == 2 && is_plain(&args[..1]) && !is_plain(args) => {
                let Some(Expr { kind: ExprKind::Starred(rows), .. }) = args.pop() else { unreachable!("checked before") };
                args.push(Expr { kind: call("_zip_rows", vec![*rows]), pos });
                if let ExprKind::Name(name) = &args[0].kind {
                    if self.is_builtin(name) && rebinding::is_builtin(name) {
                        // Builtins only take unpacked arguments where they are called.
                        let at = args[0].pos;
                        let new = |kind| Expr { kind, pos: at };
                        let values = new(ExprKind::Starred(Box::new(new(ExprKind::Name("values".into())))));
                        let result = new(ExprKind::Call { function: name.clone(), args: vec![values], keywords: Vec::new() });
                        args[0].kind = ExprKind::Lambda(Box::new(FunctionDef {
                            name: "<lambda>".into(),
                            params: vec![Param { name: "values".into(), kind: ParamKind::Rest, annotation: None, default: None }],
                            body: vec![Stmt { kind: StmtKind::Return(Some(result)), pos: at }],
                            is_async: false,
                            decorators: Vec::new(),
                        }));
                    }
                }
                expr.kind = call("_map_rows", std::mem::take(args));
            }
            ExprKind::Call { function, args, keywords } if is_builtin(function, "dict") && !keywords.is_empty() && args.len() < 2 => {
                let text = |name| Expr { kind: ExprKind::Str(name), pos };
                let mut named: Option<Expr> = None;
                let mut plain = Vec::new();
                let join = |named: &mut Option<Expr>, part| {
                    *named = Some(match named.take() {
                        Some(before) => Expr { kind: call("_join_named", vec![before, part]), pos },
                        None => part,
                    });
                };
                for (name, value) in std::mem::take(keywords) {
                    if name != "**" {
                        plain.push((text(name), value));
                        continue;
                    }
                    if !plain.is_empty() {
                        join(&mut named, Expr { kind: ExprKind::Dict(std::mem::take(&mut plain)), pos });
                    }
                    join(&mut named, Expr { kind: call("_named", vec![value]), pos });
                }
                if !plain.is_empty() {
                    join(&mut named, Expr { kind: ExprKind::Dict(plain), pos });
                }
                let named = named.expect("there are keywords");
                expr.kind = match args.is_empty() {
                    true => named.kind,
                    false => {
                        let mut given = Expr { kind: ExprKind::Call { function: "dict".into(), args: std::mem::take(args), keywords: Vec::new() }, pos };
                        self.replace_builtin(&mut given);
                        call("_merge", vec![given, named])
                    }
                };
            }
            ExprKind::Call { function, args, keywords } if UNPACKING.iter().any(|(name, _)| is_builtin(function, name)) && !is_plain(args) => {
                let (_, new) = UNPACKING.iter().find(|(name, _)| name == function).expect("just checked");
                match new {
                    Some(new) if keywords.is_empty() => expr.kind = call(new, std::mem::take(args)),
                    _ => {
                        args.insert(0, Expr { kind: ExprKind::Str(function.clone()), pos });
                        *args = vec![Expr { kind: call("_only", std::mem::take(args)), pos }];
                        // Such as `sum(value, start=1)`.
                        self.replace_builtin(expr);
                    }
                }
            }
            ExprKind::Call { function, args, keywords }
                if ["max", "min"].iter().any(|name| is_builtin(function, name)) && args.len() == 1 && is_plain(args)
                    && keywords.iter().any(|(name, _)| name == "default") && keywords.iter().all(|(name, _)| name == "default" || name == "key") =>
            {
                if matches!(&args[0].kind, ExprKind::List(items) if items.is_empty()) && keywords.len() == 1 {
                    *expr = keywords.remove(0).1;
                    return;
                }
                let is_max = function == "max";
                // The order of the options does not matter for what they usually are.
                let by_key = keywords.iter().position(|(name, _)| name == "key").map(|at| keywords.remove(at).1).filter(|key| key.kind != ExprKind::None);
                args.extend(by_key);
                let name = match (is_max, args.len()) {
                    (true, 1) => "_largest_or",
                    (false, 1) => "_smallest_or",
                    (true, _) => "_largest_by_or",
                    (false, _) => "_smallest_by_or",
                };
                args.extend(keywords.pop().map(|(_, default)| default));
                expr.kind = call(name, std::mem::take(args));
            }
            ExprKind::Call { function, args, keywords } if ["max", "min"].iter().any(|name| is_builtin(function, name)) && !is_plain(args) => {
                let key = match &mut keywords[..] {
                    [] => None,
                    [(name, _)] if name == "key" => keywords.pop().map(|(_, key)| key).filter(|key| key.kind != ExprKind::None),
                    // Python does not allow a default with several values.
                    _ => return,
                };
                let mut values = std::mem::take(args);
                let values = match values.pop() {
                    Some(Expr { kind: ExprKind::Starred(all), .. }) if values.is_empty() => *all,
                    last => {
                        values.extend(last);
                        Expr { kind: ExprKind::List(values), pos }
                    }
                };
                expr.kind = match (function == "max", key) {
                    (true, None) => call("_largest", vec![values]),
                    (false, None) => call("_smallest", vec![values]),
                    (true, Some(key)) => call("_largest_by", vec![values, key]),
                    (false, Some(key)) => call("_smallest_by", vec![values, key]),
                };
            }
            ExprKind::Call { function, args, keywords } if is_builtin(function, "sum") && is_plain(args) => {
                let start = match (&args[..], &mut keywords[..]) {
                    ([_, _], []) => args.pop(),
                    ([_], [(name, _)]) if name == "start" => keywords.pop().map(|(_, start)| start),
                    _ => None,
                };
                if let Some(start) = start {
                    let items = args.remove(0);
                    expr.kind = match &start.kind {
                        ExprKind::List(new) if new.is_empty() => call("_join", vec![items]),
                        _ => call("_sum", vec![items, start]),
                    };
                }
            }
            ExprKind::Contains { item, container, negated } => {
                let ExprKind::Call { function, args, keywords } = &mut container.kind else { return };
                if !is_builtin(function, "range") || !keywords.is_empty() || !is_plain(args) || !(1..=3).contains(&args.len()) {
                    return;
                }
                let number = |n| Expr { kind: ExprKind::Integer(n), pos };
                let mut bounds = std::mem::take(args);
                if bounds.len() == 1 {
                    bounds.insert(0, number(0));
                }
                if bounds.len() == 2 {
                    bounds.push(number(1));
                }
                bounds.insert(0, std::mem::replace(&mut **item, number(0)));
                let found = call("_in_range", bounds);
                expr.kind = match negated {
                    true => ExprKind::Unary { op: UnaryOp::Not, operand: Box::new(Expr { kind: found, pos }) },
                    false => found,
                };
            }
            ExprKind::Binary { left, op: BinaryOp::Pow, right } => {
                let is_number = |e: &Expr| matches!(e.kind, ExprKind::Integer(_) | ExprKind::BigInteger(_) | ExprKind::Float(_));
                if matches!(&right.kind, ExprKind::Unary { op: UnaryOp::Neg, operand } if !is_number(operand)) {
                    let none = || Expr { kind: ExprKind::None, pos };
                    let args = vec![std::mem::replace(&mut **left, none()), std::mem::replace(&mut **right, none())];
                    expr.kind = call("_power", args);
                }
            }
            _ => {}
        }
    }

    fn expr(&mut self, expr: &mut Expr) -> Result<()> {
        let pos = expr.pos;
        self.computed_attribute(expr)?;
        self.mark_parts(expr);
        self.asked_attribute(expr)?;
        match self.named_attribute(expr)? {
            Some((_, _, Some(_))) => return err(pos, "setattr() is only supported as a statement of its own"),
            Some((object, name, None)) => expr.kind = ExprKind::Attribute { object: Box::new(object), name },
            None => self.replace_builtin(expr),
        }
        match &mut expr.kind {
            ExprKind::Integer(_) | ExprKind::BigInteger(_) | ExprKind::Float(_) | ExprKind::Imaginary(_) | ExprKind::Str(_) | ExprKind::Bytes(_) | ExprKind::Bool(_) | ExprKind::None => {}
            ExprKind::Name(name) if name == "__name__" && self.unit != 0 && !self.is_defined(name) => {
                expr.kind = ExprKind::Str(self.loader.units[self.unit].name.clone());
            }
            ExprKind::Name(name) if name == "__main_folder__" && self.loader.units[self.unit].library => {
                let path = PathBuf::from(&self.loader.sources.file(0).path);
                let whole = std::path::absolute(&path).unwrap_or(path);
                expr.kind = ExprKind::Str(whole.parent().map_or(String::new(), |folder| folder.to_string_lossy().into_owned()));
            }
            ExprKind::Name(name) if name == "__module_names__" && self.loader.units[self.unit].library => {
                let names = self.loader.units.iter().map(|unit| &unit.name).filter(|name| !name.is_empty());
                expr.kind = ExprKind::List(names.map(|name| Expr { kind: ExprKind::Str(name.clone()), pos }).collect());
            }
            ExprKind::Name(name) if name == "__file__" && !self.is_defined(name) => {
                let path = PathBuf::from(&self.loader.sources.file(pos.file()).path);
                let whole = std::path::absolute(&path).unwrap_or(path);
                expr.kind = ExprKind::Str(whole.to_string_lossy().into_owned());
            }
            ExprKind::Name(name) => {
                self.name(name, pos)?;
                let is_builtin = name == "range" && !self.is_defined(name) && self.loader.units.iter().any(|unit| unit.name == "_range");
                if is_builtin && self.lookup(name, pos)?.is_none() {
                    *name = RANGE.into();
                }
            }
            ExprKind::Attribute { object, name } => match self.member(object, name, pos)? {
                Some(name) => {
                    expr.kind = match name.strip_prefix('\'') {
                        Some(text) => ExprKind::Str(text.into()),
                        None => ExprKind::Name(name),
                    }
                }
                None => self.expr(object)?,
            },
            ExprKind::Call { function, args, keywords } => {
                if function == "bytearray" && self.is_builtin(function) {
                    // The class gets bytes, whatever the program gives.
                    let call = ExprKind::Call { function: "bytes".into(), args: std::mem::take(args), keywords: std::mem::take(keywords) };
                    args.push(Expr { kind: call, pos });
                }
                self.name(function, pos)?;
                let asks = match function.as_str() {
                    "isinstance" | "issubclass" => args.len() == 2,
                    name => matching::ASKS.contains(&name),
                };
                if let (true, [value, class, ..]) = (asks, &mut args[..]) {
                    self.expr(value)?;
                    self.asks = true;
                    let done = self.expr(class);
                    self.asks = false;
                    return done;
                }
                if DICT_CLASSES.iter().any(|(class, before)| original(function) == Some(class) && args.len() <= *before) && !keywords.is_empty() {
                    // Counter(a=1) is Counter({"a": 1}).
                    let items = std::mem::take(keywords).into_iter();
                    let text = |name| Expr { kind: ExprKind::Str(name), pos };
                    if function.starts_with("defaultdict") && args.is_empty() {
                        args.push(Expr { kind: ExprKind::None, pos });
                    }
                    args.push(Expr { kind: ExprKind::Dict(items.map(|(name, value)| (text(name), value)).collect()), pos });
                }
                self.choose_variant(function, args, keywords, pos);
                self.choose_open(function, args, keywords);
                self.exprs(args)?;
                keywords.iter_mut().try_for_each(|(_, e)| self.expr(e))?;
                self.bind_builtin(function, args, keywords, pos);
                if made_classes::is_method(function, args) {
                    expr.kind = made_classes::method_call(function, std::mem::take(args), std::mem::take(keywords));
                } else if let Some(kind) = self.replace_call(function, args, keywords, pos)? {
                    expr.kind = kind;
                }
            }
            ExprKind::MethodCall { object, method, args, keywords } => {
                let mut member = self.member(object, method, pos)?;
                if let Some(function) = &mut member {
                    self.choose_variant(function, args, keywords, pos);
                    self.choose_open(function, args, keywords);
                }
                self.exprs(args)?;
                keywords.iter_mut().try_for_each(|(_, e)| self.expr(e))?;
                match member {
                    Some(function) if made_classes::is_method(&function, args) => {
                        expr.kind = made_classes::method_call(&function, std::mem::take(args), std::mem::take(keywords));
                    }
                    Some(function) => {
                        self.bind_builtin(&function, args, keywords, pos);
                        let (args, keywords) = (std::mem::take(args), std::mem::take(keywords));
                        expr.kind = match self.replace_call(&function, &args, &keywords, pos)? {
                            Some(kind) => kind,
                            None => ExprKind::Call { function, args, keywords },
                        };
                    }
                    None => self.expr(object)?,
                }
            }
            ExprKind::CallValue { callee, args, keywords } => {
                self.expr(callee)?;
                self.exprs(args)?;
                keywords.iter_mut().try_for_each(|(_, e)| self.expr(e))?;
            }
            ExprKind::Named { name, value } => {
                self.bound_name(name, pos)?;
                self.expr(value)?;
            }
            ExprKind::Unary { operand: e, .. }
            | ExprKind::Starred(e)
            | ExprKind::SetOf(e)
            | ExprKind::YieldFrom(e)
            | ExprKind::Async(e) => self.expr(e)?,
            ExprKind::Await(e) => {
                self.expr(e)?;
                if let ExprKind::Call { function, args, keywords } = &mut e.kind {
                    if *function == format!("sleep{MODULE_MARK}asyncio") && args.len() == 1 && keywords.is_empty() && !matches!(args[0].kind, ExprKind::Starred(_)) {
                        *function = format!("_sleep{MODULE_MARK}asyncio");
                    }
                }
            }
            ExprKind::Yield(value) => value.iter_mut().try_for_each(|e| self.expr(e))?,
            ExprKind::Binary { left, right, .. }
            | ExprKind::Logical { left, right, .. }
            | ExprKind::Is { left, right, .. }
            | ExprKind::Contains { item: left, container: right, .. }
            | ExprKind::Index { base: left, index: right } => {
                self.expr(left)?;
                self.expr(right)?;
            }
            ExprKind::Compare { first, rest } => {
                self.expr(first)?;
                rest.iter_mut().try_for_each(|(_, e)| self.expr(e))?;
            }
            ExprKind::Conditional { condition, then_value, else_value } => {
                self.expr(condition)?;
                self.expr(then_value)?;
                self.expr(else_value)?;
            }
            ExprKind::Lambda(def) => self.function(def)?,
            ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Chain(items) | ExprKind::Set(items) => self.exprs(items)?,
            ExprKind::FString(parts) => self.format(parts)?,
            ExprKind::Dict(items) => {
                for (key, value) in items {
                    self.expr(key)?;
                    self.expr(value)?;
                }
            }
            ExprKind::Generator { element, clauses } => {
                let depth = self.scopes.len();
                let later = std::mem::replace(&mut self.later, true);
                self.clauses(clauses)?;
                self.expr(element)?;
                self.later = later;
                self.scopes.truncate(depth);
            }
            ExprKind::Comprehension { element, value, clauses } => {
                let depth = self.scopes.len();
                self.clauses(clauses)?;
                self.expr(element)?;
                value.iter_mut().try_for_each(|e| self.expr(e))?;
                self.scopes.truncate(depth);
            }
            ExprKind::Slice { base, lower, upper, step } => {
                self.expr(base)?;
                [lower, upper, step].into_iter().flatten().try_for_each(|e| self.expr(e))?;
            }
        }
        Ok(())
    }

    /// Leaves the scopes of the clauses for what is evaluated inside them.
    fn clauses(&mut self, clauses: &mut [Clause]) -> Result<()> {
        for clause in clauses {
            self.mark_vars(&mut clause.iterable);
            self.expr(&mut clause.iterable)?;
            let mut names = HashSet::new();
            target_names(&clause.target, &mut names);
            self.scopes.push(names.into_iter().map(|name| (name, Local::Variable)).collect());
            self.exprs(&mut clause.conditions)?;
        }
        Ok(())
    }

    fn format(&mut self, parts: &mut [FStringPart]) -> Result<()> {
        for part in parts {
            if let FStringPart::Value { value, spec, .. } = part {
                self.expr(value)?;
                self.format(spec)?;
            }
        }
        Ok(())
    }
}

/// A display with unpacked values, such as `[a, *b]`, as `[a] + [i for i in b]`.
fn joined(items: Vec<Expr>, pos: Pos, new: fn(Vec<Expr>) -> ExprKind, all: impl Fn(Expr) -> ExprKind) -> Expr {
    let mut parts: Vec<Expr> = Vec::new();
    let mut plain = Vec::new();
    for item in items {
        if let ExprKind::Starred(value) = item.kind {
            if let ExprKind::List(items) | ExprKind::Tuple(items) = value.kind {
                plain.extend(items);
                continue;
            }
            if !plain.is_empty() {
                parts.push(Expr { kind: new(std::mem::take(&mut plain)), pos });
            }
            parts.push(Expr { kind: all(*value), pos: item.pos });
        } else {
            plain.push(item);
        }
    }
    if !plain.is_empty() || parts.is_empty() {
        parts.push(Expr { kind: new(plain), pos });
    }
    let join = |left, right| Expr { kind: ExprKind::Binary { left: Box::new(left), op: BinaryOp::Add, right: Box::new(right) }, pos };
    parts.into_iter().reduce(join).expect("there is at least one")
}

pub(crate) fn joined_list(items: Vec<Expr>, pos: Pos) -> Expr {
    joined(items, pos, ExprKind::List, |value| {
        // No program can use this name.
        let name = || Expr { kind: ExprKind::Name(format!("item{MODULE_MARK}")), pos: value.pos };
        let (element, target) = (Box::new(name()), name());
        ExprKind::Comprehension { element, value: None, clauses: vec![Clause { target, iterable: value, conditions: Vec::new() }] }
    })
}
