//! Matching the arguments of calls with the parameters of functions.
//!
//! This happens at compile time, so default values, arguments with names and
//! `*args` cost nothing extra when the program runs.
//!
//! How many items `*list` and `**dict` add is only known at run time. They are
//! kept in a variable, from which every parameter that is still free takes its
//! item, or else its default. A check before the call makes sure that they fit.

use super::*;
use ast::ParamKind;

/// The evaluated arguments of a call.
pub(super) struct Given {
    /// In the order of the source.
    pub values: Vec<Expr>,
    /// Indexes of the values without a name.
    pub positional: Vec<usize>,
    pub named: Vec<(String, usize)>,
    /// A list or dict that provides further arguments.
    /// The list after `*`.
    pub unpacked: Option<Unpacked>,
    /// The dict after `**`.
    pub options: Option<Unpacked>,
}

/// The variable that holds `*list` or `**dict`, and its type.
#[derive(Clone)]
pub(super) struct Unpacked {
    name: String,
    ty: Type,
    pos: Pos,
}

/// What an unpacked list or dict must satisfy, see `py_check_items` and
/// `py_check_options` in the runtime.
#[derive(Default)]
struct Rule {
    least: usize,
    /// How many the function needs without the dict.
    needs: usize,
    most: usize,
    problem: String,
    required: Vec<String>,
    required_keywords: Vec<String>,
    optional: Vec<String>,
    taken: Vec<String>,
    unfit: Vec<String>,
}

impl Given {
    pub fn plain(values: Vec<Expr>) -> Given {
        let positional = (0..values.len()).collect();
        Given { values, positional, named: Vec::new(), unpacked: None, options: None }
    }

    /// The variable with the list of positional arguments, if there is one.
    pub fn list_variable(&self) -> Option<(VarRef, Type)> {
        let from = self.unpacked.as_ref()?;
        let ExprKind::Store { var, .. } = &self.values[self.positional.len()].kind else {
            unreachable!("lists are stored right after the other arguments")
        };
        Some((*var, from.ty))
    }

    /// Adds the object of a method as the first argument. Of the object and the
    /// other values, in that order, the one at `first` is evaluated first.
    pub fn with_object(mut self, object: Expr, first: usize) -> Given {
        self.values.insert(0, object);
        let value = self.values.remove(first);
        self.values.insert(0, value);
        let moved = |i: usize| match i {
            i if i == first => 0,
            i if i < first => i + 1,
            i => i,
        };
        self.positional = std::iter::once(moved(0)).chain(self.positional.iter().map(|i| moved(i + 1))).collect();
        self.named.iter_mut().for_each(|(_, i)| *i = moved(*i + 1));
        self
    }
}

/// Whether a default is evaluated the same way every time.
pub(super) fn is_constant(expr: &ast::Expr) -> bool {
    match &expr.kind {
        ast::ExprKind::Integer(_) | ast::ExprKind::BigInteger(_) | ast::ExprKind::Float(_) | ast::ExprKind::Imaginary(_) | ast::ExprKind::Str(_) | ast::ExprKind::Bytes(_) | ast::ExprKind::Bool(_)
        | ast::ExprKind::None => true,
        ast::ExprKind::Unary { op: UnaryOp::Neg, operand } => {
            matches!(operand.kind, ast::ExprKind::Integer(_) | ast::ExprKind::BigInteger(_) | ast::ExprKind::Float(_) | ast::ExprKind::Imaginary(_))
        }
        ast::ExprKind::Tuple(items) => items.iter().all(is_constant),
        _ => false,
    }
}

/// The arguments with names, where `**{"a": 1}` is `a=1`.
pub(super) fn written_out(keywords: &[(String, ast::Expr)]) -> Result<Vec<(String, ast::Expr)>> {
    let mut all: Vec<(String, ast::Expr)> = Vec::new();
    for (name, value) in keywords {
        let text = |key: &ast::Expr| if let ast::ExprKind::Str(text) = &key.kind { Some(text.clone()) } else { None };
        let items = match &value.kind {
            ast::ExprKind::Dict(items) if name == "**" => items.iter().map(|(key, value)| Some((text(key)?, value.clone()))).collect(),
            _ => None,
        };
        all.extend(items.unwrap_or_else(|| vec![(name.clone(), value.clone())]));
    }
    for (i, (name, value)) in all.iter().enumerate() {
        if name != "**" && all[..i].iter().any(|(known, _)| known == name) {
            return err(value.pos, format!("keyword argument '{name}' is repeated"));
        }
    }
    Ok(all)
}

/// The module variable that holds the default of a parameter.
pub(super) fn default_name(function: &str, param: &ast::Param) -> String {
    format!("{function}.{}", param.name)
}

/// Whether an expression only reads a variable that certainly has a value.
pub(super) fn is_loaded(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Load { checked, .. } => !checked,
        // These only repeat what is known about a variable.
        ExprKind::Unwrap { value, .. } | ExprKind::Cast { value, .. } => is_loaded(value),
        _ => false,
    }
}

