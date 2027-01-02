//! Modules under other names, as in `lib = json` and `m = importlib.import_module("json")`.
//!
//! A module is no value here, but these statements do the same as `import json as lib`.

use crate::parser::ast::*;
use crate::semantic::assigned_names;
use std::collections::{HashMap, HashSet};

/// The modules that names stand for. `None` if it is not always the same one.
type Known = HashMap<String, Option<String>>;

/// Stands for the function. No module has such a name.
const IMPORT_MODULE: &str = "importlib:import_module";

pub fn expand(body: &mut [Stmt]) {
    block(body, &Known::new(), false);
}

/// Goes through the statements of a module or function.
fn block(body: &mut [Stmt], around: &Known, is_class: bool) {
    let mut known = around.clone();
    let mut assigned = HashSet::new();
    assigned_names(body, &mut assigned);
    for name in &assigned {
        known.remove(name);
    }
    // What a new name stands for can be given on in turn.
    loop {
        let mut found = Known::new();
        imports(body, &mut found);
        for (name, module) in found {
            if !assigned.contains(&name) {
                known.insert(name, module);
            }
        }
        if is_class || !replace(body, &known) {
            break;
        }
        assigned.clear();
        assigned_names(body, &mut assigned);
    }
    inner(body, &known);
}

fn imports(body: &[Stmt], found: &mut Known) {
    let mut add = |name: &str, module: String| match found.get(name) {
        Some(other) if other.as_ref() != Some(&module) => drop(found.insert(name.into(), None)),
        _ => drop(found.insert(name.into(), Some(module))),
    };
    for stmt in body {
        match &stmt.kind {
            StmtKind::Import(names) => {
                for item in names {
                    match &item.alias {
                        Some(alias) => add(alias, item.name.clone()),
                        None => {
                            let first = item.name.split('.').next().unwrap_or_default();
                            add(first, first.into());
                        }
                    }
                }
            }
            StmtKind::ImportFrom { level: 0, module, names } if module == "importlib" => {
                for item in names.iter().filter(|item| item.name == "import_module") {
                    add(item.alias.as_ref().unwrap_or(&item.name), IMPORT_MODULE.into());
                }
            }
            _ => {}
        }
    }
    for stmt in body {
        if !matches!(stmt.kind, StmtKind::FunctionDef(_) | StmtKind::ClassDef(_)) {
            stmt.parts().1.into_iter().for_each(|block| imports(block, found));
        }
    }
}

/// Returns whether it found any.
fn replace(body: &mut [Stmt], known: &Known) -> bool {
    let mut found = false;
    for stmt in body {
        let pos = stmt.pos;
        match &mut stmt.kind {
            StmtKind::FunctionDef(_) | StmtKind::ClassDef(_) => {}
            StmtKind::Assign { name, value, .. } => {
                if let Some(module) = module_of(value, known) {
                    let item = ImportedName { name: module, alias: Some(name.clone()), pos };
                    stmt.kind = StmtKind::Import(vec![item]);
                    found = true;
                }
            }
            kind => kind.blocks_mut().into_iter().for_each(|block| found |= replace(block, known)),
        }
    }
    found
}

/// The module that an expression gives.
fn module_of(value: &Expr, known: &Known) -> Option<String> {
    let meaning = |name: &str| known.get(name).cloned().flatten();
    let (is_import, args) = match &value.kind {
        ExprKind::Name(name) => return meaning(name).filter(|module| module != IMPORT_MODULE),
        ExprKind::Call { function, args, keywords } if keywords.is_empty() => {
            (function == "__import__" || meaning(function).as_deref() == Some(IMPORT_MODULE), args)
        }
        ExprKind::MethodCall { object, method, args, keywords } if keywords.is_empty() && method == "import_module" => {
            (matches!(&object.kind, ExprKind::Name(name) if meaning(name).as_deref() == Some("importlib")), args)
        }
        _ => return None,
    };
    match &args[..] {
        [Expr { kind: ExprKind::Str(module), .. }] if is_import && !module.is_empty() && !module.starts_with('.') => {
            // `__import__("a.b")` gives `a`.
            let gives_first = matches!(&value.kind, ExprKind::Call { function, .. } if function == "__import__");
            (!gives_first || !module.contains('.')).then(|| module.clone())
        }
        _ => None,
    }
}

/// Goes on with the functions and classes in the statements.
fn inner(body: &mut [Stmt], known: &Known) {
    for stmt in body {
        match &mut stmt.kind {
            StmtKind::FunctionDef(def) => {
                let mut around = known.clone();
                def.params.iter().for_each(|param| drop(around.remove(&param.name)));
                block(&mut def.body, &around, false);
            }
            StmtKind::ClassDef(def) => block(&mut def.body, known, true),
            kind => kind.blocks_mut().into_iter().for_each(|block| inner(block, known)),
        }
    }
}
