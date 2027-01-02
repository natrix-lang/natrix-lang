use natrix_lang::error::Result;
use natrix_lang::lexer::tokenize;
use natrix_lang::parser::{ast::*, parse};

fn parse_source(source: &str) -> Result<Module> {
    parse(&tokenize(source)?)
}

/// Renders an expression with every operation in parentheses.
fn show(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Integer(n) => n.to_string(),
        ExprKind::Name(name) => name.clone(),
        ExprKind::Unary { op, operand } => format!("({op:?} {})", show(operand)),
        ExprKind::Binary { left, op, right } => format!("({} {} {})", show(left), op.symbol(), show(right)),
        ExprKind::Logical { left, op, right } => format!("({} {op:?} {})", show(left), show(right)),
        ExprKind::Compare { first, rest } => {
            let rest: String = rest.iter().map(|(op, e)| format!(" {op:?} {}", show(e))).collect();
            format!("({}{rest})", show(first))
        }
        ExprKind::Conditional { condition, then_value, else_value } => {
            format!("({} if {} else {})", show(then_value), show(condition), show(else_value))
        }
        ExprKind::Call { function, args, .. } => {
            format!("{function}({})", args.iter().map(show).collect::<Vec<_>>().join(", "))
        }
        ExprKind::Index { base, index } => format!("{}[{}]", show(base), show(index)),
        ExprKind::Slice { base, lower, upper, step } => {
            let bound = |b: &Option<Box<Expr>>| b.as_ref().map_or(String::new(), |b| show(b));
            let step = step.as_ref().map_or(String::new(), |step| format!(":{}", show(step)));
            format!("{}[{}:{}{step}]", show(base), bound(lower), bound(upper))
        }
        ExprKind::Contains { item, container, negated } => {
            format!("({}{} in {})", show(item), if *negated { " not" } else { "" }, show(container))
        }
        other => format!("{other:?}"),
    }
}

fn expr(source: &str) -> String {
    match &parse_source(source).unwrap().body[..] {
        [Stmt { kind: StmtKind::Expr(e), .. }] => show(e),
        other => panic!("not an expression: {other:?}"),
    }
}

fn error(source: &str) -> String {
    let e = parse_source(source).unwrap_err();
    format!("{}:{} {}", e.pos.line, e.pos.col, e.message)
}

#[test]
fn tuples_and_targets() {
    let kind = |source: &str| parse_source(source).unwrap().body.remove(0).kind;
    assert!(matches!(kind("a, (b[0], c) = x\n"), StmtKind::Unpack { target: Expr { kind: ExprKind::Tuple(t), .. }, .. } if t.len() == 2));
    assert!(matches!(kind("x = 1,\n"), StmtKind::Assign { value: Expr { kind: ExprKind::Tuple(t), .. }, .. } if t.len() == 1));
    assert!(matches!(kind("x = (1)\n"), StmtKind::Assign { value: Expr { kind: ExprKind::Integer(1), .. }, .. }));
    assert!(matches!(kind("for i, (a, b) in x: pass\n"), StmtKind::For { target: Expr { kind: ExprKind::Tuple(t), .. }, .. } if t.len() == 2));
    assert!(matches!(kind("'a' f'b' 'c'\n"), StmtKind::Expr(Expr { kind: ExprKind::Str(s), .. }) if s == "abc"));
    let deep = 100_000;
    assert!(parse_source(&format!("for {}a in x: pass\n", "(".repeat(deep))).is_err());
    assert!(parse_source(&format!("{}1{}", "f'{".repeat(30), "}'".repeat(30))).is_ok());
}

#[test]
fn precedence() {
    assert_eq!(expr("1 + 2 * 3 - 4"), "((1 + (2 * 3)) - 4)");
    assert_eq!(expr("(1 + 2) * 3"), "((1 + 2) * 3)");
    assert_eq!(expr("-2 ** 2"), "(Neg (2 ** 2))");
    assert_eq!(expr("2 ** -1"), "(2 ** (Neg 1))");
    assert_eq!(expr("2 ** 3 ** 2"), "(2 ** (3 ** 2))");
    assert_eq!(expr("a or b and not c == d"), "(a Or (b And (Not (c Eq d))))");
    assert_eq!(expr("a < b <= c"), "(a Lt b Le c)");
    assert_eq!(expr("a if b else c if d else e"), "(a if b else (c if d else e))");
    assert_eq!(expr("-a[0] + 1"), "((Neg a[0]) + 1)");
    assert_eq!(expr("a[1:][b + 1]"), "a[1:][(b + 1)]");
    assert_eq!(expr("not a in b or c not in d"), "((Not (a in b)) Or (c not in d))");
    assert_eq!(expr("f(1, g(x) + 2)"), "f(1, (g(x) + 2))");
}

