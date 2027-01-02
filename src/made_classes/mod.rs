//! Classes that Python completes when the program runs: dataclasses, enums,
//! abstract classes, and those with `total_ordering`.
//!
//! The methods and attributes of a class must be known at compile time. So the
//! loader adds what the decorators and base classes would add, as ordinary
//! methods. The type checker knows some of them by their names, for example to
//! loop over an enum.

mod data;
mod enums;

use data::Field;
use enums::Kind as EnumKind;

use crate::error::{err, unversioned, Pos, Result, MODULE_MARK};
use crate::named_tuples::UNHASHABLE;
use crate::lexer::{self, token::TokenKind};
use crate::parser::{self, ast::*};
use crate::typing::{PROTOCOL, RUNTIME_PROTOCOL};
use std::collections::{HashMap, HashSet};

/// Makes the dict for `asdict`. Classes with this method are dataclasses.
pub const AS_DICT: &str = "_dataclass_asdict";
/// Raises the error for an assignment to an attribute of a frozen object.
pub const FROZEN: &str = "_dataclass_frozen";
/// The names of the fields that `replace` can change.
pub const ARGUMENTS: &str = "_dataclass_arguments";
/// Returns what `__match_args__` would be. Only patterns look at it.
pub const MATCH_ARGS: &str = "_dataclass_match_args";
/// Raises the error for creating an object of an abstract class.
pub const ABSTRACT: &str = "_abc_abstract";
/// The members of an enum, and those with a value or a name.
pub const MEMBERS: &str = "_enum_members";
pub const FIND: &str = "_enum_find";
pub const NAMED: &str = "_enum_named";
/// Whether a value belongs to an enum, and the dict `__members__`.
pub const HAS: &str = "_enum_has";
pub const DICT: &str = "_enum_dict";
/// The member of an `IntEnum` or `StrEnum` that is equal to a value, or None.
pub const SAME: &str = "_enum_same";
/// Gives the value of a member. An enum with one of these is equal to its values.
pub const INT_VALUE: &str = "_enum_int";
pub const TEXT_VALUE: &str = "_enum_text";
/// Marks the calls that create the members of an enum.
pub const NEW: &str = "@new";

/// The class whose instances are all dataclasses, for the library.
pub const ANY_DATA: &str = "_Data¦dataclasses";

/// Whether the loader gave an attribute or method its name.
pub fn is_hidden(name: &str) -> bool {
    ["_dataclass_", "_abc_", "_enum_"].iter().any(|start| name.starts_with(start))
}

/// Stands for the default of a field that needs more than a constant.
pub const MISSING: &str = "_Missing¦dataclasses";

/// Before the name of the variable with the default of a field, if it is not constant.
pub(crate) const DEFAULT: &str = "_dataclass_default_";
const ABC: &str = "ABC¦abc";
const ABC_META: &str = "ABCMeta¦abc";

/// What is known about a class.
#[derive(Default, Clone)]
pub struct Info {
    bases: Vec<String>,
    methods: HashSet<String>,
    /// Methods that a class that can have objects must define.
    abstracts: Vec<String>,
    is_abc: bool,
    /// All fields of a dataclass, also those of its base classes.
    fields: Option<Vec<Field>>,
    is_frozen: bool,
    enumeration: Option<EnumKind>,
    has_members: bool,
}

/// The classes of all modules, by their full names.
#[derive(Default)]
pub struct Registry(HashMap<String, Info>);

/// Completes the classes in the statements of a module. `find` gives the full
/// name of what a name with dots means at the top level, or at the definition there with
/// the second name.
pub fn expand(body: &mut Vec<Stmt>, registry: &mut Registry, find: &dyn Fn(&str, &str) -> Option<String>) -> Result<()> {
    let mut walker = Walker { registry, find, scopes: Vec::new(), place: String::new() };
    walker.block(body, "")?;
    forget_annotations(body);
    Ok(())
}

/// Annotations without a value have no meaning from now on.
fn forget_annotations(body: &mut [Stmt]) {
    for stmt in body {
        match &mut stmt.kind {
            StmtKind::Declare { .. } => stmt.kind = StmtKind::Pass,
            StmtKind::ClassDef(ClassDef { body, .. }) | StmtKind::FunctionDef(FunctionDef { body, .. }) => forget_annotations(body),
            kind => kind.blocks_mut().into_iter().for_each(|block| forget_annotations(block)),
        }
    }
}

