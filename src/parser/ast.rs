//! The syntax tree produced by the parser. It carries no type information.

use crate::error::Pos;

#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub pos: Pos,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Expr(Expr),
    /// The annotation only matters if it helps to type an empty list.
    Assign { name: String, annotation: Option<Annotation>, value: Expr },
    /// `name op= value`
    AugAssign { name: String, op: BinaryOp, value: Expr },
    /// `base[index] = value`
    AssignIndex { base: Expr, index: Expr, value: Expr },
    /// `base[index] op= value`
    AugAssignIndex { base: Expr, index: Expr, op: BinaryOp, value: Expr },
    /// `object.name = value`
    AssignAttribute { object: Expr, name: String, annotation: Option<Annotation>, value: Expr },
    /// `object.name op= value`
    AugAssignAttribute { object: Expr, name: String, op: BinaryOp, value: Expr },
    If { condition: Expr, body: Vec<Stmt>, else_body: Vec<Stmt> },
    While { condition: Expr, body: Vec<Stmt>, else_body: Vec<Stmt> },
    /// `del` of names and of items.
    Delete(Vec<Expr>),
    /// `a, b = value` or `a = b = value`. The target is a tuple of names,
    /// items, attributes and tuples, or a chain of all those.
    Unpack { target: Expr, value: Expr },
    /// The target is a name, or a tuple of names, starred names and tuples.
    For { target: Expr, iterable: Expr, body: Vec<Stmt>, else_body: Vec<Stmt> },
    FunctionDef(FunctionDef),
    ClassDef(ClassDef),
    Return(Option<Expr>),
    /// `raise value from cause`. Without a value, raises the exception that is
    /// being handled again.
    Raise { value: Option<Expr>, cause: Option<Expr> },
    Assert { condition: Expr, message: Option<Expr> },
    Try { body: Vec<Stmt>, handlers: Vec<Handler>, else_body: Vec<Stmt>, finally_body: Vec<Stmt> },
    /// `with manager as target`. Several managers become nested statements.
    With { manager: Expr, target: Option<Expr>, body: Vec<Stmt> },
    /// `import a.b as c, d`
    Import(Vec<ImportedName>),
    /// `from ..module import a, b as c`, where `level` counts the dots in front.
    /// The only name can be `*`.
    ImportFrom { level: usize, module: String, names: Vec<ImportedName> },
    Global(Vec<String>),
    Nonlocal(Vec<String>),
    Break,
    Continue,
    Pass,
    /// `name: annotation` in the body of a class, up to the expansion of named tuples.
    Declare { name: String, annotation: Annotation },
    /// `type name[params] = value`, which `typing` removes.
    TypeAlias { name: String, params: Vec<String>, value: Annotation },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportedName {
    pub name: String,
    pub alias: Option<String>,
    pub pos: Pos,
}

/// `except classes as name`
#[derive(Debug, Clone, PartialEq)]
pub struct Handler {
    /// The classes, or tuples of classes; `None` to handle everything.
    pub classes: Option<Vec<Expr>>,
    pub name: Option<String>,
    pub body: Vec<Stmt>,
    pub pos: Pos,
}

/// A type annotation such as `dict[str, int]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    /// Empty for annotations of any other form. Can contain dots.
    pub name: String,
    pub args: Vec<Annotation>,
}

impl Annotation {
    /// `a | b`
    pub fn union(mut types: Vec<Annotation>) -> Annotation {
        if types.len() == 1 {
            return types.remove(0);
        }
        let all = types.len();
        types.retain(|ty| ty.name != "None");
        let name = if types.len() == 1 && all > 1 { "Optional" } else { "Union" };
        if name == "Union" && types.len() < all {
            types.push(Annotation { name: "None".into(), args: Vec::new() });
        }
        Annotation { name: name.into(), args: types }
    }
}