#[test]
fn bitwise_precedence_and_steps() {
    assert_eq!(expr("a | b ^ c & d << e + f"), "(a | (b ^ (c & (d << (e + f)))))");
    assert_eq!(expr("a & b == c"), "((a & b) Eq c)");
    assert_eq!(expr("~a ** b"), "(Invert (a ** b))");
    assert_eq!(expr("a[::-1]"), "a[::(Neg 1)]");
    assert_eq!(expr("a[1:2:]"), "a[1:2]");
}

#[test]
fn targets_errors() {
    assert_eq!(error("a, *b, *c = x\n").split(' ').next(), Some("1:8"));
    for source in ["*a = x\n", "del f()\n", "del\n", "x := 1\n", "(a.b := 1)\n", "f(a.b := 1)\n", "a = 1 = b\n", "a = b += 1\n",
        "(a := 1) = 2\n", "a: int = b = 1\n", "del *a\n", "*a += 1\n"] {
        assert!(parse_source(source).is_err(), "{source}");
    }
}

#[test]
fn elif_becomes_nested_if() {
    let module = parse_source("if a:\n  pass\nelif b:\n  pass\nelse:\n  x = 1\n").unwrap();
    let StmtKind::If { else_body, .. } = &module.body[0].kind else { panic!() };
    let StmtKind::If { else_body, .. } = &else_body[0].kind else { panic!() };
    assert!(matches!(else_body[0].kind, StmtKind::Assign { .. }));
}