struct Walker<'a> {
    registry: &'a mut Registry,
    find: &'a dyn Fn(&str, &str) -> Option<String>,
    /// The function or class at the top level that this is in the header of.
    place: String,
    /// The full names of the classes in the functions and classes around.
    scopes: Vec<HashMap<String, String>>,
}

/// A class with the names that its own methods can use for it.
struct Place {
    /// How code in the class can write it, such as `Outer.Inner`.
    path: String,
    /// `__qualname__`
    title: String,
    /// Part of the names of hidden methods. No other class has the same.
    unique: String,
    pos: Pos,
}

impl Walker<'_> {
    /// The full name of what a name with dots stands for.
    fn resolve(&self, name: &str) -> Option<String> {
        let (first, rest) = name.split_once('.').map_or((name, None), |(first, rest)| (first, Some(rest)));
        match self.scopes.iter().rev().find_map(|scope| scope.get(first)) {
            Some(full) => Some(rest.map_or(full.clone(), |rest| format!("{full}.{rest}"))),
            None => (self.find)(name, if self.scopes.is_empty() { &self.place } else { "" }),
        }
    }

    /// The full name of what an expression without calls stands for.
    fn meaning(&self, expr: &Expr) -> Option<String> {
        self.resolve(&expr.dotted()?)
    }

    /// The function of a library module that an expression calls, with the arguments.
    #[allow(clippy::type_complexity)]
    fn call<'e>(&self, expr: &'e Expr) -> Option<(String, &'e [Expr], &'e [(String, Expr)])> {
        let (name, args, keywords) = match &expr.kind {
            ExprKind::Call { function, args, keywords } => (function.clone(), args, keywords),
            ExprKind::MethodCall { object, method, args, keywords } => (format!("{}.{method}", object.dotted()?), args, keywords),
            _ => return None,
        };
        Some((self.resolve(&name)?, args, keywords))
    }

    /// `around` is the start of `__qualname__` for what is in the block.
    fn block(&mut self, body: &mut Vec<Stmt>, around: &str) -> Result<()> {
        for stmt in body {
            let pos = stmt.pos;
            match &mut stmt.kind {
                StmtKind::ClassDef(def) => self.class(def, pos, around, None)?,
                StmtKind::FunctionDef(def) => {
                    if self.scopes.is_empty() {
                        self.place.clone_from(&def.name);
                    }
                    self.caches(def, false)?;
                    self.scopes.push(HashMap::new());
                    let inside = format!("{around}{}.<locals>.", unversioned(&def.name));
                    self.block(&mut def.body, &inside)?;
                    self.scopes.pop();
                }
                kind => {
                    for block in kind.blocks_mut() {
                        self.block(block, around)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// `outer` is the path and the full name of the class around it.
    fn class(&mut self, def: &mut ClassDef, pos: Pos, around: &str, outer: Option<(&str, &str)>) -> Result<()> {
        if self.scopes.is_empty() && outer.is_none() {
            self.place.clone_from(&def.name);
        }
        let title = format!("{around}{}", unversioned(&def.name));
        let (path, full) = match outer {
            Some((path, full)) => (format!("{path}.{}", def.name), format!("{full}.{}", def.name)),
            None if self.scopes.is_empty() => {
                (def.name.clone(), (self.find)(&def.name, "").unwrap_or_else(|| def.name.clone()))
            }
            None => (def.name.clone(), format!("{title}@{}:{}", pos.line, pos.col)),
        };
        if outer.is_none() {
            if let Some(scope) = self.scopes.last_mut() {
                // The last one with a name counts.
                scope.insert(unversioned(&def.name), full.clone());
                scope.insert(def.name.clone(), full.clone());
            }
        }
        let mut is_abstract = false;
        for (name, pos) in &mut def.bases {
            if let Some(class) = name.strip_prefix(METACLASS) {
                match self.resolve(class) {
                    Some(known) if known == ABC_META => *name = class.into(),
                    // See `semantic::metaclasses`.
                    Some(known) => is_abstract = self.info(&known).is_some_and(|info| self.derives(info, ABC_META)),
                    None => return err(*pos, format!("the metaclass '{class}' must be a class of the program that derives from 'type'")),
                }
            }
        }
        self.cached_properties(def, &format!("{}_{}", def.name, pos.line), pos)?;
        // Classes in it can be the types of fields and defaults.
        for stmt in &mut def.body {
            let pos = stmt.pos;
            match &mut stmt.kind {
                StmtKind::ClassDef(inner) => self.class(inner, pos, &format!("{title}."), Some((&path, &full)))?,
                StmtKind::FunctionDef(method) => {
                    self.caches(method, true)?;
                    self.scopes.push(HashMap::new());
                    let inside = format!("{title}.{}.<locals>.", method.name);
                    self.block(&mut method.body, &inside)?;
                    self.scopes.pop();
                }
                _ => {}
            }
        }

        let place = Place { path, title, unique: format!("{}_{}", def.name, pos.line), pos };
        let mut info = Info { bases: def.bases.iter().filter_map(|(name, _)| self.resolve(name)).collect(), ..Info::default() };
        info.methods = def.body.iter().filter_map(|stmt| if let StmtKind::FunctionDef(def) = &stmt.kind { Some(def.name.clone()) } else { None }).collect();
        if is_abstract {
            info.bases.push(ABC.into());
        }
        self.abstract_methods(def, &mut info);
        self.enumeration(def, &mut info, &place)?;
        self.class_decorators(def, &mut info, &place)?;
        self.finish_abstract(def, &info, &place)?;
        self.registry.0.insert(full, info);
        Ok(())
    }

    fn info(&self, name: &str) -> Option<&Info> {
        self.registry.0.get(name)
    }

    /// The known base classes, the nearest first.
    fn ancestors(&self, info: &Info) -> Vec<Info> {
        let mut found = Vec::new();
        for base in &info.bases {
            if let Some(base) = self.info(base) {
                found.push(base.clone());
                found.extend(self.ancestors(base));
            }
        }
        found
    }

    fn derives(&self, info: &Info, from: &str) -> bool {
        info.bases.iter().any(|base| base == from || self.info(base).is_some_and(|base| self.derives(base, from)))
    }

    fn has_method(&self, info: &Info, name: &str) -> bool {
        info.methods.contains(name) || self.ancestors(info).iter().any(|base| base.methods.contains(name))
    }

    // ---- Decorators ----

    /// Replaces `@lru_cache(...)`, and `@cache` of a method, by what does the work.
    fn caches(&self, def: &mut FunctionDef, is_method: bool) -> Result<()> {
        for decorator in &mut def.decorators {
            let pos = decorator.pos;
            let called = self.call(decorator).map(|(name, args, keywords)| (name, args.to_vec(), keywords.to_vec()));
            let is_called = called.is_some();
            let (name, args, keywords) = called.unwrap_or_else(|| (self.meaning(decorator).unwrap_or_default(), Vec::new(), Vec::new()));
            let number = |value| Expr { kind: ExprKind::Integer(value), pos };
            let size = match name.as_str() {
                "cache¦functools" if !is_called => Expr { kind: ExprKind::None, pos },
                "lru_cache¦functools" => {
                    let named = |name: &str| keywords.iter().find(|(known, _)| known == name).map(|(_, value)| value);
                    if let Some((name, value)) = keywords.iter().find(|(name, _)| name != "maxsize" && name != "typed") {
                        return err(value.pos, format!("lru_cache() has no argument '{name}'"));
                    }
                    if let Some(typed) = args.get(1).or(named("typed")).filter(|typed| !matches!(typed.kind, ExprKind::Bool(false))) {
                        return err(typed.pos, "lru_cache(typed=True) is not supported yet");
                    }
                    args.first().or(named("maxsize")).cloned().unwrap_or(number(128))
                }
                _ => continue,
            };
            if name.starts_with("cache") && !is_method {
                continue;
            }
            let class = if is_method { "_method_cache¦functools" } else { "cache¦functools" };
            let function = Expr { kind: ExprKind::Name("function".into()), pos };
            let made = Expr { kind: ExprKind::Call { function: class.into(), args: vec![function, size], keywords: Vec::new() }, pos };
            let mut lambda = methods_of("    def decorate(function):\n        return None\n", pos)?;
            let StmtKind::FunctionDef(mut lambda) = lambda.remove(0).kind else { unreachable!("it is a function") };
            lambda.name = "<lambda>".into();
            lambda.body = vec![Stmt { kind: StmtKind::Return(Some(made)), pos }];
            decorator.kind = ExprKind::Lambda(Box::new(lambda));
        }
        Ok(())
    }

    /// Makes a property of each `@cached_property`, which keeps the value in a hidden
    /// attribute.
    fn cached_properties(&self, def: &mut ClassDef, unique: &str, pos: Pos) -> Result<()> {
        let mut text = String::new();
        for stmt in &mut def.body {
            let StmtKind::FunctionDef(method) = &mut stmt.kind else { continue };
            let is_cached = |decorator: &Expr| self.meaning(decorator).is_some_and(|name| name == "cached_property¦functools");
            if !method.decorators.iter().any(is_cached) {
                continue;
            }
            if method.decorators.len() > 1 {
                return err(stmt.pos, "cached_property together with other decorators is not supported");
            }
            method.decorators.clear();
            let name = method.name.clone();
            let hidden = format!("_cached_{unique}_{name}");
            method.name = format!("{hidden}_make");
            text += &format!(
                "    @property\n    def {name}(self):\n        try:\n            return self.{hidden}\n        except AttributeError:\n            pass\n        value = self.{hidden}_make()\n        self.{hidden} = value\n        return value\n"
            );
        }
        def.body.extend(methods_of(&text, pos)?);
        Ok(())
    }

    fn class_decorators(&mut self, def: &mut ClassDef, info: &mut Info, place: &Place) -> Result<()> {
        // The last one is applied first.
        for index in (0..def.decorators.len()).rev() {
            let decorator = def.decorators[index].clone();
            let called = self.call(&decorator).map(|(name, args, keywords)| (name, args.to_vec(), keywords.to_vec()));
            let (name, args, keywords) = match called {
                Some(call) => call,
                None => (self.meaning(&decorator).unwrap_or_default(), Vec::new(), Vec::new()),
            };
            match name.as_str() {
                "dataclass¦dataclasses" => {
                    if !args.is_empty() {
                        return err(decorator.pos, "dataclass() only takes named arguments here");
                    }
                    self.dataclass(def, info, place, &keywords)?;
                }
                "total_ordering¦functools" => self.total_ordering(def, info, place)?,
                "unique¦enum" => self.unique(def, info, place)?,
                _ => continue,
            }
            def.decorators.remove(index);
        }
        Ok(())
    }

    /// Adds the comparisons that follow from the one that a class has.
    fn total_ordering(&self, def: &mut ClassDef, info: &mut Info, place: &Place) -> Result<()> {
        let Some(root) = ["__lt__", "__gt__", "__le__", "__ge__"].into_iter().find(|name| self.has_method(info, name)) else {
            return err(place.pos, "ValueError: must define at least one ordering operation: < > <= >=");
        };
        let other = |name: &str| match (root, name) {
            ("__lt__", "__gt__") | ("__gt__", "__lt__") => "not result and self != other",
            ("__lt__", "__le__") | ("__gt__", "__ge__") => "result or self == other",
            ("__le__", "__ge__") | ("__ge__", "__le__") => "not result or self == other",
            ("__le__", "__lt__") | ("__ge__", "__gt__") => "result and self != other",
            _ => "not result",
        };
        let mut text = String::new();
        for name in ["__lt__", "__gt__", "__le__", "__ge__"] {
            if !self.has_method(info, name) {
                text += &format!("    def {name}(self, other):\n        result = self.{root}(other)\n        return {}\n", other(name));
            }
        }
        self.add(def, info, &text, place)?;
        Ok(())
    }

    // ---- Abstract classes ----

    /// Forgets that methods are abstract, except for their names.
    fn abstract_methods(&self, def: &mut ClassDef, info: &mut Info) {
        let is_abstract = |decorator: &Expr| self.meaning(decorator).is_some_and(|name| name == "abstractmethod¦abc");
        for stmt in &mut def.body {
            if let StmtKind::FunctionDef(method) = &mut stmt.kind {
                let count = method.decorators.len();
                method.decorators.retain(|decorator| !is_abstract(decorator));
                if method.decorators.len() < count && !info.abstracts.contains(&method.name) {
                    info.abstracts.push(method.name.clone());
                }
            }
        }
        let bases = self.ancestors(info);
        let is_protocol = |stmt: &Stmt| matches!(&stmt.kind, StmtKind::FunctionDef(def) if is_protocol(&def.name));
        info.is_abc = def.body.iter().any(is_protocol) || info.bases.iter().any(|base| base == ABC) || bases.iter().any(|base| base.is_abc);
        let assigned: HashSet<String> = def.body.iter().filter_map(|stmt| match &stmt.kind {
            StmtKind::Assign { name, .. } => Some(name.clone()),
            _ => None,
        }).collect();
        for (i, base) in bases.iter().enumerate() {
            for name in &base.abstracts {
                // A class before it in the order can define the method.
                let defined = info.methods.contains(name)
                    || assigned.contains(name)
                    || bases[..i].iter().any(|other| other.methods.contains(name) && !other.abstracts.contains(name));
                if !defined && !info.abstracts.contains(name) {
                    info.abstracts.push(name.clone());
                }
            }
        }
        info.abstracts.sort();
    }

    fn finish_abstract(&self, def: &mut ClassDef, info: &Info, place: &Place) -> Result<()> {
        if info.abstracts.is_empty() && info.methods.iter().any(|name| is_protocol(name)) {
            let text = format!("    @staticmethod\n    def {ABSTRACT}():\n        raise TypeError(\"Protocols cannot be instantiated\")\n");
            def.body.extend(methods_of(&text, place.pos)?);
            return Ok(());
        }
        if !info.is_abc || info.abstracts.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = info.abstracts.iter().map(|name| format!("'{name}'")).collect();
        let methods = if names.len() == 1 { "method" } else { "methods" };
        let message = format!(
            "Can't instantiate abstract class {} without an implementation for abstract {methods} {}",
            def.name,
            names.join(", ")
        );
        let text = format!("    @staticmethod\n    def {ABSTRACT}():\n        raise TypeError(\"{message}\")\n");
        def.body.extend(methods_of(&text, place.pos)?);
        Ok(())
    }

    // ---- Adding methods ----

    /// Adds the methods in a text that the class does not define itself.
    fn add(&self, def: &mut ClassDef, info: &mut Info, text: &str, place: &Place) -> Result<()> {
        for mut stmt in methods_of(text, place.pos)? {
            if let StmtKind::FunctionDef(method) = &mut stmt.kind {
                if method.name == "unhashable_" {
                    method.name = UNHASHABLE.into();
                }
                if info.methods.insert(method.name.clone()) {
                    def.body.push(stmt);
                }
            }
        }
        Ok(())
    }
}

fn is_protocol(method: &str) -> bool {
    method == PROTOCOL || method == RUNTIME_PROTOCOL
}

/// Whether an expression uses one of the names.
fn mentions(expr: &Expr, is_name: &dyn Fn(&str) -> bool) -> bool {
    matches!(&expr.kind, ExprKind::Name(name) if is_name(name)) || expr.children().into_iter().any(|child| mentions(child, is_name))
}

/// Parses the methods of a class. All get the position of the class, by which the
/// type checker knows that nobody wrote them. `LIB_name_IN_module` is a name of
/// a library module.
pub fn methods_of(text: &str, pos: Pos) -> Result<Vec<Stmt>> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let mut tokens = lexer::tokenize(&format!("class C:\n{text}"))?;
    for token in &mut tokens {
        token.pos = pos;
        if let TokenKind::Identifier(name) = &mut token.kind {
            if let Some((item, module)) = name.strip_prefix("LIB_").and_then(|name| name.split_once("_IN_")) {
                *name = format!("{item}{MODULE_MARK}{module}");
            }
        }
    }
    let StmtKind::ClassDef(def) = parser::parse(&tokens)?.body.remove(0).kind else { unreachable!("the text is a class") };
    Ok(def.body)
}

/// Reports a use of a decorator or function that [`expand`] did not replace.
pub fn check(name: &str, pos: Pos) -> Result<()> {
    if pos.in_library() {
        return Ok(());
    }
    let what = match name {
        "dataclass¦dataclasses" => "dataclass only works as a decorator of a class",
        "field¦dataclasses" => "field() only works as the default of a field in a dataclass",
        "total_ordering¦functools" => "total_ordering only works as a decorator of a class",
        "lru_cache¦functools" => "lru_cache only works as a decorator",
        "cached_property¦functools" => "cached_property only works as a decorator of a method",
        "abstractmethod¦abc" => "abstractmethod only works as a decorator of a method",
        "unique¦enum" => "unique only works as a decorator of an enum",
        "auto¦enum" => "auto() only works as the value of a member of an enum",
        _ => return Ok(()),
    };
    err(pos, what)
}

/// Whether a function of `dataclasses` is a method of its first argument here.
pub fn is_method(function: &str, args: &[Expr]) -> bool {
    matches!(function, "fields¦dataclasses" | "replace¦dataclasses") && args.len() == 1
}

/// Makes that call.
pub fn method_call(function: &str, mut args: Vec<Expr>, keywords: Vec<(String, Expr)>) -> ExprKind {
    let method = if function.starts_with("fields") { "_dataclass_fields" } else { "_replace" };
    ExprKind::MethodCall { object: Box::new(args.remove(0)), method: method.into(), args, keywords }
}
