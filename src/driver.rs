//! Runs the compiler's stages and links the result into an executable.

use crate::copies::Copies;
use crate::error::{CompileError, Result};
use crate::modules::{self, Sources};
use crate::{codegen, ir, linker, python, runtime, semantic};
use std::collections::hash_map::DefaultHasher;
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// Everything up to the IR. Also returns the analyzer's warnings.
pub fn compile_to_ir(source: &str) -> Result<(ir::instruction::Module, Vec<String>)> {
    compile_files(&mut Sources::from_text("", source))
}

/// Like [`compile_to_ir`], for a program that can import files of its own.
pub fn compile_files(sources: &mut Sources) -> Result<(ir::instruction::Module, Vec<String>)> {
    compile(sources, false)
}

fn compile(sources: &mut Sources, is_library: bool) -> Result<(ir::instruction::Module, Vec<String>)> {
    let mut copies = Copies::default();
    let mut analysis = loop {
        let module = modules::load(sources, &copies)?;
        let analysis = semantic::analyze(&module);
        if !copies.join() {
            break analysis?;
        }
    };
    analysis.program.is_library = is_library;
    analysis.program.catches |= sources.traceback;
    let warnings = analysis.warnings.into_iter().map(|(pos, text)| format!("line {}: {text}", pos.line)).collect();
    Ok((ir::lower(&analysis.program, &sources.imported(), &sources.own())?, warnings))
}

#[derive(Debug)]
pub enum BuildError {
    /// The program is at fault.
    Source(CompileError),
    /// Code generation or linking failed.
    Backend(String),
}

/// Compiles `source` to an executable at `output`. Returns warnings.
///
/// With `check`, the program watches its own reference counting: it fails if a
/// string is used after it was freed, or is still alive at the end.
pub fn build(source: &str, output: &Path, check: bool) -> std::result::Result<Vec<String>, BuildError> {
    build_files(&mut Sources::from_text("", source), output, check)
}

/// Like [`build`], for a program that can import files of its own.
pub fn build_files(sources: &mut Sources, output: &Path, check: bool) -> std::result::Result<Vec<String>, BuildError> {
    let (module, warnings) = compile_files(sources).map_err(BuildError::Source)?;
    let (object, _) = codegen::compile(&module, false).map_err(|e| BuildError::Backend(e.to_string()))?;
    link(&object, output, check).map_err(BuildError::Backend)?;
    Ok(warnings)
}

/// Compiles a file to a module for CPython at `output`. Returns the notes and
/// warnings. If there is an error in the file, `sources` can show it.
pub fn build_module(path: &Path, text: &str, output: &Path, sources: &mut Sources) -> std::result::Result<Vec<String>, BuildError> {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    *sources = Sources::new(&path.to_string_lossy(), text);
    let exports = python::exports(&name, text).map_err(BuildError::Source)?;
    // The program next to the file, which imports it.
    let program = path.with_file_name("<python>");
    *sources = Sources::new(&program.to_string_lossy(), &exports.program);
    let (mut module, warnings) = compile(sources, true).map_err(BuildError::Source)?;
    let entry = module.functions.iter().position(|function| function.name == python::ENTRY);
    module.exported = Some(entry.ok_or_else(|| BuildError::Backend("the entry function is missing".into()))?);
    let (object, _) = codegen::compile(&module, false).map_err(|e| BuildError::Backend(e.to_string()))?;
    let link = || {
        let dir = TempDir::new().map_err(|e| format!("cannot create a temporary directory: {e}"))?;
        let library = runtime_library(&dir.0, false, true)?;
        // The linker leaves other files next to it, and one of them wants an ending.
        let made = dir.0.join("module.dll");
        link_with(&dir.0, &object, &library, &exports.library, &made, "cdylib")?;
        std::fs::copy(&made, output).map(|_| ()).map_err(|e| format!("cannot write '{}': {e}", output.display()))
    };
    link().map_err(BuildError::Backend)?;
    let notes = exports.notes.into_iter().map(|(pos, note)| format!("line {}: {note}", pos.line));
    Ok(notes.chain(warnings).collect())
}

/// Links the program's object file with the runtime. Where there is no finished runtime
/// yet, `rustc` does it, because it knows the right linker and system libraries.
fn link(object: &[u8], output: &Path, check: bool) -> std::result::Result<(), String> {
    if let Some(ready) = linker::READY {
        let program = linker::link(&ready, object, check).map_err(|e| format!("linking failed: {e}"))?;
        return write_program(output, &program).map_err(|e| format!("cannot write '{}': {e}", output.display()));
    }
    let dir = TempDir::new().map_err(|e| format!("cannot create a temporary directory: {e}"))?;
    let library = runtime_library(&dir.0, check, false)?;
    link_with(&dir.0, object, &library, "fn main() { runtime::start() }", output, "bin")
}