/// The result of a condition that only depends on types, such as `x is None`
/// for an `x` that is an int. A type that is not known yet, or that includes
/// both objects and None, does not decide it.
pub(super) fn known(condition: &Expr) -> Option<bool> {
    let is_none = |a: &Expr, b: &Expr| {
        let value = match (&a.kind, &b.kind) {
            (_, ExprKind::None) => a,
            (ExprKind::None, _) => b,
            _ => return None,
        };
        match value.ty {
            // See `is_function`.
            Type::Function(_) if matches!(&value.kind, ExprKind::Unwrap { value, .. } if is_loaded(value)) => Some(false),
            Type::Class(_) | Type::Function(_) | Type::Unknown => None,
            Type::Optional(_) => None,
            ty => is_loaded(value).then_some(ty == Type::None),
        }
    };
    match &condition.kind {
        // In a program, both branches of `if True` are checked.
        ExprKind::Bool(result) if condition.pos.in_library() => Some(*result),
        ExprKind::Not(e) => known(e).map(|result| !result),
        ExprKind::And(a, b) => Some(known(a)? && known(b)?),
        ExprKind::Or(a, b) => Some(known(a)? || known(b)?),
        ExprKind::Is { left, right, negated } => is_none(left, right).map(|same| same != *negated),
        ExprKind::Truthy(e) if is_loaded(e) => match e.ty {
            Type::None => Some(false),
            Type::Tuple(items) => Some(!items.is_empty()),
            _ => None,
        },
        ExprKind::IsInstance { object, classes, otherwise } if is_loaded(object) => {
            match object.ty {
                // An object is never an integer, for example.
                Type::Class(_) if classes.is_empty() => Some(*otherwise),
                Type::Class(_) | Type::Unknown => None,
                Type::Optional(_) if *otherwise => None,
                _ => Some(*otherwise),
            }
        }
        ExprKind::IsType { value, types } if is_loaded(value) => match value.ty {
            Type::Unknown => None,
            _ if types.is_empty() => Some(false),
            ty => (!ty.can_be_none() && types.len() == ty.members().len()).then_some(true),
        },
        ExprKind::Compare { first, rest } => {
            let [(op, right)] = &rest[..] else { return None };
            if let (ExprKind::Builtin { builtin: Builtin::Len, arg }, ExprKind::Int(n)) = (&first.kind, &right.kind) {
                let Type::Tuple(items) = arg.ty else { return None };
                let order = (items.len() as i64).cmp(n);
                return is_loaded(arg).then_some(match op {
                    ast::CompareOp::Eq => order.is_eq(),
                    ast::CompareOp::Ne => order.is_ne(),
                    ast::CompareOp::Lt => order.is_lt(),
                    ast::CompareOp::Le => order.is_le(),
                    ast::CompareOp::Gt => order.is_gt(),
                    ast::CompareOp::Ge => order.is_ge(),
                });
            }
            match op {
                ast::CompareOp::Eq => is_none(first, right),
                ast::CompareOp::Ne => is_none(first, right).map(|same| !same),
                _ => None,
            }
        }
        _ => None,
    }
}

impl<'a> Analyzer<'a> {
    /// Evaluates the defaults of a function that can change, or that depend on
    /// variables, where the function is defined.
    pub(super) fn defaults(
        &mut self,
        cx: &mut Context,
        name: &str,
        def: &ast::FunctionDef,
        out: &mut Vec<Stmt>,
    ) -> Result<()> {
        for param in &def.params {
            let Some(default) = param.default.as_ref().filter(|default| !is_constant(default)) else { continue };
            let mut value = self.expr(cx, default)?;
            self.declare(cx, param.annotation.as_ref(), &mut value);
            let var = self.assign_value(cx, &default_name(name, param), &mut value, default.pos)?;
            out.push(Stmt::Assign { var, value });
        }
        Ok(())
    }

