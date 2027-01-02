//! An ahead-of-time compiler from a Python subset to native executables.
//!
//! Pipeline: source -> [`lexer`] -> [`parser`] -> [`modules`] -> [`semantic`] -> [`ir`] ->
//! [`codegen`] (object file) -> [`driver`] (linked with [`runtime`]).

pub mod codegen;
mod copies;
mod dispatch;
pub mod driver;
mod enum_calls;
pub mod error;
mod formats;
mod getters;
mod imported;
pub mod ir;
pub mod lexer;
mod linker;
pub mod modules;
mod made_classes;
mod missing;
mod module_names;
mod named_tuples;
pub mod parser;
mod patterns;
mod powers;
pub mod python;
mod rebinding;
mod testcases;
pub mod runtime;
pub mod semantic;
mod typing;