fn write_program(output: &Path, program: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        // A program that is running cannot be changed, only replaced.
        if output.is_file() {
            std::fs::remove_file(output)?;
        }
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o777).open(output)?.write_all(program)
    }
    #[cfg(not(unix))]
    std::fs::write(output, program)
}

/// Links an object file, the runtime and a program or library in Rust.
fn link_with(dir: &Path, object: &[u8], library: &Path, main: &str, output: &Path, kind: &str) -> std::result::Result<(), String> {
    let object_path = dir.join("program.o");
    let main_path = dir.join("main.rs");
    std::fs::write(&object_path, object)
        .and_then(|_| std::fs::write(&main_path, main))
        .map_err(|e| format!("cannot write temporary files: {e}"))?;
    let mut link_arg = OsString::from("link-arg=");
    link_arg.push(&object_path);
    let mut runtime = OsString::from("runtime=");
    runtime.push(library);
    rustc(|c| {
        c.args(["--crate-name=program", &format!("--crate-type={kind}"), "-Cstrip=symbols", "-C"]).arg(link_arg);
        c.arg("--extern").arg(runtime).arg("-o").arg(output).arg(&main_path);
    })?;
    Ok(())
}

/// Compiles the runtime library, or finds the one compiled earlier. It is kept
/// next to the compiler's executable, or in `temp` if that is not possible.
///
/// Modules for CPython have a runtime of their own.
fn runtime_library(temp: &Path, check: bool, module: bool) -> std::result::Result<PathBuf, String> {
    // Threads of one process should not all compile it at the same time.
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // A library only works with the version of rustc that made it.
    let version = rustc(|c| {
        c.arg("-vV");
    })?;
    let mut hasher = DefaultHasher::new();
    let text = if module { [runtime::SOURCE, runtime::PYTHON_SOURCE].concat() } else { runtime::SOURCE.into() };
    (&text, version, check).hash(&mut hasher);
    let name = format!("libruntime-{:016x}.rlib", hasher.finish());
    let cache = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("natrix-runtime")));
    let cached = cache.as_ref().map(|dir| dir.join(&name));
    if let Some(path) = cached.as_ref().filter(|path| path.exists()) {
        return Ok(path.clone());
    }

    let source = temp.join("runtime.rs");
    let library = temp.join(&name);
    std::fs::write(&source, &text).map_err(|e| format!("cannot write temporary files: {e}"))?;
    rustc(|c| {
        // With one codegen unit, linking `start` brings in every function.
        c.args(["--crate-name=runtime", "--crate-type=rlib", "-Copt-level=2", "-Ccodegen-units=1"]);
        c.args(check.then_some("--cfg=natrix_check")).args(module.then_some("--cfg=natrix_module")).arg("-o").arg(&library).arg(&source);
    })?;
    if let (Some(dir), Some(path)) = (cache, cached) {
        // Renaming makes the file appear at once, complete. Failing to keep it
        // only costs time.
        let partial = dir.join(format!("{name}.{}", std::process::id()));
        let kept = std::fs::create_dir_all(&dir)
            .and_then(|_| std::fs::copy(&library, &partial))
            // Another process may use the file that it has made in the meantime.
            .and_then(|_| if path.exists() { Err(std::io::ErrorKind::AlreadyExists.into()) } else { std::fs::rename(&partial, &path) });
        if kept.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
    }
    Ok(library)
}

/// Runs `rustc` with the given arguments and returns its output.
fn rustc(arguments: impl FnOnce(&mut Command)) -> std::result::Result<Vec<u8>, String> {
    let program = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut command = Command::new(&program);
    command.arg("--edition=2021");
    arguments(&mut command);
    let result = command
        .output()
        .map_err(|e| format!("cannot run '{}', which is needed for linking: {e}", program.to_string_lossy()))?;
    if !result.status.success() {
        return Err(format!("linking failed:\n{}", String::from_utf8_lossy(&result.stderr)));
    }
    Ok(result.stdout)
}

/// A directory that is deleted when dropped.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> std::io::Result<TempDir> {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("natrix-{}-{time}-{count}", std::process::id()));
        // Fails if the path exists, so nobody else's directory is used.
        std::fs::create_dir(&path)?;
        Ok(TempDir(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
