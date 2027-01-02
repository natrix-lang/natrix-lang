//! Types `str.format` and other methods of strings that take more than strings.

use super::*;
use ast::FStringPart;

/// What reads the fields of a format that is known at compile time.
struct Template<'e> {
    /// The hidden variables with the values, first those without a name.
    values: &'e [ast::Expr],
    names: Vec<&'e str>,
    /// The number of the next value for `{}`, if there was such a field.
    next: Option<usize>,
    /// Whether a field had a number.
    numbered: bool,
}

impl Template<'_> {
    /// The parts of a format, as in an f-string. `None` if there is a mistake,
    /// which is then left to the runtime.
    fn parts(&mut self, format: &str, depth: usize) -> Option<Vec<FStringPart>> {
        let (mut parts, mut rest) = (Vec::new(), format);
        let mut literal = String::new();
        while let Some(at) = rest.find(['{', '}']) {
            literal.push_str(&rest[..at]);
            let brace = &rest[at..at + 1];
            rest = &rest[at + 1..];
            if let Some(after) = rest.strip_prefix(brace) {
                literal.push_str(brace);
                rest = after;
                continue;
            }
            if brace == "}" || depth > 1 {
                return None;
            }
            let mut in_brackets = false;
            let end = rest.find(|c| {
                in_brackets = if in_brackets { c != ']' } else { c == '[' };
                !in_brackets && matches!(c, '{' | '}' | ':' | '!')
            })?;
            let name = &rest[..end];
            rest = &rest[end..];
            let mut conversion = None;
            if let Some(after) = rest.strip_prefix('!') {
                conversion = after.chars().next().filter(|c| matches!(c, 'r' | 's' | 'a'));
                conversion?;
                rest = &after[1..];
            }
            let mut spec = "";
            if let Some(after) = rest.strip_prefix(':') {
                let mut open = 1;
                let end = after.find(|c| {
                    open += (c == '{') as i32 - (c == '}') as i32;
                    open == 0
                })?;
                spec = &after[..end];
                rest = &after[end..];
            }
            rest = rest.strip_prefix('}')?;
            let value = self.field(name)?;
            let spec = self.parts(spec, depth + 1)?;
            parts.push(FStringPart::Text(std::mem::take(&mut literal)));
            parts.push(FStringPart::Value { value, conversion, spec });
        }
        literal.push_str(rest);
        if !literal.is_empty() {
            parts.push(FStringPart::Text(literal));
        }
        Some(parts)
    }

    /// The value of a field such as `0`, `name.attribute` or `0[key]`.
    fn field(&mut self, field: &str) -> Option<ast::Expr> {
        let is_number = |text: &str| text.bytes().all(|c| c.is_ascii_digit());
        let (first, mut rest) = field.split_at(field.find(['.', '[']).unwrap_or(field.len()));
        let positional = self.values.len() - self.names.len();
        let index = if !is_number(first) {
            positional + self.names.iter().position(|name| *name == first)?
        } else {
            let index = if first.is_empty() {
                let next = self.next.unwrap_or(0);
                self.next = Some(next + 1);
                next
            } else {
                self.numbered = true;
                first.parse().ok()?
            };
            if index >= positional || (self.numbered && self.next.is_some()) {
                return None;
            }
            index
        };
        let mut value = self.values[index].clone();
        while !rest.is_empty() {
            let (object, pos) = (Box::new(value.clone()), value.pos);
            let (name, kind) = if let Some(inside) = rest.strip_prefix('[') {
                let (key, after) = inside.split_once(']')?;
                rest = after;
                let index = if is_number(key) { ast::ExprKind::Integer(key.parse().ok()?) } else { ast::ExprKind::Str(key.into()) };
                (key, ast::ExprKind::Index { base: object, index: Box::new(ast::Expr { kind: index, pos }) })
            } else {
                let inside = rest.strip_prefix('.')?;
                let (name, after) = inside.split_at(inside.find(['.', '[']).unwrap_or(inside.len()));
                rest = after;
                (name, ast::ExprKind::Attribute { object, name: name.into() })
            };
            if name.is_empty() {
                return None;
            }
            value = ast::Expr { kind, pos };
        }
        Some(value)
    }
}

/// Formats values that have attributes.
const FORMAT: &str = "_format¦_format";

/// Whether a value is an object of a class, or has some in it.
fn has_objects(ty: Type) -> bool {
    match ty {
        Type::Class(_) => true,
        Type::List(item) | Type::Row(item) | Type::Dict(_, item) | Type::Optional(item) => has_objects(*item),
        Type::Tuple(all) | Type::Mixed(all) => all.iter().any(|ty| has_objects(*ty)),
        _ => false,
    }
}