/// `for target in iterable if condition ...` inside a comprehension.
#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    pub target: Expr,
    pub iterable: Expr,
    pub conditions: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionDef {
    pub name: String,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    pub is_async: bool,
    /// From top to bottom; the last one is applied first.
    pub decorators: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub kind: ParamKind,
    pub annotation: Option<Annotation>,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Plain,
    /// Before a `/`.
    PositionalOnly,
    /// After `*` or `*args`.
    KeywordOnly,
    /// `*args`
    Rest,
    /// `**kwargs`
    KeywordRest,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassDef {
    pub name: String,
    /// The names can contain dots.
    pub bases: Vec<(String, Pos)>,
    /// A call that makes a base class, whose name is empty then. `named_tuples`
    /// replaces it.
    pub made_base: Option<Expr>,
    /// `name=value` after the base classes, without `metaclass`. Each also has an entry
    /// with [`OPTION`] in `bases`, up to `typing`.
    pub options: Vec<(String, Expr)>,
    /// Whether Python gives it attributes for its type parameters or annotations. This is
    /// set when `typing` removes these.
    pub has_more: bool,
    pub body: Vec<Stmt>,
    /// From top to bottom, like those of functions.
    pub decorators: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub pos: Pos,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Integer(i64),
    /// One that does not fit in 64 bits, as hexadecimal digits.
    BigInteger(String),
    Float(f64),
    /// `2j`
    Imaginary(f64),
    Str(String),
    /// As text, see `lexer::byte_char`.
    Bytes(String),
    Bool(bool),
    None,
    Name(String),
    Unary { op: UnaryOp, operand: Box<Expr> },
    Binary { left: Box<Expr>, op: BinaryOp, right: Box<Expr> },
    /// `first op1 e1 op2 e2 ...`; each operand is evaluated at most once.
    Compare { first: Box<Expr>, rest: Vec<(CompareOp, Expr)> },
    /// Short-circuiting `and` / `or`.
    Logical { left: Box<Expr>, op: LogicalOp, right: Box<Expr> },
    /// `then_value if condition else else_value`
    Conditional { condition: Box<Expr>, then_value: Box<Expr>, else_value: Box<Expr> },
    Call { function: String, args: Vec<Expr>, keywords: Vec<(String, Expr)> },
    /// Calls the value of an expression that is not just a name.
    CallValue { callee: Box<Expr>, args: Vec<Expr>, keywords: Vec<(String, Expr)> },
    /// A function without a name. Its body is one `return`, or for a generator
    /// expression, the loops with one `yield`.
    Lambda(Box<FunctionDef>),
    List(Vec<Expr>),
    Tuple(Vec<Expr>),
    FString(Vec<FStringPart>),
    Dict(Vec<(Expr, Expr)>),
    Set(Vec<Expr>),
    /// A set with the items of a list, which is a comprehension.
    SetOf(Box<Expr>),
    /// `[element for ...]`, or `{element: value for ...}` if there is a value.
    Comprehension { element: Box<Expr>, value: Option<Box<Expr>>, clauses: Vec<Clause> },
    /// A generator expression as the only argument of a builtin that takes all
    /// items at once. Any other is a [`Self::Lambda`] that is called.
    Generator { element: Box<Expr>, clauses: Vec<Clause> },
    Yield(Option<Box<Expr>>),
    YieldFrom(Box<Expr>),
    Await(Box<Expr>),
    /// What `async for` goes through, or `async with` enters.
    Async(Box<Expr>),
    Index { base: Box<Expr>, index: Box<Expr> },
    Slice { base: Box<Expr>, lower: Option<Box<Expr>>, upper: Option<Box<Expr>>, step: Option<Box<Expr>> },
    Attribute { object: Box<Expr>, name: String },
    /// `left is right` or `left is not right`
    Is { left: Box<Expr>, right: Box<Expr>, negated: bool },
    /// The name `**` stands for `**value`, which comes last.
    MethodCall { object: Box<Expr>, method: String, args: Vec<Expr>, keywords: Vec<(String, Expr)> },
    /// `item in container` or `item not in container`
    Contains { item: Box<Expr>, container: Box<Expr>, negated: bool },
    /// `name := value`
    Named { name: String, value: Box<Expr> },
    /// `*value` as an argument of a call, or `*target` in the target of an
    /// assignment or loop.
    Starred(Box<Expr>),
    /// The targets of `a = b = value`, from left to right.
    Chain(Vec<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum FStringPart {
    Text(String),
    /// `{value!conversion:spec}`
    Value { value: Expr, conversion: Option<char>, spec: Vec<FStringPart> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Pos,
    Not,
    Invert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    /// Only for objects.
    MatMul,
    Div,
    FloorDiv,
    Mod,
    Pow,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicalOp {
    And,
    Or,
}

impl CompareOp {
    pub fn symbol(self) -> &'static str {
        match self {
            CompareOp::Eq => "==",
            CompareOp::Ne => "!=",
            CompareOp::Lt => "<",
            CompareOp::Le => "<=",
            CompareOp::Gt => ">",
            CompareOp::Ge => ">=",
        }
    }
}

impl BinaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::MatMul => "@",
            BinaryOp::Div => "/",
            BinaryOp::FloorDiv => "//",
            BinaryOp::Mod => "%",
            BinaryOp::Pow => "**",
            BinaryOp::BitAnd => "&",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "^",
            BinaryOp::Shl => "<<",
            BinaryOp::Shr => ">>",
        }
    }
}

impl Expr {
    /// The text of a name that can contain dots, such as `Outer.Inner`.
    pub fn dotted(&self) -> Option<String> {
        match &self.kind {
            ExprKind::Name(name) => Some(name.clone()),
            ExprKind::Attribute { object, name } => Some(format!("{}.{name}", object.dotted()?)),
            _ => None,
        }
    }

    /// The expressions directly inside this one.
    pub fn children(&self) -> Vec<&Expr> {
        fn parts<'a>(list: &'a [FStringPart], out: &mut Vec<&'a Expr>) {
            for part in list {
                if let FStringPart::Value { value, spec, .. } = part {
                    out.push(value);
                    parts(spec, out);
                }
            }
        }
        fn body<'a>(list: &'a [Stmt], out: &mut Vec<&'a Expr>) {
            for stmt in list {
                let (exprs, blocks) = stmt.parts();
                out.extend(exprs);
                blocks.into_iter().for_each(|block| body(block, out));
            }
        }
        let mut out: Vec<&Expr> = Vec::new();
        match &self.kind {
            ExprKind::Integer(_) | ExprKind::BigInteger(_) | ExprKind::Float(_) | ExprKind::Imaginary(_) | ExprKind::Str(_) | ExprKind::Bytes(_) | ExprKind::Bool(_) | ExprKind::None
            | ExprKind::Name(_) => {}
            ExprKind::Unary { operand: e, .. }
            | ExprKind::Attribute { object: e, .. }
            | ExprKind::Named { value: e, .. }
            | ExprKind::Starred(e) | ExprKind::YieldFrom(e) | ExprKind::Await(e) | ExprKind::Async(e) => out.push(e),
            ExprKind::Yield(e) => out.extend(e.as_deref()),
            ExprKind::Binary { left, right, .. }
            | ExprKind::Logical { left, right, .. }
            | ExprKind::Is { left, right, .. }
            | ExprKind::Contains { item: left, container: right, .. }
            | ExprKind::Index { base: left, index: right } => out.extend([&**left, &**right]),
            ExprKind::Compare { first, rest } => {
                out.push(first);
                out.extend(rest.iter().map(|(_, e)| e));
            }
            ExprKind::Conditional { condition, then_value, else_value } => {
                out.extend([&**condition, &**then_value, &**else_value]);
            }
            ExprKind::Call { args, keywords, .. } => {
                out.extend(args);
                out.extend(keywords.iter().map(|(_, e)| e));
            }
            ExprKind::Lambda(def) => {
                out.extend(def.params.iter().filter_map(|param| param.default.as_ref()));
                body(&def.body, &mut out);
            }
            ExprKind::MethodCall { object, args, keywords, .. } | ExprKind::CallValue { callee: object, args, keywords } => {
                out.push(object);
                out.extend(args);
                out.extend(keywords.iter().map(|(_, e)| e));
            }
            ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Chain(items) | ExprKind::Set(items) => out.extend(items),
            ExprKind::SetOf(list) => out.push(list),
            ExprKind::FString(list) => parts(list, &mut out),
            ExprKind::Dict(items) => items.iter().for_each(|(k, v)| out.extend([k, v])),
            ExprKind::Comprehension { element, value, clauses } => {
                for clause in clauses {
                    out.push(&clause.iterable);
                    out.extend(&clause.conditions);
                }
                out.push(element);
                out.extend(value.as_deref());
            }
            ExprKind::Generator { element, clauses } => {
                for clause in clauses {
                    out.push(&clause.iterable);
                    out.extend(&clause.conditions);
                }
                out.push(element);
            }
            ExprKind::Slice { base, lower, upper, step } => {
                out.push(base);
                out.extend(lower.as_deref());
                out.extend(upper.as_deref());
                out.extend(step.as_deref());
            }
        }
        out
    }

    /// The expressions directly inside this one, including the targets of
    /// comprehensions. Lambdas are left out, because they have their own names.
    pub fn children_mut(&mut self) -> Vec<&mut Expr> {
        fn parts<'a>(list: &'a mut [FStringPart], out: &mut Vec<&'a mut Expr>) {
            for part in list {
                if let FStringPart::Value { value, spec, .. } = part {
                    out.push(value);
                    parts(spec, out);
                }
            }
        }
        fn all<'a>(list: &'a mut [Clause], out: &mut Vec<&'a mut Expr>) {
            for clause in list {
                out.extend([&mut clause.target, &mut clause.iterable]);
                out.extend(&mut clause.conditions);
            }
        }
        let mut out: Vec<&mut Expr> = Vec::new();
        match &mut self.kind {
            ExprKind::Integer(_) | ExprKind::BigInteger(_) | ExprKind::Float(_) | ExprKind::Imaginary(_) | ExprKind::Str(_) | ExprKind::Bytes(_) | ExprKind::Bool(_) | ExprKind::None
            | ExprKind::Name(_) | ExprKind::Lambda(_) => {}
            ExprKind::Unary { operand: e, .. }
            | ExprKind::Attribute { object: e, .. }
            | ExprKind::Named { value: e, .. }
            | ExprKind::SetOf(e) | ExprKind::Starred(e) | ExprKind::YieldFrom(e) | ExprKind::Await(e) | ExprKind::Async(e) => out.push(e),
            ExprKind::Yield(e) => out.extend(e.as_deref_mut()),
            ExprKind::Binary { left, right, .. }
            | ExprKind::Logical { left, right, .. }
            | ExprKind::Is { left, right, .. }
            | ExprKind::Contains { item: left, container: right, .. }
            | ExprKind::Index { base: left, index: right } => out.extend([&mut **left, &mut **right]),
            ExprKind::Compare { first, rest } => {
                out.push(first);
                out.extend(rest.iter_mut().map(|(_, e)| e));
            }
            ExprKind::Conditional { condition, then_value, else_value } => out.extend([&mut **condition, &mut **then_value, &mut **else_value]),
            ExprKind::Call { args, keywords, .. } => {
                out.extend(args);
                out.extend(keywords.iter_mut().map(|(_, e)| e));
            }
            ExprKind::MethodCall { object, args, keywords, .. } | ExprKind::CallValue { callee: object, args, keywords } => {
                out.push(object);
                out.extend(args);
                out.extend(keywords.iter_mut().map(|(_, e)| e));
            }
            ExprKind::List(items) | ExprKind::Tuple(items) | ExprKind::Chain(items) | ExprKind::Set(items) => out.extend(items),
            ExprKind::FString(list) => parts(list, &mut out),
            ExprKind::Dict(items) => items.iter_mut().for_each(|(k, v)| out.extend([k, v])),
            ExprKind::Comprehension { element, value, clauses } => {
                all(clauses, &mut out);
                out.push(element);
                out.extend(value.as_deref_mut());
            }
            ExprKind::Generator { element, clauses } => {
                all(clauses, &mut out);
                out.push(element);
            }
            ExprKind::Slice { base, lower, upper, step } => {
                out.push(base);
                out.extend([lower, upper, step].into_iter().filter_map(|e| e.as_deref_mut()));
            }
        }
        out
    }

    /// Where the expression contains one of a kind, not counting the bodies
    /// of functions in it.
    pub fn find(&self, test: fn(&ExprKind) -> bool) -> Option<Pos> {
        if let ExprKind::Lambda(def) = &self.kind {
            return def.params.iter().filter_map(|param| param.default.as_ref()).find_map(|default| default.find(test));
        }
        if test(&self.kind) { Some(self.pos) } else { self.children().into_iter().find_map(|child| child.find(test)) }
    }

    pub fn has(&self, test: fn(&ExprKind) -> bool) -> bool {
        self.find(test).is_some()
    }
}