    /// Types the arguments of a call. `None` if the type of an unpacked one is
    /// not known yet.
    pub(super) fn given(
        &mut self,
        cx: &mut Context,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
    ) -> Result<Option<Given>> {
        let mut values = Vec::new();
        let mut unpacked = None;
        for arg in args {
            if unpacked.is_some() {
                return err(arg.pos, "only arguments with names can follow a list that is unpacked");
            }
            if let ast::ExprKind::Starred(value) = &arg.kind {
                let pos = arg.pos;
                if let ast::ExprKind::Tuple(items) | ast::ExprKind::List(items) = &value.kind {
                    for item in items {
                        values.push(self.expr(cx, item)?);
                    }
                    continue;
                }
                let is_range = self.is_builtin_call(value, "range");
                let first = if is_range { self.sequence(cx, value)? } else { self.expr(cx, value)? };
                let mut first = self.tuple_in(cx, first)?;
                if !matches!(first.ty, Type::Tuple(_) | Type::Row(_) | Type::List(_) | Type::Unknown | Type::Optional(_)) && !first.ty.is_mixed() && !first.ty.is_numeric() && first.ty != Type::None {
                    first = self.sequence(cx, value)?;
                }
                if let Type::Row(_) = first.ty {
                    first = self.tuple_to_list(cx, first)?;
                }
                let types = match first.ty {
                    Type::Tuple(types) => types,
                    Type::Unknown => return Ok(None),
                    Type::List(_) => {
                        // Python reads the list right before the call, unless
                        // other arguments come first.
                        let copy = !values.is_empty() && !keywords.is_empty();
                        unpacked = Some(self.unpack(cx, first, copy, &mut values, pos)?);
                        continue;
                    }
                    ty => return err(pos, format!("'*' in a call needs a tuple or a list, not {ty}")),
                };
                // Anything but a variable is evaluated once and kept.
                let name = match &value.kind {
                    ast::ExprKind::Name(name) => name.clone(),
                    _ => format!("unpacked@{}:{}", pos.line, pos.col),
                };
                let ty = first.ty;
                let mut first = Some(first);
                if !matches!(value.kind, ast::ExprKind::Name(_)) {
                    if types.is_empty() {
                        return err(pos, "this tuple is always empty");
                    }
                    let var = self.assign(cx, &name, ty, pos)?;
                    let value = Box::new(first.take().unwrap());
                    first = Some(Expr { kind: ExprKind::Keep { var, value }, ty, pos });
                }
                for (index, item) in types.iter().enumerate() {
                    let base = match first.take() {
                        Some(first) => first,
                        None => self.load(cx, &name, pos)?,
                    };
                    values.push(Expr { kind: ExprKind::TupleItem { base: Box::new(base), index }, ty: *item, pos });
                }
            } else {
                values.push(self.expr(cx, arg)?);
            }
        }
        // An unpacked list is not passed itself.
        let positional = (0..values.len() - unpacked.is_some() as usize).collect();
        let mut named: Vec<(String, usize)> = Vec::new();
        let mut options = None;
        let joined = self.joined_options(cx, keywords);
        for (name, value) in joined.as_deref().unwrap_or(keywords) {
            if name == "**" {
                if let Some(names) = self.keyword_names(cx, value) {
                    // The names are known, so each value is passed on its own.
                    for name in names {
                        if named.iter().any(|(known, _)| *known == name) {
                            return err(value.pos, format!("keyword argument '{name}' is repeated"));
                        }
                        let base = Box::new(self.expr(cx, value)?);
                        let index = Box::new(Expr { kind: ExprKind::Str(name.clone()), ty: Type::Str, pos: value.pos });
                        let ty = base.ty.item();
                        named.push((name, values.len()));
                        values.push(Expr { kind: ExprKind::Index { base, index }, ty, pos: value.pos });
                    }
                    continue;
                }
                if let ast::ExprKind::Dict(items) = &value.kind {
                    for (key, value) in items {
                        let ast::ExprKind::Str(name) = &key.kind else {
                            return err(key.pos, "a dict written after '**' needs strings as keys");
                        };
                        if named.iter().any(|(known, _)| known == name) {
                            return err(key.pos, format!("keyword argument '{name}' is repeated"));
                        }
                        named.push((name.clone(), values.len()));
                        values.push(self.expr(cx, value)?);
                    }
                    continue;
                }
                let pos = value.pos;
                let value = self.expr(cx, value)?;
                let mut value = self.dict_in(cx, value, "a mapping")?;
                match value.ty {
                    Type::Unknown => return Ok(None),
                    Type::Dict(key, _) if key.suits(Type::Str) => {}
                    ty => return err(pos, format!("'**' in a call needs a dict with strings as keys, not {ty}")),
                }
                self.refine(cx, &mut value, Type::dict(Type::Str, Type::Unknown));
                options = Some(self.unpack(cx, value, false, &mut values, pos)?);
                continue;
            }
            named.push((name.clone(), values.len()));
            values.push(self.expr(cx, value)?);
        }
        Ok(Some(Given { values, positional, named, unpacked, options }))
    }

    /// The arguments with names, if several dicts are unpacked, with one dict
    /// instead of them.
    fn joined_options(&self, cx: &Context, keywords: &[(String, ast::Expr)]) -> Option<Vec<(String, ast::Expr)>> {
        let is_dict = |(name, value): &(String, ast::Expr)| {
            name == "**" && !matches!(value.kind, ast::ExprKind::Dict(_)) && self.keyword_names(cx, value).is_none()
        };
        if keywords.iter().filter(|keyword| is_dict(keyword)).count() < 2 {
            return None;
        }
        let (dicts, mut rest): (Vec<_>, Vec<_>) = keywords.iter().cloned().partition(is_dict);
        let join = |(name, all): (String, ast::Expr), (_, dict): (String, ast::Expr)| {
            let pos = dict.pos;
            let function = format!("_join_options{MODULE_MARK}_builtins");
            (name, ast::Expr { kind: ast::ExprKind::Call { function, args: vec![all, dict], keywords: Vec::new() }, pos })
        };
        rest.push(dicts.into_iter().reduce(join).expect("there are two"));
        Some(rest)
    }