#[test]
fn functions_and_loops() {
    let module = parse_source("def f(a, b: int) -> int:\n  for i in range(a):\n    break\n  return b\n").unwrap();
    let StmtKind::FunctionDef(def) = &module.body[0].kind else { panic!() };
    assert_eq!(def.params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert!(matches!(def.body[0].kind, StmtKind::For { .. }));
    assert!(matches!(def.body[1].kind, StmtKind::Return(Some(_))));
}

#[test]
fn parameters() {
    let module = parse_source("def f(a, /, b: int = 1, *c, d, e=2, **g): pass\n").unwrap();
    let StmtKind::FunctionDef(def) = &module.body[0].kind else { panic!() };
    use ParamKind::*;
    let kinds: Vec<_> = def.params.iter().map(|p| (p.name.as_str(), p.kind, p.default.is_some())).collect();
    assert_eq!(kinds, [
        ("a", PositionalOnly, false),
        ("b", Plain, true),
        ("c", Rest, false),
        ("d", KeywordOnly, false),
        ("e", KeywordOnly, true),
        ("g", KeywordRest, false),
    ]);
    assert_eq!(error("def f(a=1, b): pass\n"), "1:12 a parameter without a default cannot follow one with a default");
    assert_eq!(error("def f(**k, a): pass\n"), "1:12 no parameter can follow '**'");
    assert_eq!(error("def f(*a, *b): pass\n"), "1:11 '*' can only be used once");
    assert_eq!(error("f(a=1, a=2)\n"), "1:8 keyword argument 'a' is repeated");
}

#[test]
fn classes() {
    let module = parse_source("class A(B):\n  x = 1\n  def f(self):\n    self.y.z += 1\n").unwrap();
    let StmtKind::ClassDef(def) = &module.body[0].kind else { panic!() };
    assert_eq!((def.name.as_str(), def.bases[0].0.as_str()), ("A", "B"));
    let StmtKind::FunctionDef(method) = &def.body[1].kind else { panic!() };
    assert!(matches!(method.body[0].kind, StmtKind::AugAssignAttribute { .. }));
    let module = parse_source("a.b = a is not None\n").unwrap();
    let StmtKind::AssignAttribute { value, .. } = &module.body[0].kind else { panic!() };
    assert!(matches!(value.kind, ExprKind::Is { negated: true, .. }));
    let module = parse_source("@d\nclass A(B, C.D, object):\n  class E: pass\n  __x = 1\n  __y__ = __x\n").unwrap();
    let StmtKind::ClassDef(def) = &module.body[0].kind else { panic!() };
    let bases: Vec<&str> = def.bases.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!((def.decorators.len(), bases), (1, vec!["B", "C.D"]));
    assert!(matches!(&def.body[0].kind, StmtKind::ClassDef(inner) if inner.name == "E"));
    assert!(matches!(&def.body[1].kind, StmtKind::Assign { name, .. } if name == "_A__x"));
    let StmtKind::Assign { name, value, .. } = &def.body[2].kind else { panic!() };
    assert!(name == "__y__" && matches!(&value.kind, ExprKind::Name(name) if name == "_A__x"));
    let module = parse_source("a + b @ c\na @= b\n").unwrap();
    let StmtKind::Expr(sum) = &module.body[0].kind else { panic!() };
    let ExprKind::Binary { op: BinaryOp::Add, right, .. } = &sum.kind else { panic!() };
    assert!(matches!(right.kind, ExprKind::Binary { op: BinaryOp::MatMul, .. }));
    assert_eq!(error("class A(B, B): pass\n"), "1:12 duplicate base class 'B'");
    assert_eq!(
        error("class A:\n  if x:\n    class B: pass\n"),
        "3:5 a class in a class must be directly in its body, not in a block there"
    );
}

#[test]
fn errors() {
    assert_eq!(error("x = \n"), "1:5 expected an expression, found end of line");
    assert_eq!(error("if x\n  pass\n"), "1:5 expected ':', found end of line");
    assert_eq!(error("if x:\npass\n"), "2:1 expected an indented block, found 'pass'");
    assert_eq!(error("break\n"), "1:1 'break' outside a loop");
    assert_eq!(error("while 1:\n  pass\nelse:\n  break\n"), "4:3 'break' outside a loop");
    assert_eq!(error("return 1\n"), "1:1 'return' outside a function");
    assert_eq!(error("1 = x\n"), "1:1 can only assign to a name, an item or an attribute");
    assert_eq!(error("x = {1: 2, 3}\n"), "1:13 expected ':', found '}'");
    assert_eq!(error("try:\n  pass\n"), "3:1 expected 'except' or 'finally', found end of file");
    assert_eq!(error("try: pass\nexcept: pass\nexcept A: pass\n"), "3:1 an 'except' without a class must be the last one");
    assert_eq!(error("assert (1, 'x')\n"), "1:9 this is a tuple, which is always true; remove the parentheses");
    assert_eq!(error("yield 1\n"), "1:1 'yield' outside a function");
    assert_eq!(error("def f():\n  [(yield x) for x in 'a']\n"), "2:5 'yield' cannot be used in a comprehension");
    assert_eq!(error("def f():\n  await g()\n"), "2:3 'await' outside an async function");
    assert_eq!(error("def f():\n  async for x in y: pass\n"), "2:3 'async for' outside an async function");
    assert_eq!(error("sum(x for x in y, 2)\n"), "1:5 put parentheses around this generator expression, as it is not the only argument");
}

#[test]
fn deep_nesting_is_an_error_not_a_crash() {
    let deep = 100_000;
    assert!(parse_source(&format!("{}1{}", "(".repeat(45), ")".repeat(45))).is_ok());
    assert!(error(&format!("{}1{}", "(".repeat(deep), ")".repeat(deep))).contains("nested too deeply"));
    assert!(error(&format!("{}1", "-".repeat(deep))).contains("nested too deeply"));
    assert!(error(&"[".repeat(deep)).contains("was never closed"));
    assert!(error(&format!("{}{}", "[".repeat(deep), "]".repeat(deep))).contains("nested too deeply"));
    assert!(error(&format!("{}1{}", "{1:".repeat(deep), "}".repeat(deep))).contains("nested too deeply"));
    assert!(error(&format!("{}1", "not ".repeat(deep))).contains("nested too deeply"));
}

#[test]
fn nested_functions_and_lambdas() {
    let source = "@a.b(1)\n@c\ndef f():\n  def g(x): return x\n  h = lambda x, *y, z=1: x\n  return g(1)(2)\n";
    let module = parse_source(source).unwrap();
    let StmtKind::FunctionDef(def) = &module.body[0].kind else { panic!() };
    assert_eq!(def.decorators.len(), 2);
    assert!(matches!(&def.body[0].kind, StmtKind::FunctionDef(def) if def.name == "g"));
    let StmtKind::Assign { value, .. } = &def.body[1].kind else { panic!() };
    assert!(matches!(&value.kind, ExprKind::Lambda(def) if def.params.len() == 3));
    let StmtKind::Return(Some(value)) = &def.body[2].kind else { panic!() };
    assert!(matches!(value.kind, ExprKind::CallValue { .. }));
}

#[test]
fn imports() {
    let kinds = |source: &str| parse(&tokenize(source).unwrap()).unwrap().body.len();
    assert_eq!(kinds("def f():\n  x = yield\n  y = yield 1, 2\n  yield from (a for a in y)\nasync def g():\n  return -await f() + 1\n"), 2);
    assert_eq!(kinds("import a.b as c, d; from . import x\nfrom ..p.q import (y, z as w,)\nfrom m import *\n"), 4);
    assert_eq!(error("from a import b.c\n"), "1:16 expected end of line, found '.'");
    assert_eq!(error("def f():\n  from a import *\n"), "2:17 'import *' is only allowed at the top level");
    assert_eq!(error("import a.\n"), "1:10 expected a name, found end of line");
}
