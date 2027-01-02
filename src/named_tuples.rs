//! Named tuples: `Point = namedtuple("Point", "x y")`, and classes that derive
//! from `NamedTuple`.
//!
//! The fields of a class must be known at compile time. So the loader replaces
//! such a statement by the definition of an ordinary class, whose method
//! [`TUPLE`] returns the fields as a tuple. By this method, the type checker
//! knows that it can use an object as a tuple.
//!
//! `Point = make_dataclass("Point", ...)` becomes an ordinary dataclass.

use crate::error::{err, Pos, Result};
use crate::lexer;
use crate::parser::{self, ast::*};
use std::collections::HashSet;

/// The method that returns all fields. No program can contain its name.
pub const TUPLE: &str = "@tuple";

/// Methods that raise an error, for fields without a hash or an order.
pub const UNHASHABLE: &str = "@unhashable";
pub const UNORDERED: &str = "@unordered";

/// Ends the name of a class that another one derives its fields from.
pub const BASE_MARK: &str = "!base";

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or",
    "pass", "raise", "return", "try", "while", "with", "yield",
];

struct Field {
    name: String,
    annotation: Option<Annotation>,
    default: Option<Expr>,
}

/// What a module calls `namedtuple` and `NamedTuple`.
#[derive(Default)]
struct Names {
    functions: HashSet<String>,
    /// `make_dataclass`
    makers: HashSet<String>,
    classes: HashSet<String>,
}

impl Names {
    fn of(body: &[Stmt]) -> Names {
        let mut names = Names::default();
        for stmt in body {
            match &stmt.kind {
                StmtKind::Import(list) => {
                    for item in list {
                        let module = item.alias.as_ref().unwrap_or(&item.name);
                        match item.name.as_str() {
                            "collections" => names.functions.insert(format!("{module}.namedtuple")),
                            "dataclasses" => names.makers.insert(format!("{module}.make_dataclass")),
                            "typing" => names.classes.insert(format!("{module}.NamedTuple")),
                            _ => false,
                        };
                    }
                }
                StmtKind::ImportFrom { level: 0, module, names: list } => {
                    for item in list {
                        let name = item.alias.as_ref().unwrap_or(&item.name).clone();
                        match (module.as_str(), item.name.as_str()) {
                            ("collections", "namedtuple") => names.functions.insert(name),
                            ("dataclasses", "make_dataclass") => names.makers.insert(name),
                            ("collections", "*") => names.functions.insert("namedtuple".into()),
                            ("typing", "NamedTuple") => names.classes.insert(name),
                            ("typing", "*") => names.classes.insert("NamedTuple".into()),
                            _ => false,
                        };
                    }
                }
                _ => {}
            }
        }
        names
    }

    /// The arguments if this is a call of one of these functions.
    #[allow(clippy::type_complexity)]
    fn call<'e>(&self, functions: &HashSet<String>, expr: &'e Expr) -> Option<(&'e [Expr], &'e [(String, Expr)])> {
        let (name, args, keywords) = match &expr.kind {
            ExprKind::Call { function, args, keywords } => (function.clone(), args, keywords),
            ExprKind::MethodCall { object, method, args, keywords } => (format!("{}.{method}", object.dotted()?), args, keywords),
            _ => return None,
        };
        functions.contains(&name).then_some((args, keywords))
    }
}

/// Reports a use of `namedtuple` that [`expand`] did not replace.
pub fn check(name: &str, pos: Pos) -> Result<()> {
    if name == "make_dataclass¦dataclasses" && !pos.in_library() {
        return err(pos, "make_dataclass() only works as in 'Name = make_dataclass(\"Name\", [\"field\", (\"field\", int)])' at the top level");
    }
    if name != "namedtuple¦collections" || pos.in_library() {
        return Ok(());
    }
    err(pos, "namedtuple() only works as in 'Name = namedtuple(\"Name\", \"field field\")' at the top level, and as the base of a class")
}