    /// Keeps a list or dict, or a copy that the evaluation of other arguments
    /// cannot change, for [`Self::match_arguments`].
    fn unpack(
        &mut self,
        cx: &mut Context,
        mut value: Expr,
        copy: bool,
        values: &mut Vec<Expr>,
        pos: Pos,
    ) -> Result<Unpacked> {
        let name = format!("unpacked@{}:{}", pos.line, pos.col);
        let var = self.assign_value(cx, &name, &mut value, pos)?;
        if copy {
            let ty = value.ty;
            value = Expr { kind: ExprKind::Method { method: Method::ListCopy, object: Box::new(value), args: Vec::new() }, ty, pos };
        }
        let ty = self.variable(cx, var).ty;
        values.push(Expr { kind: ExprKind::Store { var, value: Box::new(value) }, ty: Type::None, pos });
        Ok(Unpacked { name, ty, pos })
    }

    /// Reads the whole list that is unpacked into the arguments of a call.
    pub(super) fn unpacked_list(&mut self, cx: &Context, given: &Given) -> Result<Option<Expr>> {
        let Some(from) = given.unpacked.clone() else { return Ok(None) };
        self.load_hidden(cx, &from.name, from.pos).map(Some)
    }

    /// Reads a variable whose name is not in the source.
    fn load_hidden(&mut self, cx: &Context, name: &str, pos: Pos) -> Result<Expr> {
        let nowhere = &mut Context {
            flow: cx.flow.clone(),
            scopes: Vec::new(),
            breaks: Vec::new(),
            defined: HashSet::new(),
            captured: HashSet::new(),
            ..*cx
        };
        self.load(nowhere, name, pos)
    }

    /// What a parameter gets from an unpacked list or dict: the item, or else
    /// the default. `None` if their types differ.
    fn unpacked_item(
        &mut self,
        cx: &Context,
        from: &Unpacked,
        index: ExprKind,
        default: Option<Expr>,
    ) -> Result<std::result::Result<Expr, Expr>> {
        let pos = from.pos;
        let new = |kind, ty| Expr { kind, ty, pos };
        let (at, key) = match index {
            ExprKind::Int(n) => (Some(n), new(ExprKind::Int(n), Type::Int)),
            index => (None, new(index, Type::Str)),
        };
        let base = Box::new(self.load_hidden(cx, &from.name, pos)?);
        let name = if let ExprKind::Str(name) = &key.kind { name.clone() } else { String::new() };
        let mut item = new(ExprKind::Index { base, index: Box::new(key) }, from.ty.item());
        let Some(mut default) = default else { return Ok(Ok(item)) };
        if item.ty.mix(default.ty).is_none() {
            return Ok(Err(default));
        }
        let ty = self.same_type(cx, &mut item, &mut default, pos)?;
        let container = Box::new(self.load_hidden(cx, &from.name, pos)?);
        let condition = Box::new(match at {
            Some(n) => {
                let len = new(ExprKind::Builtin { builtin: Builtin::Len, arg: container }, Type::Int);
                let rest = vec![(ast::CompareOp::Gt, new(ExprKind::Int(n), Type::Int))];
                new(ExprKind::Compare { first: Box::new(len), rest }, Type::Bool)
            }
            None => {
                let item = Box::new(new(ExprKind::Str(name), Type::Str));
                new(ExprKind::Contains { item, container, negated: false }, Type::Bool)
            }
        });
        let (then_value, else_value) = (Box::new(item), Box::new(default));
        Ok(Ok(new(ExprKind::Conditional { condition, then_value, else_value }, ty)))
    }

