//! Name resolution and type inference.
//!
//! Parameters have no declared types, so a function is compiled once per
//! combination of argument types it is called with: `add(1, 2)` and
//! `add("a", "b")` give two native functions. Such a copy is an [`Instance`].
//!
//! Recursive functions need their own return type while it is being inferred.
//! The analyzer therefore walks the whole program repeatedly. Types start as
//! `Unknown`, only ever change from `Unknown` to a known type, and are kept
//! between rounds, so the process reaches a fixed point. A last strict round
//! rejects whatever is still unknown and yields the typed tree.
//!
//! The type of `[]` is a list of `Unknown`. It is completed by later uses such
//! as `append`. Because several names can refer to the same list, that must
//! also reach the places the list came from: see [`Analyzer::refine`].

pub mod attributes;
mod bigint;
mod builtins;
mod bytes;
mod calls;
mod class_variables;
mod classes;
mod complex;
mod functions;
mod equality;
mod exceptions;
mod generators;
pub(crate) mod library;
mod matching;
mod mixed;
pub mod nested;
pub mod optional;
mod scopes;
mod sets;
mod metaclasses;
mod special;
mod supers;
mod text;
pub mod typed;

use crate::error::{err, plain, unversioned, qualified, with_module, CompileError, Pos, Result, BYTEARRAY, COPY_COLUMNS, MEMORYVIEW, LOCALS, MODULE_MARK, RANGE, SLICE, VERSION_MARK};
use crate::formats::WRITTEN;
use crate::made_classes;
use crate::named_tuples::TUPLE;
use crate::parser::ast::{self, BinaryOp, LogicalOp, UnaryOp};
use crate::parser::matching::MATCH;
use std::collections::{BTreeSet, HashMap, HashSet};
use calls::Given;
pub(crate) use classes::name_inner_classes;
use classes::ClassData;
pub use equality::Equality;
use functions::Callable;
use generators::viewed;
use scopes::label;
pub(crate) use scopes::local_classes;
use attributes::ATTRIBUTES;
use typed::*;

#[derive(Debug)]
pub struct Analysis {
    pub program: Program,
    /// Where each warning belongs.
    pub warnings: Vec<(Pos, String)>,
}

pub fn analyze(module: &ast::Module) -> Result<Analysis> {
    analyze_types(module).map_err(|mut error| {
        if error.message.contains("[...]") {
            error.message.push_str("; if containers hold others of the same kind without an end, an object can be used for them");
        }
        error
    })
}

/// Attributes that are not visible in the methods of a class: its name and that
/// of the attribute.
type Extra = BTreeSet<(String, String)>;

/// Code outside of a class can give its objects more attributes. Which class that
/// is only shows with the types, so the analysis then starts again.
fn analyze_types(module: &ast::Module) -> Result<Analysis> {
    let without = metaclasses::expand(module)?;
    let module = without.as_ref().unwrap_or(module);
    let plain_supers = supers::expand(module);
    let module = plain_supers.as_ref().unwrap_or(module);
    let mut shared = Vec::new();
    let separate = class_variables::expand(module, &mut shared);
    let module = separate.as_ref().unwrap_or(module);
    let mut extra = Extra::new();
    loop {
        let known = extra.len();
        let result = analyze_with(module, &mut extra);
        if extra.len() == known {
            shared.retain(|(pos, _)| pos.file() == 0);
            return result.map(|mut analysis| {
                analysis.warnings.extend(shared.into_iter().map(|(pos, text)| (pos, plain(&text))));
                analysis
            });
        }
    }
}

fn analyze_with(module: &ast::Module, extra: &mut Extra) -> Result<Analysis> {
    let nested = classes::with_nested_names(module);
    let module = nested.as_ref().unwrap_or(module);
    let special = special::expand(module, extra)?;
    let (module, descriptors) = special.as_ref().map_or((module, Vec::new()), |(module, descriptors)| (module, descriptors.clone()));
    let extended = exceptions::with_builtin_classes(module);
    let module = extended.as_ref().unwrap_or(module);
    let mut functions = HashMap::new();
    let mut module_names = HashSet::new();
    assigned_names(&module.body, &mut module_names);
    let mut definitions = Vec::new();
    scopes::definitions(&module.body, &mut definitions);
    let at_top: HashSet<&String> = module.body.iter().filter_map(|stmt| if let ast::StmtKind::FunctionDef(def) = &stmt.kind { Some(&def.name) } else { None }).collect();
    for (def, pos) in &definitions {
        if !def.decorators.is_empty() || !at_top.contains(&def.name) && !def.name.contains(VERSION_MARK) {
            // The name is a variable for what the decorators return. In a loop, each
            // function has its own defaults.
            module_names.insert(def.name.clone());
            continue;
        }
        if module_names.contains(&def.name) {
            return err(*pos, format!("'{}' is used both as a function and as a variable", def.name));
        }
        if functions.insert(def.name.clone(), Source::new(def, *pos)?).is_some() {
            return err(*pos, format!("function '{}' is defined twice", def.name));
        }
    }
    typed::JSON_EXTRAS.set(&[]);
    typed::USES_JSON.set(functions.contains_key(&format!("loads{MODULE_MARK}json")));
    let (classes, fields) = classes::collect(module, &mut functions, &mut module_names, extra)?;
    let scopes::Scan { module_cells, classes: local_classes, shared, failed } = scopes::scan(module, &mut functions, extra)?;
    if let Some(error) = failed {
        // If there is a variable that can be kept in an object, the analysis starts again.
        extra.extend(shared.into_iter().map(|(function, name)| (format!("{}{function}", special::SHARED), name)));
        return Err(error);
    }
    for (key, name) in extra.iter() {
        if functions.get(key).is_some_and(|source| source.parent.is_empty()) {
            module_names.insert(functions::attribute_variable(key, name, ""));
        }
    }
    let before = extra.len();
    for (name, class) in &local_classes {
        extra.extend(class.captures.iter().map(|capture| (name.clone(), capture.hidden())));
    }
    if extra.len() > before {
        return err(Pos::default(), "more attributes were found");
    }
    for source in functions.values() {
        for name in &source.globals {
            if functions.contains_key(name) || classes.iter().any(|c| c.info.0.name == *name) {
                return err(source.pos, format!("cannot rebind function '{name}' with 'global'"));
            }
            module_names.insert(name.clone());
        }
    }

    // Defaults are evaluated once, where the function is defined.
    for (name, source) in functions.iter().filter(|(name, _)| !name.contains('@')) {
        for param in source.def.params.iter().filter(|p| p.default.as_ref().is_some_and(|d| !calls::is_constant(d))) {
            module_names.insert(calls::default_name(name, param));
        }
    }

    let known = extra.len();
    let (mut deleted_globals, mut deleted_cells) = (HashSet::new(), HashSet::new());
    if attributes::deletes(&module.body) {
        // Attributes of functions are variables.
        for (key, name) in extra.iter() {
            let Some(source) = functions.get(key) else { continue };
            let variable = functions::attribute_variable(key, name, &source.parent);
            deleted_cells.extend(source.captures.iter().filter(|capture| capture.name == variable).map(scopes::Capture::hidden));
            deleted_cells.insert(format!("{variable}@{}", source.parent));
            deleted_globals.insert(variable);
        }
    }
    for source in functions.values() {
        let mut deleted = HashSet::new();
        deleted_names(&source.def.body, &mut deleted);
        deleted_globals.extend(deleted.intersection(&source.globals).cloned());
        let captures = source.captures.iter().filter(|c| deleted.contains(&c.visible) && source.nonlocals.contains(&c.visible));
        deleted_cells.extend(captures.map(scopes::Capture::hidden));
    }

    let mut assigned = HashSet::new();
    classes::attribute_targets(&module.body, &|_| false, &mut assigned);
    if attributes::is_used(&module.body, &["setattr"]) {
        attributes::possible_names(&module.body, &mut assigned);
    }

    let mut analyzer = Analyzer {
        module,
        descriptors,
        param_names: Default::default(),
        asks: false,
        extra,
        callee_parent: None,
        local_classes,
        assigned_attributes: assigned,
        functions,
        deleted_globals,
        deleted_cells,
        module_names,
        classes,
        fields,
        hooks: HashMap::new(),
        meetings: equality::Meetings::default(),
        globals: Vec::new(),
        instances: vec![Instance { name: "<module>".into(), ..Instance::default() }],
        changed: true,
        contradiction: None,
        postponed: None,
        locks_dicts: false,
        function_stores: HashSet::new(),
        trying: 0,
        settled: false,
        fills: false,
        strict: false,
        keyword_types: HashMap::new(),
        module_cells,
        callables: Vec::new(),
        live: Vec::new(),
        uses_not_implemented: exceptions::any_statement(&module.body, &|stmt| {
            matches!(&stmt.kind, ast::StmtKind::Return(Some(value)) if exceptions::gives_not_implemented(value))
        }),
        exceptions: exceptions::Known::default(),
    };
    for (settled, fills) in [(false, false), (true, false), (true, true)] {
        (analyzer.settled, analyzer.fills, analyzer.changed) = (settled, fills, true);
        while analyzer.changed {
            (analyzer.changed, analyzer.postponed) = (false, None);
            analyzer.round(module)?;
        }
        if let Some(error) = analyzer.postponed.take() {
            return Err(error);
        }
    }
    if analyzer.extra.len() > known {
        return err(Pos::default(), "more attributes were found");
    }
    analyzer.find_live();
    analyzer.strict = true;
    analyzer.contradiction = None;
    // Specializations that turned out not to be needed stay empty.
    analyzer.instances.iter_mut().for_each(|instance| instance.body = None);
    analyzer.round(module)?;
    if let Some(error) = analyzer.contradiction.take() {
        return Err(error);
    }

    let mut warnings = Vec::new();
    for (def, pos) in &definitions {
        if analyzer.functions.contains_key(&def.name) {
            if !analyzer.instances.iter().any(|i| i.name == def.name) {
                let text = format!("function '{}' is never called, so it was not type-checked or compiled", def.name);
                warnings.push((*pos, text));
            }
        }
    }
    warnings.extend(analyzer.class_warnings());
    warnings.extend(analyzer.nested_warnings());
    // It is normal to use only a part of an imported module.
    warnings.retain(|(pos, _)| pos.file() == 0);
    warnings.iter_mut().for_each(|(_, text)| *text = plain(text));
    let values = analyzer.function_values();
    let places = analyzer.places();
    let classes = analyzer.class_layouts();
    let about: Vec<(FunctionKind, String)> = analyzer.instances.iter().map(|i| analyzer.about(&i.name)).collect();
    let captures: Vec<usize> =
        analyzer.instances.iter().map(|i| analyzer.functions.get(&i.name).map_or(0, |f| f.captures.len())).collect();
    let used: HashSet<&str> = analyzer.instances.iter().map(|i| &i.name[..]).collect();
    let catches = analyzer.asks || exceptions::catches(module, &used);
    let functions = analyzer
        .instances
        .into_iter()
        .zip(captures)
        .zip(about)
        .map(|((i, captures), (kind, description))| Function {
            name: label(&i.name).to_string(),
            kind,
            description,
            library: analyzer.functions.get(&i.name).is_some_and(|f| f.pos.in_library() || f.def.params.first().is_some_and(|p| p.name.ends_with(WRITTEN))),
            params: i.args.len() + captures,
            captures,
            locals: i.locals,
            ret: i.ret,
            body: i.body.unwrap_or_default(),
        })
        .collect::<Vec<Function>>();
    // Closing a generator raises an exception in it.
    let catches = catches || analyzer.extra.iter().any(|(_, name)| name.starts_with(classes::LATE)) || functions.iter().any(|f| f.kind != FunctionKind::Plain);
    // So does the end of a program whose objects are finalized.
    let catches = catches || classes.iter().any(|class| class.hooks.iter().any(|(hook, _, _)| *hook >= typed::FREEING));
    let program = Program {
        functions,
        globals: analyzer.globals,
        order: {
            let mut names = Vec::new();
            names_in_order(&module.body, &mut names);
            names
        },
        classes,
        values,
        fields: analyzer.fields,
        catches,
        places,
        is_library: false,
        raised: analyzer.exceptions.raised.into_iter().flat_map(|(_, types)| types).collect(),
        locks_dicts: analyzer.locks_dicts,
        origins: analyzer.exceptions.origins,
    };
    Ok(Analysis { program, warnings })
}

/// Collects every name that a list of statements assigns or deletes.
pub(crate) fn assigned_names(body: &[ast::Stmt], names: &mut HashSet<String>) {
    for stmt in body {
        match &stmt.kind {
            ast::StmtKind::Assign { name, .. } | ast::StmtKind::AugAssign { name, .. } => {
                names.insert(name.clone());
            }
            ast::StmtKind::Unpack { target, .. } | ast::StmtKind::For { target, .. } => target_names(target, names),
            ast::StmtKind::Delete(targets) => targets.iter().for_each(|target| target_names(target, names)),
            ast::StmtKind::With { target: Some(target), .. } => target_names(target, names),
            _ => {}
        }
        let (exprs, blocks) = stmt.parts();
        exprs.into_iter().for_each(|expr| named_names(expr, names));
        blocks.into_iter().for_each(|block| assigned_names(block, names));
    }
}

/// Collects the names that a target assigns.
pub(crate) fn target_names(target: &ast::Expr, names: &mut HashSet<String>) {
    match &target.kind {
        ast::ExprKind::Name(name) => {
            names.insert(name.clone());
        }
        ast::ExprKind::Tuple(targets) | ast::ExprKind::Chain(targets) => {
            targets.iter().for_each(|target| target_names(target, names));
        }
        ast::ExprKind::Starred(target) => target_names(target, names),
        _ => named_names(target, names),
    }
}

/// Collects the names that `:=` assigns in an expression.
pub(crate) fn named_names(expr: &ast::Expr, names: &mut HashSet<String>) {
    if let ast::ExprKind::Named { name, .. } = &expr.kind {
        names.insert(name.clone());
    }
    if let ast::ExprKind::Lambda(def) = &expr.kind {
        // Its body has its own variables.
        return def.params.iter().filter_map(|p| p.default.as_ref()).for_each(|default| named_names(default, names));
    }
    expr.children().into_iter().for_each(|child| named_names(child, names));
}

/// The names that statements assign, in the order of the first assignments.
fn names_in_order(body: &[ast::Stmt], out: &mut Vec<String>) {
    for stmt in body {
        let blocks = stmt.parts().1;
        let (mut names, mut inner) = (HashSet::new(), HashSet::new());
        assigned_names(std::slice::from_ref(stmt), &mut names);
        blocks.iter().for_each(|block| assigned_names(block, &mut inner));
        let mut own: Vec<String> = names.into_iter().filter(|name| !inner.contains(name)).collect();
        own.sort();
        out.extend(own);
        blocks.into_iter().for_each(|block| names_in_order(block, out));
    }
    let mut seen = HashSet::new();
    out.retain(|name| seen.insert(name.clone()));
}

/// Collects the names that statements delete.
fn deleted_names(body: &[ast::Stmt], names: &mut HashSet<String>) {
    for stmt in body {
        if let ast::StmtKind::Delete(targets) = &stmt.kind {
            for target in targets {
                if let ast::ExprKind::Name(name) = &target.kind {
                    names.insert(name.clone());
                }
            }
        }
        stmt.parts().1.into_iter().for_each(|block| deleted_names(block, names));
    }
}

/// Without what `body` may delete, these variables are assigned. What is known
/// about those that it assigns is dropped too.
fn without_deleted(mut flow: Flow, body: &[ast::Stmt]) -> Flow {
    if let Some(assigned) = &mut flow {
        let mut deleted = HashSet::new();
        deleted_names(body, &mut deleted);
        // Some variables have other names inside, such as `name@value`.
        assigned.retain(|name| !deleted.contains(name.split('@').next().unwrap_or(name)));
    }
    let mut names = HashSet::new();
    assigned_names(body, &mut names);
    optional::without_facts(&mut flow, &names);
    flow
}

/// Collects the names in `global` statements.
pub(crate) fn global_names(body: &[ast::Stmt], names: &mut HashSet<String>) {
    for stmt in body {
        match &stmt.kind {
            ast::StmtKind::Global(list) => names.extend(list.iter().cloned()),
            ast::StmtKind::If { body, else_body, .. }
            | ast::StmtKind::While { body, else_body, .. }
            | ast::StmtKind::For { body, else_body, .. } => {
                global_names(body, names);
                global_names(else_body, names);
            }
            ast::StmtKind::Try { .. } | ast::StmtKind::With { .. } => {
                stmt.parts().1.into_iter().for_each(|block| global_names(block, names));
            }
            _ => {}
        }
    }
}

/// A source function with its scope information.
struct Source<'a> {
    def: &'a ast::FunctionDef,
    kind: FunctionKind,
    pos: Pos,
    locals: HashSet<String>,
    globals: HashSet<String>,
    nonlocals: HashSet<String>,
    /// The class whose body defines it, by number.
    class: Option<usize>,
    /// Whether the first parameter always gets an object, or the class, that
    /// calls do not mention.
    bound: bool,
    // The rest is filled in by `scopes::scan`.
    /// The function around this one; empty for the module.
    parent: String,
    /// What is passed to it after the arguments.
    captures: Vec<scopes::Capture>,
    /// For a method of a class in a function, what it uses of the functions
    /// around the class. The object has it in hidden attributes.
    attributes: Vec<scopes::Capture>,
    /// Nested functions of functions around this one that it uses, by name.
    outer: HashMap<String, String>,
    /// Its variables that nested functions use while they can still change.
    cells: HashSet<String>,
}

/// The error for a loop over a value of a type `{}`.
const NOT_ITERABLE: &str = "'{}' object is not iterable";

/// The last line of some statements, as far as it can be seen.
fn last_line(body: &[ast::Stmt]) -> u32 {
    fn within(e: &ast::Expr) -> u32 {
        e.children().into_iter().map(within).fold(e.pos.line, u32::max)
    }
    let lines = body.iter().map(|stmt| {
        let inner = match &stmt.kind {
            ast::StmtKind::FunctionDef(def) => last_line(&def.body),
            ast::StmtKind::ClassDef(def) => last_line(&def.body),
            _ => stmt.parts().1.into_iter().map(|block| last_line(block)).max().unwrap_or(0),
        };
        stmt.parts().0.into_iter().map(within).fold(stmt.pos.line.max(inner), u32::max)
    });
    lines.max().unwrap_or(0)
}

impl Analyzer<'_> {
    /// Where the functions of the program are, if it wants to know that.
    fn places(&self) -> Vec<(u32, u32, String)> {
        if !self.exceptions.wants_functions {
            return Vec::new();
        }
        let own = self.functions.values().filter(|source| !source.pos.in_library() && source.pos.line != 0);
        let mut places: Vec<_> = own.map(|source| {
            let name = plain(label(&source.def.name));
            (source.pos.line, last_line(&source.def.body), name.rsplit('.').next().unwrap_or_default().to_string())
        }).collect();
        places.sort();
        places
    }
}

impl<'a> Source<'a> {
    fn new(def: &'a ast::FunctionDef, pos: Pos) -> Result<Self> {
        let kind = match (def.is_async, def.yields()) {
            (true, true) => {
                fn with_value(body: &[ast::Stmt]) -> Option<Pos> {
                    body.iter().find_map(|stmt| match &stmt.kind {
                        ast::StmtKind::Return(Some(_)) => Some(stmt.pos),
                        _ => stmt.parts().1.into_iter().find_map(with_value),
                    })
                }
                if let Some(pos) = def.find(|kind| matches!(kind, ast::ExprKind::YieldFrom(_))) {
                    return err(pos, "'yield from' inside an async function");
                }
                if let Some(pos) = with_value(&def.body) {
                    return err(pos, "'return' with value in async generator");
                }
                FunctionKind::AsyncGenerator
            }
            (true, false) => FunctionKind::Async,
            (false, true) => FunctionKind::Generator,
            (false, false) => FunctionKind::Plain,
        };
        let mut globals = HashSet::new();
        global_names(&def.body, &mut globals);
        if let Some(name) = def.params.iter().map(|p| &p.name).find(|p| globals.contains(*p)) {
            return err(pos, format!("'{name}' is both a parameter and global"));
        }
        let mut locals = def.params.iter().map(|p| p.name.clone()).collect();
        assigned_names(&def.body, &mut locals);
        let mut nested = Vec::new();
        scopes::definitions(&def.body, &mut nested);
        locals.extend(nested.iter().map(|(def, _)| def.name.clone()));
        let mut nonlocals = HashSet::new();
        scopes::nonlocal_names(&def.body, false, &mut nonlocals);
        if let Some(name) = nonlocals.iter().find(|n| globals.contains(*n) || def.params.iter().any(|p| p.name == **n)) {
            return err(pos, format!("'{name}' cannot be 'nonlocal' and also a parameter or global"));
        }
        locals.retain(|name| !globals.contains(name) && !nonlocals.contains(name));
        Ok(Source {
            def,
            kind,
            pos,
            locals,
            globals,
            nonlocals,
            class: None,
            bound: false,
            parent: String::new(),
            captures: Vec::new(),
            attributes: Vec::new(),
            outer: HashMap::new(),
            cells: HashSet::new(),
        })
    }
}

#[derive(Default)]
struct Instance {
    /// The key of the function in [`Analyzer::functions`].
    name: String,
    /// If it captures variables, the instance of the function around it.
    parent: Option<usize>,
    /// The names in `**kwargs`, if they are known and the function passes them on.
    keywords: Option<Vec<String>>,
    /// Parameters that a new variable has replaced, see `replace_none`.
    renamed: HashSet<String>,
    /// Parameters that get a function in every call, never None.
    functions: Vec<usize>,
    args: Vec<Type>,
    /// The types that it was made for.
    given: Vec<Type>,
    /// The parameters, the captured variables, and all others.
    locals: Vec<Variable>,
    ret: Type,
    /// The result of the current round.
    body: Option<Vec<Stmt>>,
    visited: bool,
    /// Whether the walk of the body has found a way to return.
    returned: bool,
    /// Whether calls always end with an exception.
    never_returns: bool,
    /// Whether it can return `NotImplemented`.
    declines: bool,
}

impl Default for Type {
    fn default() -> Self {
        Type::Unknown
    }
}

struct Analyzer<'a> {
    /// Whether `hasattr` and the like made functions that catch errors.
    asks: bool,
    /// Methods are called `Class.method`. The keys of nested and decorated
    /// functions, lambdas and helpers contain an `@`.
    functions: HashMap<String, Source<'a>>,
    classes: Vec<ClassData<'a>>,
    fields: Vec<FieldInfo>,
    module: &'a ast::Module,
    /// The class variables that are descriptors, see [`special`].
    descriptors: special::Descriptors,
    /// The names of attributes that calls pass for parameters, see [`attributes`].
    param_names: std::cell::RefCell<HashMap<(usize, usize), attributes::Names>>,
    /// The functions for [`HOOKS`], by class and position.
    hooks: HashMap<(usize, usize), usize>,
    /// What `__eq__` is asked for inside containers.
    meetings: equality::Meetings,
    /// The attributes that only code outside of a class assigns.
    extra: &'a mut Extra,
    /// The function around the one whose arguments are being matched.
    callee_parent: Option<usize>,
    /// The classes that functions define, by name.
    local_classes: HashMap<String, scopes::LocalClass>,
    /// All attributes that the program assigns in any way.
    assigned_attributes: HashSet<String>,
    /// Every name the module assigns, directly or through `global`. Class
    /// variables are called `Class.variable`.
    module_names: HashSet<String>,
    /// Module variables that some function deletes, so that no code can be sure
    /// that they are assigned.
    deleted_globals: HashSet<String>,
    /// The same for variables of functions, with the names that nested functions
    /// give them.
    deleted_cells: HashSet<String>,
    /// The module variables that functions were found to use.
    globals: Vec<Variable>,
    /// `instances[0]` is the module itself. Indexes are stable across rounds.
    instances: Vec<Instance>,
    changed: bool,
    /// A use of a value from JSON that does not fit, see [`Analyzer::refine`].
    contradiction: Option<CompileError>,
    /// The first error of this round. It only counts if the types are all known.
    postponed: Option<CompileError>,
    /// See [`Program::locks_dicts`].
    locks_dicts: bool,
    /// Where functions get attributes: the function, the name and the statement.
    function_stores: HashSet<(String, String, Pos)>,
    /// How many errors around the current statement would be caught, because other code
    /// is used then.
    trying: usize,
    /// Whether the types of all arguments that occur are known. What can then
    /// still be empty everywhere gets some type.
    settled: bool,
    /// Whether that also goes for the containers that functions get.
    fills: bool,
    strict: bool,
    /// The type of the values that each function gets in `**kwargs`.
    keyword_types: HashMap<String, Type>,
    /// Variables of comprehensions in the module that need cells.
    module_cells: HashSet<String>,
    /// The functions that are used as values. Indexes are stable.
    callables: Vec<Callable>,
    /// Which instances the finished program needs. Set before the last round.
    live: Vec<bool>,
    /// Whether the program contains `return NotImplemented`.
    uses_not_implemented: bool,
    exceptions: exceptions::Known,
}

/// The variables certainly assigned at a program point; `None` if the point is
/// unreachable. An entry `name?` says that the variable is not None, and one with
/// types after it that the variable has one of those, see [`mixed`].
type Flow = Option<HashSet<String>>;

fn join(a: Flow, b: Flow) -> Flow {
    match (a, b) {
        (Some(a), Some(b)) => {
            let mut joined = a.intersection(&b).cloned().collect();
            mixed::join_types(&a, &b, &mut joined);
            Some(joined)
        }
        (a, b) => a.or(b),
    }
}

/// State for the function body being walked.
#[derive(Default)]
struct Context {
    instance: usize,
    flow: Flow,
    /// For each enclosing loop, whether a `break` was seen.
    breaks: Vec<bool>,
    /// Functions whose `def` has run. Only tracked for the module.
    defined: HashSet<String>,
    /// The number of enclosing `except` blocks.
    handlers: u32,
    /// The loop variables of enclosing comprehensions, with the names of the
    /// local variables that hold them.
    scopes: Vec<(String, String)>,
    /// Whether the current statement always runs, and only once, if the
    /// function does not return earlier.
    straight: bool,
    /// Variables of this function that function values already use.
    captured: HashSet<String>,
}

impl Context {
    /// The variable that a name in the source refers to.
    fn scoped<'n>(&'n self, name: &'n str) -> &'n str {
        self.scopes.iter().rev().find(|(n, _)| n == name).map_or(name, |(_, hidden)| hidden)
    }
}

/// The dict of `dict.items()` and the like, and otherwise the value itself.
fn behind_view(expr: &ast::Expr) -> &ast::Expr {
    match &expr.kind {
        ast::ExprKind::MethodCall { object, method, args, .. } if args.is_empty() && matches!(&method[..], "items" | "keys" | "values") => object,
        _ => expr,
    }
}

/// Whether this is a list that `tuple_to_list` made of an empty tuple, or a
/// copy. Its items then have no type any more.
fn forget_items(list: &mut Expr) -> bool {
    let is_empty = match &mut list.kind {
        ExprKind::Method { method: Method::ListCopy, object, .. } => forget_items(object),
        ExprKind::List(items) => items.is_empty() && list.ty == Type::Int.list(),
        _ => false,
    };
    if is_empty {
        list.ty = Type::Unknown.list();
    }
    is_empty
}

impl<'a> Analyzer<'a> {
    fn round(&mut self, module: &ast::Module) -> Result<()> {
        for instance in &mut self.instances {
            instance.visited = false;
        }
        self.forget_keys();
        self.forget_meetings();
        self.body(0, &module.body)?;
        self.class_hooks()?;
        self.equality_hooks();
        Ok(())
    }

    fn body(&mut self, instance: usize, body: &[ast::Stmt]) -> Result<()> {
        self.instances[instance].visited = true;
        self.instances[instance].returned = false;
        self.share_types(instance)?;
        self.start_generator(instance);
        let params = self.instances[instance].args.len();
        let mut assigned: HashSet<String> =
            self.instances[instance].locals[..params].iter().map(|v| v.name.clone()).collect();
        assigned.retain(|name| !self.deleted_cells.contains(&format!("{name}@{}", self.owner_key(instance))));
        for i in &self.instances[instance].functions {
            let name = &self.instances[instance].locals[*i].name;
            if assigned.contains(name) {
                assigned.insert(optional::fact(name));
            }
        }
        let mut scopes = Vec::new();
        if instance != 0 {
            for capture in self.functions[self.instances[instance].name.as_str()].captures.iter().filter(|c| !c.default) {
                scopes.push((capture.visible.clone(), capture.hidden()));
                if !capture.cell {
                    assigned.insert(capture.hidden());
                }
            }
        }
        let mut cx = Context {
            instance,
            flow: Some(assigned),
            breaks: Vec::new(),
            defined: HashSet::new(),
            handlers: 0,
            scopes,
            straight: instance != 0,
            captured: HashSet::new(),
        };
        let mut typed = Vec::new();
        self.load_attributes(&mut cx, &mut typed)?;
        typed.extend(self.block(&mut cx, body)?);
        if cx.flow.is_some() {
            // Control can reach the end, which returns None.
            self.returns(&cx, Type::None, Pos::default())?;
        }
        self.share_types(instance)?;
        self.finish_generator(instance);
        let never_returns = !self.instances[instance].returned;
        self.changed |= never_returns != self.instances[instance].never_returns;
        self.instances[instance].never_returns = never_returns;
        if never_returns {
            // Callers need some type for the result. If the runtime calls the
            // method, WebAssembly insists on the one that it expects.
            let instance = &mut self.instances[instance];
            let name = instance.name.rsplit('.').next().unwrap_or_default();
            let ret = HOOKS.iter().find(|(hook, _)| *hook == name).map_or(Type::None, |(_, ret)| *ret);
            self.changed |= instance.ret != ret;
            instance.ret = ret;
        }
        // The types of parameters can have been widened, see `specialize`.
        let instance = &mut self.instances[instance];
        for (arg, local) in instance.args.iter_mut().zip(&instance.locals) {
            *arg = local.ty;
        }
        instance.body = Some(typed);
        Ok(())
    }