/// Replaces the definitions of named tuples at the top level of a module.
pub fn expand(body: &mut Vec<Stmt>) -> Result<()> {
    let names = Names::of(body);
    let mut index = 0;
    while index < body.len() {
        let pos = body[index].pos;
        let mut before = None;
        match &mut body[index].kind {
            StmtKind::Assign { name, value, .. } => {
                if let Some((args, keywords)) = names.call(&names.makers, value) {
                    body[index].kind = StmtKind::ClassDef(data_class(name.clone(), args, keywords, value.pos)?);
                } else if let Some((args, keywords)) = names.call(&names.functions, value) {
                    let (title, fields) = fields_of_call(args, keywords, value.pos)?;
                    body[index].kind = StmtKind::ClassDef(class(name.clone(), Some(title), fields, pos)?);
                }
            }
            StmtKind::ClassDef(def) => {
                let hidden = format!("{}{BASE_MARK}", def.name);
                if let Some(call) = def.made_base.take() {
                    let Some((args, keywords)) = names.call(&names.functions, &call) else {
                        return err(call.pos, "expected the name of a base class, or a call of namedtuple()");
                    };
                    let (_, fields) = fields_of_call(args, keywords, call.pos)?;
                    before = Some(class(hidden.clone(), None, fields, pos)?);
                    let base = def.bases.iter_mut().find(|(name, _)| name.is_empty()).expect("the place of the call");
                    base.0 = hidden;
                } else if let Some(at) = def.bases.iter().position(|(name, _)| names.classes.contains(name)) {
                    // Type parameters do not matter.
                    def.bases.retain(|(name, _)| name != GENERIC && name.rsplit('.').next() != Some("Generic"));
                    let at = at.min(def.bases.len() - 1);
                    if def.bases.len() > 1 {
                        return err(def.bases[1 - at.min(1)].1, "a class that derives from NamedTuple cannot have other base classes");
                    }
                    def.bases[at].0 = hidden.clone();
                    let fields = fields_of_class(&mut def.body, pos)?;
                    before = Some(class(hidden, None, fields, pos)?);
                }
            }
            _ => {}
        }
        if let Some(def) = before {
            body.insert(index, Stmt { kind: StmtKind::ClassDef(def), pos });
            index += 1;
        }
        index += 1;
    }
    Ok(())
}

fn fields_of_call(args: &[Expr], keywords: &[(String, Expr)], pos: Pos) -> Result<(String, Vec<Field>)> {
    let named = |name: &str| keywords.iter().find(|(keyword, _)| keyword == name).map(|(_, value)| value);
    if let Some((name, value)) = keywords.iter().find(|(name, _)| !["typename", "field_names", "rename", "defaults", "module"].contains(&name.as_str())) {
        return err(value.pos, format!("namedtuple() has no argument '{name}'"));
    }
    let (Some(title), Some(list), true) = (args.first().or(named("typename")), args.get(1).or(named("field_names")), args.len() <= 2) else {
        return err(pos, "namedtuple() takes the name of the class and the names of its fields");
    };
    let ExprKind::Str(title) = &title.kind else { return err(title.pos, "the name of a namedtuple must be written as a string") };
    let written = "the names of the fields must be written as strings, because they must be known at compile time";
    let mut found: Vec<String> = match &list.kind {
        ExprKind::Str(text) => text.replace(',', " ").split_whitespace().map(String::from).collect(),
        ExprKind::List(items) | ExprKind::Tuple(items) => {
            let text = |item: &Expr| if let ExprKind::Str(text) = &item.kind { Ok(text.clone()) } else { err(item.pos, written) };
            items.iter().map(text).collect::<Result<_>>()?
        }
        _ => return err(list.pos, written),
    };
    let rename = match named("rename").map(|value| &value.kind) {
        None | Some(ExprKind::Bool(false)) => false,
        Some(ExprKind::Bool(true)) => true,
        Some(_) => return err(pos, "'rename' must be True or False here"),
    };
    let mut seen = HashSet::new();
    for (i, name) in found.iter_mut().enumerate() {
        let is_name = name.chars().enumerate().all(|(i, c)| c == '_' || c.is_alphabetic() || i > 0 && c.is_alphanumeric());
        let problem = if name.is_empty() || !is_name {
            Some("Type names and field names must be valid identifiers")
        } else if KEYWORDS.contains(&name.as_str()) {
            Some("Type names and field names cannot be a keyword")
        } else if name.starts_with('_') {
            Some("Field names cannot start with an underscore")
        } else if seen.contains(name) {
            Some("Encountered duplicate field name")
        } else {
            None
        };
        match problem {
            Some(_) if rename => *name = format!("_{i}"),
            Some(problem) => return err(list.pos, format!("{problem}: '{name}'")),
            None => {}
        }
        seen.insert(name.clone());
    }
    let defaults = match named("defaults").map(|value| (&value.kind, value.pos)) {
        None | Some((ExprKind::None, _)) => Vec::new(),
        Some((ExprKind::List(items) | ExprKind::Tuple(items), pos)) => {
            if items.len() > found.len() {
                return err(pos, "Got more default values than field names");
            }
            items.clone()
        }
        Some((_, pos)) => return err(pos, "the defaults of a namedtuple must be written as a tuple or list"),
    };
    let first = found.len() - defaults.len();
    let mut defaults = defaults.into_iter();
    let field = |(i, name)| Field { name, annotation: None, default: if i < first { None } else { defaults.next() } };
    Ok((title.clone(), found.into_iter().enumerate().map(field).collect()))
}