    /// Decides what each parameter of a function gets, except for the first
    /// `skip` ones.
    pub(super) fn match_arguments(
        &mut self,
        cx: &Context,
        key: &str,
        given: &mut Given,
        skip: usize,
        pos: Pos,
    ) -> Result<Vec<Passed>> {
        let (def, function) = (self.functions[key].def, label(key));
        // The object of a method is not counted.
        let hidden = if skip == 0 { self.functions[key].bound as usize } else { 0 };
        let count = |got: usize| {
            let plain = |p: &&ast::Param| matches!(p.kind, ParamKind::Plain | ParamKind::PositionalOnly);
            let all = def.params.iter().skip(skip).filter(plain);
            let most = all.clone().count() - hidden;
            let least = all.filter(|p| p.default.is_none()).count() - hidden;
            let rest = def.params.iter().any(|p| p.kind == ParamKind::Rest);
            let takes = match () {
                _ if rest => format!("at least {least}"),
                _ if least == most => most.to_string(),
                _ => format!("{least} to {most}"),
            };
            err(pos, format!("'{function}' takes {takes} argument(s), got {}", got - hidden))
        };
        let mut positional = given.positional.clone().into_iter();
        let mut named = given.named.clone();
        let mut passed = Vec::new();
        let (mut list, options) = (given.unpacked.clone(), given.options.clone());
        // What the list can give a value, if there is a dict too.
        let mut reached = Vec::new();
        // Arguments before the list, with the object of a method.
        let before = given.positional.len() + skip;
        let mut rule = Rule { least: before, needs: before, most: before, ..Rule::default() };
        for param in def.params.iter().skip(skip) {
            let next = match param.kind {
                ParamKind::Plain | ParamKind::PositionalOnly => positional.next(),
                ParamKind::KeywordOnly => None,
                ParamKind::Rest => {
                    let items: Vec<usize> = positional.by_ref().collect();
                    if let Some(list) = &list {
                        let new = |kind, ty| Expr { kind, ty, pos: list.pos };
                        let base = Box::new(self.load_hidden(cx, &list.name, list.pos)?);
                        let lower = Some(Box::new(new(ExprKind::Int((rule.most - before) as i64), Type::Int)));
                        let rest = new(ExprKind::Slice { base, lower, upper: None, step: None }, list.ty);
                        passed.push(Passed::Row { items, rest: Self::list_to_tuple(rest) });
                        rule.most = usize::MAX;
                        continue;
                    }
                    passed.push(Passed::Tuple(items));
                    continue;
                }
                ParamKind::KeywordRest => {
                    rule.taken.extend(named.iter().map(|(name, _)| name.clone()));
                    let mut names: Vec<&String> = rule.required.iter().chain(&rule.required_keywords).collect();
                    names.extend(rule.optional.iter());
                    let names = names.into_iter().cloned().collect::<Vec<_>>().join(",");
                    let rest = options.as_ref().map(|options| (options.clone(), names));
                    passed.push(self.keyword_rest(cx, key, given, std::mem::take(&mut named), rest)?);
                    continue;
                }
            };
            let by_name = match param.kind {
                ParamKind::PositionalOnly => None,
                _ => named.iter().position(|(name, _)| *name == param.name).map(|i| named.remove(i).1),
            };
            let index = match (next, by_name) {
                (Some(_), Some(i)) => {
                    return err(given.values[i].pos, format!("'{function}' gets two values for '{}'", param.name));
                }
                (a, b) => a.or(b),
            };
            if let Some(index) = index {
                if next.is_none() && list.take().is_some() {
                    rule.problem = format!("got multiple values for argument '{}'", param.name);
                }
                if param.kind != ParamKind::PositionalOnly {
                    rule.taken.push(param.name.clone());
                }
                self.declare(cx, param.annotation.as_ref(), &mut given.values[index]);
                passed.push(Passed::Arg(index));
                continue;
            }
            let is_option = options.is_some() && param.kind != ParamKind::PositionalOnly;
            let is_item = list.is_some() && param.kind != ParamKind::KeywordOnly;
            let Some(default) = &param.default else {
                if let Some(from) = list.as_ref().filter(|_| is_item) {
                    let index = ExprKind::Int((rule.most - before) as i64);
                    // Without the item, it is in the dict.
                    let option = match options.as_ref().filter(|_| is_option) {
                        Some(options) => self.unpacked_item(cx, options, ExprKind::Str(param.name.clone()), None)?.ok(),
                        None => None,
                    };
                    let has_option = option.is_some();
                    let value = match self.unpacked_item(cx, from, index, option)? {
                        Ok(value) => value,
                        Err(value) => {
                            return err(from.pos, format!("'*' and '**' have values of different types for '{}': {} and {}", param.name, from.ty.item(), value.ty));
                        }
                    };
                    passed.push(Passed::Default(value));
                    rule.most += 1;
                    rule.needs = rule.most;
                    if has_option {
                        rule.required.push(param.name.clone());
                        reached.push(param.name.clone());
                    } else {
                        rule.least = rule.most;
                        reached.push("/".into());
                    }
                    continue;
                }
                if let Some(from) = options.as_ref().filter(|_| is_option) {
                    let name = ExprKind::Str(param.name.clone());
                    let Ok(value) = self.unpacked_item(cx, from, name, None)? else { unreachable!("no default") };
                    passed.push(Passed::Default(value));
                    let keyword_only = param.kind == ParamKind::KeywordOnly;
                    let names = if keyword_only { &mut rule.required_keywords } else { &mut rule.required };
                    names.push(param.name.clone());
                    continue;
                }
                if given.named.is_empty() && param.kind != ParamKind::KeywordOnly {
                    return count(given.positional.len());
                }
                return err(pos, format!("'{function}' needs a value for '{}'", param.name));
            };
            let mut value = if is_constant(default) {
                // Constants do not depend on the context.
                let nowhere = &mut Context { flow: None, scopes: Vec::new(), breaks: Vec::new(), defined: HashSet::new(), captured: HashSet::new(), ..*cx };
                self.expr(nowhere, default)?
            } else if key.contains('@') {
                let name = scopes::default_capture(key, &param.name);
                let index = self.functions[key].captures.iter().position(|c| c.default && c.name == name);
                let index = index.expect("the default is captured");
                if list.as_ref().filter(|_| is_item).or(options.as_ref().filter(|_| is_option)).is_none() {
                    // The caller knows the type.
                    passed.push(Passed::Captured(index, Type::Unknown));
                    continue;
                }
                let capture = self.functions[key].captures[index].clone();
                let parent = self.callee_parent.expect("the function captures something");
                let variable = self.captured_variable(parent, &capture);
                Expr { kind: ExprKind::Carried(index), ty: self.instances[parent].locals[variable].ty, pos }
            } else {
                self.load_hidden(cx, &default_name(key, param), pos)?
            };
            self.declare(cx, param.annotation.as_ref(), &mut value);
            if let Some(from) = options.as_ref().filter(|_| is_option) {
                let name = ExprKind::Str(param.name.clone());
                let (names, item) = match self.unpacked_item(cx, from, name, Some(value))? {
                    Ok(value) => (&mut rule.optional, value),
                    Err(value) => (&mut rule.unfit, value),
                };
                names.push(param.name.clone());
                value = item;
            }
            if let Some(from) = list.as_ref().filter(|_| is_item) {
                let index = ExprKind::Int((rule.most - before) as i64);
                let ty = value.ty;
                value = match self.unpacked_item(cx, from, index, Some(value))? {
                    Ok(value) => {
                        rule.most += 1;
                        // Parameters without names cannot be in the dict.
                        reached.push(if is_option { param.name.clone() } else { "/".into() });
                        value
                    }
                    Err(value) => {
                        let item = from.ty.item();
                        rule.problem = format!("cannot take {item} from '*' for '{}' here, because its default is {ty}", param.name);
                        list = None;
                        value
                    }
                };
            }
            passed.push(Passed::Default(value));
        }
        if positional.next().is_some() {
            return count(given.positional.len());
        }
        if let Some((name, i)) = named.first() {
            return err(given.values[*i].pos, format!("'{function}' has no parameter '{name}'"));
        }
        if given.unpacked.is_some() || given.options.is_some() {
            let options_rule = || {
                let rest = if def.params.iter().any(|p| p.kind == ParamKind::KeywordRest) { "*" } else { "" };
                let lists = [&rule.required, &rule.required_keywords, &rule.optional, &rule.taken, &rule.unfit];
                format!("{function}|{}|{rest}", lists.map(|names| names.join(",")).join("|"))
            };
            let list_rule = || {
                let plain = |p: &&ast::Param| matches!(p.kind, ParamKind::Plain | ParamKind::PositionalOnly);
                let names: Vec<&str> = def.params.iter().filter(plain).map(|p| p.name.as_str()).collect();
                format!("{function}|{before}|{}|{}|{}|{}|{}", rule.least, rule.most, names.join(","), rule.problem, rule.needs)
            };
            let rule = match (&given.unpacked, &given.options) {
                (Some(_), Some(_)) => format!("{}\n{}\n{}", list_rule(), options_rule(), reached.join(",")),
                (Some(_), None) => list_rule(),
                _ => options_rule(),
            };
            let mut values = Vec::new();
            for from in given.unpacked.iter().chain(&given.options) {
                values.push(self.load_hidden(cx, &from.name, from.pos)?);
            }
            passed.insert(0, Passed::Check(Expr { kind: ExprKind::Check { values, rule }, ty: Type::None, pos }));
        }
        Ok(passed)
    }