    fn returns(&mut self, cx: &Context, ty: Type, pos: Pos) -> Result<()> {
        let known = self.result_type(cx.instance);
        let whole = self.whole_type(cx.instance, ty);
        let instance = &mut self.instances[cx.instance];
        if instance.never_returns && !instance.returned {
            // So it seemed in the last round, which gave it a type just in case.
            instance.ret = Type::Unknown;
        }
        let Some(merged) = instance.ret.mix(whole) else {
            return err(pos, format!("'{}' returns {ty} here but {known} elsewhere", label(&instance.name)));
        };
        self.changed |= merged != instance.ret;
        instance.ret = merged;
        instance.returned = true;
        Ok(())
    }

    // ---- Variables ----

    fn is_local(&self, cx: &Context, name: &str) -> bool {
        cx.instance != 0 && self.functions[self.instances[cx.instance].name.as_str()].locals.contains(name)
    }

    /// Finds a variable, creating it on first sight. `None` if no such name.
    fn resolve(&mut self, cx: &Context, name: &str) -> Option<VarRef> {
        let name = cx.scoped(name);
        let mut new = Variable { name: name.to_string(), ty: Type::Unknown, needs_flag: false, cell: false };
        let local = name.contains('@') || self.is_local(cx, name);
        if !local {
            if !self.module_names.contains(name) {
                return None;
            }
            if let Some(index) = self.globals.iter().position(|v| v.name == name) {
                return Some(VarRef::Global(index));
            }
            if cx.instance != 0 {
                // The module may have treated the name as its own local so
                // far; `changed` makes the next round see it as shared.
                self.globals.push(new);
                self.changed = true;
                return Some(VarRef::Global(self.globals.len() - 1));
            }
        }
        new.cell = self.is_cell(cx.instance, name);
        let locals = &mut self.instances[cx.instance].locals;
        Some(VarRef::Local(locals.iter().position(|v| v.name == name).unwrap_or_else(|| {
            locals.push(new);
            locals.len() - 1
        })))
    }

    /// What nested functions call a variable of this function, or this one a
    /// variable of a function around it.
    fn hidden_cell(&self, cx: &Context, name: &str) -> String {
        let scoped = cx.scoped(name);
        if scoped != name { scoped.to_string() } else { format!("{name}@{}", self.owner_key(cx.instance)) }
    }

    /// Whether a name is a variable, without creating it.
    fn resolve_only(&self, cx: &Context, name: &str) -> bool {
        let name = cx.scoped(name);
        name.contains('@') || self.is_local(cx, name) || self.module_names.contains(name)
            || cx.instance != 0 && self.functions[self.instances[cx.instance].name.as_str()].captures.iter().any(|c| c.visible == name)
    }

    fn variable_type(&mut self, cx: &Context, var: VarRef) -> Type {
        self.variable(cx, var).ty
    }

    fn variable(&mut self, cx: &Context, var: VarRef) -> &mut Variable {
        match var {
            VarRef::Local(index) => &mut self.instances[cx.instance].locals[index],
            VarRef::Global(index) => &mut self.globals[index],
        }
    }

    fn assign(&mut self, cx: &mut Context, name: &str, ty: Type, pos: Pos) -> Result<VarRef> {
        if self.functions.contains_key(name) && !self.is_local(cx, name) {
            return err(pos, format!("cannot assign to function '{name}'"));
        }
        let var = self.resolve(cx, name).expect("assigned names were collected");
        let variable = self.variable(cx, var);
        if let Some(merged) = variable.ty.mix(ty) {
            let changed = merged != variable.ty;
            variable.ty = merged;
            self.changed |= changed;
        } else {
            return err(pos, format!("cannot assign {ty} to '{name}', which is {}", variable.ty));
        }
        let certain = if self.is_local(cx, name) || cx.scoped(name) != name {
            !self.deleted_cells.contains(&self.hidden_cell(cx, name))
        } else {
            !self.deleted_globals.contains(name)
        };
        if let Some(assigned) = cx.flow.as_mut().filter(|_| certain) {
            let name = cx.scopes.iter().rev().find(|(n, _)| n == name).map_or(name, |(_, hidden)| hidden);
            assigned.insert(name.to_string());
        }
        self.note(cx, name, ty);
        Ok(var)
    }