impl ExprKind {
    pub fn is_yield(&self) -> bool {
        matches!(self, ExprKind::Yield(_) | ExprKind::YieldFrom(_))
    }

    /// Whether it can wait for something.
    pub fn is_await(&self) -> bool {
        matches!(self, ExprKind::Await(_) | ExprKind::Async(_))
    }
}

impl FunctionDef {
    /// Whether `yield` makes the function a generator.
    pub fn yields(&self) -> bool {
        self.has(ExprKind::is_yield)
    }

    pub fn has(&self, test: fn(&ExprKind) -> bool) -> bool {
        self.find(test).is_some()
    }

    /// Where its own body has one of these expressions.
    pub fn find(&self, test: fn(&ExprKind) -> bool) -> Option<Pos> {
        fn block(body: &[Stmt], test: fn(&ExprKind) -> bool) -> Option<Pos> {
            body.iter().find_map(|stmt| {
                let (exprs, blocks) = stmt.parts();
                exprs.into_iter().find_map(|expr| expr.find(test)).or_else(|| blocks.into_iter().find_map(|body| block(body, test)))
            })
        }
        block(&self.body, test)
    }
}

/// Before the name of a metaclass in the list of base classes.
pub const METACLASS: &str = "metaclass=";
/// The same before the name of any other option.
pub const OPTION: &str = "option=";
/// Among the base classes, this says that the class has type parameters.
pub const GENERIC: &str = "[]";