    /// Collects the arguments for `**kwargs`.
    fn keyword_rest(
        &mut self,
        cx: &Context,
        function: &str,
        given: &mut Given,
        named: Vec<(String, usize)>,
        rest: Option<(Unpacked, String)>,
    ) -> Result<Passed> {
        let mut ty = rest.as_ref().map_or(Type::Unknown, |(rest, _)| rest.ty.item());
        for (name, i) in &named {
            let value = &given.values[*i];
            ty = match ty.mix(value.ty) {
                Some(ty) => ty,
                None => {
                    let message = format!("extra arguments with names must have the same type; '{name}' is {}, not {ty}", value.ty);
                    return err(value.pos, message);
                }
            };
        }
        if ty == Type::Unknown && (named.is_empty() || self.settled) {
            // Nothing is in the dict, but the function may still use it. Other
            // calls show what it expects.
            let fallback = if self.settled { Type::Int } else { Type::Unknown };
            ty = self.keyword_types.get(function).copied().unwrap_or(fallback);
        } else if !ty.has_unknown() && !self.keyword_types.contains_key(function) {
            self.keyword_types.insert(function.to_string(), ty);
            self.changed = true;
        }
        for (_, i) in &named {
            self.refine(cx, &mut given.values[*i], ty);
        }
        let rest = match rest {
            Some((rest, names)) => {
                let mut value = self.load_hidden(cx, &rest.name, rest.pos)?;
                self.refine(cx, &mut value, Type::dict(Type::Str, ty));
                Some((value, names))
            }
            None => None,
        };
        Ok(Passed::Dict { items: named, value: ty, rest })
    }