    /// Whether a chain of comparisons can call methods of the program, so that each needs a
    /// step of its own.
    fn chains_objects(&mut self, cx: &mut Context, first: &ast::Expr, rest: &[(ast::CompareOp, ast::Expr)]) -> Result<bool> {
        for part in std::iter::once(first).chain(rest.iter().map(|(_, part)| part)) {
            let ty = self.type_of(cx, part)?;
            if ty.members().into_iter().chain([ty.some()]).any(|ty| matches!(ty, Type::Class(class) if !self.classes[class.0.id].pos.in_library())) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Assigns the value of an expression.
    fn assign_value(&mut self, cx: &mut Context, name: &str, value: &mut Expr, pos: Pos) -> Result<VarRef> {
        let is_certain = self.is_certain(cx, value);
        let var = self.assign(cx, name, value.ty, pos)?;
        if is_certain {
            self.note_certain(cx, name);
        }
        let ty = self.variable(cx, var).ty;
        self.refine(cx, value, ty);
        Ok(var)
    }

    /// Completes the list type of an expression with `ty`, which must be the
    /// result of merging it with another type, and passes the new knowledge on
    /// to wherever the list comes from.
    fn refine(&mut self, cx: &Context, expr: &mut Expr, ty: Type) {
        // An object can be used where a more general type is expected. Only the
        // contents of containers must have exactly the type expected.
        if expr.ty == Type::None || expr.ty.is_nullable() {
            return;
        }
        // A value that is not None can be used where None is allowed.
        let ty = match (expr.ty, ty) {
            (Type::Optional(_), ty) => ty,
            (_, Type::None) => return,
            _ => ty.some(),
        };
        // The same goes for integers and big ones.
        if (expr.ty, ty) == (Type::Int, Type::Big) {
            return;
        }
        // Neither must a value itself have several types, unlike its contents.
        let ty = expr.ty.shaped(ty);
        if (expr.ty, ty) == (Type::Int, Type::Big) || ty == Type::Unknown {
            return;
        }
        // A contradiction is reported where the value is used.
        let Some(ty) = expr.ty.merge(ty) else { return };
        if expr.ty == ty || expr.ty == Type::Unknown {
            return;
        }
        if self.widen(cx, expr, ty) {
            return;
        }
        expr.ty = ty;
        match &mut expr.kind {
            ExprKind::Load { var, .. } => {
                let variable = self.variable(cx, *var);
                let merged = variable.ty.merge(ty).unwrap_or(variable.ty);
                let changed = merged != variable.ty;
                variable.ty = merged;
                self.changed |= changed;
            }
            ExprKind::Call { function, .. } if *function != 0 => {
                let instance = &mut self.instances[*function];
                let merged = instance.ret.merge(ty).unwrap_or(instance.ret);
                self.changed |= merged != instance.ret;
                instance.ret = merged;
            }
            ExprKind::Invoke { targets, .. } | ExprKind::CallValue { targets, .. } => {
                for (_, target) in targets {
                    let instance = &mut self.instances[target.function];
                    let merged = instance.ret.merge(ty).unwrap_or(instance.ret);
                    self.changed |= merged != instance.ret;
                    instance.ret = merged;
                }
            }
            ExprKind::Let { body, .. } => self.refine(cx, body, ty),
            ExprKind::Unwrap { value, .. } | ExprKind::Cast { value, .. } => {
                if value.ty.some() == Type::Json && matches!(ty, Type::Dict(key, _) if *key != Type::Str) {
                    let message = format!("a dict from JSON has strings as keys, but this is used as {ty}; copy it with a loop");
                    self.contradiction.get_or_insert(CompileError { pos: expr.pos, message });
                }
                self.refine(cx, value, ty)
            }
            ExprKind::Next { .. }
            | ExprKind::Send { .. }
            | ExprKind::Throw { .. }
            | ExprKind::Yield { .. }
            | ExprKind::Delegate(_)
            | ExprKind::Same(_)
            | ExprKind::Async { .. } => self.refine_step(cx, expr, ty),
            ExprKind::Keep { var, value } | ExprKind::Store { var, value } => {
                let variable = self.variable(cx, *var);
                variable.ty = variable.ty.merge(ty).unwrap_or(variable.ty);
                self.refine(cx, value, ty);
            }
            ExprKind::Attribute { field, defaults, .. } => {
                if let Some(field) = field {
                    let info = &mut self.fields[field.id];
                    let merged = info.ty.merge(ty).unwrap_or(info.ty);
                    self.changed |= merged != info.ty;
                    info.ty = merged;
                }
                for (_, value) in defaults {
                    self.refine(cx, value, ty);
                }
            }
            ExprKind::List(items) => {
                for item in items {
                    self.refine(cx, item, ty.item());
                }
            }
            ExprKind::Tuple(items) => {
                let Type::Tuple(types) = ty else { return };
                for (item, ty) in items.iter_mut().zip(types) {
                    self.refine(cx, item, *ty);
                }
            }
            ExprKind::TupleItem { base, index } => {
                let Type::Tuple(types) = base.ty else { return };
                let mut types = vec![Type::Unknown; types.len()];
                types[*index] = ty;
                self.refine(cx, base, Type::tuple(types));
            }
            ExprKind::TupleSlice { base, indexes } => {
                let (Type::Tuple(types), Type::Tuple(known)) = (base.ty, ty) else { return };
                let mut types = vec![Type::Unknown; types.len()];
                for (index, ty) in indexes.iter().zip(known) {
                    types[*index] = *ty;
                }
                self.refine(cx, base, Type::tuple(types));
            }
            ExprKind::Binary { left, op: BinaryOp::Add, right } if matches!(ty, Type::Tuple(_)) => {
                let (Type::Tuple(types), Type::Tuple(first)) = (ty, left.ty) else { return };
                let (first, second) = types.split_at(first.len());
                self.refine(cx, left, Type::tuple(first.to_vec()));
                self.refine(cx, right, Type::tuple(second.to_vec()));
            }
            ExprKind::Dict(items) => {
                for (_, value) in items {
                    self.refine(cx, value, ty.item());
                }
            }
            ExprKind::Comprehension { element, value, .. } => {
                self.refine(cx, value.as_mut().unwrap_or(element), ty.item());
            }
            ExprKind::Conditional { then_value: a, else_value: b, .. }
            | ExprKind::And(a, b)
            | ExprKind::Or(a, b)
            | ExprKind::Binary { left: a, op: BinaryOp::Add, right: b } => {
                self.refine(cx, a, ty);
                self.refine(cx, b, ty);
            }
            ExprKind::Binary { left, right, .. } => {
                let list = if matches!(left.ty, Type::List(_)) { left } else { right };
                self.refine(cx, list, ty);
            }
            ExprKind::Slice { base, .. } => self.refine(cx, base, ty),
            ExprKind::Index { base, .. } | ExprKind::Pop { list: base, .. } => self.refine_item(cx, base, ty),
            ExprKind::Method { method, object, args } => match method {
                // A frozenset can be made of a set.
                Method::SetCopy => self.refine(cx, object, object.ty.set_of(ty.item())),
                Method::ListToTuple => self.refine(cx, object, ty.item().list()),
                Method::ListsRow => self.refine(cx, object, ty.some().item().list().list()),
                Method::ListCopy | Method::DictCopy | Method::ListSorted | Method::ListSortedBy | Method::ListReversed => self.refine(cx, object, ty),
                Method::ListExtreme | Method::ListExtremeBy => self.refine(cx, object, ty.list()),
                Method::TupleIndex | Method::TupleToList => {
                    let item = if *method == Method::TupleIndex { ty } else { ty.item() };
                    let whole = match object.ty {
                        Type::Tuple(types) => Type::tuple(vec![item; types.len()]),
                        _ => item.row(),
                    };
                    self.refine(cx, object, whole);
                }
                Method::DictKeys => self.refine(cx, object, Type::dict(ty.item(), Type::Unknown)),
                Method::DictPopItem => {
                    if let Type::Tuple(&[key, value]) = ty {
                        self.refine(cx, object, Type::dict(key, value));
                    }
                }
                Method::DictValues => self.refine_item(cx, object, ty.item()),
                Method::TupleConcat => {
                    self.refine(cx, object, ty);
                    self.refine(cx, &mut args[0], ty);
                }
                Method::SetNew => self.refine(cx, object, ty.item().list()),
                Method::SetItems => self.refine(cx, object, object.ty.set_of(ty.item())),
                Method::SetPop => self.refine(cx, object, ty.set()),
                Method::SetCombine => {
                    self.refine(cx, object, ty);
                    self.refine_item(cx, &mut args[0], ty.item());
                }
                Method::DictGet | Method::DictPop | Method::DictPopOr | Method::DictSetDefault => {
                    // The result can be None although no value in the dict is.
                    let optional = matches!(object.ty.item(), Type::Optional(_));
                    self.refine_item(cx, object, if optional { ty } else { ty.some() });
                    if let [_, default] = &mut args[..] {
                        self.refine(cx, default, ty);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Refines a list or dict of which one item has the type `ty`.
    fn refine_item(&mut self, cx: &Context, container: &mut Expr, ty: Type) {
        match container.ty {
            Type::List(_) => self.refine(cx, container, ty.list()),
            Type::Dict(..) => self.refine(cx, container, Type::dict(Type::Unknown, ty)),
            Type::Set(_) | Type::Frozen(_) => self.refine(cx, container, container.ty.set_of(ty)),
            _ => {}
        }
    }

    /// Gives two expressions their common type.
    fn same_type(&mut self, cx: &Context, a: &mut Expr, b: &mut Expr, pos: Pos) -> Result<Type> {
        let Some(ty) = a.ty.mix(b.ty) else {
            return err(pos, format!("both branches must have the same type, found {} and {}", a.ty, b.ty));
        };
        self.refine(cx, a, ty);
        self.refine(cx, b, ty);
        Ok(ty)
    }

    fn load(&mut self, cx: &mut Context, name: &str, pos: Pos) -> Result<Expr> {
        let Some(var) = self.resolve(cx, name) else {
            if name == "__name__" {
                return Ok(Expr { kind: ExprKind::Str("__main__".into()), ty: Type::Str, pos });
            }
            if let Some(function) = self.named_function(cx, name, pos)? {
                return Ok(function);
            }
            if self.functions.contains_key(name) || BUILTINS.contains(&name) || SEQUENCE_BUILTINS.contains(&name) {
                return err(pos, format!("function '{name}' can only be called, not used as a value"));
            }
            return err(pos, format!("name '{name}' is not defined"));
        };
        let checked = cx.flow.as_ref().is_some_and(|assigned| !assigned.contains(cx.scoped(name)));
        let strict = self.strict;
        let variable = self.variable(cx, var);
        variable.needs_flag |= checked;
        let ty = variable.ty;
        if strict && ty == Type::Unknown {
            return err(pos, format!("cannot infer the type of '{name}'"));
        }
        let mut value = Expr { kind: ExprKind::Load { var, name: name.to_string(), checked }, ty, pos };
        if self.is_some(cx, var, name) {
            // The check only guards against errors in the compiler.
            self.some(&mut value, format!("TypeError: '{name}' is None"));
        }
        if let VarRef::Local(index) = var {
            if !self.instances[cx.instance].locals[index].cell && self.is_not_known_yet(cx, name) {
                return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
            }
            let ty = self.narrowed(cx, name, value.ty);
            if ty != value.ty && !self.instances[cx.instance].locals[index].cell {
                let message = Some(format!("TypeError: '{name}' is {{}}"));
                value = Expr { kind: ExprKind::Cast { value: Box::new(value), message }, ty, pos };
            }
        }
        Ok(value)
    }

    // ---- Statements ----

    fn block(&mut self, cx: &mut Context, body: &[ast::Stmt]) -> Result<Vec<Stmt>> {
        let mut out = Vec::new();
        for stmt in body {
            let unlikely = self.unlikely(cx, &stmt.parts().0);
            let before = unlikely.as_ref().map(|_| cx.flow.clone());
            self.trying += unlikely.is_some() as usize;
            let result = self.block_statement(cx, stmt, &mut out);
            self.trying -= unlikely.is_some() as usize;
            match result {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    let Some(name) = unlikely else {
                        // What a library function does not accept is an error of its caller.
                        if self.strict || self.trying > 0 || stmt.pos.in_library() {
                            return Err(error);
                        }
                        // Types that are found later can still change that.
                        self.postponed.get_or_insert(error);
                        self.instances[cx.instance].returned = true;
                        cx.flow = None;
                        break;
                    };
                    // Only None can get here, if anything.
                    cx.flow = before.unwrap();
                    out.push(Stmt::Expr(self.none_failure(cx, stmt.parts().0, matches!(stmt.kind, ast::StmtKind::For { .. }), stmt.pos, &name)));
                    cx.flow = None;
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Types a statement of a block. Returns whether the next ones matter.
    fn block_statement(&mut self, cx: &mut Context, stmt: &ast::Stmt, out: &mut Vec<Stmt>) -> Result<bool> {
        {
            if let ast::StmtKind::ClassDef(def) = &stmt.kind {
                self.class_body(cx, def, stmt.pos, out)?;
            } else if let ast::StmtKind::FunctionDef(def) = &stmt.kind {
                if cx.instance != 0 || !def.decorators.is_empty() || !self.functions.contains_key(&def.name) {
                    // Decorators can change them.
                    self.initial_attributes(cx, &scopes::nested_key(&def.name, stmt.pos), stmt.pos, out)?;
                    let definition = self.definition(cx, def, stmt.pos)?;
                    out.push(definition);
                    return Ok(true);
                }
                self.defaults(cx, &def.name, def, out)?;
                self.initial_attributes(cx, &def.name, stmt.pos, out)?;
                cx.defined.insert(def.name.clone());
            } else if let ast::StmtKind::If { condition, body, else_body } = &stmt.kind {
                let is_written = matches!(condition.kind, ast::ExprKind::Bool(_) | ast::ExprKind::Integer(_));
                let condition = self.condition(cx, condition)?;
                let mut known = calls::known(&condition);
                if let Some((check, result)) = self.is_slice(cx, &condition) {
                    out.push(Stmt::Expr(check));
                    known = Some(result);
                }
                if let Some(result) = known {
                    // For these argument types, only one branch ever runs, and
                    // the other one may not even make sense.
                    out.extend(self.block(cx, if result { body } else { else_body })?);
                    return Ok(cx.flow.is_some());
                }
                if let Some(result) = matching::decided(&condition).filter(|_| !is_written) {
                    self.suppose(cx, &condition, result);
                    out.push(Stmt::Expr(condition));
                    out.extend(self.block(cx, if result { body } else { else_body })?);
                    return Ok(cx.flow.is_some());
                }
                let before = cx.flow.clone();
                self.suppose(cx, &condition, true);
                let body = self.nested_block(cx, body)?;
                let after_body = std::mem::replace(&mut cx.flow, before);
                self.suppose(cx, &condition, false);
                let else_body = self.nested_block(cx, else_body)?;
                cx.flow = join(after_body, cx.flow.take());
                out.push(Stmt::If { condition, body, else_body });
            } else if let ast::StmtKind::Delete(targets) = &stmt.kind {
                for target in targets {
                    out.push(self.delete(cx, target, stmt.pos)?);
                }
            } else if let (ast::StmtKind::While { else_body, .. }, true) = (&stmt.kind, self.never_starts(cx, stmt)?) {
                out.extend(self.block(cx, else_body)?);
            } else if let (ast::StmtKind::For { iterable, else_body, .. }, true) = (&stmt.kind, self.is_empty(cx, stmt)?) {
                self.expr(cx, behind_view(iterable))?;
                out.extend(self.block(cx, else_body)?);
            } else if let Some(stmt) = self.statement(cx, stmt)? {
                out.push(stmt);
            }
        }
        Ok(true)
    }

    /// Types statements that may not run, or run several times.
    fn nested_block(&mut self, cx: &mut Context, body: &[ast::Stmt]) -> Result<Vec<Stmt>> {
        let straight = std::mem::replace(&mut cx.straight, false);
        let body = self.block(cx, body);
        cx.straight = straight;
        body
    }

    /// Whether a statement is a `while` loop with a condition that is false for
    /// these argument types.
    fn never_starts(&mut self, cx: &mut Context, stmt: &ast::Stmt) -> Result<bool> {
        let ast::StmtKind::While { condition, .. } = &stmt.kind else { return Ok(false) };
        if self.never_filled(cx, condition)? {
            return Ok(true);
        }
        // If the loop does start, its condition is typed again.
        let before = cx.flow.clone();
        let never = calls::known(&self.condition(cx, condition)?) == Some(false);
        if !never {
            cx.flow = before;
        }
        Ok(never)
    }

    /// Whether a statement is a loop over an empty tuple in a variable, such as
    /// `*args` without arguments, or over a container that nothing fills.
    fn is_empty(&mut self, cx: &mut Context, stmt: &ast::Stmt) -> Result<bool> {
        let ast::StmtKind::For { iterable, .. } = &stmt.kind else { return Ok(false) };
        Ok(self.is_empty_tuple(cx, iterable)? || self.never_filled(cx, iterable)?)
    }

    /// Whether this is a container of which nothing says what it holds, now that everything
    /// is known. So nothing is ever put into it.
    fn never_filled(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<bool> {
        let expr = behind_view(expr);
        let is_simple = match &expr.kind {
            ast::ExprKind::Name(name) => self.resolve(cx, name).is_some(),
            ast::ExprKind::List(items) => items.is_empty(),
            ast::ExprKind::Attribute { object, .. } => matches!(&object.kind, ast::ExprKind::Name(name) if self.resolve(cx, name).is_some()),
            _ => false,
        };
        if !self.strict || !is_simple {
            return Ok(false);
        }
        Ok(match self.type_of(cx, expr)? {
            Type::List(item) | Type::Set(item) | Type::Frozen(item) | Type::Dict(item, _) => *item == Type::Unknown,
            _ => false,
        })
    }

    fn is_empty_tuple(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<bool> {
        let ast::ExprKind::Name(name) = &expr.kind else { return Ok(false) };
        if self.resolve(cx, name).is_none() {
            return Ok(false);
        }
        let value = self.load(cx, name, expr.pos)?;
        Ok(value.ty == Type::tuple(Vec::new()) && calls::is_loaded(&value))
    }

    fn statement(&mut self, cx: &mut Context, stmt: &ast::Stmt) -> Result<Option<Stmt>> {
        let pos = stmt.pos;
        Ok(Some(match &stmt.kind {
            ast::StmtKind::Pass | ast::StmtKind::Declare { .. } | ast::StmtKind::TypeAlias { .. } | ast::StmtKind::Global(_) | ast::StmtKind::Nonlocal(_) => return Ok(None),
            ast::StmtKind::Import(_) | ast::StmtKind::ImportFrom { .. } => unreachable!("`modules` resolves imports"),
            ast::StmtKind::FunctionDef(_) | ast::StmtKind::ClassDef(_) | ast::StmtKind::If { .. } | ast::StmtKind::Delete(_) => unreachable!("handled by `block`"),
            ast::StmtKind::Expr(expr) => {
                if let Some(done) = self.attribute_statement(cx, expr)? {
                    return Ok(Some(done));
                }
                let mut expr = self.expr(cx, expr)?;
                if let ExprKind::Yield { used, .. } = &mut expr.kind {
                    *used = false;
                }
                Stmt::Expr(expr)
            }
            ast::StmtKind::Assign { name, annotation, value } => {
                let mut value = self.expr(cx, value)?;
                self.declare(cx, annotation.as_ref(), &mut value);
                if cx.straight && !matches!(value.ty, Type::None | Type::Class(_) | Type::Unknown) {
                    self.replace_none(cx, name);
                }
                Stmt::Assign { var: self.assign_value(cx, name, &mut value, pos)?, value }
            }
            ast::StmtKind::AssignIndex { base, index, value: given } => {
                if let Some(changed) = self.change_slice(cx, "_set_slice", Some(given), base, index, pos)? {
                    return Ok(Some(Stmt::Expr(changed)));
                }
                let value = given;
                let mut value = self.expr(cx, value)?;
                let source = base;
                let base = self.expr(cx, base)?;
                self.no_slice(base.ty, index)?;
                if base.ty.is_mixed() {
                    let make = |base, value: Option<ast::Expr>| {
                        vec![ast::StmtKind::AssignIndex { base, index: index.clone(), value: value.expect("given") }]
                    };
                    let by = self.type_of(cx, index)?;
                    let failure = |s: &Self, ty| s.item_change_failure(ty, "assignment", by, index);
                    return self.mixed_statement(cx, source, Some(given), &failure, &make, pos).map(Some);
                }
                if let Type::Class(_) = base.ty {
                    let index = self.expr(cx, index)?;
                    return Ok(Some(Stmt::Expr(self.invoke(cx, base, "__setitem__", Given::plain(vec![index, value]), 2, pos)?)));
                }
                let (mut base, index) = self.subscript_of(cx, base, index)?;
                self.item_value(cx, &mut base, &mut value)?;
                self.known_items(&base)?;
                Stmt::AssignIndex { base, index, value }
            }
            ast::StmtKind::AugAssignIndex { base, index, op, value } => {
                let found = self.expr(cx, base)?.ty;
                self.no_slice(found, index)?;
                if let Some(bounds) = self.slice_bounds(found, index) {
                    let function = match op {
                        BinaryOp::Add => "_extend_slice",
                        BinaryOp::Mul => "_repeat_slice",
                        _ => return err(pos, format!("a list does not support '{}='", op.symbol())),
                    };
                    let args: Vec<_> = std::iter::once(base.clone()).chain(bounds).chain([value.clone()]).collect();
                    return self.call(cx, &format!("{function}{MODULE_MARK}_builtins"), &args, &[], pos).map(|call| Some(Stmt::Expr(call)));
                }
                if let (Type::Dict(..), BinaryOp::BitOr) = (found.some().item(), op) {
                    let item = ast::ExprKind::Index { base: Box::new(base.clone()), index: Box::new(index.clone()) };
                    return self.update_dict(cx, item, value, pos).map(Some);
                }
                if found.is_mixed() {
                    let make = |base, _| {
                        vec![ast::StmtKind::AugAssignIndex { base, index: index.clone(), op: *op, value: value.clone() }]
                    };
                    let by = self.type_of(cx, index)?;
                    let failure = |s: &Self, ty| s.item_change_failure(ty, "assignment", by, index);
                    return self.mixed_statement(cx, base, None, &failure, &make, pos).map(Some);
                }
                if matches!(found, Type::Class(_)) || self.updates_in_place(found.some().item(), *op) {
                    let hidden = |what: &str| format!("{what}@{}:{}", pos.line, pos.col);
                    let name = |what: &str| Box::new(ast::Expr { kind: ast::ExprKind::Name(hidden(what)), pos });
                    let target = ast::Expr { kind: ast::ExprKind::Index { base: name("base"), index: name("index") }, pos };
                    let parts = vec![(hidden("base"), base.clone()), (hidden("index"), index.clone())];
                    return self.update_through(cx, parts, target, *op, value, pos).map(Some);
                }
                let (mut base, index) = self.subscript(cx, base, index)?;
                self.known_items(&base)?;
                let ty = base.ty.item();
                let mut right = self.added(cx, ty, *op, value)?;
                if *op == BinaryOp::Add && matches!(ty.some(), Type::List(_)) {
                    let mut target = Expr {
                        kind: ExprKind::Index { base: Box::new(base), index: Box::new(index) },
                        ty,
                        pos,
                    };
                    self.extend(cx, &mut target, &mut right, pos)?;
                    return Ok(Some(Stmt::Extend { target, value: right }));
                }
                if let (Type::Set(_), Some(code)) = (ty.some(), sets::operation(*op)) {
                    let target = Expr { kind: ExprKind::Index { base: Box::new(base), index: Box::new(index) }, ty, pos };
                    return Ok(Some(Stmt::Expr(self.set_operation(cx, Method::SetUpdate, target, *op, code, right, pos)?)));
                }
                let mut item = Expr { kind: ExprKind::Item, ty, pos };
                self.update_operands(&mut item, *op, &mut right);
                let mut value = self.augmented(cx, item, *op, right, pos)?;
                self.item_value(cx, &mut base, &mut value)?;
                Stmt::UpdateIndex { base, index, value }
            }
            ast::StmtKind::AugAssign { name, op, value } => {
                self.update_variable(cx, name, *op, value, pos)?
            }
            ast::StmtKind::AssignAttribute { object, name, annotation, value: given } => {
                let value = given;
                let mut value = self.expr(cx, value)?;
                self.declare(cx, annotation.as_ref(), &mut value);
                if name == "errno" {
                    self.whole(&mut value);
                }
                if let Some(variable) = self.class_variable(cx, object, name)? {
                    return Ok(Some(Stmt::Assign { var: self.assign_value(cx, &variable, &mut value, pos)?, value }));
                }
                let source = object;
                let object = self.expr(cx, object)?;
                if object.ty.is_mixed() {
                    let make = |object, value: Option<ast::Expr>| {
                        let value = value.expect("given");
                        vec![ast::StmtKind::AssignAttribute { object, name: name.clone(), annotation: None, value }]
                    };
                    let failure = |s: &Self, ty| s.attribute_change_failure(ty, name);
                    return self.mixed_statement(cx, source, Some(given), &failure, &make, pos).map(Some);
                }
                let is_raw = annotation.as_ref().is_some_and(|annotation| annotation.name == special::RAW);
                let value = match self.ask_setattr(cx, &object, name, value, is_raw, pos)? {
                    Ok(call) => return Ok(Some(Stmt::Expr(call))),
                    Err(value) => value,
                };
                let (object, mut value) = match self.set_property(cx, object, name, value, pos)? {
                    Ok(call) => return Ok(Some(Stmt::Expr(call))),
                    Err(parts) => parts,
                };
                // A list of an empty '*args' fits any attribute with a list, see
                // `tuple_to_list`.
                let is_empty = forget_items(&mut value);
                let (object, field) = self.attribute_target(cx, object, name, value.ty, pos)?;
                if let (Some(field), true) = (field, is_empty) {
                    if self.fields[field.id].ty == Type::Unknown.list() {
                        self.assign_field(field.id, name, Type::Int.list(), pos)?;
                    }
                }
                let ty = field.map_or(Type::Unknown, |field| self.fields[field.id].ty);
                self.refine(cx, &mut value, ty);
                let field = field.unwrap_or(Field { slot: 0, id: 0 });
                Stmt::AssignAttribute { object, field, value }
            }
            ast::StmtKind::AugAssignAttribute { object, name, op, value } => {
                if let Some(variable) = self.class_variable(cx, object, name)? {
                    if self.is_late(&variable) {
                        let old = ast::Expr { kind: ast::ExprKind::Attribute { object: Box::new(object.clone()), name: name.clone() }, pos };
                        let sum = ast::ExprKind::Binary { left: Box::new(old), op: *op, right: Box::new(value.clone()) };
                        let kind = ast::StmtKind::AssignAttribute { object: object.clone(), name: name.clone(), annotation: None, value: ast::Expr { kind: sum, pos } };
                        return self.statement(cx, &ast::Stmt { kind, pos });
                    }
                    return self.update_variable(cx, &variable, *op, value, pos).map(Some);
                }
                let typed = self.expr(cx, object)?;
                if typed.ty.is_mixed() {
                    let make = |object, _| {
                        vec![ast::StmtKind::AugAssignAttribute { object, name: name.clone(), op: *op, value: value.clone() }]
                    };
                    let failure = |s: &Self, ty| s.attribute_change_failure(ty, name);
                    return self.mixed_statement(cx, object, None, &failure, &make, pos).map(Some);
                }
                if self.is_frozen(&typed) {
                    // A list changes all the same before the error.
                    let hidden = format!("frozen@{}:{}", pos.line, pos.col);
                    let read = ast::Expr { kind: ast::ExprKind::Attribute { object: Box::new(object.clone()), name: name.clone() }, pos };
                    let steps = [
                        ast::StmtKind::Assign { name: hidden.clone(), annotation: None, value: read },
                        ast::StmtKind::AugAssign { name: hidden, op: *op, value: value.clone() },
                    ];
                    let mut body = self.block(cx, &steps.map(|kind| ast::Stmt { kind, pos }))?;
                    body.push(Stmt::Expr(self.refuse_change(cx, typed, name, pos)?));
                    let condition = Expr { kind: ExprKind::Bool(true), ty: Type::Bool, pos };
                    return Ok(Some(Stmt::If { condition, body, else_body: Vec::new() }));
                }
                let flow = cx.flow.clone();
                let current = self.attribute(cx, object, name, pos)?.ty;
                cx.flow = flow;
                if let (Type::Dict(..), BinaryOp::BitOr, false) = (current.some(), op, self.is_property_of(&typed, name)) {
                    let dict = ast::ExprKind::Attribute { object: Box::new(object.clone()), name: name.clone() };
                    return self.update_dict(cx, dict, value, pos).map(Some);
                }
                if self.is_property_of(&typed, name) || self.asks_method(&typed, special::SET) || matches!(typed.ty, Type::Class(class) if self.asks_reading(class, name)) || self.updates_in_place(current, *op) {
                    let hidden = format!("object@{}:{}", pos.line, pos.col);
                    let base = Box::new(ast::Expr { kind: ast::ExprKind::Name(hidden.clone()), pos });
                    let target = ast::Expr { kind: ast::ExprKind::Attribute { object: base, name: name.clone() }, pos };
                    return self.update_through(cx, vec![(hidden, object.clone())], target, *op, value, pos).map(Some);
                }
                let mut target = self.attribute(cx, object, name, pos)?;
                let mut right = self.added(cx, target.ty, *op, value)?;
                if *op == BinaryOp::Add && matches!(target.ty.some(), Type::List(_)) {
                    self.updatable(&target, name)?;
                    self.extend(cx, &mut target, &mut right, pos)?;
                    return Ok(Some(Stmt::Extend { target, value: right }));
                }
                if let (Type::Set(_), Some(code)) = (target.ty.some(), sets::operation(*op)) {
                    self.updatable(&target, name)?;
                    return Ok(Some(Stmt::Expr(self.set_operation(cx, Method::SetUpdate, target, *op, code, right, pos)?)));
                }
                let mut item = Expr { kind: ExprKind::Item, ty: target.ty, pos };
                self.update_operands(&mut item, *op, &mut right);
                let mut value = self.augmented(cx, item, *op, right, pos)?;
                self.updatable(&target, name)?;
                if let ExprKind::Attribute { field: Some(field), .. } = target.kind {
                    self.assign_field(field.id, name, value.ty, pos)?;
                    self.refine(cx, &mut value, self.fields[field.id].ty);
                }
                Stmt::UpdateAttribute { target, value }
            }
            ast::StmtKind::Return(Some(value)) if exceptions::gives_not_implemented(value) => self.decline(cx, value, pos)?,
            ast::StmtKind::Return(value) => {
                let mut value = match value {
                    Some(value) => Some(self.expr(cx, value)?),
                    None => None,
                };
                if let (Some(value), Some(name)) = (&mut value, self.instances[cx.instance].name.rsplit('.').next()) {
                    // The runtime calls these, and wants a machine number.
                    match name {
                        "__hash__" if value.ty == Type::Big => {
                            let inside = std::mem::replace(value, Expr { kind: ExprKind::None, ty: Type::None, pos });
                            *value = bigint::wrap(Builtin::Hash, inside, Type::Int);
                        }
                        "__len__" => self.whole(value),
                        _ => {}
                    }
                }
                if value.as_ref().is_some_and(|value| self.never_returns(value)) {
                    cx.flow = None;
                    return Ok(value.map(Stmt::Expr));
                }
                self.returns(cx, value.as_ref().map_or(Type::None, |v| v.ty), pos)?;
                if let Some(value) = &mut value {
                    self.refine(cx, value, self.result_type(cx.instance));
                }
                cx.flow = None;
                Stmt::Return(value)
            }
            ast::StmtKind::Raise { value, cause } => self.raise(cx, value.as_ref(), cause.as_ref(), pos)?,
            ast::StmtKind::Assert { condition, message } => self.assert(cx, condition, message.as_ref(), pos)?,
            ast::StmtKind::Try { body, handlers, else_body, finally_body } => {
                self.try_statement(cx, body, handlers, else_body, finally_body)?
            }
            ast::StmtKind::With { manager, target, body } => {
                self.with_statement(cx, manager, target.as_ref(), body, pos)?
            }
            ast::StmtKind::Break => {
                *cx.breaks.last_mut().expect("the parser checks 'break'") = true;
                cx.flow = None;
                Stmt::Break
            }
            ast::StmtKind::Continue => {
                cx.flow = None;
                Stmt::Continue
            }
            ast::StmtKind::While { condition, body, else_body } => {
                cx.flow = without_deleted(cx.flow.take(), body);
                let mut names = HashSet::new();
                named_names(condition, &mut names);
                optional::without_facts(&mut cx.flow, &names);
                let condition = self.condition(cx, condition)?;
                let endless = matches!(condition.kind, ExprKind::Bool(true));
                let before = cx.flow.clone();
                self.suppose(cx, &condition, true);
                let finished = self.facts(cx, &condition, false);
                let (body, else_body) = self.loop_blocks(cx, body, else_body, before, finished, endless)?;
                Stmt::While { condition, body, else_body }
            }
            ast::StmtKind::For { target, iterable, body, else_body } => {
                let source = iterable;
                let (mut iterable, ty) = self.iterable(cx, iterable)?;
                if self.unpacks_object(target, ty) {
                    // The items become tuples one by one, in the loop.
                    let item = ast::Expr { kind: ast::ExprKind::Name(format!("item@{}:{}", pos.line, pos.col)), pos };
                    let is_known = |ty: Type| !matches!(ty, Type::Class(_) | Type::Iterator(_) | Type::View(..));
                    let value = match ty.is_mixed() && ty.members().into_iter().all(is_known) {
                        true => item.clone(),
                        false => Self::with_tuples(&item, target, ty),
                    };
                    let unpack = ast::Stmt { kind: ast::StmtKind::Unpack { target: target.clone(), value }, pos };
                    let body = std::iter::once(unpack).chain(body.iter().cloned()).collect();
                    let kind = ast::StmtKind::For { target: item, iterable: source.clone(), body, else_body: else_body.clone() };
                    return self.statement(cx, &ast::Stmt { kind, pos });
                }
                cx.flow = without_deleted(cx.flow.take(), body);
                let mut names = HashSet::new();
                target_names(target, &mut names);
                optional::without_facts(&mut cx.flow, &names);
                let before = cx.flow.clone();
                let pattern = self.bind_loop(cx, target, &mut iterable, ty, None)?;
                let (body, else_body) = self.loop_blocks(cx, body, else_body, before, Vec::new(), false)?;
                Stmt::For { pattern, iterable, body, else_body }
            }
            ast::StmtKind::Unpack { target, value } => {
                let mut typed = self.expr(cx, value)?;
                if let ast::ExprKind::Tuple(_) = target.kind {
                    typed = self.tuple_in(cx, typed)?;
                }
                if matches!((&target.kind, typed.ty), (ast::ExprKind::Tuple(_), Type::Class(_) | Type::Set(_) | Type::Frozen(_) | Type::Dict(..))) {
                    // An object is unpacked like the list of what it yields.
                    typed = self.sequence(cx, value)?;
                }
                if let (ast::ExprKind::Tuple(targets), Type::Iterator(_) | Type::View(..)) = (&target.kind, typed.ty) {
                    if targets.iter().any(|target| matches!(target.kind, ast::ExprKind::Starred(_))) {
                        typed = self.collect(cx, typed)?;
                    } else {
                        // Takes one more, like Python, to see whether there are too many.
                        let count = ast::Expr { kind: ast::ExprKind::Integer(targets.len() as i64 + 1), pos: value.pos };
                        let args = [value.clone(), count];
                        typed = self.call(cx, &format!("_first_ones{MODULE_MARK}_builtins"), &args, &[], value.pos)?;
                    }
                }
                let mut value = typed;
                if matches!(target.kind, ast::ExprKind::Tuple(_)) && value.ty.is_mixed() {
                    self.some(&mut value, "TypeError: cannot unpack non-iterable NoneType object");
                    value = self.mixed_items(cx, value, "cannot unpack non-iterable {} object")?;
                }
                let is_text = matches!((&target.kind, value.ty.some()), (ast::ExprKind::Tuple(_), Type::Str | Type::Bytes));
                if is_text {
                    // As a list, it can get other items later.
                    self.some(&mut value, "TypeError: cannot unpack non-iterable NoneType object");
                    let method = if value.ty == Type::Str { Method::StrChars } else { Method::BytesItems };
                    let ty = value.ty.item().list();
                    value = Self::method_call(method, value, Vec::new(), ty);
                }
                let is_certain = self.is_certain(cx, &value);
                let mut pattern = self.bind(cx, target, value.ty, None)?;
                if is_certain {
                    self.note_certain_target(cx, target);
                }
                let ty = match &pattern {
                    // Only a list of the rest has to have the same type.
                    Pattern::Tuple(parts, _) if is_text => {
                        let rest = parts.iter().find(|part| part.is_starred());
                        rest.map_or(value.ty, |rest| self.pattern_type(cx, rest, value.ty))
                    }
                    _ => self.pattern_type(cx, &pattern, value.ty),
                };
                self.refine(cx, &mut value, ty);
                if let ast::ExprKind::Chain(_) = target.kind {
                    // One target can say something about the types of the others.
                    pattern = self.bind(cx, target, value.ty, None)?;
                }
                Stmt::Unpack { pattern, value }
            }
        }))
    }

    /// Types `del target`.
    fn delete(&mut self, cx: &mut Context, target: &ast::Expr, pos: Pos) -> Result<Stmt> {
        if let ast::ExprKind::Name(name) = &target.kind {
            let hidden = cx.scoped(name).to_string();
            let source = self.functions.get(&self.instances[cx.instance].name);
            if source.is_some_and(|source| source.captures.iter().any(|c| !c.default && !c.cell && c.hidden() == hidden)) {
                return err(target.pos, format!("cannot delete '{name}', which belongs to the function around this one"));
            }
            let mut value = self.load(cx, name, target.pos)?;
            if value.ty == Type::Unknown && !self.strict {
                return Ok(Stmt::Expr(value));
            }
            while let ExprKind::Unwrap { value: inside, .. } | ExprKind::Cast { value: inside, .. } = value.kind {
                value = *inside;
            }
            let ExprKind::Load { var, checked, .. } = value.kind else {
                return err(target.pos, format!("cannot delete '{name}'"));
            };
            self.variable(cx, var).needs_flag = true;
            if let Some(assigned) = &mut cx.flow {
                assigned.remove(&hidden);
            }
            return Ok(Stmt::Delete { var, name: name.clone(), checked, pos });
        }
        let (target, is_raw) = match &target.kind {
            ast::ExprKind::Call { function, args, .. } if function == special::RAW => (&args[0], true),
            _ => (target, false),
        };
        if let ast::ExprKind::Attribute { object: source, name } = &target.kind {
            if let Some(class) = self.class_ref(cx, source) {
                return err(target.pos, format!("the class variable '{name}' of '{}' cannot be deleted", label(&class.0.name)));
            }
            let object = self.expr(cx, source)?;
            if object.ty == Type::Unknown && !self.strict {
                return Ok(Stmt::Expr(object));
            }
            if object.ty.is_mixed() {
                let make = |object, _| {
                    let kind = ast::ExprKind::Attribute { object: Box::new(object), name: name.clone() };
                    vec![ast::StmtKind::Delete(vec![ast::Expr { kind, pos: target.pos }])]
                };
                let failure = |s: &Self, ty| s.attribute_change_failure(ty, name);
                return self.mixed_statement(cx, source, None, &failure, &make, pos);
            }
            if !is_raw && self.asks_method(&object, special::DELETE) {
                return self.ask_method(cx, &object, special::DELETE, name, Vec::new(), pos).map(Stmt::Expr);
            }
            if self.is_property_of(&object, name) {
                return self.delete_property(cx, object, name, pos).map(Stmt::Expr);
            }
            let is_builtin = |class: Class| class.0.is_exception && exceptions::is_builtin_attribute(name, |base| class.is_a(self.builtin_class(base)));
            if matches!(object.ty, Type::Class(class) if is_builtin(class)) {
                return err(target.pos, format!("the attribute '{name}' of an exception cannot be deleted"));
            }
            let (object, field) = self.attribute_target(cx, object, name, Type::Unknown, pos)?;
            let Some(field) = field else { return Ok(Stmt::Expr(object)) };
            // From now on, reading it needs a check.
            self.changed |= !std::mem::replace(&mut self.fields[field.id].checked, true);
            return Ok(Stmt::DeleteAttribute { object, field, name: name.clone(), pos });
        }
        let ast::ExprKind::Index { base, index } = &target.kind else { unreachable!("the parser checks targets") };
        if let Some(changed) = self.change_slice(cx, "_delete_slice", None, base, index, pos)? {
            return Ok(Stmt::Expr(changed));
        }
        let source = base;
        let base = self.expr(cx, base)?;
        self.no_slice(base.ty, index)?;
        if base.ty.is_mixed() {
            let make = |base, _| {
                let kind = ast::ExprKind::Index { base: Box::new(base), index: index.clone() };
                vec![ast::StmtKind::Delete(vec![ast::Expr { kind, pos: target.pos }])]
            };
            let by = self.type_of(cx, index)?;
            let failure = |s: &Self, ty| s.item_change_failure(ty, "deletion", by, index);
            return self.mixed_statement(cx, source, None, &failure, &make, pos);
        }
        if let Type::Class(_) = base.ty {
            let index = self.expr(cx, index)?;
            return Ok(Stmt::Expr(self.invoke(cx, base, "__delitem__", Given::plain(vec![index]), 0, pos)?));
        }
        let (base, index) = self.subscript_of(cx, base, index)?;
        let (method, ty) = match base.ty {
            Type::Dict(..) => (Method::DictPop, base.ty.item()),
            Type::Str => return err(pos, "strings cannot be changed"),
            Type::Bytes => return err(pos, "'bytes' object does not support item assignment"),
            _ => (Method::ListDelete, Type::None),
        };
        self.known_items(&base)?;
        let kind = ExprKind::Method { method, object: Box::new(base), args: vec![index] };
        Ok(Stmt::Expr(Expr { kind, ty, pos }))
    }

    /// Prepares for an assignment to a parameter that is None in this instance,
    /// as in `if x is None: x = []`. From here on, a new variable holds the
    /// value, which can have any type.
    fn replace_none(&mut self, cx: &mut Context, name: &str) {
        let args = &self.instances[cx.instance].args;
        let param = self.instances[cx.instance].locals[..args.len()].iter().position(|local| local.name == name);
        let replaceable = cx.scoped(name) == name && !cx.captured.contains(name);
        if param.is_some_and(|i| args[i] == Type::None) && replaceable {
            self.instances[cx.instance].renamed.insert(name.to_string());
            cx.scopes.push((name.to_string(), format!("{name}@value")));
        }
    }

    /// `name op= value`
    fn update_variable(
        &mut self,
        cx: &mut Context,
        name: &str,
        op: BinaryOp,
        value: &ast::Expr,
        pos: Pos,
    ) -> Result<Stmt> {
        let mut left = self.load(cx, name, pos)?;
        if self.updates_in_place(left.ty, op) {
            let source = ast::Expr { kind: ast::ExprKind::Name(name.into()), pos };
            let make = |changed: ast::Expr, _| {
                let ast::ExprKind::Name(hidden) = &changed.kind else { unreachable!("it is a name") };
                let update = ast::StmtKind::AugAssign { name: hidden.clone(), op, value: value.clone() };
                vec![update, ast::StmtKind::Assign { name: name.into(), annotation: None, value: changed }]
            };
            let failure = |_: &Self, ty: Type| Some(format!("TypeError: unsupported operand type(s) for {}=: '{}'", op.symbol(), ty.python_name()));
            return self.mixed_statement(cx, &source, None, &failure, &make, pos);
        }
        if let (Type::Dict(..), BinaryOp::BitOr) = (left.ty.some(), op) {
            return self.update_dict(cx, ast::ExprKind::Name(name.into()), value, pos);
        }
        let mut right = self.added(cx, left.ty, op, value)?;
        if op == BinaryOp::Add && matches!(left.ty.some(), Type::List(_)) {
            self.extend(cx, &mut left, &mut right, pos)?;
            return Ok(Stmt::Extend { target: left, value: right });
        }
        if let (Type::Set(_), Some(code)) = (left.ty.some(), sets::operation(op)) {
            return Ok(Stmt::Expr(self.set_operation(cx, Method::SetUpdate, left, op, code, right, pos)?));
        }
        self.update_operands(&mut left, op, &mut right);
        let mut value = self.augmented(cx, left, op, right, pos)?;
        Ok(Stmt::Assign { var: self.assign_value(cx, name, &mut value, pos)?, value })
    }

    /// Types what `target op= value` adds. A list takes anything iterable.
    fn added(&mut self, cx: &mut Context, target: Type, op: BinaryOp, value: &ast::Expr) -> Result<Expr> {
        if op == BinaryOp::Add && matches!(target.some(), Type::List(_)) {
            let is_other = self.is_builtin_call(value, "range") || {
                let ty = self.type_of(cx, value)?;
                matches!(ty, Type::Tuple(_) | Type::Row(_) | Type::Str | Type::Bytes | Type::Set(_) | Type::Frozen(_) | Type::Dict(..) | Type::Class(_))
            };
            if is_other {
                return self.sequence(cx, value);
            }
        }
        self.expr(cx, value)
    }

    /// Types `dict |= value`, which changes the dict itself.
    fn update_dict(&mut self, cx: &mut Context, dict: ast::ExprKind, value: &ast::Expr, pos: Pos) -> Result<Stmt> {
        let object = Box::new(ast::Expr { kind: dict, pos });
        let kind = ast::ExprKind::MethodCall { object, method: "update".into(), args: vec![value.clone()], keywords: Vec::new() };
        self.expr(cx, &ast::Expr { kind, pos }).map(Stmt::Expr)
    }

    /// Completes the type of a value with that in an annotation.
    fn declare(&mut self, cx: &Context, annotation: Option<&ast::Annotation>, value: &mut Expr) {
        if value.ty.has_unknown() {
            let declared = annotation.and_then(|annotation| self.annotated_type(annotation));
            if let Some(ty) = declared.and_then(|ty| ty.merge(value.ty)) {
                self.refine(cx, value, ty);
            }
        }
    }

    /// Reads an annotation such as `list[int]`. `None` for anything unusual.
    fn annotated_type(&self, annotation: &ast::Annotation) -> Option<Type> {
        let read = |annotation| self.annotated_type(annotation);
        match (annotation.name.as_str(), &annotation.args[..]) {
            ("int", []) => Some(Type::Int),
            ("float", []) => Some(Type::Float),
            ("bool", []) => Some(Type::Bool),
            ("str", []) => Some(Type::Str),
            ("bytes", []) => Some(Type::Bytes),
            ("None", []) => Some(Type::None),
            ("list" | "List", [item]) => read(item).map(Type::list),
            ("tuple" | "Tuple", [item, rest]) if rest.name == "..." => Some(read(item)?.row()),
            ("tuple" | "Tuple", items) => Some(Type::tuple(items.iter().map(read).collect::<Option<_>>()?)),
            ("set" | "Set", [item]) => Some(read(item)?.set()),
            ("frozenset" | "FrozenSet", [item]) => Some(read(item)?.frozen()),
            ("dict" | "Dict", [key, value]) => Some(Type::dict(read(key)?, read(value)?)),
            ("Optional", [item]) => read(item).map(Type::or_none),
            ("Union", [first, others @ ..]) => {
                others.iter().try_fold(read(first)?, |ty, other| ty.mix(read(other)?))
            }
            (name, []) => self.classes.iter().find(|c| c.info.0.name == name).map(|c| Type::Class(c.info)),
            _ => None,
        }
    }

    /// In early rounds, a variable that is None so far may turn out to hold
    /// objects, so its type does not count as known where None has no meaning.
    fn soften(&self, value: &mut Expr) {
        if !self.strict && value.ty == Type::None {
            value.ty = Type::Unknown;
        }
    }

    /// Walks a loop's body and `else`. `before` is the flow state ahead of the
    /// loop, which is also what is certain once the loop has finished, together
    /// with the facts in `finished`.
    fn loop_blocks(
        &mut self,
        cx: &mut Context,
        body: &[ast::Stmt],
        else_body: &[ast::Stmt],
        before: Flow,
        finished: Vec<String>,
        endless: bool,
    ) -> Result<(Vec<Stmt>, Vec<Stmt>)> {
        cx.breaks.push(false);
        // The condition can assign what the body then deletes.
        let after_break = without_deleted(before.clone(), body);
        let body = self.nested_block(cx, body)?;
        let breaks = cx.breaks.pop().unwrap();
        cx.flow = if endless { None } else { before };
        optional::learn(&mut cx.flow, finished);
        let else_body = self.nested_block(cx, else_body)?;
        if breaks {
            cx.flow = join(cx.flow.take(), after_break);
        }
        Ok((body, else_body))
    }

    fn range(&mut self, cx: &mut Context, iterable: &ast::Expr) -> Result<Range> {
        let pos = iterable.pos;
        let args = match &iterable.kind {
            ast::ExprKind::Call { args, keywords, .. } if keywords.is_empty() => args,
            _ => return err(pos, "range() takes no keyword arguments"),
        };
        let given = match &args[..] {
            [ast::Expr { kind: ast::ExprKind::Starred(values), .. }] => {
                let mut all = values.clone();
                if !matches!(self.type_of(cx, values)?, Type::Tuple(_)) {
                    let function = format!("_range_parts{MODULE_MARK}_builtins");
                    all.kind = ast::ExprKind::Call { function, args: vec![(**values).clone()], keywords: Vec::new() };
                }
                let all = ast::Expr { kind: ast::ExprKind::Starred(all), pos: args[0].pos };
                // Three parts, until their types are known.
                self.given(cx, &[all], &[])?.map_or_else(|| (0..3).map(|_| Expr { kind: ExprKind::Int(1), ty: Type::Int, pos }).collect(), |given| given.values)
            }
            args => args.iter().map(|arg| self.expr(cx, arg)).collect::<Result<_>>()?,
        };
        let mut typed = Vec::new();
        for mut arg in given {
            self.as_index(cx, &mut arg)?;
            self.some(&mut arg, "TypeError: 'NoneType' object cannot be interpreted as an integer");
            self.only_int(cx, &mut arg, "TypeError: '{}' object cannot be interpreted as an integer")?;
            self.whole(&mut arg);
            if !matches!(arg.ty, Type::Int | Type::Bool | Type::Unknown) {
                return err(arg.pos, format!("range() needs int arguments, not {}", arg.ty));
            }
            typed.push(arg);
        }
        let int = |n| Expr { kind: ExprKind::Int(n), ty: Type::Int, pos };
        let mut args = typed.into_iter();
        let (start, stop, step) = match (args.next(), args.next(), args.next(), args.next()) {
            (Some(stop), None, None, None) => (int(0), stop, int(1)),
            (Some(start), Some(stop), None, None) => (start, stop, int(1)),
            (Some(start), Some(stop), Some(step), None) => (start, stop, step),
            _ => return err(pos, "range() takes 1 to 3 arguments"),
        };
        Ok(Range { start, stop, step, reversed: false, pos })
    }

    // ---- Lists ----

    /// In the strict round, rejects containers whose items would have to be
    /// used although nothing says what they are.
    fn known_items(&self, container: &Expr) -> Result<()> {
        let unknown = match container.ty {
            Type::Dict(key, value) => *key == Type::Unknown || *value == Type::Unknown,
            ty => ty.item() == Type::Unknown,
        };
        if self.strict && unknown {
            return err(container.pos, format!("cannot infer the item type of this container; {ANNOTATE}"));
        }
        Ok(())
    }

    /// Types `base[index]`, up to checking what is known about the items.
    fn subscript(&mut self, cx: &mut Context, base: &ast::Expr, index: &ast::Expr) -> Result<(Expr, Expr)> {
        let base = self.expr(cx, base)?;
        self.subscript_of(cx, base, index)
    }

    fn subscript_of(&mut self, cx: &mut Context, mut base: Expr, index: &ast::Expr) -> Result<(Expr, Expr)> {
        self.some(&mut base, "TypeError: 'NoneType' object is not subscriptable");
        let index = match base.ty {
            Type::Tuple(_) | Type::Row(_) => return err(base.pos, "tuples cannot be changed"),
            Type::Dict(..) => self.key(cx, &mut base, index)?,
            Type::List(_) | Type::Str | Type::Bytes => self.index(cx, index)?,
            Type::Unknown => self.expr(cx, index)?,
            ty => return err(base.pos, format!("{ty} has no items")),
        };
        Ok((base, index))
    }

    /// Types `base[index]` for a tuple. The item's type is only known if the
    /// index is, or if all items have the same type.
    fn tuple_item(&mut self, cx: &mut Context, base: Expr, index: &ast::Expr, pos: Pos) -> Result<Expr> {
        let index = self.index(cx, index)?;
        let base = Box::new(base);
        if let (Type::Tuple(types), &ExprKind::Int(n)) = (base.ty, &index.kind) {
            let at = if n < 0 { n + types.len() as i64 } else { n };
            let Some(ty) = usize::try_from(at).ok().and_then(|at| types.get(at)) else {
                if !self.strict {
                    // It could turn out to be one of several tuples.
                    return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
                }
                return err(index.pos, format!("a tuple of {} items has no item {n}", types.len()));
            };
            return Ok(Expr { kind: ExprKind::TupleItem { base, index: at as usize }, ty: *ty, pos });
        }
        let Some(ty) = base.ty.common_item() else {
            return err(index.pos, format!("the index into {} must be a number, because the item types differ", base.ty));
        };
        Ok(Expr { kind: ExprKind::Method { method: Method::TupleIndex, object: base, args: vec![index] }, ty, pos })
    }

    fn index(&mut self, cx: &mut Context, index: &ast::Expr) -> Result<Expr> {
        self.index_or(cx, index, Builtin::Index)
    }

    /// Types an index. `builtin` chooses the error for one that is too large.
    fn index_or(&mut self, cx: &mut Context, index: &ast::Expr, builtin: Builtin) -> Result<Expr> {
        let mut index = self.expr(cx, index)?;
        self.as_index(cx, &mut index)?;
        self.some(&mut index, "TypeError: indices must be integers or slices, not NoneType");
        self.only_int(cx, &mut index, "TypeError: indices must be integers or slices, not {}")?;
        self.fit(&mut index, builtin);
        if !matches!(index.ty, Type::Int | Type::Bool | Type::Unknown) {
            return err(index.pos, format!("indices must be int, not {}", index.ty));
        }
        Ok(index)
    }

    /// Types an expression that is used as a key of `dict`.
    fn key(&mut self, cx: &mut Context, dict: &mut Expr, key: &ast::Expr) -> Result<Expr> {
        let mut key = self.expr(cx, key)?;
        if dict.ty.key().is_tuple() {
            key = self.tuple_in(cx, key)?;
        }
        if dict.ty.item().some() == Type::Json && dict.ty.key() == Type::Str {
            // The dict can come from JSON, and then it cannot get other keys.
            self.some(&mut key, "TypeError: the keys of JSON values are strings, not NoneType");
            self.only(&mut key, |ty| ty == Type::Str, "TypeError: the keys of JSON values are strings, not {}");
        }
        let is_loaded = matches!(&dict.kind, ExprKind::Cast { value, .. } if value.ty.some() == Type::Json);
        if is_loaded && key.ty.is_unlike(Type::Str) {
            return err(key.pos, format!("the keys of JSON values are strings, not {}", key.ty));
        }
        self.key_type(cx, dict, key.ty, key.pos)?;
        self.can_miss(dict.ty.key(), key.pos)?;
        Ok(key)
    }

    fn key_type(&mut self, cx: &Context, dict: &mut Expr, key: Type, pos: Pos) -> Result<()> {
        if let Some(reason) = key.unhashable() {
            return err(pos, format!("{key} cannot be a dict key, because {reason}"));
        }
        if dict.ty.key().mix(key).is_none() {
            return err(pos, format!("the keys of this dict are {}, not {key}", dict.ty.key()));
        }
        let key = dict.ty.key().mix(key).expect("checked above");
        self.refine(cx, dict, Type::dict(key, Type::Unknown));
        Ok(())
    }

    /// Makes sure that a value of type `ty` can be an item of a list or a value
    /// of a dict.
    fn item_type(&mut self, cx: &Context, container: &mut Expr, ty: Type, pos: Pos) -> Result<()> {
        if let (true, Some(reason)) = (container.ty.is_set(), ty.unhashable()) {
            return err(pos, format!("{ty} cannot be in a set, because {reason}"));
        }
        // Loaded data only holds what JSON can have.
        if container.ty.item().some() == Type::Json && !ty.is_json() {
            return err(pos, format!("cannot put {ty} into a {}", container.ty));
        }
        let part = match container.ty {
            Type::List(_) => ty.list(),
            Type::Set(_) | Type::Frozen(_) => container.ty.set_of(ty),
            Type::Dict(..) => Type::dict(Type::Unknown, ty),
            Type::Str => return err(container.pos, "strings cannot be changed"),
            Type::Bytes => return err(container.pos, "'bytes' object doesn't support item deletion"),
            _ => return Ok(()),
        };
        let Some(ty) = container.ty.mix(part) else {
            return err(pos, format!("cannot put {ty} into a {}", container.ty));
        };
        self.refine(cx, container, ty);
        Ok(())
    }

    /// Like [`Self::item_type`], for the value of an expression.
    fn item_value(&mut self, cx: &Context, container: &mut Expr, value: &mut Expr) -> Result<()> {
        self.item_type(cx, container, value.ty, value.pos)?;
        self.refine(cx, value, container.ty.item());
        Ok(())
    }

    fn extend(&mut self, cx: &mut Context, target: &mut Expr, value: &mut Expr, pos: Pos) -> Result<()> {
        self.some(target, "TypeError: 'NoneType' object is not iterable");
        self.some(value, "TypeError: 'NoneType' object is not iterable");
        if let (Type::List(_), Type::Iterator(_) | Type::View(..)) = (target.ty, value.ty) {
            let items = std::mem::replace(value, Expr { kind: ExprKind::None, ty: Type::None, pos });
            *value = self.collect(cx, items)?;
        }
        if let (Type::List(_), true) = (target.ty, value.ty.is_mixed() || value.ty == Type::Str) {
            let items = std::mem::replace(value, Expr { kind: ExprKind::None, ty: Type::None, pos });
            *value = self.mixed_items(cx, items, NOT_ITERABLE)?;
        }
        let value_ty = value.ty;
        if value_ty.is_mixed() && !target.ty.is_like(value_ty) {
            // The runtime does not look at what this says about its type.
            self.only(value, |ty| ty.is_like(target.ty), "TypeError: '{}' object is not iterable");
            if value.ty.is_mixed() {
                return err(pos, format!("cannot extend {} with {value_ty}", target.ty));
            }
        }
        let known = if target.ty.is_like(value.ty) { target.ty.mix(value.ty) } else { target.ty.merge(value.ty) };
        let Some(ty) = known else {
            return err(pos, format!("cannot extend {} with {}", target.ty, value.ty));
        };
        self.refine(cx, target, ty);
        self.refine(cx, value, ty);
        Ok(())
    }

    /// Types an argument that must have a particular type.
    fn argument(&mut self, cx: &mut Context, arg: &ast::Expr, ty: Type) -> Result<Expr> {
        let mut arg = self.expr(cx, arg)?;
        self.some(&mut arg, format!("TypeError: expected {ty}, not NoneType"));
        self.only(&mut arg, |found| found.suits(ty), format!("TypeError: expected {ty}, not {{}}"));
        if arg.ty == Type::None || !arg.ty.suits(ty) {
            return err(arg.pos, format!("expected {ty} here, found {}", arg.ty));
        }
        Ok(arg)
    }

    /// The `reverse` option of `sort` and `sorted`.
    fn reverse(&mut self, cx: &mut Context, keywords: &[(String, ast::Expr)], pos: Pos) -> Result<Expr> {
        match keywords {
            [] => Ok(Expr { kind: ExprKind::Bool(false), ty: Type::Bool, pos }),
            [(name, value)] if name == "reverse" => self.condition(cx, value),
            [(name, _), rest @ ..] | [rest @ .., (name, _)] if name == "key" => self.reverse(cx, rest, pos),
            [(name, value), ..] => err(value.pos, format!("option '{name}' is not supported yet")),
        }
    }

    fn orderable(&self, list: &Expr, pos: Pos) -> Result<()> {
        match list.ty.item() {
            item if item.is_ordered() => Ok(()),
            // `json.dumps` can sort the keys of any dict. Only the program knows
            // whether it does.
            _ if pos.in_library() => Ok(()),
            item => err(pos, format!("{item} items have no order")),
        }
    }

    fn method(
        &mut self,
        cx: &mut Context,
        object: &ast::Expr,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        if let ("from_bytes", Some("int")) = (name, self.builtin_type(cx, object)) {
            return self.int_from_bytes(cx, args, keywords, pos);
        }
        if let ("maketrans", Some("str")) = (name, self.builtin_type(cx, object)) {
            return self.make_translation(cx, args, keywords, pos);
        }
        if let Some(call) = self.bytes_function(cx, object, name, args)? {
            return Ok(call);
        }
        if let Some(call) = self.class_call(cx, object, name, args, keywords, pos)? {
            return Ok(call);
        }
        if let (Some(function), true, true) = (calls::builtin_for(name, args.len()), keywords.is_empty(), name.starts_with("__")) {
            // `items.__iter__()` of a value that is no object.
            let ty = self.type_of(cx, object)?;
            let is_iterator = matches!(ty, Type::Iterator(_)) && matches!(function, "iter" | "next");
            if is_iterator || ty.is_tuple() || ty.is_set() || matches!(ty, Type::List(_) | Type::Dict(..) | Type::Str | Type::Bytes) && function != "next" {
                let kind = match function {
                    "in" => ast::ExprKind::Contains { item: Box::new(args[0].clone()), container: Box::new(object.clone()), negated: false },
                    "[]" => ast::ExprKind::Index { base: Box::new(object.clone()), index: Box::new(args[0].clone()) },
                    _ => ast::ExprKind::Call { function: function.into(), args: vec![object.clone()], keywords: Vec::new() },
                };
                return self.expr(cx, &ast::Expr { kind, pos });
            }
        }
        let object = Box::new(self.expr(cx, object)?);
        self.method_on(cx, object, name, args, keywords, pos)
    }

    /// Types `object.name(...)`, once the type of the object is known.
    fn method_on(
        &mut self,
        cx: &mut Context,
        mut object: Box<Expr>,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let raw = name.strip_prefix(special::RAW_GET);
        let name = raw.unwrap_or(name);
        self.some_object(&mut object, name);
        if object.ty.is_mixed() {
            return self.mixed_method(cx, *object, name, args, keywords, pos);
        }
        if matches!(object.ty, Type::Iterator(_) | Type::Coroutine(_) | Type::Task(_)) {
            return self.iterator_method(cx, object, name, args, keywords, pos);
        }
        if matches!(object.ty, Type::Function(_)) && self.classes_of(object.ty).is_none() {
            let callee = self.attribute_of(cx, *object, name, pos)?;
            return self.call_with(cx, callee, args, keywords, pos);
        }
        if let Type::Class(class) = object.ty {
            // The methods of numbers and texts.
            if self.is_enum(class) && class.0.value.is_some() && !self.has_method(class, name) && !self.has_attribute(class, name) && !self.has_field(class, name) {
                let value = Box::new(self.attribute_of(cx, *object, "value", pos)?);
                return self.method_on(cx, value, name, args, keywords, pos);
            }
            if name == "_replace" && (class.0.is_named_tuple || self.has_method(class, made_classes::ARGUMENTS)) && args.is_empty() {
                return self.replace_fields(cx, *object, class, keywords, pos);
            }
            if let Some(function) = self.exception_method(class, name) {
                let object = self.not_none(cx, *object, name);
                let Some(mut given) = self.given(cx, args, keywords)? else {
                    return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
                };
                if given.values.len() != 1 || !given.named.is_empty() {
                    return err(pos, format!("TypeError: {name}() takes exactly one argument"));
                }
                given = Given::plain(vec![object, given.values.remove(0)]);
                return self.call_directly(cx, &function, None, Some(given), pos);
            }
            if !self.has_method(class, name) || self.is_property_of(&object, name) || raw.is_none() && self.asks_reading(class, name) {
                // It can still hold a function.
                let is_field = self.has_field(class, name);
                let is_known = is_field || self.asks_reading(class, name) || self.has_attribute(class, name) || self.has_method(class, "__getattr__");
                if !is_known {
                    self.method_of(class, name, pos)?;
                }
                let callee = self.attribute_of(cx, *object, name, pos)?;
                if let (false, Type::Function(_), None) = (is_field, callee.ty, self.classes_of(callee.ty)) {
                    if self.strict && matches!(callee.kind, ExprKind::Attribute { .. }) {
                        return err(pos, format!("'{name}' is a class variable with a function; call it as 'Class.{name}'"));
                    }
                }
                return self.call_with(cx, callee, args, keywords, pos);
            }
            let in_library = self.classes[class.0.id].pos.in_library();
            let converted = if in_library { self.library_arguments(&class.0.name, args) } else { None };
            let args = converted.as_deref().unwrap_or(args);
            let Some(given) = self.given(cx, args, keywords)? else {
                return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
            };
            let call = self.invoke(cx, *object, name, given, 0, pos)?;
            self.pass_decline(cx, name, &call);
            return Ok(call);
        }
        if self.classes_of(object.ty).is_some() {
            return match self.given(cx, args, keywords)? {
                Some(given) => self.call_member(cx, *object, name, Some(given), pos),
                None => Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos }),
            };
        }
        if object.ty == Type::Unknown {
            return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
        }
        if let (Type::Float, "as_integer_ratio" | "is_integer" | "conjugate", [], []) = (object.ty, name, args, keywords) {
            return Ok(self.float_method(cx, *object, name, pos));
        }
        if let Type::Int | Type::Big | Type::Bool = object.ty {
            let ty = object.ty;
            let found = self.int_method(cx, *object, name, args, keywords, pos)?;
            return found.map_or_else(|| err(pos, format!("{ty} has no method '{name}'")), Ok);
        }
        if (object.ty, name, args.len()) == (Type::Complex, "conjugate", 0) {
            return Ok(Self::complex_neg(*object, true));
        }
        if object.ty == Type::Bytes {
            return self.bytes_method(cx, object, name, args, keywords, pos);
        }
        if object.ty == Type::Str {
            return self.string_method(cx, object, name, args, keywords, pos);
        }
        if let (Type::Dict(..), "update", [] | [_], false) = (object.ty, name, args, keywords.is_empty()) {
            // One dict with everything.
            let new = |kind| ast::Expr { kind, pos };
            let call = |function: String, args| new(ast::ExprKind::Call { function, args, keywords: Vec::new() });
            let first = args.first().map(|other| call("dict".into(), vec![other.clone()]));
            let named = keywords.iter().map(|(name, value)| match name.as_str() {
                "**" => value.clone(),
                _ => new(ast::ExprKind::Dict(vec![(new(ast::ExprKind::Str(name.clone())), value.clone())])),
            });
            let join = |all, more| call(format!("_merge{MODULE_MARK}_builtins"), vec![all, more]);
            let all = first.into_iter().chain(named).reduce(join).expect("there are arguments");
            return self.method_on(cx, object, name, &[all], &[], pos);
        }
        if !keywords.is_empty() && name != "sort" {
            return err(pos, format!("'{name}' takes no keyword arguments here"));
        }
        if object.ty.is_set() {
            return self.set_method(cx, object, name, args, pos);
        }
        if let (true, "count" | "index", [value]) = (object.ty.is_tuple(), name, args) {
            return self.tuple_search(cx, *object, value, name == "index", pos);
        }
        let container = object.ty;
        let (method, args, ty) = match (container, name, args) {
            (Type::List(_), "append", [value]) => {
                let mut value = Box::new(self.expr(cx, value)?);
                self.item_value(cx, &mut object, &mut value)?;
                return Ok(Expr { kind: ExprKind::Append { list: object, value }, ty: Type::None, pos });
            }
            (Type::List(_), "pop", [] | [_]) => {
                self.known_items(&object)?;
                let index = args.first().map(|i| self.index_or(cx, i, Builtin::Narrow)).transpose()?.map(Box::new);
                return Ok(Expr { ty: object.ty.item(), kind: ExprKind::Pop { list: object, index }, pos });
            }
            (Type::List(_), "sort", []) => {
                if let Some(key) = key_option(keywords) {
                    let reverse = self.reverse(cx, keywords, pos)?;
                    return self.by_key(cx, *object, key, reverse, Method::ListSortBy, pos);
                }
                self.orderable(&object, pos)?;
                (Method::ListSort, vec![self.reverse(cx, keywords, pos)?], Type::None)
            }
            (Type::List(_), "reverse", []) => (Method::ListReverse, vec![], Type::None),
            (Type::List(_), "clear", []) => (Method::ListClear, vec![], Type::None),
            (Type::List(_), "copy", []) => (Method::ListCopy, vec![], object.ty),
            (Type::List(_), "insert", [index, value]) => {
                let index = self.index_or(cx, index, Builtin::Narrow)?;
                let mut value = self.expr(cx, value)?;
                self.item_value(cx, &mut object, &mut value)?;
                (Method::ListInsert, vec![index, value], Type::None)
            }
            (Type::List(_), "remove" | "index" | "count", [value]) => {
                let mut value = self.expr(cx, value)?;
                self.item_value(cx, &mut object, &mut value)?;
                match name {
                    "remove" => (Method::ListRemove, vec![value], Type::None),
                    "index" => (Method::ListIndex, vec![value], Type::Int),
                    _ => (Method::ListCount, vec![value], Type::Int),
                }
            }
            (Type::List(_), "extend", [items]) => {
                let mut items = self.sequence(cx, items)?;
                self.extend(cx, &mut object, &mut items, pos)?;
                (Method::ListExtend, vec![items], Type::None)
            }
            (Type::Dict(..), "get", [key]) => self.get_or_none(cx, &mut object, Method::DictGet, key, pos)?,
            (Type::Dict(..), "get" | "pop", [key, ast::Expr { kind: ast::ExprKind::None, .. }]) => {
                let method = if name == "get" { Method::DictGet } else { Method::DictPopOr };
                self.get_or_none(cx, &mut object, method, key, pos)?
            }
            (Type::Dict(..), "get" | "pop" | "setdefault", [key, default]) => {
                let key = self.key(cx, &mut object, key)?;
                let mut default = self.expr(cx, default)?;
                if name != "setdefault" && object.ty.item().merge(default.ty).is_none() {
                    return self.get_or_other(cx, name == "pop", *object, key, default, pos);
                }
                self.item_value(cx, &mut object, &mut default)?;
                let method = match name {
                    "get" => Method::DictGet,
                    "pop" => Method::DictPopOr,
                    _ => Method::DictSetDefault,
                };
                let ty = object.ty.item();
                (method, vec![key, default], ty)
            }
            (Type::Dict(..), "pop", [key]) => {
                let key = self.key(cx, &mut object, key)?;
                self.known_items(&object)?;
                (Method::DictPop, vec![key], object.ty.item())
            }
            (Type::Dict(..), "popitem", []) => {
                self.known_items(&object)?;
                (Method::DictPopItem, vec![], Type::tuple(vec![object.ty.key(), object.ty.item()]))
            }
            (Type::Dict(..), "update", [other]) => {
                let is_pairs = |ty| matches!(ty, Type::List(_) | Type::Tuple(_) | Type::Row(_) | Type::Set(_) | Type::Iterator(_) | Type::View(..));
                let kind = match is_pairs(self.type_of(cx, other)?) {
                    true => ast::ExprKind::Call { function: "dict".into(), args: vec![other.clone()], keywords: Vec::new() },
                    false => other.kind.clone(),
                };
                let mut other = self.expr(cx, &ast::Expr { kind, pos: other.pos })?;
                self.some(&mut other, "TypeError: 'NoneType' object is not iterable");
                let mut other = self.dict_in(cx, other, "iterable")?;
                self.extend(cx, &mut object, &mut other, pos)?;
                (Method::DictUpdate, vec![other], Type::None)
            }
            (Type::Dict(..), "clear", []) => (Method::DictClear, vec![], Type::None),
            (Type::Dict(..), "copy", []) => (Method::DictCopy, vec![], object.ty),
            (Type::Dict(..), "keys" | "values" | "items", []) => {
                let view = match name {
                    "keys" => View::Keys,
                    "values" => View::Values,
                    _ => View::Items,
                };
                self.known_items(&object)?;
                return Ok(Expr { ty: Type::view(view, object.ty), kind: ExprKind::Same(object), pos });
            }
            _ => {
                let count = args.len();
                return err(pos, format!("method '{name}' of {container} with {count} argument(s) is not supported yet"));
            }
        };
        Ok(Expr { kind: ExprKind::Method { method, object, args }, ty, pos })
    }

    /// `get(key)` or `pop(key, None)`.
    fn get_or_none(
        &mut self,
        cx: &mut Context,
        dict: &mut Expr,
        method: Method,
        key: &ast::Expr,
        pos: Pos,
    ) -> Result<(Method, Vec<Expr>, Type)> {
        let key = self.key(cx, dict, key)?;
        // Until more is known, None would say too much.
        let ty = if dict.ty.item() == Type::Unknown { Type::Unknown } else { dict.ty.item().or_none() };
        if ty == Type::Unknown && self.strict {
            self.known_items(dict)?;
        }
        Ok((method, vec![key, Expr { kind: ExprKind::None, ty: Type::None, pos }], ty))
    }

    // ---- Assigning to patterns ----

    /// Assigns a value of type `ty`. With a `scope`, names become the hidden
    /// variables of a comprehension.
    fn bind(&mut self, cx: &mut Context, target: &ast::Expr, ty: Type, scope: Option<&str>) -> Result<Pattern> {
        let pos = target.pos;
        Ok(match &target.kind {
            ast::ExprKind::Name(name) => {
                let name = format!("{name}{}", scope.unwrap_or(""));
                Pattern::Var(self.assign(cx, &name, ty, pos)?)
            }
            ast::ExprKind::Index { base, index } => {
                let typed = self.expr(cx, base)?;
                self.no_slice(typed.ty, index)?;
                if let Some(bounds) = self.slice_bounds(typed.ty, index) {
                    let mut given = vec![typed];
                    for bound in &bounds {
                        given.push(self.expr(cx, bound)?);
                    }
                    return self.bind_call(cx, ty, pos, |s, cx, value| {
                        given.insert(0, value);
                        s.call_directly(cx, &format!("_set_slice{MODULE_MARK}_builtins"), None, Some(Given::plain(given)), pos)
                    });
                }
                if let Type::Class(_) = typed.ty {
                    let index = self.expr(cx, index)?;
                    return self.bind_call(cx, ty, pos, |s, cx, value| {
                        s.invoke(cx, typed, "__setitem__", Given::plain(vec![index, value]), 0, pos)
                    });
                }
                let (mut base, index) = self.subscript_of(cx, typed, index)?;
                self.item_type(cx, &mut base, ty, pos)?;
                self.known_items(&base)?;
                Pattern::Item { base, index }
            }
            ast::ExprKind::Attribute { object, name } => {
                if let Some(variable) = self.class_variable(cx, object, name)? {
                    return Ok(Pattern::Var(self.assign(cx, &variable, ty, pos)?));
                }
                let object = self.expr(cx, object)?;
                if self.asks_method(&object, special::SET) {
                    return self.bind_call(cx, ty, pos, |s, cx, value| s.ask_method(cx, &object, special::SET, name, vec![value], pos));
                }
                if self.is_property_of(&object, name) {
                    return self.bind_call(cx, ty, pos, |s, cx, value| match s.set_property(cx, object, name, value, pos)? {
                        Ok(call) => Ok(call),
                        Err(_) => unreachable!("this is a property"),
                    });
                }
                let (object, field) = self.attribute_target(cx, object, name, ty, pos)?;
                Pattern::Attribute { object, field: field.unwrap_or(Field { slot: 0, id: 0 }) }
            }
            ast::ExprKind::Tuple(targets) => {
                let star = targets.iter().position(|target| matches!(target.kind, ast::ExprKind::Starred(_)));
                // None is noticed when the program runs.
                let ty = ty.some();
                let types = match (ty, star) {
                    (Type::Tuple(items), Some(star)) => {
                        let after = targets.len() - star - 1;
                        if items.len() < star + after {
                            let (got, least) = (items.len(), star + after);
                            return err(pos, format!("cannot unpack {got} values into at least {least} targets"));
                        }
                        let (first, last) = (&items[..star], &items[items.len() - after..]);
                        let rest = Type::tuple(items[star..items.len() - after].to_vec());
                        let Some(item) = rest.common_item() else {
                            return err(targets[star].pos, "the values for a target with a star must have the same type");
                        };
                        [first, &[item.list()], last].concat()
                    }
                    (Type::Tuple(items), None) if items.len() == targets.len() => items.to_vec(),
                    (Type::Tuple(items), None) => {
                        return err(pos, format!("cannot unpack {} values into {} targets", items.len(), targets.len()));
                    }
                    (Type::List(item) | Type::Row(item), _) => {
                        let mut types = vec![*item; targets.len()];
                        if let Some(star) = star {
                            types[star] = item.list();
                        }
                        types
                    }
                    (Type::Str | Type::Bytes, _) => {
                        let mut types = vec![ty.item(); targets.len()];
                        if let Some(star) = star {
                            types[star] = ty.item().list();
                        }
                        types
                    }
                    (Type::Unknown, _) => vec![Type::Unknown; targets.len()],
                    _ => return err(pos, format!("cannot unpack {ty}")),
                };
                let bind = |(target, ty): (&ast::Expr, Type)| self.bind(cx, target, ty, scope);
                Pattern::Tuple(targets.iter().zip(types).map(bind).collect::<Result<_>>()?, pos)
            }
            ast::ExprKind::Starred(target) => Pattern::Starred(Box::new(self.bind(cx, target, ty, scope)?)),
            ast::ExprKind::Chain(targets) => {
                Pattern::Chain(targets.iter().map(|target| self.bind(cx, target, ty, scope)).collect::<Result<_>>()?)
            }
            _ => return err(pos, "can only assign to a name or an item"),
        })
    }

    /// A target that needs a call to assign it.
    fn bind_call(
        &mut self,
        cx: &mut Context,
        ty: Type,
        pos: Pos,
        call: impl FnOnce(&mut Self, &mut Context, Expr) -> Result<Expr>,
    ) -> Result<Pattern> {
        let name = format!("target@{}:{}", pos.line, pos.col);
        let var = self.assign(cx, &name, ty, pos)?;
        let value = self.load(cx, &name, pos)?;
        if value.ty == Type::Unknown {
            return Ok(Pattern::Var(var));
        }
        Ok(Pattern::Call { var, call: call(self, cx, value)? })
    }

    /// What the variables of a pattern say about the type of its value, of
    /// which `source` is known.
    fn pattern_type(&mut self, cx: &Context, pattern: &Pattern, source: Type) -> Type {
        if let (Type::Optional(inner), Pattern::Tuple(..)) = (source, pattern) {
            return self.pattern_type(cx, pattern, *inner).or_none();
        }
        match (pattern, source) {
            (Pattern::Var(var) | Pattern::Call { var, .. }, _) => self.variable(cx, *var).ty,
            (Pattern::Item { base, .. }, _) => base.ty.item(),
            (Pattern::Attribute { field, .. }, _) => self.fields.get(field.id).map_or(Type::Unknown, |field| field.ty),
            (Pattern::Starred(pattern), _) => self.pattern_type(cx, pattern, source),
            (Pattern::Chain(patterns), _) => {
                let merge = |ty: Type, part| ty.mix(self.pattern_type(cx, part, source)).unwrap_or(ty);
                patterns.iter().fold(source, merge)
            }
            (Pattern::Tuple(parts, _), Type::Tuple(items)) if parts.iter().any(Pattern::is_starred) => {
                let star = parts.iter().position(Pattern::is_starred).expect("checked");
                let after = parts.len() - star - 1;
                let mut types = items.to_vec();
                for (i, part) in parts.iter().enumerate() {
                    if i == star {
                        let rest = star..items.len() - after;
                        let item = Type::tuple(items[rest.clone()].to_vec()).common_item().unwrap_or_default();
                        let item = self.pattern_type(cx, part, item.list()).item();
                        types[rest].fill(item);
                    } else {
                        let at = if i < star { i } else { items.len() + i - parts.len() };
                        types[at] = self.pattern_type(cx, part, items[at]);
                    }
                }
                Type::tuple(types)
            }
            (Pattern::Tuple(parts, _), Type::Tuple(items)) => {
                Type::tuple(parts.iter().zip(items).map(|(p, ty)| self.pattern_type(cx, p, *ty)).collect())
            }
            (Pattern::Tuple(parts, _), Type::List(item) | Type::Row(item)) => {
                let merge = |ty: Type, part: &Pattern| {
                    let known = if part.is_starred() {
                        self.pattern_type(cx, part, item.list()).item()
                    } else {
                        self.pattern_type(cx, part, *item)
                    };
                    ty.mix(known).unwrap_or(ty)
                };
                let item = parts.iter().fold(*item, merge);
                if let Type::Row(_) = source { item.row() } else { item.list() }
            }
            _ => Type::Unknown,
        }
    }

    // ---- Iteration ----

    /// Types what a loop goes through, and says what it yields each time.
    fn iterable(&mut self, cx: &mut Context, iterable: &ast::Expr) -> Result<(Iterable, Type)> {
        let pos = iterable.pos;
        let mut parts = (true, false);
        if let Some(reversed) = self.reversed_object(cx, iterable)? {
            return self.iterable(cx, &reversed);
        }
        let mut object = match &iterable.kind {
            ast::ExprKind::Async(inner) => return self.async_iterable(cx, inner),
            ast::ExprKind::Call { .. } if self.is_builtin_call(iterable, "range") => {
                return Ok((Iterable::Range(Box::new(self.range(cx, iterable)?)), Type::Int));
            }
            ast::ExprKind::Call { args, .. } if self.is_builtin_call(iterable, "reversed") => match &args[..] {
                [inner] if self.is_builtin_call(inner, "range") => {
                    let range = Range { reversed: true, ..self.range(cx, inner)? };
                    return Ok((Iterable::Range(Box::new(range)), Type::Int));
                }
                _ => self.sequence(cx, iterable)?,
            },
            ast::ExprKind::Call { args, keywords, .. } if self.is_builtin_call(iterable, "enumerate") => {
                let (inner, start) = match (&args[..], &keywords[..]) {
                    ([inner], []) => (inner, None),
                    ([inner, start], []) => (inner, Some(start)),
                    ([inner], [(name, start)]) if name == "start" => (inner, Some(start)),
                    _ => return err(pos, "enumerate() takes something iterable and an optional start"),
                };
                let (inner, ty) = self.iterable(cx, inner)?;
                let start = match start {
                    Some(start) => self.index(cx, start)?,
                    None => Expr { kind: ExprKind::Int(0), ty: Type::Int, pos },
                };
                return Ok((Iterable::Enumerate { inner: Box::new(inner), start }, Type::tuple(vec![Type::Int, ty])));
            }
            ast::ExprKind::Call { args, keywords, .. } if self.is_builtin_call(iterable, "zip") => {
                if !keywords.is_empty() {
                    return err(pos, "options of zip() are not supported yet");
                }
                // With an empty list, there is nothing to go through.
                let is_simple = |arg: &ast::Expr| matches!(&arg.kind, ast::ExprKind::Name(_)) || matches!(&arg.kind, ast::ExprKind::List(items) if items.iter().all(sets::is_constant));
                let is_empty = |arg: &ast::Expr| matches!(&arg.kind, ast::ExprKind::List(items) if items.is_empty());
                if args.is_empty() || args.iter().all(is_simple) && args.iter().any(is_empty) {
                    let nothing = Expr { kind: ExprKind::List(Vec::new()), ty: Type::tuple(Vec::new()).list(), pos };
                    return self.iterate(cx, nothing, (true, false), pos);
                }
                let all = args.iter().map(|a| self.iterable(cx, a)).collect::<Result<Vec<_>>>()?;
                let (inner, types) = all.into_iter().unzip();
                return Ok((Iterable::Zip(inner), Type::tuple(types)));
            }
            ast::ExprKind::Call { function, args, keywords }
                if self.is_builtin_call(iterable, "map") || self.is_builtin_call(iterable, "filter") =>
            {
                if !keywords.is_empty() {
                    return err(pos, format!("{function}() takes no keyword arguments"));
                }
                if let [ast::Expr { kind: ast::ExprKind::Name(_), .. }, ast::Expr { kind: ast::ExprKind::List(items), .. }] = &args[..] {
                    if items.is_empty() {
                        let nothing = Expr { kind: ExprKind::List(Vec::new()), ty: Type::tuple(Vec::new()).list(), pos };
                        return self.iterate(cx, nothing, (true, false), pos);
                    }
                }
                return self.mapped(cx, args, function == "filter", pos);
            }
            ast::ExprKind::MethodCall { object, method, args, keywords }
                if ["keys", "values", "items"].contains(&method.as_str()) && args.is_empty() && keywords.is_empty() =>
            {
                let mut object = self.expr(cx, object)?;
                self.some_object(&mut object, method);
                match object.ty {
                    Type::Dict(..) | Type::Unknown => {
                        parts = (method != "values", method != "keys");
                        object
                    }
                    _ => self.expr(cx, iterable)?,
                }
            }
            ast::ExprKind::Set(items) if items.iter().all(sets::is_constant) => {
                let list = self.expr(cx, &ast::Expr { kind: ast::ExprKind::List(items.clone()), pos })?;
                self.set_from(cx, list, 3, pos)?
            }
            _ => self.list_or(cx, iterable)?,
        };
        self.some(&mut object, "TypeError: 'NoneType' object is not iterable");
        if object.ty.is_mixed() {
            object = self.mixed_items(cx, object, NOT_ITERABLE)?;
        }
        self.iterate(cx, object, parts, pos)
    }

    /// Types what `async for` goes through: an asynchronous generator, or an object for
    /// which one is made.
    fn async_iterable(&mut self, cx: &mut Context, inner: &ast::Expr) -> Result<(Iterable, Type)> {
        let pos = inner.pos;
        let mut object = self.expr(cx, inner)?;
        self.soften(&mut object);
        if let Type::Class(_) = object.ty {
            object = self.invoke(cx, object, "__aiter__", Given::plain(Vec::new()), 0, pos)?;
            if let Type::Class(_) = object.ty {
                object = self.call_directly(cx, &format!("_async_items{MODULE_MARK}_builtins"), None, Some(Given::plain(vec![object])), pos)?;
            }
        }
        match object.ty {
            Type::Iterator(steps) if steps.waits => Ok((Iterable::Iterator(object), steps.item)),
            Type::Unknown => Ok((Iterable::Sequence(object), Type::Unknown)),
            ty => err(pos, format!("'async for' needs an object with __aiter__, not {ty}")),
        }
    }

    /// Types a loop over a value. Of a dict, `parts` says whether it goes
    /// through the keys, and whether through the values.
    fn iterate(&mut self, cx: &mut Context, mut object: Expr, parts: (bool, bool), pos: Pos) -> Result<(Iterable, Type)> {
        object = self.tuple_in(cx, object)?;
        if matches!(object.ty, Type::Class(class) if class.0.name != library::FILE) {
            return self.object_iterable(cx, object, pos);
        }
        if object.ty.is_tuple() {
            object = self.tuple_to_list(cx, object)?;
        }
        if object.ty == Type::Bytes {
            object = Self::method_call(Method::BytesItems, object, Vec::new(), Type::Int.list());
        }
        Ok(match object.ty {
            Type::Unknown | Type::List(_) | Type::Str => {
                let ty = object.ty.item();
                (Iterable::Sequence(object), ty)
            }
            Type::Class(class) if class.0.name == library::FILE => (Iterable::Lines(object), Type::Str),
            Type::Dict(key, value) => {
                let (keys, values) = parts;
                let ty = match parts {
                    (true, true) => Type::tuple(vec![*key, *value]),
                    (true, _) => *key,
                    _ => *value,
                };
                (Iterable::Dict { dict: object, keys, values }, ty)
            }
            Type::Set(item) | Type::Frozen(item) => (Iterable::Dict { dict: object, keys: true, values: false }, *item),
            Type::Iterator(steps) if steps.waits => return err(pos, "only 'async for' can go through an asynchronous generator"),
            Type::Iterator(steps) => (Iterable::Iterator(object), steps.item),
            Type::View(view, key, value) => {
                let ty = match view {
                    View::Keys => *key,
                    View::Values => *value,
                    View::Items => Type::tuple(vec![*key, *value]),
                };
                (Iterable::Dict { dict: viewed(object), keys: view.keys(), values: view.values() }, ty)
            }
            Type::Coroutine(_) => return err(pos, "a coroutine cannot be iterated over; use 'await'"),
            ty => return err(pos, format!("cannot iterate over {ty}")),
        })
    }

    /// Types an expression of which only the items matter, so that a tuple
    /// written in place can be a list.
    fn list_or(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Expr> {
        match &expr.kind {
            ast::ExprKind::Tuple(items) => {
                self.expr(cx, &ast::Expr { kind: ast::ExprKind::List(items.clone()), pos: expr.pos })
            }
            _ => self.expr(cx, expr),
        }
    }

    fn tuple_to_list(&mut self, cx: &Context, mut tuple: Expr) -> Result<Expr> {
        let pos = tuple.pos;
        if self.settled && tuple.ty == Type::tuple(Vec::new()) {
            // Nothing says what the items would be, and there are none.
            return Ok(Expr { kind: ExprKind::List(Vec::new()), ty: Type::Int.list(), pos });
        }
        let Some(item) = tuple.ty.common_item() else {
            return err(pos, format!("the items of {} have different types; unpack it instead", tuple.ty));
        };
        if let Type::Tuple(types) = tuple.ty {
            // Lists in it with different types get the same one.
            self.refine(cx, &mut tuple, Type::tuple(vec![item; types.len()]));
        }
        let kind = ExprKind::Method { method: Method::TupleToList, object: Box::new(tuple), args: Vec::new() };
        Ok(Expr { kind, ty: item.list(), pos })
    }

    /// The opposite of the above. Only the type of the items is known.
    fn list_to_tuple(list: Expr) -> Expr {
        let (ty, pos) = (list.ty.item().row(), list.pos);
        Expr { kind: ExprKind::Method { method: Method::ListToTuple, object: Box::new(list), args: Vec::new() }, ty, pos }
    }

    /// `tuple.index(value)` or `tuple.count(value)`
    fn tuple_search(&mut self, cx: &mut Context, tuple: Expr, value: &ast::Expr, index: bool, pos: Pos) -> Result<Expr> {
        let mut value = self.expr(cx, value)?;
        let mut list = self.tuple_to_list(cx, tuple)?;
        self.item_value(cx, &mut list, &mut value)?;
        let method = if index { Method::TupleFind } else { Method::ListCount };
        Ok(Expr { pos, ..Self::method_call(method, list, vec![value], Type::Int) })
    }

    /// Passes on what the loop variables say about what is yielded.
    fn refine_iterable(&mut self, cx: &Context, iterable: &mut Iterable, ty: Type) -> Result<()> {
        match iterable {
            Iterable::Range(_) | Iterable::Lines(_) => {}
            Iterable::Sequence(sequence) => {
                // What the items go to can have more types than they have.
                self.refine_item(cx, sequence, sequence.ty.item().shaped(ty));
                self.known_items(sequence)?;
            }
            Iterable::Iterator(iterator) => {
                let ty = if let Type::Iterator(steps) = iterator.ty { steps.item.shaped(ty) } else { ty };
                self.refine(cx, iterator, Type::yields(ty));
            }
            Iterable::Dict { dict, keys, values } => {
                let dict_type = match (*keys, *values, ty) {
                    (true, true, Type::Tuple(&[key, value])) => Type::dict(dict.ty.key().shaped(key), dict.ty.item().shaped(value)),
                    (true, true, _) => Type::Unknown,
                    (true, _, item) if dict.ty.is_set() => dict.ty.set_of(dict.ty.item().shaped(item)),
                    (true, _, key) => Type::dict(dict.ty.key().shaped(key), Type::Unknown),
                    (_, _, value) => Type::dict(Type::Unknown, dict.ty.item().shaped(value)),
                };
                self.refine(cx, dict, dict_type);
                self.known_items(dict)?;
            }
            Iterable::Enumerate { inner, .. } => {
                let ty = if let Type::Tuple(&[_, ty]) = ty { ty } else { Type::Unknown };
                self.refine_iterable(cx, inner, ty)?;
            }
            Iterable::Zip(all) => {
                for (i, inner) in all.iter_mut().enumerate() {
                    let ty = if let Type::Tuple(types) = ty { types[i] } else { Type::Unknown };
                    self.refine_iterable(cx, inner, ty)?;
                }
            }
            Iterable::Map { inner, filter: true, .. } => self.refine_iterable(cx, inner, ty)?,
            Iterable::Map { call, .. } => self.refine(cx, call, ty),
            Iterable::Object { next, .. } => self.refine(cx, next, ty),
        }
        Ok(())
    }

    /// Assigns what a loop yields to its target.
    fn bind_loop(
        &mut self,
        cx: &mut Context,
        target: &ast::Expr,
        iterable: &mut Iterable,
        ty: Type,
        scope: Option<&str>,
    ) -> Result<Pattern> {
        let pattern = self.bind(cx, target, ty, scope)?;
        let ty = self.pattern_type(cx, &pattern, ty);
        self.refine_iterable(cx, iterable, ty)?;
        Ok(pattern)
    }

    /// Turns `reversed(object)` into `object.__reversed__()` if that exists.
    fn reversed_object(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Option<ast::Expr>> {
        let ast::ExprKind::Call { args, .. } = &expr.kind else { return Ok(None) };
        let [object] = &args[..] else { return Ok(None) };
        let simple = matches!(object.kind, ast::ExprKind::Name(_) | ast::ExprKind::Attribute { .. } | ast::ExprKind::Call { .. });
        if !simple || !self.is_builtin_call(expr, "reversed") {
            return Ok(None);
        }
        if ["reversed", "enumerate", "zip", "map", "filter", "range"].iter().any(|name| self.is_builtin_call(object, name)) {
            return Ok(None);
        }
        let Type::Class(class) = self.expr(cx, object)?.ty else { return Ok(None) };
        if !self.has_method(class, "__reversed__") {
            return Ok(None);
        }
        let (object, method) = (Box::new(object.clone()), "__reversed__".into());
        let kind = ast::ExprKind::MethodCall { object, method, args: Vec::new(), keywords: Vec::new() };
        Ok(Some(ast::Expr { kind, pos: expr.pos }))
    }

    fn is_builtin_call(&self, expr: &ast::Expr, name: &str) -> bool {
        matches!(&expr.kind, ast::ExprKind::Call { function, .. } if function == name)
            && !self.functions.contains_key(name)
    }

    /// Library functions and methods take anything iterable, but `range` is not a
    /// value here. Iterators and containers only need its items one by one,
    /// other modules get a list. `random` also takes ranges that are too large for
    /// one, as an object. `None` if there is nothing to change.
    pub(super) fn library_arguments(&self, name: &str, args: &[ast::Expr]) -> Option<Vec<ast::Expr>> {
        let is_random = name.ends_with(&format!("{MODULE_MARK}random"));
        if is_random || !args.iter().any(|arg| self.is_builtin_call(arg, "range")) {
            return None;
        }
        let function = if ["itertools", "collections"].iter().any(|module| name.contains(&format!("{MODULE_MARK}{module}"))) { "iter" } else { "list" };
        let convert = |arg: &ast::Expr| {
            if !self.is_builtin_call(arg, "range") {
                return arg.clone();
            }
            ast::Expr { kind: ast::ExprKind::Call { function: function.into(), args: vec![arg.clone()], keywords: Vec::new() }, pos: arg.pos }
        };
        Some(args.iter().map(convert).collect())
    }

    /// Types an argument that may be anything iterable, as a list.
    fn sequence(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Expr> {
        let pos = expr.pos;
        let is_items = matches!(&expr.kind, ast::ExprKind::MethodCall { method, args, .. }
            if method == "items" && args.is_empty());
        if is_items || ["range", "enumerate", "zip", "map", "filter"].iter().any(|name| self.is_builtin_call(expr, name)) {
            // The same as [i for i in ...].
            let name = || ast::Expr { kind: ast::ExprKind::Name("i".into()), pos };
            let clause = ast::Clause { target: name(), iterable: expr.clone(), conditions: Vec::new() };
            return self.comprehension(cx, &name(), None, &[clause], pos);
        }
        if let Some(reversed) = self.reversed_object(cx, expr)? {
            return self.sequence(cx, &reversed);
        }
        if let (ast::ExprKind::Call { args, keywords, .. }, true) = (&expr.kind, self.is_builtin_call(expr, "reversed")) {
            let ([inner], []) = (&args[..], &keywords[..]) else {
                return err(pos, format!("reversed() takes exactly one argument, got {}", args.len() + keywords.len()));
            };
            if ["reversed", "enumerate", "zip", "map", "filter"].iter().any(|name| self.is_builtin_call(inner, name))
                || matches!(self.expr(cx, inner), Ok(Expr { ty: Type::Iterator(_), .. }))
            {
                return err(inner.pos, "reversed() needs something with a length, such as a list");
            }
            let object = self.sequence(cx, inner)?;
            if object.ty == Type::Unknown {
                return Ok(object);
            }
            let ty = object.ty;
            let kind = ExprKind::Method { method: Method::ListReversed, object: Box::new(object), args: Vec::new() };
            return Ok(Expr { kind, ty, pos });
        }
        let mut method = Method::DictKeys;
        let mut object = match &expr.kind {
            ast::ExprKind::MethodCall { object, method: name, args, keywords }
                if (name == "keys" || name == "values") && args.is_empty() && keywords.is_empty() =>
            {
                if name == "values" {
                    method = Method::DictValues;
                }
                let mut object = self.expr(cx, object)?;
                self.some_object(&mut object, name);
                match object.ty {
                    Type::Dict(..) | Type::Unknown => object,
                    _ => self.expr(cx, expr)?,
                }
            }
            _ => self.list_or(cx, expr)?,
        };
        self.some(&mut object, "TypeError: 'NoneType' object is not iterable");
        if object.ty.is_mixed() {
            return self.mixed_items(cx, object, NOT_ITERABLE);
        }
        object = self.tuple_in(cx, object)?;
        if matches!(object.ty, Type::Class(class) if class.0.name != library::FILE) {
            let name = || ast::Expr { kind: ast::ExprKind::Name("i".into()), pos };
            let clause = ast::Clause { target: name(), iterable: expr.clone(), conditions: Vec::new() };
            return self.comprehension(cx, &name(), None, &[clause], pos);
        }
        if matches!(object.ty, Type::Iterator(_) | Type::View(..)) {
            return self.collect(cx, object);
        }
        let ty = match object.ty {
            Type::List(_) | Type::Unknown => return Ok(object),
            Type::Tuple(_) | Type::Row(_) => return self.tuple_to_list(cx, object),
            Type::Dict(key, _) if method == Method::DictKeys => key.list(),
            Type::Dict(_, value) => value.list(),
            Type::Set(item) | Type::Frozen(item) => {
                method = Method::SetItems;
                item.list()
            }
            Type::Str => {
                method = Method::StrChars;
                Type::Str.list()
            }
            Type::Bytes => {
                method = Method::BytesItems;
                Type::Int.list()
            }
            Type::Class(class) if class.0.name == library::FILE => {
                let kind = ast::ExprKind::MethodCall {
                    object: Box::new(expr.clone()),
                    method: "readlines".into(),
                    args: Vec::new(),
                    keywords: Vec::new(),
                };
                return self.expr(cx, &ast::Expr { kind, pos });
            }
            ty => return err(pos, format!("cannot iterate over {ty}")),
        };
        Ok(Expr { kind: ExprKind::Method { method, object: Box::new(object), args: Vec::new() }, ty, pos })
    }

    /// The loop variables of a comprehension are its own. They become local
    /// variables whose names no program can contain.
    fn comprehension(
        &mut self,
        cx: &mut Context,
        element: &ast::Expr,
        value: Option<&ast::Expr>,
        clauses: &[ast::Clause],
        pos: Pos,
    ) -> Result<Expr> {
        if self.never_filled(cx, &clauses[0].iterable)? {
            let iterable = self.expr(cx, behind_view(&clauses[0].iterable))?;
            let (kind, ty) = match value {
                Some(_) => (ExprKind::Dict(Vec::new()), Type::dict(Type::Unknown, Type::Unknown)),
                None => (ExprKind::List(Vec::new()), Type::Unknown.list()),
            };
            return Ok(self.never(cx.instance, vec![iterable], kind, ty, pos));
        }
        let (outer, flow) = (cx.scopes.len(), cx.flow.clone());
        let mut typed = Vec::new();
        for (i, clause) in clauses.iter().enumerate() {
            let (mut iterable, ty) = self.iterable(cx, &clause.iterable)?;
            if self.unpacks_object(&clause.target, ty) {
                // `for item in items for a, b in [item as a tuple]`
                let item = ast::Expr { kind: ast::ExprKind::Name(format!("item@{i}")), pos };
                let list = vec![Self::with_tuples(&item, &clause.target, ty)];
                let inner = ast::Clause { iterable: ast::Expr { kind: ast::ExprKind::List(list), pos }, ..clause.clone() };
                let outside = ast::Clause { target: item, iterable: clause.iterable.clone(), conditions: Vec::new() };
                let mut clauses = clauses.to_vec();
                clauses.splice(i..=i, [outside, inner]);
                cx.scopes.truncate(outer);
                cx.flow = flow;
                return self.comprehension(cx, element, value, &clauses, pos);
            }
            let scope = scopes::clause_scope(pos, i);
            let pattern = self.bind_loop(cx, &clause.target, &mut iterable, ty, Some(&scope))?;
            let mut names = HashSet::new();
            target_names(&clause.target, &mut names);
            cx.scopes.extend(names.into_iter().map(|name| (name.clone(), format!("{name}{scope}"))));
            let mut conditions = Vec::new();
            for condition in &clause.conditions {
                let condition = self.condition(cx, condition)?;
                self.suppose(cx, &condition, true);
                conditions.push(condition);
            }
            typed.push(Clause { pattern, iterable, conditions });
        }
        let element = Box::new(self.expr(cx, element)?);
        let value = value.map(|v| self.expr(cx, v)).transpose()?.map(Box::new);
        cx.scopes.truncate(outer);
        cx.flow = flow;
        let ty = match &value {
            Some(value) => Type::dict(element.ty, value.ty),
            None => element.ty.list(),
        };
        let mut result = Expr { kind: ExprKind::None, ty, pos };
        if value.is_some() {
            self.key_type(cx, &mut result, element.ty, element.pos)?;
        }
        result.kind = ExprKind::Comprehension { element, value, clauses: typed };
        Ok(result)
    }

    /// `tuple(...)`. The length must be known, because it is part of the type.
    fn tuple_from(&mut self, cx: &mut Context, args: &[ast::Expr], pos: Pos) -> Result<Expr> {
        let items = match args {
            [] => Vec::new(),
            [ast::Expr { kind: ast::ExprKind::List(items) | ast::ExprKind::Tuple(items), .. }] => items.clone(),
            [arg] => {
                let list = self.sequence(cx, arg)?;
                let is_empty = matches!(&list.kind, ExprKind::List(items) if items.is_empty());
                return Ok(match list.kind {
                    ExprKind::Method { method: Method::TupleToList, object, .. } if !self.is_builtin_call(arg, "list") => *object,
                    // Where a tuple is always empty, `sequence` makes a list.
                    _ if is_empty => Expr { kind: ExprKind::Tuple(Vec::new()), ty: Type::tuple(Vec::new()), pos },
                    _ if list.ty == Type::Unknown => list,
                    _ => Expr { pos, ..Self::list_to_tuple(list) },
                });
            }
            _ => return err(pos, format!("tuple() takes at most one argument, got {}", args.len())),
        };
        self.expr(cx, &ast::Expr { kind: ast::ExprKind::Tuple(items), pos })
    }

    /// The fields of a named tuple as a tuple, and the members of an enum. Other values stay as they are.
    pub(super) fn tuple_in(&mut self, cx: &Context, mut value: Expr) -> Result<Expr> {
        if let Some([class]) = self.classes_of(value.ty).as_deref() {
            // An enum stands for its members.
            if let Some((_, member)) = self.find_member(*class, made_classes::MEMBERS) {
                let pos = value.pos;
                return self.call_directly(cx, &member.key, None, Some(Given::plain(Vec::new())), pos);
            }
        }
        if !value.ty.some().is_named_tuple() {
            return Ok(value);
        }
        self.some(&mut value, "TypeError: 'NoneType' object is not iterable");
        let pos = value.pos;
        self.invoke(cx, value, TUPLE, Given::plain(Vec::new()), 0, pos)
    }

    /// Whether this is a named tuple without an `__eq__` of its own.
    pub(super) fn has_plain_equality(&self, class: Class) -> bool {
        class.0.is_named_tuple && self.find_method(class, "__eq__") == self.find_method(class, TUPLE)
    }

    /// Whether a named tuple of type `ty` is compared as a tuple with the other
    /// type. Objects of one class have methods for that, and other classes can
    /// have their own.
    fn compares_as_tuple(&self, ty: Type, other: Type) -> bool {
        let (Type::Class(class), other) = (ty.some(), other.some()) else { return false };
        let is_plain = |class: Class| self.has_plain_equality(class);
        let related = |a: Class, b: Class| a.is_a(b) || b.is_a(a);
        class.0.is_named_tuple && is_plain(class)
            && match other {
                Type::Class(other) => other.0.is_named_tuple && is_plain(other) && !related(class, other),
                Type::Unknown | Type::None => false,
                // It is not equal to a number, for example.
                other => !other.is_mixed(),
            }
    }

    /// Whether a loop with this target unpacks named tuples, or values of several types.
    fn unpacks_object(&self, target: &ast::Expr, ty: Type) -> bool {
        let ast::ExprKind::Tuple(targets) = &target.kind else { return false };
        match ty.some() {
            Type::Tuple(items) if items.len() == targets.len() => {
                targets.iter().zip(items).any(|(target, ty)| self.unpacks_object(target, *ty))
            }
            // Values of several types, such as tuples of different lengths.
            ty => ty.is_named_tuple() || ty.is_mixed(),
        }
    }

    /// The value of a loop, in which named tuples that the target unpacks become
    /// tuples, and values of several types lists.
    fn with_tuples(value: &ast::Expr, target: &ast::Expr, ty: Type) -> ast::Expr {
        let (ast::ExprKind::Tuple(targets), pos) = (&target.kind, value.pos) else { return value.clone() };
        let kind = match ty.some() {
            Type::Tuple(types) if types.len() == targets.len() => {
                let item = |(i, (target, ty)): (usize, (&ast::Expr, &Type))| {
                    let index = Box::new(ast::Expr { kind: ast::ExprKind::Integer(i as i64), pos });
                    let item = ast::Expr { kind: ast::ExprKind::Index { base: Box::new(value.clone()), index }, pos };
                    Self::with_tuples(&item, target, *ty)
                };
                ast::ExprKind::Tuple(targets.iter().zip(types).enumerate().map(item).collect())
            }
            ty if ty.is_named_tuple() => {
                ast::ExprKind::MethodCall { object: Box::new(value.clone()), method: TUPLE.into(), args: vec![], keywords: vec![] }
            }
            ty if ty.is_mixed() => {
                ast::ExprKind::Call { function: format!("_unpacked{MODULE_MARK}_builtins"), args: vec![value.clone()], keywords: vec![] }
            }
            _ => return value.clone(),
        };
        ast::Expr { kind, pos }
    }

    /// Types `object._replace(name=value, ...)` of a named tuple.
    fn replace_fields(&mut self, cx: &mut Context, mut object: Expr, class: Class, keywords: &[(String, ast::Expr)], pos: Pos) -> Result<Expr> {
        let fields = self.tuple_fields(class);
        let mut keywords = calls::written_out(keywords)?;
        if let Some((name, _)) = keywords.iter().find(|(name, _)| name != "**" && !fields.contains(name)) {
            return err(pos, format!("Got unexpected field names: ['{name}']"));
        }
        if self.family(class).into_iter().any(|other| other != class && self.classes[other.0.id].created) {
            return err(pos, format!("_replace() is not supported where the object can belong to a class derived from {}", class.0.name));
        }
        let name = format!("object@{}:{}", pos.line, pos.col);
        let var = self.assign_value(cx, &name, &mut object, pos)?;
        let new = |kind| ast::Expr { kind, pos };
        let source = new(ast::ExprKind::Name(name));
        let mut kept = vec![(var, object)];
        // Which fields a dict has is only known at run time. All values are then
        // evaluated first, in the order of the source.
        let mut options = None;
        if keywords.iter().any(|(name, _)| name == "**") {
            let mut keep = |s: &mut Self, name: String, value: &ast::Expr| {
                let mut typed = s.expr(cx, value)?;
                let var = s.assign_value(cx, &name, &mut typed, pos)?;
                kept.push((var, typed));
                Ok(new(ast::ExprKind::Name(name)))
            };
            for (i, (_, value)) in keywords.iter_mut().enumerate() {
                *value = keep(self, format!("value{i}@{}:{}", pos.line, pos.col), value)?;
            }
            let call = |name: &str, args| new(ast::ExprKind::Call { function: format!("{name}{MODULE_MARK}_builtins"), args, keywords: Vec::new() });
            let text = |text: String| new(ast::ExprKind::Str(text));
            let (dicts, named): (Vec<_>, Vec<_>) = keywords.into_iter().partition(|(name, _)| name == "**");
            let all = dicts.into_iter().map(|(_, dict)| dict).reduce(|all, more| call("_join_options", vec![all, more])).expect("there is one");
            let taken: Vec<&str> = named.iter().map(|(name, _)| name.as_str()).collect();
            let class_name = if class.0.is_named_tuple { String::new() } else { label(&class.0.name).to_string() };
            let checked = call("_new_fields", vec![all, text(fields.join(",")), text(taken.join(",")), text(class_name)]);
            options = Some(keep(self, format!("fields@{}:{}", pos.line, pos.col), &checked)?);
            keywords = named;
        }
        let value = |field: String| {
            if let Some((_, value)) = keywords.iter().find(|(name, _)| *name == field) {
                return (field, value.clone());
            }
            let mut value = new(ast::ExprKind::Attribute { object: Box::new(source.clone()), name: field.clone() });
            if let Some(options) = &options {
                let name = || Box::new(new(ast::ExprKind::Str(field.clone())));
                let options = || Box::new(options.clone());
                let condition = Box::new(new(ast::ExprKind::Contains { item: name(), container: options(), negated: false }));
                let then_value = Box::new(new(ast::ExprKind::Index { base: options(), index: name() }));
                value = new(ast::ExprKind::Conditional { condition, then_value, else_value: Box::new(value) });
            }
            (field, value)
        };
        let values: Vec<_> = fields.into_iter().map(value).collect();
        let body = self.construct(cx, class, &[], &values, pos)?;
        let ty = body.ty;
        let with = |body, (var, value)| Expr { kind: ExprKind::Let { var, value: Box::new(value), body: Box::new(body) }, ty, pos };
        Ok(kept.into_iter().rev().fold(body, with))
    }

    /// The values of a list of members of an `IntEnum` or `StrEnum`. Other lists
    /// stay as they are.
    fn enum_values(&mut self, cx: &mut Context, list: Expr, pos: Pos) -> Result<Expr> {
        let mut list = list;
        if !matches!(list.ty.item(), Type::Class(class) if class.0.value.is_some()) {
            return Ok(list);
        }
        let name = format!("members@{}:{}", pos.line, pos.col);
        let var = self.assign_value(cx, &name, &mut list, pos)?;
        let expr = |kind| ast::Expr { kind, pos };
        let item = || expr(ast::ExprKind::Name("member".into()));
        let value = expr(ast::ExprKind::Attribute { object: Box::new(item()), name: "value".into() });
        let clause = ast::Clause { target: item(), iterable: expr(ast::ExprKind::Name(name)), conditions: Vec::new() };
        let values = self.comprehension(cx, &value, None, &[clause], pos)?;
        let ty = values.ty;
        Ok(Expr { kind: ExprKind::Let { var, value: Box::new(list), body: Box::new(values) }, ty, pos })
    }

    /// The dict in an object of a class such as `Counter`. Other values stay as
    /// they are.
    pub(super) fn dict_in(&mut self, cx: &mut Context, value: Expr, wrong: &str) -> Result<Expr> {
        let pos = value.pos;
        let mut value = match value.ty {
            ty if ty.is_dict_object() => self.attribute_of(cx, value, "_data", pos)?,
            // `os.environ`
            Type::Class(class) if class.0.name == format!("_Environ{MODULE_MARK}os") => self.invoke(cx, value, "copy", Given::plain(Vec::new()), 0, pos)?,
            _ => value,
        };
        self.only(&mut value, |ty| matches!(ty, Type::Dict(..)), format!("TypeError: '{{}}' object is not {wrong}"));
        Ok(value)
    }

    /// `dict(...)` of a dict, or of something that yields pairs.
    fn dict_from(&mut self, cx: &mut Context, arg: &ast::Expr, pos: Pos) -> Result<Expr> {
        let is_dict = |ty: Type| ty.members().iter().any(|ty| matches!(ty, Type::Dict(..))) || ty.is_dict_object();
        if matches!(arg.kind, ast::ExprKind::Name(_)) || self.type_of(cx, arg).is_ok_and(is_dict) {
            let object = self.expr(cx, arg)?;
            let mut object = Box::new(self.dict_in(cx, object, "iterable")?);
            self.some(&mut object, "TypeError: 'NoneType' object is not iterable");
            if let ty @ Type::Dict(..) = object.ty {
                return Ok(Expr { kind: ExprKind::Method { method: Method::DictCopy, object, args: Vec::new() }, ty, pos });
            }
        }
        // As in CPython, an object with `keys` is a mapping, not pairs.
        if let Ok(Type::Class(class)) = self.type_of(cx, arg) {
            if self.has_method(class, "keys") {
                let ast::ExprKind::Name(_) = arg.kind else {
                    return self.call(cx, &format!("_dict_of_mapping{MODULE_MARK}_builtins"), std::slice::from_ref(arg), &[], pos);
                };
                // {key: arg[key] for key in arg.keys()}, without a function in
                // between, which would join copies of classes such as ChainMap.
                let key = ast::Expr { kind: ast::ExprKind::Name("key¦".into()), pos };
                let keys = ast::ExprKind::MethodCall { object: Box::new(arg.clone()), method: "keys".into(), args: Vec::new(), keywords: Vec::new() };
                let clause = ast::Clause { target: key.clone(), iterable: ast::Expr { kind: keys, pos }, conditions: Vec::new() };
                let value = ast::Expr { kind: ast::ExprKind::Index { base: Box::new(arg.clone()), index: Box::new(key.clone()) }, pos };
                return self.comprehension(cx, &key, Some(&value), &[clause], pos);
            }
        }
        // The same as {k: v for k, v in ...}.
        let name = |name: &str| ast::Expr { kind: ast::ExprKind::Name(name.into()), pos };
        let target = ast::Expr { kind: ast::ExprKind::Tuple(vec![name("k"), name("v")]), pos };
        let clause = ast::Clause { target, iterable: arg.clone(), conditions: Vec::new() };
        self.comprehension(cx, &name("k"), Some(&name("v")), &[clause], pos)
    }

    // ---- Formatting ----

    /// Types the parts of an f-string as one string.
    fn fstring(&mut self, cx: &mut Context, parts: &[ast::FStringPart], pos: Pos) -> Result<Expr> {
        let mut typed = Vec::new();
        for part in parts {
            let (value, conversion, spec) = match part {
                ast::FStringPart::Text(text) => {
                    typed.push(Expr { kind: ExprKind::Str(text.clone()), ty: Type::Str, pos });
                    continue;
                }
                ast::FStringPart::Value { value, conversion, spec } => (value, conversion, spec),
            };
            let value = self.expr(cx, value)?;
            let mut value = self.shown_sum(value)?;
            let to_string = |builtin, value: Expr| {
                let pos = value.pos;
                Expr { kind: ExprKind::Builtin { builtin, arg: Box::new(value) }, ty: Type::Str, pos }
            };
            let formats = match value.ty {
                Type::Class(class) => self.has_method(class, "__format__"),
                ty => ty.is_mixed() && self.has_format(ty),
            };
            match conversion {
                None => {}
                Some('r') => value = to_string(Builtin::Repr, value),
                // Without a spec or `__format__`, the value becomes a string below
                // anyway, which keeps the quicker ways for numbers.
                Some('s') if spec.is_empty() && !formats => {}
                Some('s') => value = to_string(Builtin::Str, value),
                Some(_) => value = self.native(cx, "str_ascii", vec![to_string(Builtin::Repr, value)], pos)?,
            }
            let formats = formats && conversion.is_none();
            typed.push(if spec.is_empty() && !formats {
                to_string(Builtin::Str, value)
            } else {
                let spec = self.fstring(cx, spec, pos)?;
                self.format_value(cx, value, spec)?
            });
        }
        Ok(Expr { kind: ExprKind::Concat(typed), ty: Type::Str, pos })
    }

    fn format_value(&mut self, cx: &Context, mut value: Expr, spec: Expr) -> Result<Expr> {
        let pos = value.pos;
        // None and most objects can be formatted if nothing says how.
        let is_empty = match &spec.kind {
            ExprKind::Str(text) => text.is_empty(),
            ExprKind::Concat(parts) => parts.is_empty(),
            _ => false,
        };
        let is_written = is_empty || matches!(spec.kind, ExprKind::Str(_)) || matches!(&spec.kind, ExprKind::Concat(parts) if matches!(parts[..], [Expr { kind: ExprKind::Str(_), .. }]));
        let can_be_none = value.ty.can_be_none() && !self.is_certain(cx, &value);
        if can_be_none && !value.ty.is_mixed() && value.ty != Type::None {
            if is_written && !is_empty && !value.ty.is_nullable() {
                self.some(&mut value, "TypeError: unsupported format string passed to NoneType.__format__");
            } else {
                return self.call_directly(cx, &format!("_format_optional{MODULE_MARK}_builtins"), None, Some(Given::plain(vec![value, spec])), pos);
            }
        }
        if value.ty.is_mixed() {
            return self.mixed_format(cx, value, spec, pos);
        }
        if matches!(value.ty, Type::Class(class) if self.has_method(class, "__format__")) {
            return Ok(self.object_builtin(cx, "format", vec![value, spec], pos)?.ok().expect("there is such a method"));
        }
        if !value.ty.is_numeric() && !matches!(value.ty, Type::Complex | Type::Str | Type::Unknown) {
            if is_empty || !is_written || value.ty == Type::None {
                return self.call_directly(cx, &format!("_format_plain{MODULE_MARK}_builtins"), None, Some(Given::plain(vec![value, spec])), pos);
            }
            return err(pos, format!("{} does not support formats; convert it with str() first", value.ty));
        }
        Ok(Expr { kind: ExprKind::Format { value: Box::new(value), spec: Box::new(spec) }, ty: Type::Str, pos })
    }

    /// Builtins whose argument can be anything iterable.
    fn sequence_builtin(
        &mut self,
        cx: &mut Context,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let key = if matches!(name, "sorted" | "min" | "max") { key_option(keywords) } else { None };
        if name != "sorted" && keywords.iter().any(|(option, _)| option != "key" || !matches!(name, "min" | "max")) {
            return err(pos, format!("options of {name}() are not supported yet"));
        }
        if let ("min" | "max", [_, _, ..], Some(key)) = (name, args, key) {
            let list = self.expr(cx, &ast::Expr { kind: ast::ExprKind::List(args.to_vec()), pos })?;
            let max = Expr { kind: ExprKind::Bool(name == "max"), ty: Type::Bool, pos };
            return self.by_key(cx, list, key, max, Method::ListExtremeBy, pos);
        }
        if let ("min" | "max", [_, _, ..]) = (name, args) {
            let args = args.iter().map(|a| self.expr(cx, a)).collect::<Result<Vec<_>>>()?;
            let mut ty = Type::Unknown;
            for arg in &args {
                ty = match ty.mix(arg.ty) {
                    Some(ty) if ty.is_ordered() => ty,
                    _ => return err(arg.pos, format!("{name}() needs values of one ordered type, found {}", arg.ty)),
                };
            }
            let mut args = args;
            if args.iter().any(|a| a.ty == Type::Unknown) {
                ty = Type::Unknown;
            }
            for arg in &mut args {
                self.refine(cx, arg, ty);
            }
            return Ok(Expr { kind: ExprKind::Extreme { args, max: name == "max" }, ty, pos });
        }
        if let ("sum", [items, rest @ ..]) = (name, args) {
            // Objects such as decimals, which the library adds up.
            let is_object = |ty: Type| matches!(ty, Type::Class(class) if class.0.value.is_none());
            let start = rest.first().map(|start| self.type_of(cx, start)).transpose()?;
            if rest.len() < 2 && (start.is_some_and(is_object) || self.type_of(cx, items).is_ok_and(|ty| is_object(ty.item()) || ty.item().members().into_iter().any(is_object) || matches!(ty, Type::Tuple(items) if items.first().is_some_and(|ty| is_object(*ty))))) {
                return self.call(cx, &format!("_add_up{MODULE_MARK}_builtins"), args, &[], pos);
            }
        }
        let arg = match (name, args) {
            ("list", []) => return Ok(Expr { kind: ExprKind::List(Vec::new()), ty: Type::Unknown.list(), pos }),
            ("dict", []) => {
                let ty = Type::dict(Type::Unknown, Type::Unknown);
                return Ok(Expr { kind: ExprKind::Dict(Vec::new()), ty, pos });
            }
            ("dict", [arg]) => return self.dict_from(cx, arg, pos),
            ("set", []) => return self.set_from(cx, Expr { kind: ExprKind::List(Vec::new()), ty: Type::Unknown.list(), pos }, 0, pos),
            ("set", [arg]) => return self.set_of(cx, arg, pos),
            ("frozenset", []) => {
                let empty = Expr { kind: ExprKind::List(Vec::new()), ty: Type::Unknown.list(), pos };
                return Ok(Self::frozen(self.set_from(cx, empty, 0, pos)?));
            }
            ("frozenset", [arg]) => return self.frozenset_of(cx, arg, pos),
            ("tuple", _) => return self.tuple_from(cx, args, pos),
            ("sum" | "any" | "all", [arg]) => match self.fold(cx, name, arg, pos)? {
                Ok(fold) => return Ok(fold),
                Err(list) => list,
            },
            (_, [arg]) => self.sequence(cx, arg)?,
            _ => return err(pos, format!("{name}() with {} argument(s) is not supported yet", args.len())),
        };
        if arg.ty == Type::Unknown {
            return Ok(arg);
        }
        let item = arg.ty.item();
        if let Some(key) = key {
            let (method, option) = match name {
                "sorted" => (Method::ListSortedBy, self.reverse(cx, keywords, pos)?),
                _ => (Method::ListExtremeBy, Expr { kind: ExprKind::Bool(name == "max"), ty: Type::Bool, pos }),
            };
            return self.by_key(cx, arg, key, option, method, pos);
        }
        let arg = if name == "sum" { self.enum_values(cx, arg, pos)? } else { arg };
        let item = if name == "sum" { arg.ty.item() } else { item };
        let (method, args, ty) = match name {
            // These are new lists, which need no copy.
            "list" if matches!(arg.kind, ExprKind::Comprehension { .. } | ExprKind::Method {
                method: Method::TupleToList | Method::DictKeys | Method::DictValues | Method::SetItems | Method::StrChars | Method::BytesItems
                    | Method::ListReversed | Method::ListSorted | Method::StrSplit | Method::StrSplitOn, .. }) => return Ok(arg),
            "any" => (Method::ListAny, vec![], Type::Bool),
            "all" => (Method::ListAll, vec![], Type::Bool),
            "list" => (Method::ListCopy, vec![], arg.ty),
            "sorted" => {
                self.orderable(&arg, pos)?;
                (Method::ListSorted, vec![self.reverse(cx, keywords, pos)?], arg.ty)
            }
            "sum" if item.is_mixed() => return self.mixed_sum(arg, pos),
            "sum" => match item.some() {
                Type::Big | Type::Int | Type::Bool => (Method::ListSumBig, vec![], Type::Big),
                Type::Unknown => (Method::ListSumInt, vec![], Type::Int),
                Type::Complex => (Method::ListSumComplex, vec![], Type::Complex),
                Type::Float => (Method::ListSumFloat, vec![], Type::Float),
                _ => return err(pos, format!("cannot add up {item} items")),
            },
            _ => {
                self.orderable(&arg, pos)?;
                self.known_items(&arg)?;
                let max = Expr { kind: ExprKind::Bool(name == "max"), ty: Type::Bool, pos };
                (Method::ListExtreme, vec![max], item)
            }
        };
        Ok(Expr { kind: ExprKind::Method { method, object: Box::new(arg), args }, ty, pos })
    }

    // ---- Expressions ----

    /// Types an expression of which only the truth value matters. Unlike in a
    /// value context, `and` and `or` may then mix operand types.
    fn condition(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Expr> {
        let kind = match &expr.kind {
            ast::ExprKind::Unary { op: UnaryOp::Not, operand } => {
                ExprKind::Not(Box::new(self.condition(cx, operand)?))
            }
            ast::ExprKind::Logical { left, op, right } => {
                let left = Box::new(self.condition(cx, left)?);
                let known = if let ExprKind::Bool(result) = left.kind { Some(result) } else { calls::known(&left) };
                match known {
                    Some(result) if result == (*op == LogicalOp::Or) => return Ok(*left),
                    Some(_) => return self.condition(cx, right),
                    None => {}
                }
                let before = cx.flow.clone();
                self.suppose(cx, &left, *op == LogicalOp::And);
                let right = Box::new(self.branch(cx, right, true)?);
                cx.flow = join(before, cx.flow.take());
                match op {
                    LogicalOp::And => ExprKind::And(left, right),
                    LogicalOp::Or => ExprKind::Or(left, right),
                }
            }
            ast::ExprKind::Integer(n) => ExprKind::Bool(*n != 0),
            ast::ExprKind::BigInteger(_) => ExprKind::Bool(true),
            // Whether there are any `**kwargs`, for functions that are compiled for each call.
            ast::ExprKind::Name(_) if expr.pos.in_library() && self.keyword_names(cx, expr).is_some() => {
                ExprKind::Bool(self.keyword_names(cx, expr).is_some_and(|names| !names.is_empty()))
            }
            _ => {
                let value = self.expr(cx, expr)?;
                if value.ty == Type::Bool {
                    return Ok(value);
                }
                ExprKind::Truthy(Box::new(value))
            }
        };
        Ok(Expr { kind, ty: Type::Bool, pos: expr.pos })
    }

    fn expr(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Expr> {
        if let (true, ast::ExprKind::Call { function, args, .. }) = (self.strict, &expr.kind) {
            if function == special::FIELDS {
                // The function that it calls has no place in the source for this error.
                let ty = self.type_of(cx, &args[0])?;
                self.function_order(ty, self.function_names(ty), expr.pos)?;
            }
        }
        let result = self.any_expr(cx, expr);
        if let Ok(value) = &result {
            self.note_type(value.ty);
        }
        result.map_err(|error| {
            if !error.pos.in_library() || expr.pos.in_library() {
                return error;
            }
            // The program is at fault, not the library.
            CompileError { pos: expr.pos, message: format!("in this call of a library function: {}", error.message) }
        })
    }

    fn any_expr(&mut self, cx: &mut Context, expr: &ast::Expr) -> Result<Expr> {
        let pos = expr.pos;
        if let Some(test) = self.type_test(cx, expr)? {
            return Ok(test);
        }
        let (kind, ty) = match &expr.kind {
            ast::ExprKind::Integer(n) => (ExprKind::Int(*n), Type::Int),
            ast::ExprKind::BigInteger(digits) => (ExprKind::BigInt(bigint::literal(digits)), Type::Big),
            ast::ExprKind::Float(n) => (ExprKind::Float(*n), Type::Float),
            ast::ExprKind::Imaginary(n) => return Ok(Self::imaginary(*n, pos)),
            ast::ExprKind::Bool(b) => (ExprKind::Bool(*b), Type::Bool),
            ast::ExprKind::Str(s) => (ExprKind::Str(s.clone()), Type::Str),
            ast::ExprKind::Bytes(s) => {
                return Ok(Self::as_bytes(Expr { kind: ExprKind::Str(s.clone()), ty: Type::Str, pos }));
            }
            ast::ExprKind::None => (ExprKind::None, Type::None),
            ast::ExprKind::Name(name) => return self.load(cx, name, pos),
            ast::ExprKind::Unary { op: UnaryOp::Not, .. } => return self.condition(cx, expr),
            ast::ExprKind::Unary { op, operand } => {
                let value = self.expr(cx, operand)?;
                return self.unary(cx, *op, value, pos);
            }
            ast::ExprKind::Binary { left: first, op, right: second } => {
                let mut left = self.expr(cx, first)?;
                let mut right = self.expr(cx, second)?;
                let has_dict = |ty: Type| ty.members().iter().any(|ty| matches!(ty, Type::Dict(..)));
                let one_is_dict = matches!(left.ty, Type::Dict(..)) || matches!(right.ty, Type::Dict(..));
                if *op == BinaryOp::BitOr && one_is_dict && has_dict(left.ty) && has_dict(right.ty) {
                    let args = [(**first).clone(), (**second).clone()];
                    return self.call(cx, &format!("_merge{MODULE_MARK}_builtins"), &args, &[], pos);
                }
                if let BinaryOp::Add | BinaryOp::Mul | BinaryOp::Mod = op {
                    // Unless the class says what the operator does.
                    if left.ty.is_named_tuple() && self.has_operator(left.ty, *op) || right.ty.is_named_tuple() && self.has_operator(right.ty, *op) {
                        return self.binary(cx, left, *op, right, pos);
                    }
                    left = self.tuple_in(cx, left)?;
                    right = self.tuple_in(cx, right)?;
                }
                return self.binary(cx, left, *op, right, pos);
            }
            ast::ExprKind::List(items) => {
                let mut typed = Vec::new();
                let mut ty = Type::Unknown;
                for item in items {
                    let item = self.expr(cx, item)?;
                    let Some(merged) = ty.mix(item.ty) else {
                        return err(item.pos, format!("all items of a list must have the same type, found {ty} and {}", item.ty));
                    };
                    ty = merged;
                    typed.push(item);
                }
                for item in &mut typed {
                    self.refine(cx, item, ty);
                }
                (ExprKind::List(typed), ty.list())
            }
            ast::ExprKind::Index { base, index } => {
                if self.class_ref(cx, base).is_some_and(|class| self.is_enum(class)) {
                    // `Color["RED"]`
                    return self.method(cx, base, made_classes::NAMED, std::slice::from_ref(&**index), &[], pos);
                }
                let base = self.expr(cx, base)?;
                return self.index_of(cx, base, index, pos);
            }
            ast::ExprKind::Slice { base, lower, upper, step } => {
                let base = self.expr(cx, base)?;
                return self.slice_of(cx, base, [lower, upper, step], pos);
            }
            ast::ExprKind::Named { name, value } => {
                let mut value = self.expr(cx, value)?;
                let outer = cx.instance != 0 && self.functions[&self.instances[cx.instance].name].nonlocals.contains(name);
                if !name.contains('@') && ((cx.scoped(name) != name && !outer) || self.resolve(cx, name).is_none()) {
                    return err(pos, format!("':=' cannot assign to '{name}' here"));
                }
                let var = self.assign_value(cx, name, &mut value, pos)?;
                let ty = value.ty;
                (ExprKind::Keep { var, value: Box::new(value) }, ty)
            }
            ast::ExprKind::Chain(_) => unreachable!("only a target"),
            ast::ExprKind::Tuple(items) => {
                let items = items.iter().map(|i| self.expr(cx, i)).collect::<Result<Vec<_>>>()?;
                let ty = Type::tuple(items.iter().map(|i| i.ty).collect());
                (ExprKind::Tuple(items), ty)
            }
            ast::ExprKind::FString(parts) => return self.fstring(cx, parts, pos),
            ast::ExprKind::Dict(items) => {
                let mut dict = Expr { kind: ExprKind::None, ty: Type::dict(Type::Unknown, Type::Unknown), pos };
                let mut typed = Vec::new();
                for (key, value) in items {
                    let key = self.key(cx, &mut dict, key)?;
                    let value = self.expr(cx, value)?;
                    let Some(ty) = dict.ty.mix(Type::dict(Type::Unknown, value.ty)) else {
                        let known = dict.ty.item();
                        return err(value.pos, format!("all values of a dict must have the same type, found {known} and {}", value.ty));
                    };
                    dict.ty = ty;
                    typed.push((key, value));
                }
                for (_, value) in &mut typed {
                    self.refine(cx, value, dict.ty.item());
                }
                (ExprKind::Dict(typed), dict.ty)
            }
            ast::ExprKind::Set(items) => {
                let constant = items.len() > 2 && items.iter().all(sets::is_constant);
                let list = self.expr(cx, &ast::Expr { kind: ast::ExprKind::List(items.clone()), pos })?;
                return self.set_from(cx, list, constant as i64, pos);
            }
            ast::ExprKind::SetOf(list) => {
                let list = self.expr(cx, list)?;
                return self.set_from(cx, list, 0, pos);
            }
            ast::ExprKind::Comprehension { element, value, clauses } => {
                if self.is_empty_tuple(cx, &clauses[0].iterable)? {
                    let (kind, ty) = match value {
                        Some(_) => (ExprKind::Dict(Vec::new()), Type::dict(Type::Unknown, Type::Unknown)),
                        None => (ExprKind::List(Vec::new()), Type::Unknown.list()),
                    };
                    return Ok(Expr { kind, ty, pos });
                }
                return self.comprehension(cx, element, value.as_deref(), clauses, pos);
            }
            ast::ExprKind::MethodCall { object, method, args, keywords } => {
                return self.method(cx, object, method, args, keywords, pos);
            }
            ast::ExprKind::Starred(_) => {
                return err(pos, "'*' only works on the left of '=', and in calls of print() and of functions, methods and classes in this file");
            }
            ast::ExprKind::Attribute { object, name } => {
                if let Some(method) = self.builtin_method(cx, object, name, pos) {
                    return Ok(method);
                }
                if let Some(type_name) = self.type_name(cx, object, name, pos)? {
                    return Ok(type_name);
                }
                return self.attribute(cx, object, name, pos);
            }
            ast::ExprKind::Is { left, right, negated } => {
                let (mut left, right) = (Box::new(self.expr(cx, left)?), Box::new(self.expr(cx, right)?));
                self.meet(left.ty, right.ty);
                if right.ty == Type::None && self.is_function(cx, &left) {
                    // Tells `known` that this is not None.
                    let ty = left.ty;
                    left = Box::new(Expr { ty, pos, kind: ExprKind::Unwrap { value: left, message: "TypeError: this is None".into() } });
                }
                if let (true, Type::Bool, _) | (_, Type::Bool, true) = (left.ty.is_mixed(), if left.ty.is_mixed() { right.ty } else { left.ty }, right.ty.is_mixed()) {
                    return self.mixed_is_bool(cx, *left, *right, *negated, pos);
                }
                let has_identity = |ty: Type| {
                    ty.is_nullable()
                        || ty.some() == Type::None
                        || matches!(ty, Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) | Type::Iterator(_) | Type::Task(_) | Type::Unknown)
                };
                let none = left.ty == Type::None || right.ty == Type::None;
                let is_simple = |ty: Type| matches!(ty, Type::Int | Type::Big | Type::Float | Type::Bool | Type::Str | Type::Bytes | Type::Complex | Type::Tuple(_) | Type::Row(_));
                let is_other = |ty: Type| matches!(ty.some(), Type::Class(_) | Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Iterator(_));
                if is_simple(left.ty) && is_other(right.ty) || is_other(left.ty) && is_simple(right.ty) {
                    return Ok(self.never(cx.instance, vec![*left, *right], ExprKind::Bool(*negated), Type::Bool, pos));
                }
                if !self.strict && (left.ty == Type::Unknown || right.ty == Type::Unknown) {
                    return Ok(Expr { kind: ExprKind::None, ty: Type::Unknown, pos });
                }
                if !none && (left.ty.is_mixed() || right.ty.is_mixed()) {
                    return self.mixed_is(cx, *left, *right, *negated, pos);
                }
                if !none && !(has_identity(left.ty.some()) && has_identity(right.ty.some())) {
                    return err(pos, format!("use == to compare {} with {}", left.ty, right.ty));
                }
                (ExprKind::Is { left, right, negated: *negated }, Type::Bool)
            }
            ast::ExprKind::Contains { item, container, negated } => {
                let source = container;
                let item = Box::new(self.expr(cx, item)?);
                let is_view = matches!(&container.kind, ast::ExprKind::MethodCall { method, .. }
                    if method == "keys" || method == "values");
                let container = if is_view { self.sequence(cx, container)? } else { self.list_or(cx, container)? };
                let mut container = container;
                if let Some([class]) = self.classes_of(container.ty).as_deref() {
                    if let Some((_, member)) = self.find_member(*class, made_classes::HAS) {
                        let has = self.call_directly(cx, &member.key, None, Some(Given::plain(vec![*item])), pos)?;
                        return Ok(if *negated { Expr { kind: ExprKind::Not(Box::new(has)), ty: Type::Bool, pos } } else { has });
                    }
                }
                let message = "TypeError: argument of type 'NoneType' is not iterable";
                self.some(&mut container, message);
                let container = self.tuple_in(cx, container)?;
                let is_tuple = container.ty.is_tuple();
                let container = if is_tuple { self.tuple_to_list(cx, container)? } else { container };
                let mut container = Box::new(container);
                self.soften(&mut container);
                if matches!(container.ty, Type::Class(class) if !self.has_method(class, "__contains__")) {
                    // Goes through all items.
                    *container = self.sequence(cx, source)?;
                }
                match container.ty {
                    Type::View(View::Keys, ..) => container = Box::new(viewed(*container)),
                    Type::View(..) => container = Box::new(self.collect(cx, *container)?),
                    Type::Iterator(_) => return self.in_iterator(cx, *item, *container, *negated, pos),
                    _ => {}
                }
                self.meet(item.ty, container.ty.item());
                return self.contains(cx, *item, *container, *negated, pos);
            }
            ast::ExprKind::Compare { first, rest } if rest.len() > 1 && self.chains_objects(cx, first, rest)? => {
                // `a < b < c` is `a < (x := b) and x < c`.
                let new = |kind, pos| ast::Expr { kind, pos };
                let mut left = (**first).clone();
                let mut all: Option<ast::Expr> = None;
                for (i, (op, right)) in rest.iter().enumerate() {
                    let (mut right, at) = (right.clone(), right.pos);
                    let mut next = None;
                    if i + 1 < rest.len() && !matches!(right.kind, ast::ExprKind::Name(_)) {
                        let name = format!("chain@{}:{}", at.line, at.col);
                        next = Some(new(ast::ExprKind::Name(name.clone()), at));
                        right = new(ast::ExprKind::Named { name, value: Box::new(right) }, at);
                    }
                    let next = next.unwrap_or_else(|| right.clone());
                    let pair = new(ast::ExprKind::Compare { first: Box::new(std::mem::replace(&mut left, next)), rest: vec![(*op, right)] }, pos);
                    all = Some(match all {
                        Some(before) => new(ast::ExprKind::Logical { left: Box::new(before), op: LogicalOp::And, right: Box::new(pair) }, pos),
                        None => pair,
                    });
                }
                return self.expr(cx, &all.expect("there are at least two"));
            }
            ast::ExprKind::Compare { first, rest } => {
                let mut first = Box::new(self.expr(cx, first)?);
                if let [(_, right)] = &rest[..] {
                    let ty = self.type_of(cx, right)?;
                    if self.compares_as_tuple(first.ty, ty) {
                        *first = self.tuple_in(cx, *first)?;
                    }
                }
                let mut left = first.ty;
                let mut typed = Vec::new();
                let mut certain = None;
                for (op, right) in rest {
                    let mut right = self.expr(cx, right)?;
                    if self.compares_as_tuple(right.ty, left) {
                        right = self.tuple_in(cx, right)?;
                    }
                    self.meet(left, right.ty);
                    left.members().iter().for_each(|a| right.ty.members().iter().for_each(|b| self.note_contents(*a, *b)));
                    // The first two operands are always evaluated.
                    certain.get_or_insert_with(|| cx.flow.clone());
                    let equality = matches!(op, ast::CompareOp::Eq | ast::CompareOp::Ne);
                    let none = left == Type::None || right.ty == Type::None;
                    let defines = |ty: Type| matches!(ty, Type::Class(class)
                        if !self.has_plain_equality(class) && (self.has_method(class, "__eq__") || self.has_method(class, "__ne__")));
                    if none && equality && rest.len() == 1 && (defines(left) || defines(right.ty)) {
                        let object = if left == Type::None { right } else { *first };
                        return Ok(self.equals_none(cx, object, *op, pos)?.expect("this is an object"));
                    }
                    if rest.len() == 1 && self.can_order(left, *op, right.ty) {
                        return self.ordering(cx, *first, *op, right, pos);
                    }
                    if none && (equality || !self.strict) {
                        left = right.ty;
                        typed.push((*op, right));
                        continue;
                    }
                    // The lowering checks for None, once both are evaluated.
                    left = left.some();
                    if equality && rest.len() == 1 && self.asks_objects(left, right.ty) {
                        return self.equality(cx, *first, *op, right, pos);
                    }
                    if left.is_mixed() || right.ty.is_mixed() {
                        // They are compared by what they are.
                        left = right.ty;
                        typed.push((*op, right));
                        continue;
                    }
                    if let (Type::Class(a), Type::Class(b)) = (left, right.ty) {
                        if *op == ast::CompareOp::Ne && self.has_method(a, "__ne__") {
                            let differ = |s: &mut Self, left: Expr, mut right: Vec<Expr>, _: Type| {
                                s.reflected_unequal(cx, left, right.remove(0), pos)
                            };
                            let result = if self.uses_not_implemented {
                                self.with_fallback(cx, *first, "__ne__", vec![right], pos, differ)?
                            } else {
                                self.invoke(cx, *first, "__ne__", Given::plain(vec![right]), 0, pos)?
                            };
                            return Ok(Expr { kind: ExprKind::Truthy(Box::new(result)), ty: Type::Bool, pos });
                        }
                        if equality && rest.len() == 1 && a.0.group != b.0.group && (defines(left) || defines(right.ty)) {
                            return self.equals_other(cx, *first, *op, right, pos);
                        }
                        self.comparable(a, *op, b, right.pos)?;
                        left = right.ty;
                        typed.push((*op, right));
                        continue;
                    }
                    if left.is_tuple() && right.ty.some().is_tuple() {
                        // Whether the items can be compared shows when the
                        // program runs.
                        if equality || (left.is_ordered() && right.ty.is_ordered()) {
                            if let Some(ty) = left.merge(right.ty.some()) {
                                self.refine(cx, &mut right, ty);
                            }
                            left = right.ty;
                            typed.push((*op, right));
                            continue;
                        }
                    }
                    if (left.is_tuple() || left.is_set() || matches!(left, Type::List(_) | Type::Dict(..))) && right.ty != Type::Unknown {
                        let other = right.ty.some();
                        // Sets and frozensets can be compared.
                        let merged = if left.is_set() && other.is_set() { left.item().merge(other.item()).map(|item| other.set_of(item)) } else { left.merge(other) };
                        if let Some(ty) = merged.filter(|ty| equality || ty.is_ordered() || ty.is_set()) {
                            // An always empty list on the left has no items to
                            // compare, so only the right side is completed.
                            self.refine(cx, &mut right, ty);
                            left = ty;
                            typed.push((*op, right));
                            continue;
                        }
                    }
                    let is_container = |ty: Type| ty.is_tuple() || ty.is_set() || matches!(ty, Type::List(_) | Type::Dict(..));
                    let comparable = left == Type::Unknown
                        || (equality && (left.is_unlike(right.ty.some()) || (is_container(left) && is_container(right.ty.some()))))
                        || right.ty == Type::Unknown
                        || (equality && matches!((left, right.ty), (Type::Function(_), Type::Function(_))))
                        || (equality && matches!((left.some(), right.ty.some()), (Type::Task(_), Type::Task(_)) | (Type::Iterator(_), Type::Iterator(_)) | (Type::Coroutine(_), Type::Coroutine(_))))
                        || (left.is_numeric() && right.ty.some().is_numeric())
                        || (equality && [left, right.ty.some()].iter().all(|ty| ty.is_numeric() || *ty == Type::Complex))
                        || (left == right.ty.some() && matches!(left, Type::Str | Type::Bytes));
                    if !comparable {
                        if let (true, false, Type::List(_), Type::List(_), 1) = (pos.in_library(), equality, left, right.ty, rest.len()) {
                            // Such as the method `__lt__` of a deque, which the program need not use.
                            let sign = Expr { kind: ExprKind::Str(op.symbol().into()), ty: Type::Str, pos };
                            let given = Given::plain(vec![*first, right, sign]);
                            return self.call_directly(cx, &format!("_order_lists{MODULE_MARK}_builtins"), None, Some(given), pos);
                        }
                        return err(right.pos, format!("cannot compare {left} with {}", right.ty));
                    }
                    left = right.ty;
                    typed.push((*op, right));
                }
                cx.flow = certain.unwrap_or_default();
                (ExprKind::Compare { first, rest: typed }, Type::Bool)
            }
            ast::ExprKind::Logical { left, op, right } => {
                let mut left = Box::new(self.expr(cx, left)?);
                if left.ty == Type::None && calls::is_loaded(&left) {
                    return if *op == LogicalOp::Or { self.expr(cx, right) } else { Ok(*left) };
                }
                if let (Type::Bool, Some(result)) = (left.ty, calls::known(&left)) {
                    return if result == (*op == LogicalOp::And) { self.expr(cx, right) } else { Ok(*left) };
                }
                let before = cx.flow.clone();
                // What the left side says if the right one is evaluated.
                let truth = Expr { kind: ExprKind::Truthy(left), ty: Type::Bool, pos };
                self.suppose(cx, &truth, *op == LogicalOp::And);
                let ExprKind::Truthy(inside) = truth.kind else { unreachable!("made above") };
                left = inside;
                let mut right = Box::new(self.branch(cx, right, false)?);
                if let ExprKind::Fail(_) = right.kind {
                    right.ty = left.ty;
                }
                cx.flow = join(before, cx.flow.take());
                // `x or y` is only `x` if that is not None.
                let kept = match (op, left.ty) {
                    (LogicalOp::Or, Type::None) => Type::Unknown,
                    (LogicalOp::Or, ty) => ty.some(),
                    (LogicalOp::And, ty) => ty,
                };
                let Some(ty) = kept.mix(right.ty) else {
                    return err(pos, format!("both branches must have the same type, found {} and {}", left.ty, right.ty));
                };
                self.refine(cx, &mut left, ty);
                self.refine(cx, &mut right, ty);
                match op {
                    LogicalOp::And => (ExprKind::And(left, right), ty),
                    LogicalOp::Or => (ExprKind::Or(left, right), ty),
                }
            }
            ast::ExprKind::Conditional { condition, then_value, else_value } => {
                let condition = Box::new(self.condition(cx, condition)?);
                if let Some(result) = calls::known(&condition) {
                    return self.expr(cx, if result { then_value } else { else_value });
                }
                let before = cx.flow.clone();
                self.suppose(cx, &condition, true);
                let mut then_value = Box::new(self.branch(cx, then_value, false)?);
                let after_then = std::mem::replace(&mut cx.flow, before);
                self.suppose(cx, &condition, false);
                let mut else_value = Box::new(self.branch(cx, else_value, false)?);
                cx.flow = join(after_then, cx.flow.take());
                if let ExprKind::Fail(_) = then_value.kind {
                    then_value.ty = else_value.ty;
                } else if let ExprKind::Fail(_) = else_value.kind {
                    else_value.ty = then_value.ty;
                }
                let ty = self.same_type(cx, &mut then_value, &mut else_value, pos)?;
                (ExprKind::Conditional { condition, then_value, else_value }, ty)
            }
            ast::ExprKind::Generator { element, clauses } => {
                let kind = ast::ExprKind::Comprehension { element: element.clone(), value: None, clauses: clauses.clone() };
                return self.expr(cx, &ast::Expr { kind, pos });
            }
            ast::ExprKind::Yield(value) => return self.yield_value(cx, value.as_deref(), pos),
            ast::ExprKind::YieldFrom(value) => return self.yield_from(cx, value, pos),
            ast::ExprKind::Await(value) => return self.await_value(cx, value, pos),
            ast::ExprKind::Async(_) => return err(pos, "'async' is not supported here"),
            ast::ExprKind::Lambda(def) => return self.function_value(cx, &scopes::nested_key(&def.name, pos), pos),
            ast::ExprKind::CallValue { callee, args, keywords } => {
                if let ast::ExprKind::Call { function, args: parts, .. } = &callee.kind {
                    if let Some(function) = function.strip_prefix(ATTRIBUTES) {
                        return self.computed_attribute(cx, function, parts, Some((args, keywords)), pos);
                    }
                }
                let callee = self.expr(cx, callee)?;
                return self.call_with(cx, callee, args, keywords, pos);
            }
            ast::ExprKind::Call { function, args, keywords } => {
                return self.call(cx, function, args, keywords, pos);
            }
        };
        Ok(Expr { kind, ty, pos })
    }

    fn unary(&mut self, cx: &mut Context, op: UnaryOp, mut value: Expr, pos: Pos) -> Result<Expr> {
        let symbol = match op {
            UnaryOp::Neg => "-",
            UnaryOp::Invert => "~",
            _ => "+",
        };
        self.some(&mut value, format!("TypeError: bad operand type for unary {symbol}: 'NoneType'"));
        if value.ty.is_mixed() {
            return self.mixed_unary(cx, value, op, symbol, pos);
        }
        if let Type::Class(_) = value.ty {
            let name = match op {
                UnaryOp::Neg => "__neg__",
                UnaryOp::Pos => "__pos__",
                _ => "__invert__",
            };
            return self.invoke(cx, value, name, Given::plain(Vec::new()), 0, pos);
        }
        if value.ty == Type::Complex && op != UnaryOp::Invert {
            return Ok(if op == UnaryOp::Neg { Self::complex_neg(value, false) } else { value });
        }
        if op == UnaryOp::Invert {
            // ~x is x ^ -1.
            let ones = Expr { kind: ExprKind::Int(-1), ty: Type::Int, pos };
            if !matches!(value.ty, Type::Int | Type::Big | Type::Bool | Type::Unknown) {
                return err(pos, format!("bad operand type for unary operator: {}", value.ty));
            }
            return self.binary(cx, value, BinaryOp::BitXor, ones, pos);
        }
        let ty = match value.ty {
            Type::Int | Type::Bool => Type::Int,
            Type::Big | Type::Float | Type::Unknown => value.ty,
            other => return err(pos, format!("bad operand type for unary operator: {other}")),
        };
        let (kind, ty) = match (op, value.kind) {
            (UnaryOp::Neg, ExprKind::Int(n)) if n != i64::MIN => (ExprKind::Int(-n), ty),
            // That -9223372036854775808 is a large one too leaves a number for None.
            (UnaryOp::Neg, ExprKind::Float(n)) => (ExprKind::Float(-n), ty),
            (UnaryOp::Neg, kind) if ty == Type::Int => {
                (ExprKind::Neg(Box::new(bigint::widen(Expr { kind, ..value }))), Type::Big)
            }
            (UnaryOp::Neg, kind) => (ExprKind::Neg(Box::new(Expr { kind, ..value })), ty),
            // Unary plus only turns a bool into an int.
            (_, kind) if value.ty == Type::Bool => {
                let arg = Box::new(Expr { kind, ..value });
                (ExprKind::Builtin { builtin: Builtin::Int, arg }, ty)
            }
            (_, kind) => (kind, ty),
        };
        Ok(Expr { kind, ty, pos })
    }

    /// Types `base[index]`.
    fn index_of(&mut self, cx: &mut Context, mut base: Expr, index: &ast::Expr, pos: Pos) -> Result<Expr> {
        self.some(&mut base, "TypeError: 'NoneType' object is not subscriptable");
        if base.ty.is_mixed() {
            return self.mixed_index(cx, base, index, pos);
        }
        if base.ty.is_named_tuple() && !matches!(base.ty, Type::Class(class) if self.has_method(class, "__getitem__")) {
            base = self.tuple_in(cx, base)?;
        }
        if let Type::Class(_) = base.ty {
            let index = self.expr(cx, index)?;
            return self.invoke(cx, base, "__getitem__", Given::plain(vec![index]), 0, pos);
        }
        if let Some(part) = self.slice_value(cx, &base, index)? {
            let given = Given::plain(vec![base, part]);
            return self.call_directly(cx, &format!("_part{MODULE_MARK}_builtins"), None, Some(given), pos);
        }
        if base.ty.is_tuple() {
            return self.tuple_item(cx, base, index, pos);
        }
        let (base, index) = self.subscript_of(cx, base, index)?;
        self.known_items(&base)?;
        let ty = base.ty.item();
        Ok(Expr { kind: ExprKind::Index { base: Box::new(base), index: Box::new(index) }, ty, pos })
    }

    /// The index into a list and the like, if it is an object that `slice` made.
    fn slice_value(&mut self, cx: &mut Context, base: &Expr, index: &ast::Expr) -> Result<Option<Expr>> {
        let exists = self.functions.contains_key(&format!("_part{MODULE_MARK}_builtins"));
        let is_sequence = matches!(base.ty, Type::List(_) | Type::Str | Type::Bytes | Type::Tuple(_) | Type::Row(_));
        if !exists || !is_sequence || !matches!(index.kind, ast::ExprKind::Name(_) | ast::ExprKind::Attribute { .. } | ast::ExprKind::Call { .. }) {
            return Ok(None);
        }
        let flow = cx.flow.clone();
        let value = self.expr(cx, index)?;
        if matches!(value.ty, Type::Class(class) if class.0.name == SLICE) {
            return Ok(Some(value));
        }
        cx.flow = flow;
        Ok(None)
    }

    /// For `isinstance(i, slice)` where `i` is a slice: what checks that it is not
    /// None after all. So `__getitem__` can go on with code for other types.
    fn is_slice(&self, cx: &Context, condition: &Expr) -> Option<(Expr, bool)> {
        let (object, classes) = match &condition.kind {
            ExprKind::Not(inner) => return self.is_slice(cx, inner).map(|(check, result)| (check, !result)),
            ExprKind::IsInstance { object, classes, .. } => (object, classes),
            _ => return None,
        };
        let Type::Class(class) = object.ty else { return None };
        if class.0.name != SLICE || !classes.contains(&class.0.id) || !calls::is_loaded(object) {
            return None;
        }
        Some((self.not_none(cx, mixed::again(object)?, "indices"), true))
    }

    /// Start, stop and step, if this is the slice of a list as a target.
    fn slice_bounds(&self, base: Type, index: &ast::Expr) -> Option<Vec<ast::Expr>> {
        let ast::ExprKind::Call { function, args, .. } = &index.kind else { return None };
        if function != SLICE || !matches!(base, Type::List(_)) {
            return None;
        }
        let mut bounds = args.clone();
        if let Some(step) = bounds.last_mut().filter(|step| step.kind == ast::ExprKind::None) {
            step.kind = ast::ExprKind::Integer(1);
        }
        Some(bounds)
    }

    /// Assigns to a slice of a list, or deletes it, with a function of `_builtins`.
    fn change_slice(
        &mut self,
        cx: &mut Context,
        function: &str,
        value: Option<&ast::Expr>,
        base: &ast::Expr,
        index: &ast::Expr,
        pos: Pos,
    ) -> Result<Option<Expr>> {
        let ty = self.type_of(cx, base)?;
        let Some(bounds) = self.slice_bounds(ty, index) else { return Ok(None) };
        let args: Vec<_> = value.into_iter().chain([base]).cloned().chain(bounds).collect();
        self.call(cx, &format!("{function}{MODULE_MARK}_builtins"), &args, &[], pos).map(Some)
    }

    /// Fails for a slice of something else than an object, where it would have
    /// to change.
    fn no_slice(&self, base: Type, index: &ast::Expr) -> Result<()> {
        let is_slice = matches!(&index.kind, ast::ExprKind::Call { function, .. } if function == SLICE);
        if is_slice && !matches!(base, Type::Class(_) | Type::Unknown | Type::List(_)) {
            return err(index.pos, format!("a slice of {base} cannot be assigned or deleted yet"));
        }
        Ok(())
    }

    /// Types `base[lower:upper:step]`.
    fn slice_of(
        &mut self,
        cx: &mut Context,
        base: Expr,
        [lower, upper, step]: [&Option<Box<ast::Expr>>; 3],
        pos: Pos,
    ) -> Result<Expr> {
        let mut base = base;
        self.some(&mut base, "TypeError: 'NoneType' object is not subscriptable");
        if !matches!(base.ty, Type::Class(class) if self.has_method(class, "__getitem__")) {
            base = self.tuple_in(cx, base)?;
        }
        let base = Box::new(base);
        if base.ty.is_mixed() {
            return self.mixed_slice(cx, *base, [lower, upper, step], pos);
        }
        if let Type::Class(class) = base.ty {
            if self.is_library_class(class) && ![RANGE, BYTEARRAY, MEMORYVIEW].contains(&&class.0.name[..]) {
                return err(pos, format!("cannot slice {}", base.ty));
            }
            let bound = |bound: &Option<Box<ast::Expr>>| bound.as_ref().map_or(ast::Expr { kind: ast::ExprKind::None, pos }, |b| (**b).clone());
            let args = [lower, upper, step].map(bound);
            let index = self.call(cx, SLICE, &args, &[], pos)?;
            return self.invoke(cx, *base, "__getitem__", Given::plain(vec![index]), 0, pos);
        }
        let has_step = step.is_some();
        let mut bound = |bound: &Option<Box<ast::Expr>>| -> Result<Option<Box<Expr>>> {
            let Some(bound) = bound else { return Ok(None) };
            if let ast::ExprKind::None = bound.kind {
                return Ok(None);
            }
            let mut value = self.expr(cx, bound)?;
            if value.ty == Type::None && matches!(value.kind, ExprKind::Load { .. } | ExprKind::Attribute { .. }) {
                return Ok(None);
            }
            self.as_index(cx, &mut value)?;
            self.soften(&mut value);
            self.only_int(cx, &mut value, "TypeError: slice indices must be integers or None or have an __index__ method")?;
            self.clamp(&mut value);
            if !matches!(value.ty, Type::Optional(Type::Big)) && !matches!(value.ty.some(), Type::Int | Type::Bool | Type::Unknown) {
                return err(value.pos, format!("indices must be int, not {}", value.ty));
            }
            if has_step && matches!(value.ty, Type::Optional(_)) {
                return err(value.pos, "a bound that can be None is not supported yet in a slice with a step");
            }
            Ok(Some(Box::new(value)))
        };
        let (lower, upper, step) = (bound(lower)?, bound(upper)?, bound(step)?);
        let is_number = |bound: &Option<Box<Expr>>| bound.as_ref().map_or(true, |bound| matches!(bound.kind, ExprKind::Int(_)));
        let is_known = [&lower, &upper, &step].into_iter().all(is_number);
        if matches!(base.ty, Type::Row(_)) || matches!(base.ty, Type::Tuple(_)) && !is_known {
            let Some(item) = base.ty.common_item() else {
                return err(pos, format!("cannot slice {} here, because the types of its items have nothing in common", base.ty));
            };
            if step.is_none() {
                return Ok(Expr { kind: ExprKind::Slice { base, lower, upper, step }, ty: item.row(), pos });
            }
            let base = Box::new(self.tuple_to_list(cx, *base)?);
            let ty = base.ty;
            return Ok(Self::list_to_tuple(Expr { kind: ExprKind::Slice { base, lower, upper, step }, ty, pos }));
        }
        if let Type::Tuple(types) = base.ty {
            let indexes = tuple_slice(types.len(), &lower, &upper, &step, pos)?;
            let ty = Type::tuple(indexes.iter().map(|index| types[*index]).collect());
            return Ok(Expr { kind: ExprKind::TupleSlice { base, indexes }, ty, pos });
        }
        if !matches!(base.ty, Type::List(_) | Type::Str | Type::Bytes | Type::Unknown) {
            return err(pos, format!("cannot slice {}", base.ty));
        }
        if base.ty == Type::Bytes && step.is_some() {
            let base = Box::new(Self::as_text(*base));
            let kind = ExprKind::Slice { base, lower, upper, step };
            return Ok(Self::as_bytes(Expr { kind, ty: Type::Str, pos }));
        }
        let ty = base.ty;
        Ok(Expr { kind: ExprKind::Slice { base, lower, upper, step }, ty, pos })
    }

    /// Types `item in container`.
    fn contains(&mut self, cx: &Context, mut item: Expr, container: Expr, negated: bool, pos: Pos) -> Result<Expr> {
        let inside = if let Type::Dict(key, _) = container.ty { *key } else { container.ty.item() };
        self.note_meeting(item.ty, inside);
        if !item.ty.is_mixed() && !inside.is_mixed() && !matches!(container.ty, Type::Class(_) | Type::Str) {
            // A member of an IntEnum is equal to a number.
            match (item.ty, inside) {
                (Type::Class(member), _) if member.0.value.is_some() && !matches!(inside.some(), Type::Class(_) | Type::Unknown) => {
                    let found = [made_classes::INT_VALUE, made_classes::TEXT_VALUE].into_iter().find_map(|name| self.find_member(member, name));
                    let (_, value) = found.expect("it is generated too");
                    item = self.call_directly(cx, &value.key, None, Some(Given::plain(vec![item])), pos)?;
                }
                (_, Type::Class(member)) if member.0.value.is_some_and(|value| !matches!(item.ty.some(), Type::Class(_)) && !value.is_unlike(item.ty)) => {
                    let (_, same) = self.find_member(member, made_classes::SAME).expect("it is generated too");
                    item = self.call_directly(cx, &same.key, None, Some(Given::plain(vec![item])), pos)?;
                }
                _ => {}
            }
        }
        if inside.is_tuple() {
            item = self.tuple_in(cx, item)?;
        } else if inside.members().iter().any(|ty| ty.is_named_tuple()) && item.ty.some().is_tuple() && !inside.is_mixed() {
            if let Type::List(_) = container.ty {
                return self.contains_other(cx, item, container, negated, pos);
            }
            return err(item.pos, format!("cannot look for {} in {}; write it as a named tuple too", item.ty, container.ty));
        }
        let mixed = item.ty.is_mixed() && !inside.is_mixed() && !matches!(container.ty, Type::Class(_) | Type::Unknown);
        if mixed || container.ty.is_mixed() {
            return self.mixed_contains(cx, item, container, negated, pos);
        }
        if container.ty.is_set() {
            item = self.set_key(cx, &container, item);
        }
        if (container.ty.is_set() || matches!(container.ty, Type::List(_) | Type::Dict(..))) && item.ty != Type::None && inside.is_unlike(item.ty) {
            if let (false, Some(reason)) = (matches!(container.ty, Type::List(_)), item.ty.unhashable()) {
                return err(item.pos, format!("{} cannot be a key, because {reason}", item.ty));
            }
            return Ok(self.never(cx.instance, vec![item, container], ExprKind::Bool(negated), Type::Bool, pos));
        }
        let (mut item, mut container) = (Box::new(item), Box::new(container));
        if let Type::Class(_) = container.ty {
            let result = self.invoke(cx, *container, "__contains__", Given::plain(vec![*item]), 1, pos)?;
            let result = Box::new(result);
            let truth = Expr { kind: ExprKind::Truthy(result), ty: Type::Bool, pos };
            return Ok(if negated {
                Expr { kind: ExprKind::Not(Box::new(truth)), ty: Type::Bool, pos }
            } else {
                truth
            });
        }
        if container.ty == Type::Bytes {
            self.some(&mut item, "TypeError: a bytes-like object is required, not 'NoneType'");
            item = Box::new(match item.ty {
                Type::Bytes => Self::as_text(*item),
                Type::Int | Type::Bool => Self::method_call(Method::BytesOfInt, *item, Vec::new(), Type::Str),
                _ => *item,
            });
            container = Box::new(Self::as_text(*container));
        }
        if container.ty == Type::Str {
            self.some(&mut item, "TypeError: 'in <string>' requires string as left operand, not NoneType");
        }
        // None can be looked for where it cannot be.
        let plain = match container.ty {
            Type::List(item) => !matches!(item, Type::Optional(_)),
            Type::Dict(key, _) | Type::Set(key) | Type::Frozen(key) => !matches!(key, Type::Optional(_)),
            _ => false,
        };
        if plain && item.ty == Type::None && !container.ty.item().is_nullable() {
            return Ok(Expr { kind: ExprKind::Contains { item, container, negated }, ty: Type::Bool, pos });
        }
        let wanted = if plain { item.ty.some() } else { item.ty };
        match (wanted, container.ty) {
            (_, Type::Unknown) | (Type::Str | Type::Unknown, Type::Str) => {}
            // A number can be equal to an object, such as a Decimal.
            (_, Type::List(_) | Type::Set(_) | Type::Frozen(_))
                if wanted.merge(container.ty.item()).is_some()
                    || [wanted, container.ty.item().some()].iter().any(|ty| matches!(ty, Type::Class(_))) && wanted.mix(container.ty.item()).is_some() => {
                self.item_type(cx, &mut container, wanted, item.pos)?;
                self.refine(cx, &mut item, container.ty.item());
            }
            (key, Type::Dict(..)) => self.key_type(cx, &mut container, key, item.pos)?,
            (_, Type::List(found)) if self.asks_objects(item.ty, *found) => return self.contains_other(cx, *item, *container, negated, pos),
            (Type::Class(a), Type::List(Type::Class(b))) => {
                if self.has_method(a, "__eq__") || self.has_method(*b, "__eq__") {
                    return self.contains_other(cx, *item, *container, negated, pos);
                }
                return Ok(self.never(cx.instance, vec![*item, *container], ExprKind::Bool(negated), Type::Bool, pos));
            }
            (a, b) => return err(pos, format!("cannot look for {a} in {b}")),
        }
        Ok(Expr { kind: ExprKind::Contains { item, container, negated }, ty: Type::Bool, pos })
    }

    /// `left + right` and `left * right` for tuples, if the length of the result
    /// is not known.
    fn tuple_binary(&mut self, cx: &Context, left: &mut Expr, op: BinaryOp, right: &mut Expr, pos: Pos) -> Result<Option<Expr>> {
        let (a, b) = (left.ty.some(), right.ty.some());
        let is_count = |ty| matches!(ty, Type::Int | Type::Big | Type::Bool);
        let fits = match op {
            BinaryOp::Add => a.is_tuple() && b.is_tuple() && (matches!(a, Type::Row(_)) || matches!(b, Type::Row(_))),
            BinaryOp::Mul => a.is_tuple() && is_count(b) || is_count(a) && b.is_tuple(),
            _ => false,
        };
        if !fits {
            return Ok(None);
        }
        let mut operands = Vec::new();
        for (operand, name) in [(left, [String::from("NoneType"), b.python_name()]), (right, [a.python_name(), "NoneType".into()])] {
            let mut operand = std::mem::replace(operand, Expr { kind: ExprKind::None, ty: Type::None, pos });
            self.some(&mut operand, optional::operand_error(op, false, &name[0], &name[1]));
            operands.push(operand);
        }
        let mut right = operands.pop().expect("there are two");
        if op == BinaryOp::Add {
            let mut left = operands.remove(0);
            let ty = Type::Unknown.row().mix(left.ty).and_then(|ty| ty.mix(right.ty));
            let Some(ty) = ty else {
                return err(pos, format!("unsupported operand types for +: {} and {}", left.ty, right.ty));
            };
            self.refine(cx, &mut left, ty);
            self.refine(cx, &mut right, ty);
            return Ok(Some(Expr { pos, ..Self::method_call(Method::TupleConcat, left, vec![right], ty) }));
        }
        if right.ty.is_tuple() {
            right = self.tuple_to_list(cx, right)?;
        } else {
            operands = vec![self.tuple_to_list(cx, operands.remove(0))?];
        }
        let result = self.binary(cx, operands.remove(0), op, right, pos)?;
        Ok(Some(Expr { pos, ..Self::list_to_tuple(result) }))
    }

    fn binary(&mut self, cx: &Context, mut left: Expr, op: BinaryOp, mut right: Expr, pos: Pos) -> Result<Expr> {
        if let (Type::Str, BinaryOp::Mod, Type::Optional(Type::Tuple(_) | Type::Row(_) | Type::Dict(..))) = (left.ty.some(), op, right.ty) {
            return err(pos, format!("cannot format {}; check for None first", right.ty));
        }
        if left.ty.some() == Type::Str && op == BinaryOp::Mod && !right.ty.is_mixed() {
            self.some(&mut left, optional::operand_error(op, false, "NoneType", &right.ty.python_name()));
            self.percent_numbers(cx, &left, &mut right)?;
            return Ok(percent(Method::StrPercent, left, right, pos));
        }
        if left.ty == Type::Bytes && op == BinaryOp::Mod && !right.ty.is_mixed() {
            return self.bytes_percent(cx, left, right, pos);
        }
        if left.ty.is_mixed() || right.ty.is_mixed() {
            return self.mixed_binary(cx, left, op, right, pos);
        }
        if matches!(left.ty, Type::Class(_)) || matches!(right.ty, Type::Class(_)) {
            return self.operator(cx, left, op, right, pos);
        }
        self.soften(&mut left);
        self.soften(&mut right);
        if left.ty.some() == Type::Complex || right.ty.some() == Type::Complex {
            return self.complex_binary(left, op, right, pos);
        }
        if let (Type::Dict(..), BinaryOp::BitOr, Type::Dict(..)) = (left.ty, op, right.ty) {
            return self.call_directly(cx, &format!("_merge{MODULE_MARK}_builtins"), None, Some(Given::plain(vec![left, right])), pos);
        }
        if let (true, Some(code), true) = (left.ty.some().is_set(), sets::operation(op), right.ty.some().is_set()) {
            return self.set_operation(cx, Method::SetCombine, left, op, code, right, pos);
        }
        if let (&ExprKind::Int(_), BinaryOp::Mul, Type::Tuple(_)) = (&left.kind, op, right.ty) {
            std::mem::swap(&mut left, &mut right);
        }
        if let (Type::Tuple(types), BinaryOp::Mul, &ExprKind::Int(count)) = (left.ty, op, &right.kind) {
            let count = usize::try_from(count).unwrap_or(0);
            if count * types.len() <= 1000 {
                let indexes: Vec<usize> = (0..count).flat_map(|_| 0..types.len()).collect();
                let ty = Type::tuple(indexes.iter().map(|index| types[*index]).collect());
                return Ok(Expr { kind: ExprKind::TupleSlice { base: Box::new(left), indexes }, ty, pos });
            }
        }
        if let Some(result) = self.tuple_binary(cx, &mut left, op, &mut right, pos)? {
            return Ok(result);
        }
        if op == BinaryOp::Mul {
            let (first, second) = (left.ty, right.ty);
            // The number of times to repeat a sequence.
            for (value, other) in [(&mut left, second), (&mut right, first)] {
                if matches!(other.some(), Type::List(_) | Type::Str | Type::Bytes) {
                    if value.ty == Type::Optional(&Type::Big) {
                        self.some(value, "TypeError: can't multiply sequence by non-int of type 'NoneType'");
                    }
                    self.fit(value, Builtin::Repeat);
                }
            }
        }
        // The lowering checks for None, once both are evaluated.
        let ty = match (left.ty.some(), op, right.ty.some()) {
            (a @ Type::List(_), BinaryOp::Add, b @ Type::List(_)) if a.mix(b).is_some() => {
                self.same_type(cx, &mut left, &mut right, pos)?.some()
            }
            (list @ Type::List(_), BinaryOp::Mul, Type::Int | Type::Bool) => list,
            (Type::Int | Type::Bool, BinaryOp::Mul, list @ Type::List(_)) => list,
            (Type::Unknown, ..) | (.., Type::Unknown) => Type::Unknown,
            _ if self.bytes_binary(&left, op, &right).is_some() => Type::Bytes,
            (Type::Str, BinaryOp::Add, Type::Str) => Type::Str,
            (Type::Str, BinaryOp::Mul, Type::Int | Type::Bool) => Type::Str,
            (Type::Int | Type::Bool, BinaryOp::Mul, Type::Str) => Type::Str,
            (Type::Tuple(a), BinaryOp::Add, Type::Tuple(b)) => {
                Type::tuple([a, b].concat())
            }
            (Type::Bool, BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor, Type::Bool) => Type::Bool,
            (l, BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::Shl | BinaryOp::Shr, r)
                if l.is_numeric() && r.is_numeric() =>
            {
                if l == Type::Float || r == Type::Float {
                    return err(pos, format!("unsupported operand types for {}: {l} and {r}", op.symbol()));
                }
                self.grown(&left, op, &right)
            }
            (l, op, r) if op != BinaryOp::MatMul && l.is_numeric() && r.is_numeric() => {
                let negative_power = op == BinaryOp::Pow && matches!(right.kind, ExprKind::Int(n) if n < 0);
                if l == Type::Float || r == Type::Float || op == BinaryOp::Div || negative_power {
                    Type::Float
                } else {
                    self.grown(&left, op, &right)
                }
            }
            (l, op, r) => {
                return err(pos, format!("unsupported operand types for {}: {l} and {r}", op.symbol()));
            }
        };
        if let (Type::Big, Some(number)) = (ty, bigint::folded(&left, op, &right, pos)) {
            return Ok(number);
        }
        Ok(Expr { kind: ExprKind::Binary { left: Box::new(left), op, right: Box::new(right) }, ty, pos })
    }

    fn call(
        &mut self,
        cx: &mut Context,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        if let Some(function) = name.strip_prefix(MATCH) {
            return self.pattern_call(cx, function, args, pos);
        }
        if let Some(function) = name.strip_prefix(ATTRIBUTES) {
            return self.computed_attribute(cx, function, args, None, pos);
        }
        if cx.scoped(name) != name || self.is_local(cx, name) || self.module_names.contains(name) {
            let callee = self.load(cx, name, pos)?;
            return self.call_with(cx, callee, args, keywords, pos);
        }
        let hidden = ["type", "issubclass"].contains(&name) && !self.functions.contains_key(name);
        if let ("type", [object], true) = (name, args, hidden && self.class_named(cx, name).is_none()) {
            let object = self.expr(cx, object)?;
            return self.class_of_object(cx, object, pos);
        }
        if let ("issubclass", true) = (name, hidden) {
            return self.is_subclass(cx, args, pos);
        }
        if cx.instance != 0 && self.functions[self.instances[cx.instance].name.as_str()].outer.contains_key(name) {
            let callee = self.load(cx, name, pos)?;
            return self.call_with(cx, callee, args, keywords, pos);
        }
        if let Some(class) = self.class_named(cx, name) {
            return self.construct(cx, class, args, keywords, pos);
        }
        if let ("__is_class", [value]) = (name, args) {
            // For the library: whether this can only be a class, which the types say.
            let value = self.expr(cx, value)?;
            let is_class = match value.ty {
                Type::Function(functions) => functions.0.iter().map(|info| self.class_by_id(cx, info.id, pos)).collect::<Result<Vec<_>>>()?.iter().all(Option::is_some),
                _ => false,
            };
            return Ok(Expr { kind: ExprKind::Bool(is_class), ty: Type::Bool, pos });
        }
        if name == "isinstance" && !self.functions.contains_key(name) {
            return self.is_instance(cx, args, pos);
        }
        if let Some(answer) = self.question(cx, name, args, keywords, pos)? {
            return Ok(answer);
        }
        if let Some(iterator) = self.iterator_builtin(cx, name, args, keywords, pos)? {
            return Ok(iterator);
        }
        if !self.functions.contains_key(name) && SEQUENCE_BUILTINS.contains(&name) {
            return self.sequence_builtin(cx, name, args, keywords, pos);
        }
        if name == "bytes" && !self.functions.contains_key(name) {
            return self.new_bytes(cx, args, keywords, pos);
        }
        if let ("str", [data, options @ ..], true) = (name, args, args.len() + keywords.len() > 1) {
            if !self.functions.contains_key(name) {
                let data = self.expr(cx, data)?;
                if !matches!(data.ty, Type::Bytes | Type::Unknown) {
                    return err(pos, format!("decoding to str needs bytes, not {}", data.ty));
                }
                return self.recode(cx, Expr { ty: Type::Bytes, ..data }, name, options, keywords);
            }
        }
        if let Some(call) = self.unpacked_numbers(cx, name, args, keywords, pos)? {
            return Ok(call);
        }
        if !self.functions.contains_key(name) {
            if name == "print" && keywords.iter().any(|(name, _)| name == "**") {
                return self.print_options(cx, args, keywords, pos);
            }
            if name == "print" && keywords.iter().any(|(name, _)| name == "file" || name == "flush") {
                return self.print_to(cx, args, keywords, pos);
            }
            if name == "print" && args.iter().any(|arg| matches!(arg.kind, ast::ExprKind::Starred(_))) {
                return self.print_starred(cx, args, keywords, pos);
            }
            let is_starred = args.iter().any(|arg| matches!(arg.kind, ast::ExprKind::Starred(_)));
            if name == "range" && is_starred && self.functions.contains_key(&format!("{RANGE}.__init__")) {
                return self.call(cx, RANGE, args, keywords, pos);
            }
            let typed = args.iter().map(|a| self.expr(cx, a)).collect::<Result<Vec<_>>>()?;
            if let (Some(name), true) = (name.strip_prefix("__"), pos.in_library()) {
                return self.library_native(cx, name, typed, pos);
            }
            return self.builtin(cx, name, args, typed, keywords, pos);
        }
        if cx.instance == 0 && !cx.defined.contains(name) {
            return err(pos, format!("'{name}' is called before it is defined"));
        }
        if let Some(native) = self.forwards_to(name, args, keywords) {
            // No need for a function in between.
            let typed = args.iter().map(|a| self.expr(cx, a)).collect::<Result<Vec<_>>>()?;
            return self.library_native(cx, native, typed, pos);
        }
        if self.functions[name].pos.in_library() {
            if let Some(args) = self.library_arguments(name, args) {
                return self.call(cx, name, &args, keywords, pos);
            }
        }
        let unknown = |args| Ok(Expr { kind: ExprKind::Call { function: 0, args, passed: Vec::new() }, ty: Type::Unknown, pos });
        let Some(mut given) = self.given(cx, args, keywords)? else { return unknown(Vec::new()) };
        if self.settled && matches!(name, "dumps¦json" | "dump¦json") {
            // It does not matter what empty lists could hold.
            for value in &mut given.values {
                self.refine(cx, value, value.ty.filled_with_json());
            }
        }
        let mut passed = self.match_arguments(cx, name, &mut given, 0, pos)?;
        let types = self.passed_types(&passed, &given.values)?;
        // Not enough may be known to choose a specialization in this round.
        let keywords = self.passed_keywords(name, &passed);
        let is_function = |passed: &Passed| matches!(passed, Passed::Arg(i) if self.is_function(cx, &given.values[*i]));
        let functions: Vec<usize> = (0..passed.len()).filter(|i| is_function(&passed[*i])).collect();
        let Some(function) = self.specialize_with(name, None, types, keywords, functions, pos)? else { return unknown(given.values) };
        self.pass(cx, function, &mut passed, &mut given.values);
        let ty = self.instances[function].ret;
        if self.strict && ty == Type::Unknown {
            return err(pos, format!("cannot infer what '{name}' returns; does it always call itself?"));
        }
        Ok(Expr { kind: ExprKind::Call { function, args: given.values, passed }, ty, pos })
    }

    /// Finds or creates the instance of a function for some argument types.
    /// `None` if they are not known well enough yet.
    fn specialize(&mut self, name: &str, types: Vec<Type>, pos: Pos) -> Result<Option<usize>> {
        self.specialize_in(name, None, types, None, pos)
    }

    /// A function that calls itself with longer and longer tuples would need an
    /// endless number of specializations. After some, they get tuples of any
    /// length.
    fn limit_lengths(&self, name: &str, types: &mut [Type]) {
        const MAX_LENGTHS: usize = 8;
        for (i, ty) in types.iter_mut().enumerate().filter(|(_, ty)| matches!(ty, Type::Tuple(_))) {
            let others = self.instances.iter().filter(|instance| instance.name == name);
            let lengths: HashSet<usize> = others
                .filter_map(|instance| if let Type::Tuple(items) = instance.args.get(i)? { Some(items.len()) } else { None })
                .collect();
            let Type::Tuple(items) = ty else { continue };
            if lengths.len() >= MAX_LENGTHS && !lengths.contains(&items.len()) {
                *ty = ty.common_item().map_or(*ty, Type::row);
            }
        }
    }

    /// Like [`Self::specialize`]. A function that captures variables belongs to
    /// the instance `parent` of the function around it. `keywords` are the
    /// names in `**kwargs`, if they matter.
    fn specialize_in(
        &mut self,
        name: &str,
        parent: Option<usize>,
        types: Vec<Type>,
        keywords: Option<Vec<String>>,
        pos: Pos,
    ) -> Result<Option<usize>> {
        self.specialize_with(name, parent, types, keywords, Vec::new(), pos)
    }

    /// The same for a call where the parameters in `functions` get a function that is
    /// certainly not None.
    fn specialize_with(
        &mut self,
        name: &str,
        parent: Option<usize>,
        mut types: Vec<Type>,
        keywords: Option<Vec<String>>,
        functions: Vec<usize>,
        pos: Pos,
    ) -> Result<Option<usize>> {
        self.limit_lengths(name, &mut types);
        let def = self.functions[name].def;
        if types.len() != def.params.len() {
            let count = types.len();
            return err(pos, format!("'{}' must have exactly {count} parameter(s), because operators and builtins call it", label(name)));
        }
        if types.iter().any(|ty| ty.depth() > MAX_DEPTH) {
            // A function that calls itself with ever deeper types, such as
            // f([x]), would need an endless number of specializations.
            return err(pos, format!("the types passed to '{}' are nested too deeply", label(name)));
        }
        if types.iter().any(|ty| ty.has_unknown()) {
            if !self.settled || types.contains(&Type::Unknown) && !self.strict {
                return Ok(None);
            }
            // Nothing else says what is in this container. The function may fill
            // it, and then its parameter gets the type.
            let made = |types: &[Type]| self.instances.iter().any(|i| {
                i.name == name && i.parent == parent && i.keywords == keywords && i.given == types && !i.args.iter().any(|ty| ty.has_unknown())
            });
            let is_made = made(&types);
            if self.strict && !is_made && !made(&types.iter().map(|ty| ty.filled()).collect::<Vec<_>>()) {
                return err(pos, format!("cannot infer the item type of a container passed to '{}'; {ANNOTATE}", label(name)));
            }
            if self.fills && !is_made {
                // Nothing ever fills it, so any type will do.
                types.iter_mut().for_each(|ty| *ty = ty.filled());
                if types.iter().any(|ty| ty.has_unknown()) {
                    return Ok(None);
                }
            }
        }
        // Types that only differ in object types, including None, share an
        // instance, whose parameters have the more general types.
        let fits_type = |(a, b): (&Type, &Type)| a.accepts(*b);
        let fits = |i: &Instance| {
            // The body can have widened a parameter so much that it accepts more
            // than what this instance is for.
            let given = i.given.iter().zip(&types).map(|(given, ty)| given == ty);
            i.name == name && i.parent == parent && i.keywords == keywords && i.functions == functions
                && i.args.iter().zip(&types).zip(given).all(|(pair, given)| given || fits_type(pair))
        };
        let known = self.instances.iter().skip(1).position(fits).map(|i| i + 1);
        let known = if known.is_some() { known } else { self.shared_instance(name, parent, &types, pos)? };
        let function = known.unwrap_or_else(|| {
            let cells = &self.functions[name].cells;
            let param = |(param, ty): (&ast::Param, &Type)| Variable {
                name: param.name.clone(),
                ty: *ty,
                needs_flag: false,
                cell: cells.contains(&param.name),
            };
            let mut locals: Vec<Variable> = def.params.iter().zip(&types).map(param).collect();
            locals.extend(self.capture_variables(name));
            self.instances.push(Instance {
                name: name.to_string(),
                parent,
                keywords,
                functions,
                locals,
                args: types.clone(),
                given: types.clone(),
                ..Instance::default()
            });
            self.changed = true;
            self.instances.len() - 1
        });
        let instance = &mut self.instances[function];
        for (i, ty) in types.into_iter().enumerate() {
            let merged = instance.locals[i].ty.merge(ty).expect("checked to be compatible");
            self.changed |= merged != instance.locals[i].ty;
            instance.locals[i].ty = merged;
            instance.args[i] = merged;
        }
        if !self.instances[function].visited {
            self.body(function, &def.body)?;
        }
        Ok(Some(function))
    }

    fn builtin(
        &mut self,
        cx: &mut Context,
        name: &str,
        args: &[ast::Expr],
        mut typed: Vec<Expr>,
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        if let "print" | "str" | "repr" = name {
            typed = typed.into_iter().map(|arg| self.shown_sum(arg)).collect::<Result<_>>()?;
        }
        if name == "print" {
            let (mut sep, mut end) = (None, None);
            for (keyword, value) in keywords {
                if let ast::ExprKind::None = value.kind {
                    continue;
                }
                let mut value = self.expr(cx, value)?;
                self.some(&mut value, format!("TypeError: {keyword} must be None or a string, not NoneType"));
                self.only(&mut value, |ty| ty == Type::Str, format!("TypeError: {keyword} must be None or a string, not {{}}"));
                if !matches!(value.ty, Type::Str | Type::Unknown) {
                    return err(value.pos, format!("'{keyword}' must be a string"));
                }
                match keyword.as_str() {
                    "sep" => sep = Some(Box::new(value)),
                    "end" => end = Some(Box::new(value)),
                    _ => return err(value.pos, format!("print() option '{keyword}' is not supported")),
                }
            }
            return Ok(Expr { kind: ExprKind::Print { args: typed, sep, end }, ty: Type::None, pos });
        }
        if !BUILTINS.contains(&name) {
            return err(pos, format!("function '{name}' is not defined"));
        }
        if let ("format", [_] | [_, _], true) = (name, args, keywords.is_empty()) {
            let empty = Expr { kind: ExprKind::Str(String::new()), ty: Type::Str, pos };
            let spec = if args.len() == 2 { typed.pop().unwrap() } else { empty };
            if !matches!(spec.ty, Type::Str | Type::Unknown) {
                return err(spec.pos, "the format must be a string");
            }
            return self.format_value(cx, typed.pop().unwrap(), spec);
        }
        if typed.iter().any(|arg| arg.ty.is_mixed()) && !matches!(name, "str" | "repr" | "hash" | "bool" | "input") {
            return self.mixed_builtin(cx, name, args, typed, keywords, pos);
        }
        if name == "complex" {
            for (name, value) in keywords {
                match (name.as_str(), typed.len()) {
                    ("real", 0) | ("imag", 1) => {}
                    ("imag", 0) => typed.push(Expr { kind: ExprKind::Int(0), ty: Type::Int, pos }),
                    _ => return err(value.pos, format!("complex() does not accept '{name}' here")),
                }
                typed.push(self.expr(cx, value)?);
            }
            return self.complex_call(typed, pos);
        }
        if name == "range" {
            if self.functions.contains_key(&format!("{RANGE}.__init__")) {
                return self.call(cx, RANGE, args, keywords, pos);
            }
            return err(pos, "range() can only be used directly in a 'for' loop");
        }
        if matches!(typed.first(), Some(Expr { ty: Type::Class(_), .. })) && keywords.is_empty() {
            typed = match self.object_builtin(cx, name, typed, pos)? {
                Ok(call) => return Ok(call),
                Err(typed) => typed,
            };
        }
        if name == "pow" && keywords.is_empty() && args.len() == 2 {
            let exponent = typed.pop().unwrap();
            return self.binary(cx, typed.pop().unwrap(), BinaryOp::Pow, exponent, pos);
        }
        let mut typed = match self.library_call(cx, name, typed, keywords, pos)? {
            Ok(call) => return Ok(call),
            Err(typed) => typed,
        };
        let zero = match name {
            "int" => Some((ExprKind::Int(0), Type::Int)),
            "float" => Some((ExprKind::Float(0.0), Type::Float)),
            "bool" => Some((ExprKind::Bool(false), Type::Bool)),
            "str" => Some((ExprKind::Str(String::new()), Type::Str)),
            _ => None,
        };
        if let (Some((kind, ty)), true) = (zero, keywords.is_empty() && args.is_empty()) {
            return Ok(Expr { kind, ty, pos });
        }
        if !keywords.is_empty() || args.len() != 1 {
            return err(pos, format!("{name}() takes exactly one argument here"));
        }
        if name == "bool" {
            return self.condition(cx, &args[0]);
        }
        if let "hex" | "oct" | "bin" = name {
            let mut value = typed.pop().unwrap();
            self.as_index(cx, &mut value)?;
            self.some(&mut value, "TypeError: 'NoneType' object cannot be interpreted as an integer");
            if !matches!(value.ty, Type::Int | Type::Big | Type::Bool | Type::Unknown) {
                return err(value.pos, format!("{name}() needs an int, not {}", value.ty));
            }
            if value.ty == Type::Bool {
                value = bigint::wrap(Builtin::Int, value, Type::Int);
            }
            let spec = match name {
                "hex" => "#x",
                "oct" => "#o",
                _ => "#b",
            };
            return self.format_value(cx, value, Expr { kind: ExprKind::Str(spec.into()), ty: Type::Str, pos });
        }
        let mut arg = Box::new(typed.pop().unwrap());
        match name {
            "str" | "repr" => {}
            "len" => self.some(&mut arg, "TypeError: object of type 'NoneType' has no len()"),
            _ => self.some(&mut arg, format!("TypeError: bad operand type for {name}(): 'NoneType'")),
        }
        if name == "len" && self.classes_of(arg.ty).is_some() {
            arg = Box::new(self.tuple_in(cx, *arg)?);
        }
        if let ("len", Type::Class(class)) = (name, arg.ty) {
            self.method_of(class, "__len__", pos)?;
            return Ok(Expr { kind: ExprKind::Builtin { builtin: Builtin::Len, arg }, ty: Type::Int, pos });
        }
        let (builtin, ty) = match (name, arg.ty) {
            ("int", Type::Big | Type::Float) => (Builtin::Big, Type::Big),
            ("int", Type::Int | Type::Bool | Type::Unknown) => (Builtin::Int, Type::Int),
            ("abs", Type::Complex) => return Ok(Self::complex_part(*arg, 2)),
            ("float", Type::Int | Type::Big | Type::Float | Type::Bool | Type::Unknown) => (Builtin::Float, Type::Float),
            ("str", _) => (Builtin::Str, Type::Str),
            ("repr", _) => (Builtin::Repr, Type::Str),
            ("hash", ty) if ty.is_hashable() => (Builtin::Hash, Type::Int),
            ("abs", Type::Big | Type::Float | Type::Unknown) => (Builtin::Abs, arg.ty),
            ("abs", Type::Int | Type::Bool) => {
                arg = Box::new(bigint::widen(*arg));
                (Builtin::Abs, Type::Big)
            }
            ("len", Type::Str | Type::Bytes | Type::List(_) | Type::Dict(..) | Type::Set(_) | Type::Frozen(_) | Type::Tuple(_) | Type::Row(_) | Type::View(..) | Type::Unknown) => {
                (Builtin::Len, Type::Int)
            }
            (_, ty) => return err(pos, format!("{name}() does not support {ty} here")),
        };
        Ok(Expr { kind: ExprKind::Builtin { builtin, arg }, ty, pos })
    }
}

impl Analyzer<'_> {
    /// Converts objects that `%d` or `%f` in a constant format needs as numbers.
    fn percent_numbers(&mut self, cx: &Context, format: &Expr, values: &mut Expr) -> Result<()> {
        let ExprKind::Str(format) = &format.kind else { return Ok(()) };
        if let ExprKind::Tuple(items) = &mut values.kind {
            self.percent_values(cx, format, &mut items.iter_mut())?;
            values.ty = Type::tuple(items.iter().map(|item| item.ty).collect());
            return Ok(());
        }
        self.percent_values(cx, format, &mut std::iter::once(values))
    }

    fn percent_values(&mut self, cx: &Context, format: &str, values: &mut dyn Iterator<Item = &mut Expr>) -> Result<()> {
        let mut letters = format.chars();
        while letters.any(|letter| letter == '%') {
            let kind = loop {
                match letters.next() {
                    // One dict has all the values.
                    None | Some('(') => return Ok(()),
                    Some('*') => drop(values.next()),
                    Some(letter) if "#0- +.123456789hlL".contains(letter) => {}
                    Some(letter) => break letter,
                }
            };
            if kind == '%' {
                continue;
            }
            let Some(value) = values.next() else { return Ok(()) };
            let Type::Class(class) = value.ty else { continue };
            let (function, method) = match kind {
                'd' | 'i' | 'u' => ("int", "__int__"),
                'e' | 'E' | 'f' | 'F' | 'g' | 'G' => ("float", "__float__"),
                _ => continue,
            };
            if self.has_method(class, method) {
                let pos = value.pos;
                let object = std::mem::replace(value, Expr { kind: ExprKind::None, ty: Type::None, pos });
                match self.object_builtin(cx, function, vec![object], pos)? {
                    Ok(number) => *value = number,
                    Err(mut objects) => *value = objects.remove(0),
                }
            }
        }
        Ok(())
    }
}

/// The option `key` of `sort` and the like.
fn key_option(keywords: &[(String, ast::Expr)]) -> Option<&ast::Expr> {
    let (_, key) = keywords.iter().find(|(name, _)| name == "key")?;
    (key.kind != ast::ExprKind::None).then_some(key)
}

/// `format % values`
fn percent(method: Method, format: Expr, values: Expr, pos: Pos) -> Expr {
    let values = if values.ty.is_tuple() {
        values
    } else {
        Expr { ty: Type::tuple(vec![values.ty]), pos: values.pos, kind: ExprKind::Tuple(vec![values]) }
    };
    let kind = ExprKind::Method { method, object: Box::new(format), args: vec![values] };
    Expr { kind, ty: Type::Str, pos }
}

/// The positions that a slice of a tuple with `len` items takes. They must be
/// known now, because they decide about the type.
fn tuple_slice(
    len: usize,
    lower: &Option<Box<Expr>>,
    upper: &Option<Box<Expr>>,
    step: &Option<Box<Expr>>,
    pos: Pos,
) -> Result<Vec<usize>> {
    let number = |bound: &Option<Box<Expr>>| match bound.as_ref().map(|bound| &bound.kind) {
        None => Ok(None),
        Some(ExprKind::Int(n)) => Ok(Some(*n as i128)),
        _ => unreachable!("checked by the caller"),
    };
    let step = number(step)?.unwrap_or(1);
    if step == 0 {
        return err(pos, "slice step cannot be zero");
    }
    let len = len as i128;
    // Going backwards, the bounds are one place further to the left.
    let (first, last) = if step > 0 { (0, len) } else { (-1, len - 1) };
    let resolve = |bound: i128| (if bound < 0 { bound + len } else { bound }).clamp(first, last);
    let (start, end) = if step > 0 { (first, last) } else { (last, first) };
    let mut at = number(lower)?.map_or(start, resolve);
    let upper = number(upper)?.map_or(end, resolve);
    let mut indexes = Vec::new();
    while if step > 0 { at < upper } else { at > upper } {
        indexes.push(at as usize);
        at += step;
    }
    Ok(indexes)
}

const ANNOTATE: &str = "declare it, for example 'xs: list[int] = []'";

const SEQUENCE_BUILTINS: &[&str] = &["list", "dict", "set", "frozenset", "sorted", "sum", "min", "max", "any", "all", "tuple", "reversed"];

const BUILTINS: &[&str] = &[
    "iter", "next", "aiter", "anext",
    "print", "range", "int", "float", "str", "bool", "abs", "len", "repr", "format", "enumerate", "zip", "map", "filter", "isinstance",
    "super", "input", "round", "ord", "chr", "divmod", "pow", "hash", "iter", "next", "type", "issubclass", "bytes", "hex", "oct", "bin", "complex",
    "callable", "id", "ascii",
];