impl<'a> Analyzer<'a> {
    /// Types `text.format(...)` and `text.format_map(...)`. A constant text is
    /// taken apart now, like an f-string.
    pub(super) fn format_method(
        &mut self,
        cx: &mut Context,
        object: Expr,
        name: &str,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        if name == "format_map" {
            let ([mapping], []) = (args, keywords) else { return err(pos, "format_map() takes exactly one argument") };
            let mut mapping = self.expr(cx, mapping)?;
            self.some(&mut mapping, "TypeError: 'NoneType' object is not subscriptable");
            if self.needs_objects(&object, std::slice::from_ref(&mapping)) {
                let none = Expr { kind: ExprKind::None, ty: Type::None, pos };
                return self.call_directly(cx, FORMAT, None, Some(Given::plain(vec![object, none, mapping])), pos);
            }
            return self.format_values(object, vec![mapping], "**".into(), true, pos);
        }
        let plain = args.iter().all(|arg| !matches!(arg.kind, ast::ExprKind::Starred(_))) && keywords.iter().all(|(name, _)| name != "**");
        if let (ExprKind::Str(text), true) = (&object.kind, plain) {
            let given: Vec<&ast::Expr> = args.iter().chain(keywords.iter().map(|(_, value)| value)).collect();
            let hidden = |i: usize| format!("format{i}@{}:{}", pos.line, pos.col);
            let variable = |(i, arg): (usize, &&ast::Expr)| ast::Expr { kind: ast::ExprKind::Name(hidden(i)), pos: arg.pos };
            let values: Vec<ast::Expr> = given.iter().enumerate().map(variable).collect();
            let names = keywords.iter().map(|(name, _)| name.as_str()).collect();
            let mut template = Template { values: &values, names, next: None, numbered: false };
            if let Some(parts) = template.parts(text, 0) {
                let mut kept = Vec::new();
                for (i, arg) in given.into_iter().enumerate() {
                    let mut value = self.expr(cx, arg)?;
                    kept.push((self.assign_value(cx, &hidden(i), &mut value, arg.pos)?, value));
                }
                let result = self.fstring(cx, &parts, pos)?;
                return Ok(Self::with_operands(kept, result));
            }
        }
        let (mut values, mut layout) = (Vec::new(), Vec::new());
        for arg in args {
            let ast::ExprKind::Starred(items) = &arg.kind else {
                values.push(self.expr(cx, arg)?);
                layout.push("");
                continue;
            };
            let items = match self.expr(cx, items) {
                Ok(items) if matches!(items.ty, Type::Tuple(_) | Type::Unknown) => items,
                _ => self.sequence(cx, items)?,
            };
            if !matches!(items.ty, Type::Tuple(_) | Type::List(_) | Type::Unknown) {
                return err(arg.pos, format!("'*' in a call needs a tuple or a list, not {}", items.ty));
            }
            values.push(items);
            layout.push("*");
        }
        for (name, value) in keywords {
            let mut value = self.expr(cx, value)?;
            if name == "**" {
                self.some(&mut value, "TypeError: argument after ** must be a mapping, not NoneType");
            }
            values.push(value);
            layout.push(name);
        }
        if self.needs_objects(&object, &values) {
            return self.format_objects(cx, object, values, &layout, pos);
        }
        self.format_values(object, values, layout.join(","), false, pos)
    }

    /// Whether the format can ask for what only objects know: their attributes, or how
    /// they format themselves.
    fn needs_objects(&self, format: &Expr, values: &[Expr]) -> bool {
        let has_attributes = !matches!(&format.kind, ExprKind::Str(text) if !text.contains('.'));
        values.iter().any(|value| self.has_format(value.ty) || has_attributes && has_objects(value.ty))
            || values.iter().any(|value| matches!(value.ty, Type::Class(_)) && matches!(&format.kind, ExprKind::Str(text) if text.contains('[')))
    }

    /// Formats values with `src/library/_format.py`.
    fn format_objects(&mut self, cx: &mut Context, format: Expr, values: Vec<Expr>, layout: &[&str], pos: Pos) -> Result<Expr> {
        let new = |kind| ast::Expr { kind, pos };
        let call = |name: &str, args| new(ast::ExprKind::Call { function: format!("{name}{MODULE_MARK}_builtins"), args, keywords: Vec::new() });
        let mut kept = Vec::new();
        let mut positional = Vec::new();
        let mut named = None;
        for (i, (mut value, what)) in std::iter::once((format, "")).chain(values.into_iter().zip(layout.iter().copied())).enumerate() {
            let hidden = format!("format{i}@{}:{}", pos.line, pos.col);
            let at = value.pos;
            kept.push((self.assign_value(cx, &hidden, &mut value, at)?, value));
            let value = new(ast::ExprKind::Name(hidden));
            match what {
                _ if i == 0 => {}
                "" => positional.push(value),
                "*" => positional.push(new(ast::ExprKind::Starred(Box::new(value)))),
                name => {
                    let part = match name {
                        "**" => value,
                        name => new(ast::ExprKind::Dict(vec![(new(ast::ExprKind::Str(name.into())), value)])),
                    };
                    named = Some(match named.take() {
                        Some(before) => call("_join_options", vec![before, part]),
                        None => part,
                    });
                }
            }
        }
        let is_plain = positional.iter().all(|arg| !matches!(arg.kind, ast::ExprKind::Starred(_)));
        let positional = if is_plain { new(ast::ExprKind::List(positional)) } else { crate::modules::joined_list(positional, pos) };
        let format = new(ast::ExprKind::Name(format!("format0@{}:{}", pos.line, pos.col)));
        let args = vec![format, positional, named.unwrap_or_else(|| new(ast::ExprKind::None))];
        let result = self.expr(cx, &new(ast::ExprKind::Call { function: FORMAT.into(), args, keywords: Vec::new() }))?;
        Ok(Self::with_operands(kept, result))
    }