    pub(super) fn passed_types(&self, passed: &[Passed], args: &[Expr]) -> Result<Vec<Type>> {
        let mut types = Vec::new();
        for passed in passed {
            types.push(match passed {
                Passed::Arg(i) => args[*i].ty,
                Passed::Default(value) => value.ty,
                Passed::Captured(_, ty) => *ty,
                Passed::Tuple(items) => Type::tuple(items.iter().map(|i| args[*i].ty).collect()),
                Passed::Row { items, rest } => {
                    let mut all = rest.ty.item();
                    for i in items {
                        let ty = args[*i].ty;
                        let Some(both) = all.mix(ty) else {
                            return err(args[*i].pos, format!("'*args' cannot hold both {ty} and {all}"));
                        };
                        all = both;
                    }
                    all.row()
                }
                Passed::Dict { value, .. } => Type::dict(Type::Str, *value),
                Passed::Check(_) => continue,
            });
        }
        Ok(types)
    }

    /// Gives arguments the types that the parameters of a function have.
    pub(super) fn pass(&mut self, cx: &Context, function: usize, passed: &mut [Passed], args: &mut [Expr]) {
        // The object of a new object is not among the arguments.
        let params = passed.iter_mut().filter(|passed| !matches!(passed, Passed::Check(_)));
        let params: Vec<&mut Passed> = params.collect();
        let skip = self.instances[function].args.len() - params.len();
        for (i, passed) in params.into_iter().enumerate() {
            let ty = self.instances[function].args[i + skip];
            match passed {
                Passed::Arg(i) => self.refine(cx, &mut args[*i], ty),
                Passed::Default(value) => self.refine(cx, value, ty),
                Passed::Captured(_, known) => *known = ty,
                Passed::Tuple(items) => {
                    let Type::Tuple(types) = ty else { continue };
                    for (i, ty) in items.iter().zip(types) {
                        self.refine(cx, &mut args[*i], *ty);
                    }
                }
                Passed::Row { items, rest } => {
                    for i in items {
                        self.refine(cx, &mut args[*i], ty.item());
                    }
                    self.refine(cx, rest, ty);
                }
                Passed::Check(_) => {}
                Passed::Dict { items, value, rest } => {
                    *value = ty.item();
                    if let Some((rest, _)) = rest {
                        self.refine(cx, rest, ty);
                    }
                    for (_, i) in items {
                        self.refine(cx, &mut args[*i], ty.item());
                    }
                }
            }
        }
    }

    /// Types `print(..., **options)`. What is in the dict is only known at run
    /// time, so a function of `_builtins` looks at it.
    pub(super) fn print_options(
        &mut self,
        cx: &mut Context,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let keywords = written_out(keywords)?;
        if keywords.iter().all(|(name, _)| name != "**") {
            return self.call(cx, "print", args, &keywords, pos);
        }
        let new = |kind| ast::Expr { kind, pos };
        let call = |name: &str, args| new(ast::ExprKind::Call { function: format!("{name}{MODULE_MARK}_builtins"), args, keywords: Vec::new() });
        let (file, rest): (Vec<_>, Vec<_>) = keywords.into_iter().partition(|(name, _)| name == "file");
        let dict = |(name, value): (String, ast::Expr)| match name.as_str() {
            "**" => value,
            _ => new(ast::ExprKind::Dict(vec![(new(ast::ExprKind::Str(name)), value)])),
        };
        let options = rest.into_iter().map(dict).reduce(|all, more| call("_join_options", vec![all, more])).expect("there is a dict");
        let has_file = new(ast::ExprKind::Bool(!file.is_empty()));
        let file = file.into_iter().next().map_or(new(ast::ExprKind::None), |(_, file)| file);
        let texts = match args {
            [] => new(ast::ExprKind::List(vec![new(ast::ExprKind::Str(String::new()))])),
            _ => self.starred_texts(cx, args, pos),
        };
        self.expr(cx, &call("_print_options", vec![texts, options, file, has_file]))
    }

