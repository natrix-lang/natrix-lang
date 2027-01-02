//! Compiles the runtime to a finished executable, so that `natrix` can make programs
//! without `rustc`: see `src/linker/mod.rs`, which adds the code of a program to it.

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write;
use std::path::Path;
use std::process::Command;

/// What is behind this in the executable is described in `src/linker/mod.rs`.
const MARK: &str = "natrix program 1";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/runtime");
    let out = std::env::var("OUT_DIR").unwrap();
    let out = Path::new(&out);
    let setting = |name: &str| std::env::var(name).unwrap_or_default();
    let is_supported = ["windows", "linux"].contains(&&setting("CARGO_CFG_TARGET_OS")[..]) && setting("CARGO_CFG_TARGET_ARCH") == "x86_64";
    let made = if is_supported { prepare(out, &setting("RUSTC"), &setting("TARGET")) } else { None };
    let text = match made {
        Some(names) => format!(
            "Some(Ready {{ plain: include_bytes!(\"plain.exe\"), checked: include_bytes!(\"checked.exe\"), mark: b{MARK:?}, names: &{names:?} }})"
        ),
        None => "None".into(),
    };
    std::fs::write(out.join("ready.rs"), text).unwrap();
}

/// Makes both variants, and returns the names of the functions that programs can call.
fn prepare(out: &Path, rustc: &str, target: &str) -> Option<Vec<String>> {
    let read = |name: &str| std::fs::read_to_string(format!("src/runtime/{name}")).unwrap();
    let table = read("mod.rs");
    let list = table.lines().find(|line| line.starts_with("pub const SOURCE:")).expect("the list of runtime files");
    let mut source: String = list.split("include_str!(\"").skip(1).map(|rest| read(rest.split('"').next().unwrap())).collect();
    // Macros make some of them. Their names are in the table of the compiler, or, for
    // functions of C, in lines such as `py_math_sin system_sin c"sin" f64::sin, false;`.
    let listed = table.lines().filter_map(|line| Some(line.split_once("= \"")?.1.split_once('"')?.0));
    let words: HashSet<&str> = source.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
    let names = source.split("extern \"C\" fn ").skip(1).map(|rest| rest.split('(').next().unwrap());
    let of_c = source.lines().filter(|line| line.contains(" c\"")).filter_map(|line| line.split_whitespace().next());
    let names: BTreeSet<&str> = names.chain(of_c).chain(listed.filter(|name| words.contains(name))).filter(|name| name.starts_with("py_")).collect();
    let names: Vec<String> = names.into_iter().filter(|name| *name != "py_main").map(str::to_string).collect();
    write!(
        source,
        r#"
fn main() {{
    start()
}}

mod program {{
    #[repr(C)]
    struct Program {{
        mark: [u8; 16],
        main: usize,
        raised: *mut *mut super::PyObject,
        functions: [*const (); {count}],
    }}

    unsafe impl Sync for Program {{}}

    #[no_mangle]
    static mut py_raised: *mut super::PyObject = std::ptr::null_mut();

    #[used]
    static PROGRAM: Program = Program {{ mark: *b{MARK:?}, main: 0, raised: std::ptr::addr_of_mut!(py_raised), functions: [{functions}] }};

    #[no_mangle]
    unsafe extern "C" fn py_main(stack_limit: usize) {{
        // It is filled in when a program is made, and counts from here.
        let main = std::ptr::read_volatile(std::ptr::addr_of!(PROGRAM.main));
        let main = main.wrapping_add(std::ptr::addr_of!(PROGRAM) as usize);
        std::mem::transmute::<usize, unsafe extern "C" fn(usize)>(main)(stack_limit)
    }}
}}
"#,
        count = names.len(),
        functions = names.iter().map(|name| format!("super::{name} as *const ()")).collect::<Vec<_>>().join(", "),
    )
    .unwrap();
    let path = out.join("program.rs");
    std::fs::write(&path, source).unwrap();
    let start = |name: &str, options: &[&str]| {
        let mut command = Command::new(rustc);
        command.args(["--edition=2021", "--crate-name=program", "--cap-lints=allow", "--target", target]);
        command.args(["-Copt-level=2", "-Ccodegen-units=1", "-Cstrip=symbols"]).args(options).arg("-o").arg(out.join(name)).arg(&path);
        command.spawn()
    };
    let both = [start("plain.exe", &[]), start("checked.exe", &["--cfg=natrix_check"])];
    let worked = both.map(|child| child.and_then(|mut child| child.wait()).is_ok_and(|status| status.success()));
    if worked != [true, true] {
        println!("cargo:warning=the runtime could not be prepared, so making programs will need rustc");
        return None;
    }
    Some(names)
}
