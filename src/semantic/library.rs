//! String methods, and builtins that are one call to the runtime.

use super::*;
use crate::runtime::{Kind, NATIVES};

/// The codes of `py_str_is` in the runtime.
const QUESTIONS: &[&str] = &[
    "isdigit", "isdecimal", "isnumeric", "isalpha", "isalnum", "isspace", "isupper", "islower", "istitle", "isascii",
    "isidentifier", "isprintable",
];

/// The codes of `py_str_case` in the runtime.
const CASES: &[&str] = &["title", "capitalize", "swapcase"];

/// The class of what `open` returns.
pub(crate) const FILE: &str = "TextIOWrapper¦_io";
/// The same for binary mode.
pub(crate) const BINARY_FILE: &str = "BinaryFile¦_io";
/// The same if only the running program knows the mode.
pub(crate) const ANY_FILE: &str = "AnyFile¦_io";

impl<'a> Analyzer<'a> {
    /// The runtime function that a library function consists of, if its body is
    /// just the call, with the arguments as they are.
    pub(super) fn forwards_to(&self, name: &str, args: &[ast::Expr], keywords: &[(String, ast::Expr)]) -> Option<&'a str> {
        let source = &self.functions[name];
        let plain = !args.iter().any(|arg| matches!(arg.kind, ast::ExprKind::Starred(_)));
        if !source.pos.in_library() || !keywords.is_empty() || args.len() != source.def.params.len() || !plain {
            return None;
        }
        let [ast::Stmt { kind: ast::StmtKind::Return(Some(value)), .. }] = &source.def.body[..] else { return None };
        let ast::ExprKind::Call { function, args: passed, .. } = &value.kind else { return None };
        let same = |(param, arg): (&ast::Param, &ast::Expr)| matches!(&arg.kind, ast::ExprKind::Name(name) if *name == param.name);
        let forwards = passed.len() == args.len() && source.def.params.iter().zip(passed).all(same);
        function.strip_prefix("__").filter(|_| forwards)
    }

    /// Types what the library calls with `__` in front of its name.
    pub(super) fn library_native(&mut self, cx: &mut Context, name: &str, mut args: Vec<Expr>, pos: Pos) -> Result<Expr> {
        if name.starts_with("async_") {
            if let Some(done) = self.async_operation(cx, name, &mut args, pos)? {
                return Ok(done);
            }
        }
        if let ("json_extra", 1) = (name, args.len()) {
            // Gives back its argument, which JSON values can hold from now on.
            let mut value = args.remove(0);
            self.soften(&mut value);
            match value.ty.add_to_json() {
                Some(is_new) => self.changed |= is_new,
                None => return err(pos, format!("a function for values of JSON cannot return {} here", value.ty)),
            }
            return Ok(value);
        }
        self.native(cx, name, args, pos)
    }

    /// Types the call of a runtime function by a library module.
    pub(super) fn native(&mut self, cx: &Context, name: &str, mut args: Vec<Expr>, pos: Pos) -> Result<Expr> {
        // `math.floor(x)` and others call a method if `x` is an object.
        if let (Some(rounding @ ("floor" | "ceil" | "trunc")), [Type::Class(class)]) =
            (name.strip_prefix("math_"), &args.iter().map(|arg| arg.ty).collect::<Vec<_>>()[..])
        {
            let method = format!("__{rounding}__");
            if self.has_method(*class, &method) {
                return self.invoke(cx, args.remove(0), &method, Given::plain(Vec::new()), 0, pos);
            }
        }
        self.exceptions.wants_functions |= name == "call_function";
        let big = args.iter().any(|arg| arg.ty == Type::Big);
        // Some functions have a variant for big integers.
        let special = format!("{name}_big");
        let special = NATIVES.iter().find(|native| big && native.name == special);
        let native = special.or_else(|| NATIVES.iter().find(|native| native.name == name)).unwrap_or_else(|| panic!("no native function {name}"));
        assert_eq!(native.params.len(), args.len(), "arguments of {name}");
        for (arg, kind) in args.iter_mut().zip(native.params) {
            if let (Kind::Error, Type::Class(_) | Type::Unknown) = (kind, arg.ty) {
                continue;
            }
            if let (Kind::Object, Type::Class(_) | Type::Function(_) | Type::Unknown) = (kind, arg.ty) {
                continue;
            }
            if let (Kind::Values, Type::List(_)) | (Kind::Entries, Type::Dict(..)) = (kind, arg.ty) {
                continue;
            }
            self.soften(arg);
            if let (Kind::Task, Type::Task(_)) = (kind, arg.ty) {
                continue;
            }
            let wanted = kind.to_type();
            if let (Type::Float | Type::Str, Type::Class(class)) = (wanted, arg.ty) {
                // Files and folders can be given as `pathlib.Path`.
                let method = if wanted == Type::Float { "__float__" } else { "__fspath__" };
                if self.has_method(class, method) {
                    let object = std::mem::replace(arg, Expr { kind: ExprKind::None, ty: Type::None, pos });
                    *arg = self.invoke(cx, object, method, Given::plain(Vec::new()), 0, pos)?;
                }
            }
            if wanted == Type::Bytes {
                self.frozen_bytes(cx, arg)?;
            }
            match wanted {
                Type::Float => self.only_float(cx, arg, "TypeError: must be real number, not {}")?,
                Type::Int => self.only_int(cx, arg, "TypeError: '{}' object cannot be interpreted as an integer")?,
                wanted => self.only(arg, |ty| ty.suits(wanted), format!("TypeError: expected {wanted}, not {{}}")),
            }
            if wanted == Type::Int {
                self.whole(arg);
            }
            match (wanted, arg.ty) {
                (_, Type::Unknown) => return Ok(Expr { kind: ExprKind::None, ty: native.ret.to_type(), pos }),
                (Type::Float, Type::Int | Type::Big | Type::Bool) | (Type::Int, Type::Bool) => {
                    let builtin = if wanted == Type::Float { Builtin::Float } else { Builtin::Int };
                    let value = std::mem::replace(arg, Expr { kind: ExprKind::None, ty: Type::None, pos });
                    *arg = Expr { pos: value.pos, kind: ExprKind::Builtin { builtin, arg: Box::new(value) }, ty: wanted };
                }
                (Type::Big, Type::Int | Type::Bool) => {
                    let value = std::mem::replace(arg, Expr { kind: ExprKind::None, ty: Type::None, pos });
                    *arg = super::bigint::widen(value);
                }
                (wanted, ty) if wanted.merge(ty) == Some(wanted) => {}
                (wanted, ty) => return err(arg.pos, format!("this must be {wanted}, not {ty}")),
            }
        }
        let ty = match native.ret {
            Kind::Error => Type::Class(self.builtin_class("BaseException")),
            Kind::Task if name == "async_current" => native.ret.to_type().or_none(),
            ret => ret.to_type(),
        };
        Ok(Expr { kind: ExprKind::Native { native, args }, ty, pos })
    }

    /// Types `print` with the option `file` or `flush`, by printing one string.
    pub(super) fn print_to(
        &mut self,
        cx: &mut Context,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let new = |kind| ast::Expr { kind, pos };
        let option = |wanted: &str| keywords.iter().find(|(name, _)| name == wanted).map(|(_, value)| value);
        let is_none = |value: &ast::Expr| value.kind == ast::ExprKind::None;
        if let Some((name, value)) = keywords.iter().find(|(name, _)| !["sep", "end", "file", "flush"].contains(&name.as_str())) {
            return err(value.pos, format!("print() option '{name}' is not supported"));
        }
        let separator = |name, default: &str| match option(name).filter(|value| !is_none(value)) {
            Some(value) => ast::FStringPart::Value { value: value.clone(), conversion: None, spec: Vec::new() },
            None => ast::FStringPart::Text(default.into()),
        };
        for name in ["sep", "end"] {
            if let Some(value) = option(name).filter(|value| !is_none(value)) {
                let typed = self.expr(cx, value)?;
                if !matches!(typed.ty, Type::Str | Type::Unknown) {
                    return err(value.pos, format!("'{name}' must be a string"));
                }
            }
        }
        let is_starred = args.iter().any(|arg| matches!(arg.kind, ast::ExprKind::Starred(_)));
        let texts = is_starred.then(|| self.starred_texts(cx, args, pos));
        let mut parts = Vec::new();
        if let Some(texts) = &texts {
            let sep = option("sep").filter(|value| !is_none(value)).cloned().unwrap_or(new(ast::ExprKind::Str(" ".into())));
            let kind = ast::ExprKind::MethodCall { object: Box::new(sep), method: "join".into(), args: vec![texts.clone()], keywords: Vec::new() };
            parts.push(ast::FStringPart::Value { value: new(kind), conversion: None, spec: Vec::new() });
        }
        for (i, arg) in args.iter().enumerate().filter(|_| !is_starred) {
            if i > 0 {
                parts.push(separator("sep", " "));
            }
            parts.push(ast::FStringPart::Value { value: arg.clone(), conversion: Some('s'), spec: Vec::new() });
        }
        parts.push(separator("end", "\n"));
        let text = new(ast::ExprKind::FString(parts));
        let flush = match option("flush") {
            Some(flush) => self.condition(cx, flush)?,
            None => Expr { kind: ExprKind::Bool(false), ty: Type::Bool, pos },
        };
        let Some(file) = option("file").filter(|value| !is_none(value)) else {
            let text = self.expr(cx, &text)?;
            return self.native(cx, "file_print", vec![text, flush], pos);
        };
        let typed = self.expr(cx, file)?;
        // Without one, `None` stands for the standard output. The check only helps
        // for variables that nothing else can change.
        let can_be_none = match &typed.kind {
            ExprKind::Load { var: VarRef::Local(index), name, .. } => {
                !self.instances[cx.instance].locals[*index].cell && !self.is_some(cx, VarRef::Local(*index), name)
            }
            _ => false,
        };
        match typed.ty {
            Type::None | Type::Class(_) if can_be_none => {
                let rest = keywords.iter().filter(|(name, _)| name != "file").cloned().collect();
                let print = |keywords| new(ast::ExprKind::Call { function: "print".into(), args: args.to_vec(), keywords });
                if typed.ty == Type::None {
                    return self.expr(cx, &print(rest));
                }
                let none = Box::new(new(ast::ExprKind::None));
                let condition = Box::new(new(ast::ExprKind::Is { left: Box::new(file.clone()), right: none, negated: true }));
                let (then_value, else_value) = (Box::new(print(keywords.to_vec())), Box::new(print(rest)));
                return self.expr(cx, &new(ast::ExprKind::Conditional { condition, then_value, else_value }));
            }
            Type::Class(class) if class.0.name == FILE => {}
            Type::Unknown => return Ok(Expr { kind: ExprKind::None, ty: Type::None, pos }),
            Type::Class(_) => return self.print_to_object(cx, args, texts, keywords, pos),
            ty => return err(file.pos, format!("print() needs an object with a method 'write' here, not {ty}")),
        }
        let flush = option("flush").cloned().unwrap_or(new(ast::ExprKind::Bool(false)));
        let kind = ast::ExprKind::MethodCall { object: Box::new(file.clone()), method: "_print".into(), args: vec![text, flush], keywords: Vec::new() };
        self.expr(cx, &new(kind))
    }

    /// Types `print` with an object of any class as the file. As in Python, its
    /// method `write` gets one value after the other.
    /// `texts` is the list of them if it is not just `args`.
    fn print_to_object(
        &mut self,
        cx: &mut Context,
        args: &[ast::Expr],
        texts: Option<ast::Expr>,
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let new = |kind| ast::Expr { kind, pos };
        let option = |wanted: &str| keywords.iter().find(|(name, _)| name == wanted).map(|(_, value)| value.clone());
        let text = |name, default: &str| match option(name) {
            Some(value) if value.kind != ast::ExprKind::None => value,
            _ => new(ast::ExprKind::Str(default.into())),
        };
        let file = option("file").expect("the caller found it");
        let part = |arg: &ast::Expr| ast::Expr {
            kind: ast::ExprKind::FString(vec![ast::FStringPart::Value { value: arg.clone(), conversion: Some('s'), spec: Vec::new() }]),
            pos: arg.pos,
        };
        let mut given = vec![file, text("end", "\n")];
        let mut name = "_print_end".to_string();
        if !args.is_empty() {
            name = "_print".into();
            let texts = texts.unwrap_or_else(|| new(ast::ExprKind::List(args.iter().map(part).collect())));
            given.extend([text("sep", " "), texts]);
        }
        if let Some(flush) = option("flush").filter(|flush| flush.kind != ast::ExprKind::Bool(false)) {
            name += "_flush";
            given.push(flush);
        }
        let kind = ast::ExprKind::Call { function: format!("{name}¦_builtins"), args: given, keywords: Vec::new() };
        self.expr(cx, &new(kind))
    }

    pub(super) fn string_method(
        &mut self,
        cx: &mut Context,
        object: Box<Expr>,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        if name == "encode" {
            return self.recode(cx, *object, name, args, keywords);
        }
        if let "format" | "format_map" = name {
            return self.format_method(cx, *object, name, args, keywords, pos);
        }
        self.text_method(cx, object, name, args, keywords, Type::Str, pos)
    }

    /// Types a method of text. It can stand for bytes, as type `of` says; then
    /// the arguments are bytes too.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn text_method(
        &mut self,
        cx: &mut Context,
        object: Box<Expr>,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        of: Type,
        pos: Pos,
    ) -> Result<Expr> {
        // The parameters that can be given by name.
        let names: &[&str] = match name {
            "split" | "rsplit" => &["sep", "maxsplit"],
            "splitlines" => &["keepends"],
            "expandtabs" => &["tabsize"],
            "replace" => &["", "", "count"],
            _ => &[],
        };
        let mut given: Vec<Option<&ast::Expr>> = args.iter().map(Some).collect();
        for (keyword, value) in keywords {
            let Some(at) = names.iter().position(|name| name == keyword) else {
                return err(value.pos, format!("'{name}' has no option '{keyword}' here"));
            };
            if at < args.len() {
                return err(value.pos, format!("'{keyword}' is given twice"));
            }
            given.resize(given.len().max(at + 1), None);
            given[at] = Some(value);
        }

        let int = |n| Expr { kind: ExprKind::Int(n), ty: Type::Int, pos };
        let bool = |b| Expr { kind: ExprKind::Bool(b), ty: Type::Bool, pos };
        let from_right = bool(name.starts_with('r'));
        let sides = match name {
            "lstrip" | "rjust" => 1,
            "rstrip" | "ljust" => 2,
            _ => 3,
        };
        let is_none = |arg: &ast::Expr| matches!(arg.kind, ast::ExprKind::None);
        let (method, args, ty) = match (name, &given[..]) {
            ("upper", []) => (Method::StrUpper, vec![], Type::Str),
            ("lower", []) => (Method::StrLower, vec![], Type::Str),
            ("strip" | "lstrip" | "rstrip", []) => (Method::StrStrip, vec![int(sides)], Type::Str),
            ("strip" | "lstrip" | "rstrip", [Some(chars)]) => {
                (Method::StrStripOf, vec![self.part(cx, chars, of, false)?, int(sides)], Type::Str)
            }
            ("split" | "rsplit", [] | [_] | [_, _]) => {
                let separator = given.first().copied().flatten().filter(|arg| !is_none(arg));
                let separator = separator.map(|arg| self.part(cx, arg, of, false)).transpose()?;
                let most = given.get(1).copied().flatten().map_or(Ok(int(-1)), |arg| self.index(cx, arg))?;
                match separator {
                    Some(separator) => (Method::StrSplitOn, vec![separator, most, from_right], Type::Str.list()),
                    None => (Method::StrSplit, vec![most, from_right], Type::Str.list()),
                }
            }
            ("splitlines", []) => (Method::StrLines, vec![bool(false)], Type::Str.list()),
            ("splitlines", [Some(keep)]) => (Method::StrLines, vec![self.condition(cx, keep)?], Type::Str.list()),
            ("partition" | "rpartition", [Some(separator)]) => {
                let separator = self.part(cx, separator, of, false)?;
                (Method::StrPartition, vec![separator, from_right], Type::tuple(vec![Type::Str; 3]))
            }
            ("join", [Some(parts)]) => {
                let ast = parts;
                let mut parts = self.sequence(cx, ast)?;
                self.some(&mut parts, "TypeError: can only join an iterable");
                let mut parts = self.enum_values(cx, parts, pos)?;
                if of == Type::Str && !parts.ty.suits(of.list()) && parts.ty.item().is_mixed() && parts.ty.item().members().contains(&Type::Str) {
                    parts = self.call(cx, &format!("_texts{MODULE_MARK}_builtins"), std::slice::from_ref(ast), &[], pos)?;
                }
                if !parts.ty.suits(of.list()) {
                    return err(parts.pos, format!("join() needs {}, not {}", if of == Type::Str { "strings" } else { "bytes" }, parts.ty));
                }
                // What a function returns may only not be known yet.
                if self.settled || parts.ty.item() != Type::Unknown {
                    self.refine(cx, &mut parts, of.list());
                }
                if of == Type::Bytes {
                    // The runtime raises CPython's error for a None.
                    if parts.ty == Type::Bytes.or_none().list() {
                        parts = Self::method_call(Method::BytesSomeList, parts, Vec::new(), Type::Str.list());
                    } else {
                        if let Type::List(Type::Optional(_)) = parts.ty {
                            return err(parts.pos, "join() of bytes that can be None is not supported yet");
                        }
                        parts = Self::as_bytes(Expr { ty: Type::Bytes.list(), ..parts });
                    }
                }
                (Method::StrJoin, vec![parts], Type::Str)
            }
            ("replace", [Some(old), Some(new)] | [Some(old), Some(new), Some(_)]) => {
                let (old, new) = (self.part(cx, old, of, false)?, self.part(cx, new, of, false)?);
                let most = given.get(2).copied().flatten().map_or(Ok(int(-1)), |arg| self.index(cx, arg))?;
                (Method::StrReplace, vec![old, new, most], Type::Str)
            }
            ("startswith" | "endswith", [Some(part), bounds @ ..]) if bounds.len() <= 2 => {
                let mut parts = self.affixes(cx, part, of)?;
                let is_suffix = name == "endswith";
                let is_tuple = parts.ty.is_tuple();
                if !is_tuple && bounds.is_empty() {
                    (if is_suffix { Method::StrEndsWith } else { Method::StrStartsWith }, vec![parts], Type::Bool)
                } else {
                    if !is_tuple {
                        parts = Expr { ty: Type::tuple(vec![Type::Str]), pos: parts.pos, kind: ExprKind::Tuple(vec![parts]) };
                    }
                    let [start, end] = self.bounds(cx, bounds, pos)?;
                    (Method::StrMatches, vec![parts, start, end, bool(is_suffix)], Type::Bool)
                }
            }
            ("expandtabs", [] | [_]) => {
                let size = given.first().copied().flatten().map_or(Ok(int(8)), |arg| self.index(cx, arg))?;
                (Method::StrExpandTabs, vec![size], Type::Str)
            }
            ("casefold", []) => (Method::StrCasefold, vec![], Type::Str),
            ("translate", [Some(table)]) if of == Type::Str => {
                (Method::StrTranslate, vec![self.translation(cx, table)?], Type::Str)
            }
            ("removeprefix" | "removesuffix", [Some(part)]) => {
                let part = self.part(cx, part, of, false)?;
                (Method::StrRemove, vec![part, bool(name == "removesuffix")], Type::Str)
            }
            ("find" | "rfind" | "index" | "rindex" | "count", [Some(part), bounds @ ..]) if bounds.len() <= 2 => {
                let mut args = vec![self.part(cx, part, of, true)?];
                args.extend(self.bounds(cx, bounds, pos)?);
                if name == "count" {
                    (Method::StrCount, args, Type::Int)
                } else {
                    args.push(int(name.starts_with('r') as i64 + 2 * name.ends_with("index") as i64 + 4 * (of == Type::Bytes) as i64));
                    (Method::StrFind, args, Type::Int)
                }
            }
            ("center" | "ljust" | "rjust", [Some(width)] | [Some(width), Some(_)]) => {
                let width = self.index(cx, width)?;
                let fill = match given.get(1).copied().flatten() {
                    Some(fill) => self.part(cx, fill, of, false)?,
                    None => Expr { kind: ExprKind::Str(" ".into()), ty: Type::Str, pos },
                };
                (Method::StrPad, vec![width, fill, int(sides)], Type::Str)
            }
            ("zfill", [Some(width)]) => (Method::StrZeros, vec![self.index(cx, width)?], Type::Str),
            (_, []) if CASES.contains(&name) => {
                let which = CASES.iter().position(|case| *case == name).expect("checked");
                (Method::StrCase, vec![int(which as i64)], Type::Str)
            }
            (_, []) if QUESTIONS.contains(&name) => {
                let which = QUESTIONS.iter().position(|question| *question == name).expect("checked");
                (Method::StrIs, vec![int(which as i64)], Type::Bool)
            }
            _ => {
                let count = given.len();
                return err(pos, format!("method '{name}' of {of} with {count} argument(s) is not supported yet"));
            }
        };
        Ok(Expr { kind: ExprKind::Method { method, object, args }, ty, pos })
    }

    /// Types the arguments that limit a search to a part of a text.
    fn bounds(&mut self, cx: &mut Context, given: &[Option<&ast::Expr>], pos: Pos) -> Result<[Expr; 2]> {
        let mut bound = |i: usize, default| match given.get(i).copied().flatten() {
            Some(arg) if arg.kind != ast::ExprKind::None => self.index(cx, arg),
            _ => Ok(Expr { kind: ExprKind::Int(default), ty: Type::Int, pos }),
        };
        Ok([bound(0, 0)?, bound(1, i64::MAX)?])
    }

    /// Types the call of a builtin that takes numbers or text. Gives the
    /// arguments back if it is another builtin.
    pub(super) fn library_call(
        &mut self,
        cx: &mut Context,
        name: &str,
        mut args: Vec<Expr>,
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<std::result::Result<Expr, Vec<Expr>>> {
        if !matches!((name, args.len()), ("int", 1 | 2) | ("float", 1) | ("input" | "round" | "ord" | "chr" | "divmod" | "pow", _)) {
            return Ok(Err(args));
        }
        for (keyword, value) in keywords {
            // Both are the second parameter.
            if args.len() != 1 || !matches!((name, keyword.as_str()), ("round", "ndigits") | ("int", "base")) {
                return err(value.pos, format!("{name}() has no option '{keyword}' here"));
            }
            args.push(self.expr(cx, value)?);
        }
        if name != "input" {
            let message = match name {
                "int" => "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'",
                "float" => "float() argument must be a string or a real number, not 'NoneType'",
                "ord" => "ord() expected string of length 1, but NoneType found",
                "chr" => "'NoneType' object cannot be interpreted as an integer",
                "round" => "type NoneType doesn't define __round__ method",
                _ => "unsupported operand type(s): 'NoneType'",
            };
            args.iter_mut().for_each(|arg| self.some(arg, format!("TypeError: {message}")));
        }
        // Only these can do something with the size.
        let first = match name {
            "divmod" => 2,
            "pow" => 3,
            "int" | "float" | "round" => 1,
            _ => 0,
        };
        args.iter_mut().skip(first).for_each(|arg| if name == "chr" { self.clamp(arg) } else { self.whole(arg) });
        let types: Vec<Type> = args.iter().map(|arg| arg.ty).collect();
        let whole = |ty: &Type| matches!(ty, Type::Int | Type::Big | Type::Bool);
        let (method, ty) = match (name, &types[..]) {
            ("int" | "float", [ty]) if *ty != Type::Str => return Ok(Err(args)),
            ("int", [Type::Str]) => {
                args.push(Expr { kind: ExprKind::Int(10), ty: Type::Int, pos });
                (Method::StrToBig, Type::Big)
            }
            ("int", [Type::Str, base]) if whole(base) => (Method::StrToBig, Type::Big),
            ("float", [Type::Str]) => (Method::StrToFloat, Type::Float),
            ("input", [] | [_]) => {
                let prompt = match args.pop() {
                    Some(prompt) if prompt.ty == Type::Str => prompt,
                    Some(prompt) => {
                        let pos = prompt.pos;
                        Expr { kind: ExprKind::Builtin { builtin: Builtin::Str, arg: Box::new(prompt) }, ty: Type::Str, pos }
                    }
                    None => Expr { kind: ExprKind::Str(String::new()), ty: Type::Str, pos },
                };
                args.push(prompt);
                (Method::Input, Type::Str)
            }
            ("ord", [Type::Str]) => (Method::Ord, Type::Int),
            ("chr", [code]) if whole(code) => (Method::Chr, Type::Str),
            ("round", [Type::Float]) => (Method::RoundFloat, Type::Big),
            ("round", [Type::Float, digits]) if whole(digits) => (Method::RoundFloatTo, Type::Float),
            ("round", [Type::Big]) => return Ok(Ok(args.remove(0))),
            ("round", [number]) if whole(number) => {
                let arg = Box::new(args.remove(0));
                return Ok(Ok(Expr { kind: ExprKind::Builtin { builtin: Builtin::Int, arg }, ty: Type::Int, pos }));
            }
            ("round", [number, digits]) if whole(number) && whole(digits) => {
                let number = bigint::widen(args.remove(0));
                args.insert(0, number);
                (Method::RoundInt, Type::Big)
            }
            ("pow", [a, b, c]) if whole(a) && whole(b) && whole(c) => {
                args = args.into_iter().map(bigint::widen).collect();
                (Method::BigPowMod, Type::Big)
            }
            ("divmod", [a, b]) if a.is_numeric() && b.is_numeric() => {
                let has_big = types.contains(&Type::Big) || self.may_overflow(&args[1]);
                let part = if types.contains(&Type::Float) { Type::Float } else if has_big { Type::Big } else { Type::Int };
                let rest = if part == Type::Big && types[1] != Type::Big { Type::Int } else { part };
                let (right, left) = (Box::new(args.remove(1)), Box::new(args.remove(0)));
                let ty = Type::tuple(vec![part, rest]);
                return Ok(Ok(Expr { kind: ExprKind::DivMod { left, right }, ty, pos }));
            }
            _ if types.contains(&Type::Unknown) => {
                let ty = match (name, types.len()) {
                    ("int" | "ord", _) | ("round", 1) | ("pow", 3) => Type::Int,
                    ("chr", _) => Type::Str,
                    _ => Type::Unknown,
                };
                return Ok(Ok(Expr { kind: ExprKind::None, ty, pos }));
            }
            _ => {
                let types: Vec<String> = types.iter().map(Type::to_string).collect();
                return err(pos, format!("{name}() does not support these arguments: ({})", types.join(", ")));
            }
        };
        let object = Box::new(args.remove(0));
        Ok(Ok(Expr { kind: ExprKind::Method { method, object, args }, ty, pos }))
    }
}