/// The class for a call of `make_dataclass`.
fn data_class(name: String, args: &[Expr], keywords: &[(String, Expr)], pos: Pos) -> Result<ClassDef> {
    let named = |name: &str| keywords.iter().find(|(keyword, _)| keyword == name).map(|(_, value)| value);
    let (Some(title), Some(fields), true) = (args.first().or(named("cls_name")), args.get(1).or(named("fields")), args.len() <= 2) else {
        return err(pos, "make_dataclass() takes the name of the class and its fields");
    };
    match &title.kind {
        ExprKind::Str(title) if *title == name => {}
        ExprKind::Str(_) => return err(title.pos, "the class and the variable must have the same name here"),
        _ => return err(title.pos, "the name of a dataclass must be written as a string"),
    }
    let written = "the fields must be written as a list of names and tuples, because they must be known at compile time";
    let (ExprKind::List(fields) | ExprKind::Tuple(fields)) = &fields.kind else { return err(fields.pos, written) };
    let any = || Annotation { name: "object".into(), args: Vec::new() };
    let mut body = Vec::new();
    for field in fields {
        let (field_name, annotation, default) = match &field.kind {
            ExprKind::Str(field_name) => (field_name, any(), None),
            ExprKind::Tuple(parts) | ExprKind::List(parts) => match &parts[..] {
                [Expr { kind: ExprKind::Str(field_name), .. }, ty] => (field_name, annotation_of(ty), None),
                [Expr { kind: ExprKind::Str(field_name), .. }, ty, default] => (field_name, annotation_of(ty), Some(default.clone())),
                _ => return err(field.pos, written),
            },
            _ => return err(field.pos, written),
        };
        let name = field_name.clone();
        let kind = match default {
            Some(value) => StmtKind::Assign { name, annotation: Some(annotation), value },
            None => StmtKind::Declare { name, annotation },
        };
        body.push(Stmt { kind, pos: field.pos });
    }
    let mut bases = Vec::new();
    let mut options = Vec::new();
    for (option, value) in keywords {
        match (option.as_str(), &value.kind) {
            ("cls_name" | "fields" | "module", _) | ("namespace", ExprKind::None) => {}
            ("bases", ExprKind::Tuple(all)) => {
                for base in all {
                    let Some(base_name) = base.dotted() else { return err(base.pos, "expected the name of a base class") };
                    bases.push((base_name, base.pos));
                }
            }
            ("namespace", ExprKind::Dict(items)) => {
                for (key, value) in items {
                    let ExprKind::Str(key) = &key.kind else { return err(key.pos, "the names must be written as strings") };
                    let kind = match &value.kind {
                        ExprKind::Lambda(def) => {
                            let mut def = def.clone();
                            def.name.clone_from(key);
                            StmtKind::FunctionDef(*def)
                        }
                        _ => StmtKind::Assign { name: key.clone(), annotation: None, value: value.clone() },
                    };
                    body.push(Stmt { kind, pos: value.pos });
                }
            }
            ("bases" | "namespace", _) => return err(value.pos, format!("'{option}' must be written out here")),
            _ => options.push((option.clone(), value.clone())),
        }
    }
    if body.is_empty() {
        body.push(Stmt { kind: StmtKind::Pass, pos });
    }
    let decorator = Expr { kind: ExprKind::Call { function: DATACLASS.into(), args: Vec::new(), keywords: options }, pos };
    Ok(ClassDef { name, bases, made_base: None, options: Vec::new(), has_more: false, body, decorators: vec![decorator] })
}

/// The annotation that is written as an expression. Others say nothing.
fn annotation_of(expr: &Expr) -> Annotation {
    let (name, args) = match &expr.kind {
        ExprKind::None => ("None".into(), Vec::new()),
        ExprKind::Str(name) if name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') => (name.clone(), Vec::new()),
        ExprKind::Index { base, index } => {
            let args = if let ExprKind::Tuple(all) = &index.kind { all.iter().map(annotation_of).collect() } else { vec![annotation_of(index)] };
            (base.dotted().unwrap_or_default(), args)
        }
        ExprKind::Binary { op: BinaryOp::BitOr, left, right } => return Annotation::union(vec![annotation_of(left), annotation_of(right)]),
        _ => (expr.dotted().unwrap_or_default(), Vec::new()),
    };
    Annotation { name, args }
}