impl StmtKind {
    /// The expressions directly in this statement, including targets. Nested
    /// definitions are left out.
    pub fn exprs_mut(&mut self) -> Vec<&mut Expr> {
        match self {
            StmtKind::Expr(e) | StmtKind::Assign { value: e, .. } | StmtKind::AugAssign { value: e, .. } | StmtKind::Return(Some(e)) => vec![e],
            StmtKind::Unpack { target, value } => vec![target, value],
            StmtKind::AssignIndex { base, index, value } | StmtKind::AugAssignIndex { base, index, value, .. } => vec![base, index, value],
            StmtKind::AssignAttribute { object, value, .. } | StmtKind::AugAssignAttribute { object, value, .. } => vec![object, value],
            StmtKind::Delete(targets) => targets.iter_mut().collect(),
            StmtKind::Raise { value, cause } => value.iter_mut().chain(cause).collect(),
            StmtKind::Assert { condition, message } => std::iter::once(condition).chain(message).collect(),
            StmtKind::Try { handlers, .. } => handlers.iter_mut().flat_map(|handler| handler.classes.iter_mut().flatten()).collect(),
            StmtKind::With { manager, target, .. } => std::iter::once(manager).chain(target).collect(),
            StmtKind::If { condition: e, .. } | StmtKind::While { condition: e, .. } => vec![e],
            StmtKind::For { target, iterable, .. } => vec![target, iterable],
            StmtKind::FunctionDef(_) | StmtKind::ClassDef(_) | StmtKind::Return(None) | StmtKind::Global(_)
            | StmtKind::Nonlocal(_) | StmtKind::Import(_) | StmtKind::ImportFrom { .. }
            | StmtKind::Break | StmtKind::Continue | StmtKind::Pass | StmtKind::Declare { .. } | StmtKind::TypeAlias { .. } => vec![],
        }
    }