    /// Types `pow(*values)` and `divmod(*values)` as the builtin itself, with the
    /// items of tuples whose lengths fit it, as CPython passes them. Otherwise,
    /// such as for a list, `_pow_values` and `_divmod_values` count them.
    pub(super) fn unpacked_numbers(
        &mut self,
        cx: &mut Context,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Option<Expr>> {
        let helpers: [(&str, &str, &[usize]); 2] = [("_pow_values", "pow", &[2, 3]), ("_divmod_values", "divmod", &[2])];
        let Some((_, builtin, counts)) = helpers.iter().find(|(helper, ..)| name == format!("{helper}{MODULE_MARK}_builtins")) else {
            return Ok(None);
        };
        if !keywords.is_empty() {
            return Ok(None);
        }
        let lengths = self.starred_lengths(cx, args);
        let count = |(arg, len): (&ast::Expr, &Option<usize>)| if matches!(arg.kind, ast::ExprKind::Starred(_)) { *len } else { Some(1) };
        let count: Option<usize> = args.iter().zip(&lengths).map(count).sum();
        if !count.is_some_and(|count| counts.contains(&count)) {
            return Ok(None);
        }
        let given = self.given(cx, args, &[])?.expect("the types are known");
        if given.values.iter().any(|value| value.ty.is_mixed()) {
            return Ok(None);
        }
        // The builtin only looks at how many arguments there are.
        let shape: Vec<ast::Expr> = given.values.iter().map(|value| ast::Expr { kind: ast::ExprKind::None, pos: value.pos }).collect();
        self.builtin(cx, builtin, &shape, given.values, &[], pos).map(Some)
    }

    /// Types `print(*values)`.
    pub(super) fn print_starred(
        &mut self,
        cx: &mut Context,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let lengths = self.starred_lengths(cx, args);
        if args.iter().zip(&lengths).all(|(arg, len)| len.is_some() || !matches!(arg.kind, ast::ExprKind::Starred(_))) {
            let given = self.given(cx, args, &[])?.expect("the types are known");
            return self.builtin(cx, "print", args, given.values, keywords, pos);
        }
        // The number of values is only known at run time, so print one string.
        let new = |kind| ast::Expr { kind, pos };
        let (sep, rest): (Vec<_>, Vec<_>) = keywords.iter().cloned().partition(|(name, _)| name == "sep");
        let sep = sep.into_iter().next().map_or(new(ast::ExprKind::Str(" ".into())), |(_, sep)| sep);
        let texts = self.starred_texts(cx, args, pos);
        let joined = new(ast::ExprKind::MethodCall { object: Box::new(sep), method: "join".into(), args: vec![texts], keywords: Vec::new() });
        self.call(cx, "print", &[joined], &rest, pos)
    }

    /// The numbers of items of those arguments with a `*` that are tuples.
    fn starred_lengths(&mut self, cx: &mut Context, args: &[ast::Expr]) -> Vec<Option<usize>> {
        let mut lengths = Vec::new();
        for arg in args {
            lengths.push(match &arg.kind {
                // Calls such as reversed() only work in the loop below, which also
                // reports any other error.
                ast::ExprKind::Starred(value) => match self.expr(cx, value) {
                    Ok(Expr { ty: Type::Tuple(types), .. }) => Some(types.len()),
                    _ => None,
                },
                _ => None,
            });
        }
        lengths
    }

    /// What `print` writes for its arguments, as a list:
    /// `[f"{a}"] + [f"{item}" for item in values]` for `print(a, *values)`.
    pub(super) fn starred_texts(&mut self, cx: &mut Context, args: &[ast::Expr], pos: Pos) -> ast::Expr {
        let lengths = self.starred_lengths(cx, args);
        let new = |kind| ast::Expr { kind, pos };
        // Unlike an f-string, `print` does not ask for `__format__`.
        let text = |value: ast::Expr| {
            new(ast::ExprKind::FString(vec![ast::FStringPart::Value { value, conversion: Some('s'), spec: Vec::new() }]))
        };
        let item = || new(ast::ExprKind::Name("item".into()));
        let mut list: Option<ast::Expr> = None;
        for (arg, len) in args.iter().zip(lengths) {
            // The position tells apart the loop variables of several arguments.
            let part = ast::Expr { pos: arg.pos, kind: match &arg.kind {
                // The items of a tuple can have different types.
                ast::ExprKind::Starred(value) if len.is_some() && matches!(value.kind, ast::ExprKind::Name(_)) => {
                    let index = |i| Box::new(new(ast::ExprKind::Integer(i as i64)));
                    let item = |i| new(ast::ExprKind::Index { base: value.clone(), index: index(i) });
                    ast::ExprKind::List((0..len.unwrap()).map(|i| text(item(i))).collect())
                }
                ast::ExprKind::Starred(value) if matches!(value.kind, ast::ExprKind::Tuple(_) | ast::ExprKind::List(_)) => {
                    let (ast::ExprKind::Tuple(items) | ast::ExprKind::List(items)) = &value.kind else { unreachable!("just checked") };
                    ast::ExprKind::List(items.iter().cloned().map(text).collect())
                }
                ast::ExprKind::Starred(values) => ast::ExprKind::Comprehension {
                    element: Box::new(text(item())),
                    value: None,
                    clauses: vec![ast::Clause { target: item(), iterable: (**values).clone(), conditions: Vec::new() }],
                },
                _ => ast::ExprKind::List(vec![text(arg.clone())]),
            } };
            list = Some(match list {
                Some(list) => new(ast::ExprKind::Binary { left: Box::new(list), op: BinaryOp::Add, right: Box::new(part) }),
                None => part,
            });
        }
        list.expect("there are arguments")
    }
}

/// What does the same as a special method of a list, text or the like.
pub(super) fn builtin_for(method: &str, count: usize) -> Option<&'static str> {
    Some(match (method, count) {
        ("__iter__", 0) => "iter",
        ("__next__", 0) => "next",
        ("__len__", 0) => "len",
        ("__str__", 0) => "str",
        ("__repr__", 0) => "repr",
        ("__hash__", 0) => "hash",
        ("__reversed__", 0) => "reversed",
        ("__contains__", 1) => "in",
        ("__getitem__", 1) => "[]",
        _ => return None,
    })
}