/// The full name of the decorator.
pub const DATACLASS: &str = "dataclass¦dataclasses";

/// Takes the fields out of the body of a class.
fn fields_of_class(body: &mut Vec<Stmt>, pos: Pos) -> Result<Vec<Field>> {
    let mut fields: Vec<Field> = Vec::new();
    let mut rest = Vec::new();
    for stmt in std::mem::take(body) {
        let (name, annotation, default) = match stmt.kind {
            StmtKind::Declare { name, annotation } => (name, annotation, None),
            StmtKind::Assign { name, annotation: Some(annotation), value } => (name, annotation, Some(value)),
            _ => {
                rest.push(stmt);
                continue;
            }
        };
        if name.starts_with('_') {
            return err(stmt.pos, format!("Field names cannot start with an underscore: '{name}'"));
        }
        if default.is_none() && fields.last().is_some_and(|field| field.default.is_some()) {
            return err(stmt.pos, format!("Non-default namedtuple field {name} cannot follow default fields"));
        }
        fields.push(Field { name, annotation: Some(annotation), default });
    }
    if rest.is_empty() {
        rest.push(Stmt { kind: StmtKind::Pass, pos });
    }
    *body = rest;
    Ok(fields)
}

/// The class for a named tuple. `title` is the name that `repr` shows if it is
/// not the one of the class.
fn class(name: String, title: Option<String>, fields: Vec<Field>, pos: Pos) -> Result<ClassDef> {
    let list = |form: &dyn Fn(&str) -> String| fields.iter().map(|field| form(&field.name)).collect::<Vec<_>>().join(", ");
    let tuple = |items: String| if fields.len() == 1 { format!("({items},)") } else { format!("({items})") };
    let values = tuple(list(&|name| format!("self.{name}")));
    let mut text = format!("class C:\n    _fields = {}\n", tuple(list(&|name| format!("'{name}'"))));
    text += &format!("    def __init__(self, {}):\n        pass\n", list(&|name| name.into()));
    for field in &fields {
        text += &format!("        self.{0} = {0}\n", field.name);
    }
    text += &format!("    def tuple_(self):\n        return {values}\n");
    text += &format!("    def __len__(self):\n        return {}\n", fields.len());
    for operator in ["eq", "lt", "le", "gt", "ge"] {
        let symbol = match operator {
            "eq" => "==",
            "lt" => "<",
            "le" => "<=",
            "gt" => ">",
            _ => ">=",
        };
        let other = tuple(list(&|name| format!("other.{name}")));
        text += &format!("    def __{operator}__(self, other):\n        return {values} {symbol} {other}\n");
    }
    text += &format!("    def __hash__(self):\n        return hash({values})\n");
    text += "    def unhashable_(self):\n        raise TypeError('unhashable type in a named tuple')\n";
    text += "    def unordered_(self, other):\n        raise TypeError('the fields of these named tuples have no order')\n";
    let title = match title {
        Some(title) if title != name => title,
        _ => "{type(self).__name__}".into(),
    };
    text += &format!("    def __repr__(self):\n        return f\"{title}({})\"\n", list(&|name| format!("{name}={{self.{name}!r}}")));
    if !fields.is_empty() {
        text += &format!("    def _asdict(self):\n        return {{{}}}\n", list(&|name| format!("'{name}': self.{name}")));
        let targets = tuple(list(&|name| name.into()));
        let arguments = list(&|name| name.into());
        text += &format!("    @classmethod\n    def _make(cls, iterable):\n        {targets} = iterable\n        return cls({arguments})\n");
    }
    for method in ["count", "index"] {
        if !fields.is_empty() && !fields.iter().any(|field| field.name == method) {
            text += &format!("    def {method}(self, value, /):\n        return {values}.{method}(value)\n");
        }
    }

    let mut tokens = lexer::tokenize(&text)?;
    tokens.iter_mut().for_each(|token| token.pos = pos);
    let StmtKind::ClassDef(mut def) = parser::parse(&tokens)?.body.remove(0).kind else { unreachable!("the text is a class") };
    def.name = name;
    for stmt in &mut def.body {
        let StmtKind::FunctionDef(method) = &mut stmt.kind else { continue };
        match method.name.as_str() {
            "tuple_" => method.name = TUPLE.into(),
            "unhashable_" => method.name = UNHASHABLE.into(),
            "unordered_" => method.name = UNORDERED.into(),
            "__init__" => {
                for (param, field) in method.params[1..].iter_mut().zip(&fields) {
                    param.annotation = field.annotation.clone();
                    param.default = field.default.clone();
                }
            }
            _ => {}
        }
    }
    Ok(def)
}