    /// The blocks directly in this statement, without those of nested definitions.
    pub fn blocks_mut(&mut self) -> Vec<&mut Vec<Stmt>> {
        match self {
            StmtKind::Try { body, handlers, else_body, finally_body } => {
                let mut blocks = vec![body];
                blocks.extend(handlers.iter_mut().map(|handler| &mut handler.body));
                blocks.extend([else_body, finally_body]);
                blocks
            }
            StmtKind::With { body, .. } => vec![body],
            StmtKind::If { body, else_body, .. } | StmtKind::While { body, else_body, .. } | StmtKind::For { body, else_body, .. } => {
                vec![body, else_body]
            }
            _ => Vec::new(),
        }
    }
}

impl Stmt {
    /// The expressions directly in this statement, without the targets of
    /// assignments, and the blocks in it. Nested definitions are left out.
    pub fn parts(&self) -> (Vec<&Expr>, Vec<&[Stmt]>) {
        match &self.kind {
            StmtKind::Expr(e) | StmtKind::Assign { value: e, .. } | StmtKind::AugAssign { value: e, .. }
            | StmtKind::Unpack { value: e, .. } | StmtKind::Return(Some(e)) => (vec![e], vec![]),
            StmtKind::AssignIndex { base, index, value } | StmtKind::AugAssignIndex { base, index, value, .. } => {
                (vec![base, index, value], vec![])
            }
            StmtKind::AssignAttribute { object, value, .. } | StmtKind::AugAssignAttribute { object, value, .. } => {
                (vec![object, value], vec![])
            }
            StmtKind::Delete(targets) => (targets.iter().collect(), vec![]),
            StmtKind::Raise { value, cause } => (value.iter().chain(cause).collect(), vec![]),
            StmtKind::Assert { condition, message } => (std::iter::once(condition).chain(message).collect(), vec![]),
            StmtKind::Try { body, handlers, else_body, finally_body } => {
                let mut blocks = vec![&body[..]];
                blocks.extend(handlers.iter().map(|handler| &handler.body[..]));
                blocks.extend([&else_body[..], &finally_body[..]]);
                (handlers.iter().flat_map(|handler| handler.classes.iter().flatten()).collect(), blocks)
            }
            StmtKind::With { manager, body, .. } => (vec![manager], vec![body]),
            StmtKind::If { condition: e, body, else_body }
            | StmtKind::While { condition: e, body, else_body }
            | StmtKind::For { iterable: e, body, else_body, .. } => (vec![e], vec![body, else_body]),
            StmtKind::FunctionDef(_) | StmtKind::ClassDef(_) | StmtKind::Return(None) | StmtKind::Global(_)
            | StmtKind::Nonlocal(_) | StmtKind::Import(_) | StmtKind::ImportFrom { .. }
            | StmtKind::Break | StmtKind::Continue | StmtKind::Pass | StmtKind::Declare { .. } | StmtKind::TypeAlias { .. } => (vec![], vec![]),
        }
    }
}