    /// Formats values when the program runs. For `layout` see `Template` in the
    /// runtime.
    fn format_values(&mut self, format: Expr, values: Vec<Expr>, layout: String, mapping: bool, pos: Pos) -> Result<Expr> {
        for (value, what) in values.iter().zip(layout.split(',')) {
            if what == "**" && !matches!(value.ty, Type::Dict(..) | Type::Unknown) {
                return err(value.pos, format!("the values for a format must be in a dict, not {}", value.ty));
            }
        }
        let ty = Type::tuple(values.iter().map(|value| value.ty).collect());
        let args = vec![
            Expr { kind: ExprKind::Tuple(values), ty, pos },
            Expr { kind: ExprKind::Str(layout), ty: Type::Str, pos },
            Expr { kind: ExprKind::Bool(mapping), ty: Type::Bool, pos },
        ];
        Ok(Expr { kind: ExprKind::Method { method: Method::StrFormat, object: Box::new(format), args }, ty: Type::Str, pos })
    }

    /// Whether objects of a type, or something in them, format themselves.
    pub(super) fn has_format(&self, ty: Type) -> bool {
        match ty {
            Type::Class(class) => self.has_method(class, "__format__"),
            Type::List(item) | Type::Row(item) | Type::Dict(_, item) | Type::Optional(item) => self.has_format(*item),
            Type::Json => false,
            Type::Nested(nest) => nest.leaves().iter().any(|ty| self.has_format(*ty)),
            Type::Tuple(all) | Type::Mixed(all) => all.iter().any(|ty| self.has_format(*ty)),
            _ => false,
        }
    }

    /// Types the first argument of `startswith` and `endswith`: a text, or a tuple
    /// of what `of` says.
    pub(super) fn affixes(&mut self, cx: &mut Context, arg: &ast::Expr, of: Type) -> Result<Expr> {
        let value = self.expr(cx, arg)?;
        let types = match value.ty {
            Type::Tuple(types) => types,
            Type::Row(item) => std::slice::from_ref(item),
            _ => return self.part(cx, arg, of, false),
        };
        if let Some(ty) = types.iter().find(|ty| ![of, Type::Unknown].contains(ty)) {
            return err(arg.pos, format!("expected a tuple of {of} here, found {ty} in it"));
        }
        Ok(value)
    }

    /// Types the table for `translate`.
    pub(super) fn translation(&mut self, cx: &mut Context, arg: &ast::Expr) -> Result<Expr> {
        let mut table = self.expr(cx, arg)?;
        self.some(&mut table, "TypeError: 'NoneType' object is not subscriptable");
        match table.ty {
            Type::Dict(key, _) if !key.has_hooks() => Ok(table),
            Type::Unknown => Ok(table),
            ty => err(arg.pos, format!("translate() needs a dict like that from str.maketrans(), not {ty}")),
        }
    }

    /// Types `str.maketrans(...)`.
    pub(super) fn make_translation(
        &mut self,
        cx: &mut Context,
        args: &[ast::Expr],
        keywords: &[(String, ast::Expr)],
        pos: Pos,
    ) -> Result<Expr> {
        let function = match args {
            [table] => {
                let mut table = self.expr(cx, table)?;
                self.some(&mut table, "TypeError: if you give only one argument to maketrans it must be a dict");
                match table.ty {
                    Type::Dict(Type::Int | Type::Big | Type::Bool, _) => {
                        let ty = table.ty;
                        return Ok(Self::method_call(Method::DictCopy, table, Vec::new(), ty));
                    }
                    Type::Dict(Type::Mixed(_), _) => "_from_mixed_keys",
                    Type::Dict(..) | Type::Unknown => "_from_dict",
                    ty => return err(pos, format!("maketrans() with one argument needs a dict, not {ty}")),
                }
            }
            [_, _] => "_from_pairs",
            _ => "_from_pairs_without",
        };
        self.call(cx, &format!("{function}¦_maketrans"), args, keywords, pos)
    }
}
