// ---- More of the system, for library modules ----

// The runtime is one file, so this continues `rt.rs`.

// ---- Numbers of decimal ----

#[no_mangle]
pub unsafe extern "C" fn py_decimal_sum(a: u64, a_exponent: i64, b: u64, b_exponent: i64, minus: u8, _line: i64) -> i64 {
    const MOST: i64 = 1_000_000_000_000_000;
    let usual = |number, exponent: i64| big_as_int(number).filter(|number| (1..MOST).contains(number) && (-80..80).contains(&exponent));
    let (Some(a), Some(b)) = (usual(a, a_exponent), usual(b, b_exponent)) else { return 0 };
    let least = a_exponent.min(b_exponent);
    let scaled = |number: i64, exponent: i64| 10i64.checked_pow((exponent - least) as u32).and_then(|power| number.checked_mul(power)).filter(|number| *number < MOST * 1000);
    let (Some(a), Some(b)) = (scaled(a, a_exponent), scaled(b, b_exponent)) else { return 0 };
    let total = if minus != 0 { a - b } else { a + b };
    if total.abs() < MOST { total } else { 0 }
}

// ---- Numbers as bytes, for struct ----

/// Half a float: 1 bit for the sign, 5 for the exponent and 10 for the rest.
fn from_half(bits: u16) -> f64 {
    let (sign, exponent, rest) = (if bits >> 15 == 1 { -1.0 } else { 1.0 }, (bits >> 10 & 31) as i32, (bits & 1023) as f64);
    sign * match exponent {
        0 => rest * 2f64.powi(-24),
        31 if rest == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        _ => (1024.0 + rest) * 2f64.powi(exponent - 25),
    }
}

/// `None` if it is too large.
fn to_half(value: f64) -> Option<u16> {
    let sign = (value.is_sign_negative() as u16) << 15;
    let size = value.abs();
    if size.is_nan() {
        return Some(sign | 0x7e00);
    }
    if size.is_infinite() {
        return Some(sign | 0x7c00);
    }
    // Far more than what fits. The rest is for what is rounded.
    if size >= 65536.0 {
        return None;
    }
    // In steps of the smallest number that is possible there.
    let mut exponent = 1;
    while exponent < 31 && size >= 2f64.powi(exponent - 14) {
        exponent += 1;
    }
    let steps = size / 2f64.powi(exponent - 25);
    let mut whole = steps.floor() as u32;
    let rest = steps - steps.floor();
    if rest > 0.5 || rest == 0.5 && whole % 2 == 1 {
        whole += 1;
    }
    // A carry goes to the exponent by itself.
    let bits = ((exponent - 1) as u32) * 1024 + whole;
    (bits < 0x7c00).then_some(sign | bits as u16)
}

/// The bytes of a float in the first places.
fn float_bytes(value: f64, kind: i64, line: i64) -> [u8; 8] {
    let (_, size, is_big) = item_kind(kind);
    let mut bytes = [0; 8];
    match size {
        2 => match to_half(value) {
            Some(bits) => bytes[..2].copy_from_slice(&bits.to_le_bytes()),
            None => fail(line, "OverflowError: float too large to pack with e format"),
        },
        4 => {
            let short = value as f32;
            // C makes it infinite.
            if short.is_infinite() && value.is_finite() && kind >> 17 == 0 {
                fail(line, "OverflowError: float too large to pack with f format");
            }
            bytes[..4].copy_from_slice(&short.to_le_bytes());
        }
        _ => bytes = value.to_le_bytes(),
    }
    if is_big {
        bytes[..size].reverse();
    }
    bytes
}

// The library gives places that fit: what is written is new and has the right size, and
// the size of what is read was checked.

/// Zeros, which the functions that follow write into before the program sees them.
#[no_mangle]
pub extern "C" fn py_data_new(size: i64, _line: i64) -> *const PyStr {
    let size = size as usize;
    let data = heap::allocate(size);
    unsafe {
        std::ptr::write_bytes(bytes(data), 0, size);
        ((*data).len, (*data).chars) = (size, size);
    }
    data
}

#[no_mangle]
pub unsafe extern "C" fn py_data_put(data: *const PyStr, at: i64, part: *const PyStr, _line: i64) {
    std::ptr::copy_nonoverlapping(raw(part).as_ptr(), bytes(data).add(at as usize), (*part).len);
}

/// The letter, the size, and whether the first byte is the highest.
fn item_kind(kind: i64) -> (u8, usize, bool) {
    (kind as u8, (kind >> 8 & 255) as usize, kind >> 16 & 1 != 0)
}

/// Whether the number fits.
#[no_mangle]
pub unsafe extern "C" fn py_data_put_int(data: *const PyStr, at: i64, kind: i64, value: u64, _line: i64) -> u8 {
    let (letter, size, is_big) = item_kind(kind);
    let is_signed = letter.is_ascii_lowercase();
    let bits = match big_as_int(value) {
        Some(value) => {
            let fits = match (is_signed, size) {
                (true, 8) => true,
                (true, _) => value >> (size * 8 - 1) == value >> 63,
                (false, 8) => value >= 0,
                (false, _) => value >> (size * 8) == 0,
            };
            if !fits {
                return 0;
            }
            value as u64
        }
        None => {
            let value = big(value);
            if is_signed || size < 8 || value.negative || value.digits.len() != 1 {
                return 0;
            }
            value.digits[0]
        }
    };
    let target = bytes(data).add(at as usize) as *mut u8;
    if is_big {
        std::ptr::copy_nonoverlapping(bits.to_be_bytes().as_ptr().add(8 - size), target, size);
    } else {
        std::ptr::copy_nonoverlapping(bits.to_le_bytes().as_ptr(), target, size);
    }
    1
}

#[no_mangle]
pub unsafe extern "C" fn py_data_put_float(data: *const PyStr, at: i64, kind: i64, value: f64, line: i64) {
    guard(|| {
        let found = float_bytes(plain_nan(value), kind, line);
        std::ptr::copy_nonoverlapping(found.as_ptr(), bytes(data).add(at as usize) as *mut u8, item_kind(kind).1);
    })
}

/// The bits of an item, with more of the highest one if it is a number with a sign.
unsafe fn item_bits(data: *const PyStr, at: i64, kind: i64) -> u64 {
    let (letter, size, is_big) = item_kind(kind);
    let source = bytes(data).add(at as usize);
    let mut all = [0; 8];
    std::ptr::copy_nonoverlapping(source, all.as_mut_ptr(), size);
    let free = 64 - size as u32 * 8;
    // At the upper end
    let bits = if is_big { u64::from_be_bytes(all) } else { u64::from_le_bytes(all) << free };
    if letter.is_ascii_lowercase() { (bits as i64 >> free) as u64 } else { bits >> free }
}

/// Of up to four bytes.
#[no_mangle]
pub unsafe extern "C" fn py_data_get_small(data: *const PyStr, at: i64, kind: i64, _line: i64) -> i64 {
    item_bits(data, at, kind) as i64
}

#[no_mangle]
pub unsafe extern "C" fn py_data_get_int(data: *const PyStr, at: i64, kind: i64, _line: i64) -> u64 {
    let bits = item_bits(data, at, kind);
    if (kind as u8).is_ascii_lowercase() || bits >> 63 == 0 { py_big_from_int(bits as i64) } else { new_big(false, vec![bits]) }
}

#[no_mangle]
pub unsafe extern "C" fn py_data_get_float(data: *const PyStr, at: i64, kind: i64, _line: i64) -> f64 {
    // Without a sign, so the bits stay as they are.
    let bits = item_bits(data, at, kind & !255);
    match item_kind(kind).1 {
        2 => from_half(bits as u16),
        4 => f32::from_bits(bits as u32) as f64,
        // One NaN stands for None.
        _ => f64::from_bits(if bits == NONE_FLOAT { bits + 1 } else { bits }),
    }
}

// ---- Files ----

/// What `stat` gives for a file: the mode, number, device, links, owner, group and
/// size, and three times in nanoseconds: of the last access, of the last change, and
/// when it was made or its entry changed.
#[no_mangle]
pub unsafe extern "C" fn py_os_stat(path: *const PyStr, follow: u8, line: i64) -> *mut PyList {
    guard(|| {
        let name = text(path);
        let found = if follow != 0 { std::fs::metadata(name) } else { std::fs::symlink_metadata(name) };
        let found = found.unwrap_or_else(|error| fail_system(error, &[name], line));
        int_list(stat_numbers(name, &found))
    })
}

#[cfg(unix)]
fn stat_numbers(_: &str, found: &std::fs::Metadata) -> Vec<i64> {
    use std::os::unix::fs::MetadataExt;
    let time = |seconds: i64, more: i64| seconds * 1_000_000_000 + more;
    vec![
        found.mode() as i64, found.ino() as i64, found.dev() as i64, found.nlink() as i64, found.uid() as i64, found.gid() as i64, found.size() as i64,
        time(found.atime(), found.atime_nsec()), time(found.mtime(), found.mtime_nsec()), time(found.ctime(), found.ctime_nsec()),
    ]
}

#[cfg(windows)]
fn stat_numbers(name: &str, found: &std::fs::Metadata) -> Vec<i64> {
    use std::os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle};
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandle(file: *mut std::ffi::c_void, out: *mut u32) -> i32;
    }
    // Attributes, 3 times, the number of the volume, the size, links and the number of the file.
    let mut more = [0u32; 13];
    // So that it also opens directories and links.
    let flags = 0x0200_0000 | if found.is_symlink() { 0x0020_0000 } else { 0 };
    if let Ok(file) = std::fs::OpenOptions::new().access_mode(0).custom_flags(flags).open(name) {
        unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, more.as_mut_ptr()) };
    }
    let lower = name.to_ascii_lowercase();
    let runs = [".exe", ".bat", ".cmd", ".com"].iter().any(|ending| lower.ends_with(ending));
    let rights = if found.file_attributes() & 1 != 0 { 0o444 } else { 0o666 };
    let mode = if found.is_symlink() {
        0o120000 | rights | 0o111 * runs as i64
    } else if found.is_dir() {
        0o040111 | rights
    } else {
        0o100000 | rights | 0o111 * runs as i64
    };
    // Windows counts from 1601 on, in steps of 100 ns.
    let time = |time: u64| (time as i64 - 116_444_736_000_000_000) * 100;
    vec![
        mode, (more[11] as i64) << 32 | more[12] as i64, more[7] as i64, more[10].max(1) as i64, 0, 0, found.file_size() as i64,
        time(found.last_access_time()), time(found.last_write_time()), time(found.creation_time()),
    ]
}

#[cfg(not(any(unix, windows)))]
fn stat_numbers(_: &str, found: &std::fs::Metadata) -> Vec<i64> {
    vec![0, 0, 0, 1, 0, 0, found.len() as i64, 0, 0, 0]
}

/// Whether this process can read (4), change (2) or run (1) a file.
#[no_mangle]
pub unsafe extern "C" fn py_os_access(path: *const PyStr, mode: i64, _line: i64) -> u8 {
    let name = text(path);
    #[cfg(unix)]
    {
        extern "C" {
            fn access(path: *const std::ffi::c_char, mode: i32) -> i32;
        }
        std::ffi::CString::new(name).is_ok_and(|name| access(name.as_ptr(), mode as i32) == 0) as u8
    }
    #[cfg(not(unix))]
    {
        let found = std::fs::metadata(name);
        found.is_ok_and(|found| mode & 2 == 0 || found.is_dir() || !found.permissions().readonly()) as u8
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_os_mode(path: *const PyStr, mode: i64, line: i64) {
    guard(|| {
        let name = text(path);
        let done = std::fs::metadata(name).and_then(|found| {
            let mut rights = found.permissions();
            #[cfg(unix)]
            std::os::unix::fs::PermissionsExt::set_mode(&mut rights, mode as u32);
            #[cfg(not(unix))]
            rights.set_readonly(mode & 0o200 == 0);
            std::fs::set_permissions(name, rights)
        });
        done.unwrap_or_else(|error| fail_system(error, &[name], line))
    })
}

/// Sets when a file was used and changed last, in nanoseconds.
#[no_mangle]
pub unsafe extern "C" fn py_os_times(path: *const PyStr, used: i64, changed: i64, line: i64) {
    guard(|| {
        let name = text(path);
        let time = |ns: i64| {
            let size = std::time::Duration::from_nanos(ns.unsigned_abs());
            if ns < 0 { std::time::UNIX_EPOCH - size } else { std::time::UNIX_EPOCH + size }
        };
        let mut options = std::fs::OpenOptions::new();
        options.write(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0200_0000);
        let file = options.open(name).or_else(|_| std::fs::File::open(name));
        let times = std::fs::FileTimes::new().set_accessed(time(used)).set_modified(time(changed));
        file.and_then(|file| file.set_times(times)).unwrap_or_else(|error| fail_system(error, &[name], line))
    })
}

/// Makes a hard link (0), or a symbolic link to a file (1) or directory (2).
#[no_mangle]
pub unsafe extern "C" fn py_os_link(from: *const PyStr, to: *const PyStr, kind: i64, line: i64) {
    guard(|| {
        let (from, to) = (text(from), text(to));
        #[cfg(unix)]
        let done = if kind == 0 { std::fs::hard_link(from, to) } else { std::os::unix::fs::symlink(from, to) };
        #[cfg(windows)]
        let done = match kind {
            0 => std::fs::hard_link(from, to),
            1 => std::os::windows::fs::symlink_file(from, to),
            _ => std::os::windows::fs::symlink_dir(from, to),
        };
        #[cfg(not(any(unix, windows)))]
        let done: std::io::Result<()> = if kind < 0 { Ok(()) } else { Err(std::io::ErrorKind::Unsupported.into()) };
        done.unwrap_or_else(|error| fail_system(error, &[from, to], line))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_os_read_link(path: *const PyStr, line: i64) -> *const PyStr {
    guard(|| match std::fs::read_link(text(path)) {
        Ok(found) => new_str(&found.to_string_lossy()),
        Err(error) => fail_system(error, &[text(path)], line),
    })
}

// ---- The process ----

#[no_mangle]
pub extern "C" fn py_os_process(_line: i64) -> i64 {
    if cfg!(target_family = "wasm") { 1 } else { std::process::id() as i64 }
}

/// The number of processors, or 0 if nobody knows.
#[no_mangle]
pub extern "C" fn py_os_processors(_line: i64) -> i64 {
    std::thread::available_parallelism().map_or(0, |count| count.get() as i64)
}

#[no_mangle]
pub unsafe extern "C" fn py_os_enter(path: *const PyStr, line: i64) {
    guard(|| std::env::set_current_dir(text(path)).unwrap_or_else(|error| fail_system(error, &[text(path)], line)))
}

#[no_mangle]
pub extern "C" fn py_os_end(code: i64, _line: i64) {
    system::exit(code as i32)
}

#[no_mangle]
pub extern "C" fn py_os_executable(_line: i64) -> *const PyStr {
    new_str(&std::env::current_exe().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default())
}

unsafe fn is_variable_name(name: *const PyStr, line: i64) -> &'static str {
    let name = text(name);
    if name.is_empty() || name.contains(['=', '\0']) {
        fail(line, if name.contains('\0') { "ValueError: embedded null character" } else { "ValueError: illegal environment variable name" });
    }
    name
}

#[no_mangle]
pub unsafe extern "C" fn py_os_set_variable(name: *const PyStr, value: *const PyStr, line: i64) {
    guard(|| {
        let name = is_variable_name(name, line);
        if text(value).contains('\0') {
            fail(line, "ValueError: embedded null character");
        }
        std::env::set_var(name, text(value))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_os_remove_variable(name: *const PyStr, line: i64) {
    guard(|| std::env::remove_var(is_variable_name(name, line)))
}

/// Names and values in turns.
#[no_mangle]
pub extern "C" fn py_os_variables(_line: i64) -> *mut PyList {
    let all: Vec<String> = std::env::vars_os().flat_map(|(name, value)| [name, value]).map(|part| part.to_string_lossy().into_owned()).collect();
    str_list(all.iter().map(String::as_str))
}

/// Random bytes that nobody can predict.
#[no_mangle]
pub extern "C" fn py_os_random(count: i64, line: i64) -> *const PyStr {
    guard(|| {
        let Ok(count) = usize::try_from(count) else { fail(line, "ValueError: negative argument not allowed") };
        let mut data = vec![0u8; count];
        if !system::random(&mut data) {
            fail(line, "NotImplementedError: the system has no source of random numbers");
        }
        new_bytes(&data)
    })
}

#[no_mangle]
pub extern "C" fn py_os_is_terminal(stream: i64, _line: i64) -> u8 {
    system::is_console(stream) as u8
}

/// The columns of the terminal times 65536, and its lines; 0 if there is none.
#[no_mangle]
pub extern "C" fn py_os_terminal(_line: i64) -> i64 {
    system::console_size().map_or(0, |(columns, lines)| columns << 16 | lines)
}

#[no_mangle]
pub extern "C" fn py_os_error_text(number: i64, _line: i64) -> *const PyStr {
    new_str(&system::error_text(number as i32))
}

/// Seconds that the processor has spent on this process.
#[no_mangle]
pub extern "C" fn py_time_process(_line: i64) -> f64 {
    system::processor_time()
}

/// The name of the time zone, for summer time if the flag is set.
#[no_mangle]
pub extern "C" fn py_time_zone_name(summer: u8, _line: i64) -> *const PyStr {
    new_str(&system::zone_name(summer != 0))
}

/// Whether there is summer time at a time.
#[no_mangle]
pub extern "C" fn py_time_is_summer(seconds: i64, _line: i64) -> u8 {
    system::is_summer(seconds) as u8
}

// ---- Other programs ----

struct Running {
    child: std::process::Child,
    /// What was read from its output and its errors, by threads that are done once
    /// these can be joined.
    readers: [Option<std::thread::JoinHandle<Vec<u8>>>; 2],
    read: [Option<Vec<u8>>; 2],
    merged: Option<std::io::PipeReader>,
    /// The pipes that were open files of the program before.
    returned: [Option<OpenFile>; 3],
}

static RUNNING: Single<Vec<Running>> = Single(std::cell::UnsafeCell::new(Vec::new()));

fn running(number: i64) -> &'static mut Running {
    unsafe { &mut (&mut *RUNNING.0.get())[number as usize] }
}

/// What a stream is: inherited (0), a pipe (1), nothing (2), the same as the output (3),
/// or an open file whose number is 10 less.
fn stream(kind: i64, line: i64) -> std::process::Stdio {
    use std::process::Stdio;
    match kind {
        0 => Stdio::inherit(),
        1 => Stdio::piped(),
        2 => Stdio::null(),
        10 => Stdio::inherit(),
        11 => std::io::stdout().into(),
        12 => std::io::stderr().into(),
        _ => {
            let file = open_file(kind - 10, line);
            let _ = file.write_waiting();
            match &file.raw {
                Raw::File(file) => file.try_clone().map_or_else(|error| fail_system(error, &[], line), Stdio::from),
                _ => fail(line, "ValueError: this file cannot be used for another program"),
            }
        }
    }
}

/// Starts a program, or a command of the shell if there is one. `variables` are the
/// names and values of its environment, if the flag is set.
#[no_mangle]
pub unsafe extern "C" fn py_process_start(
    args: *const PyList, shell: *const PyStr, folder: *const PyStr, variables: *const PyList, has_variables: u8, input: i64, output: i64, errors: i64, line: i64,
) -> i64 {
    guard(|| {
        use std::process::Command;
        let texts = |list: *const PyList| -> Vec<&str> { items(list).iter().map(|item| text(*item as *const PyStr)).collect() };
        // What the program prints so far comes first.
        flush();
        let args = texts(args);
        let mut command = if args.is_empty() {
            #[cfg(windows)]
            let command = {
                let mut command = Command::new(std::env::var_os("COMSPEC").unwrap_or("cmd.exe".into()));
                std::os::windows::process::CommandExt::raw_arg(&mut command, format!("/c \"{}\"", text(shell)));
                command
            };
            #[cfg(not(windows))]
            let command = {
                let mut command = Command::new("/bin/sh");
                command.args(["-c", text(shell)]);
                command
            };
            command
        } else {
            let mut command = Command::new(args[0]);
            command.args(&args[1..]);
            command
        };
        if !text(folder).is_empty() {
            command.current_dir(text(folder));
        }
        if has_variables != 0 {
            command.env_clear();
            let variables = texts(variables);
            command.envs(variables.chunks(2).map(|pair| (pair[0], pair[1])));
        }
        command.stdin(stream(input, line));
        let mut merged = None;
        if errors == 3 && output == 1 {
            let (reader, writer) = std::io::pipe().unwrap_or_else(|error| fail_system(error, &[], line));
            let other = writer.try_clone().unwrap_or_else(|error| fail_system(error, &[], line));
            command.stdout(writer).stderr(other);
            merged = Some(reader);
        } else {
            command.stdout(stream(output, line)).stderr(stream(if errors == 3 { if output == 0 { 11 } else { output } } else { errors }, line));
        }
        let child = command.spawn().unwrap_or_else(|error| {
            let name = if args.is_empty() { text(shell) } else { args[0] };
            // Windows does not say which file is missing.
            let names = [name];
            fail_system(error, if cfg!(windows) { &[] } else { &names }, line)
        });
        let all = &mut *RUNNING.0.get();
        all.push(Running { child, readers: [None, None], read: [None, None], merged, returned: [None, None, None] });
        all.len() as i64 - 1
    })
}

#[no_mangle]
pub extern "C" fn py_process_number(process: i64, _line: i64) -> i64 {
    running(process).child.id() as i64
}

fn exit_status(status: std::process::ExitStatus) -> i64 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return -(signal as i64);
    }
    let code = status.code().unwrap_or(-1);
    if cfg!(windows) { code as u32 as i64 } else { code as i64 }
}

/// What [`py_process_wait`] gives if the program still runs.
const STILL_RUNNING: i64 = i64::MIN;

/// Waits for the end of a program for some seconds, or without a limit if that is
/// negative. Returns its exit code.
#[no_mangle]
pub extern "C" fn py_process_wait(process: i64, seconds: f64, line: i64) -> i64 {
    guard(|| {
        let child = &mut running(process).child;
        if seconds < 0.0 {
            return child.wait().map_or_else(|error| fail_system(error, &[], line), exit_status);
        }
        let start = std::time::Instant::now();
        let mut pause = 1;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return exit_status(status),
                Ok(None) if start.elapsed().as_secs_f64() >= seconds => return STILL_RUNNING,
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(pause)),
                Err(error) => fail_system(error, &[], line),
            }
            pause = (pause * 2).min(20);
        }
    })
}

/// Ends a program, or sends it a signal.
#[no_mangle]
pub extern "C" fn py_process_signal(process: i64, signal: i64, line: i64) {
    guard(|| {
        let child = &mut running(process).child;
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        #[cfg(unix)]
        if signal != 9 {
            extern "C" {
                fn kill(process: i32, signal: i32) -> i32;
            }
            unsafe { kill(child.id() as i32, signal as i32) };
            return;
        }
        let _ = signal;
        child.kill().unwrap_or_else(|error| fail_system(error, &[], line))
    })
}

/// Gives a program its input, and reads what it prints, until both are done or the time
/// is over. Returns whether they are.
#[no_mangle]
pub unsafe extern "C" fn py_process_talk(process: i64, input: *const PyStr, has_input: u8, seconds: f64, line: i64) -> u8 {
    guard(|| {
        use std::io::{Read, Write};
        let it = running(process);
        let data = if has_input != 0 { raw(input).to_vec() } else { Vec::new() };
        // The program can end without reading all of it.
        if let Some(mut pipe) = it.child.stdin.take() {
            std::thread::spawn(move || drop(pipe.write_all(&data)));
        } else if let Some(OpenFile { raw: Raw::File(mut pipe), mut waiting, .. }) = it.returned[0].take() {
            waiting.extend(data);
            std::thread::spawn(move || drop(pipe.write_all(&waiting)));
        }
        fn read(mut from: impl Read + Send + 'static) -> Option<std::thread::JoinHandle<Vec<u8>>> {
            Some(std::thread::spawn(move || {
                let mut all = Vec::new();
                let _ = from.read_to_end(&mut all);
                all
            }))
        }
        if let Some(pipe) = it.child.stdout.take() {
            it.readers[0] = read(pipe);
        }
        if let Some(pipe) = it.merged.take() {
            it.readers[0] = read(pipe);
        }
        if let Some(pipe) = it.child.stderr.take() {
            it.readers[1] = read(pipe);
        }
        for (i, file) in it.returned[1..].iter_mut().enumerate() {
            // Some of it can have been read, but not used.
            if let Some(OpenFile { raw: Raw::File(pipe), buffer, .. }) = file.take() {
                it.readers[i] = read(std::io::Cursor::new(buffer).chain(pipe));
            }
        }
        let start = std::time::Instant::now();
        while seconds >= 0.0 && it.readers.iter().flatten().any(|reader| !reader.is_finished()) {
            if start.elapsed().as_secs_f64() >= seconds {
                return 0;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for (reader, read) in it.readers.iter_mut().zip(&mut it.read) {
            if let Some(reader) = reader.take() {
                *read = Some(reader.join().unwrap_or_default());
            }
        }
        let left = if seconds < 0.0 { -1.0 } else { (seconds - start.elapsed().as_secs_f64()).max(0.0) };
        (py_process_wait(process, left, line) != STILL_RUNNING) as u8
    })
}

/// What a program has printed (0) or reported as errors (1).
#[no_mangle]
pub extern "C" fn py_process_output(process: i64, which: i64, _line: i64) -> *const PyStr {
    new_bytes(running(process).read[which as usize].as_deref().unwrap_or_default())
}

/// Takes such a file back, for [`py_process_talk`].
#[no_mangle]
pub extern "C" fn py_process_return(process: i64, which: i64, file: i64, _line: i64) {
    let Some(place) = open_files().get_mut(file as usize) else { return };
    if let Some(mut file) = place.take() {
        if !file.is_closed() {
            file.buffer.drain(..file.used);
            file.used = 0;
            running(process).returned[which as usize] = Some(file);
        }
    }
}

/// The pipe to a program (0) or from it (1 and 2) as an open file.
#[no_mangle]
pub unsafe extern "C" fn py_process_file(process: i64, which: i64, encoding: *const PyStr, errors: *const PyStr, line: i64) -> i64 {
    guard(|| {
        let codec = find_codec(text(encoding), line);
        if !["strict", "ignore", "replace", "backslashreplace", "xmlcharrefreplace"].contains(&text(errors)) {
            check_handler(text(errors), line);
        }
        let it = running(process);
        #[cfg(windows)]
        fn file(from: impl Into<std::os::windows::io::OwnedHandle>) -> std::fs::File {
            std::fs::File::from(from.into())
        }
        #[cfg(unix)]
        fn file(from: impl Into<std::os::fd::OwnedFd>) -> std::fs::File {
            std::fs::File::from(from.into())
        }
        #[cfg(any(windows, unix))]
        let found = match which {
            0 => it.child.stdin.take().map(file),
            1 => it.child.stdout.take().map(file).or_else(|| it.merged.take().map(file)),
            _ => it.child.stderr.take().map(file),
        };
        #[cfg(not(any(windows, unix)))]
        let found: Option<std::fs::File> = { let _ = (it, which); None };
        let Some(found) = found else { fail(line, "ValueError: this stream is not a pipe") };
        let files = open_files();
        files.push(Some(OpenFile {
            raw: Raw::File(found),
            readable: which != 0,
            writable: which == 0,
            buffer: Vec::new(),
            used: 0,
            at_end: false,
            waiting: Vec::new(),
            translate: true,
            ends: Ends::Any,
            line_end: if cfg!(windows) { "\r\n" } else { "\n" },
            codec,
            errors: text(errors).into(),
            // UTF-8 has no mark, unlike UTF-16.
            fresh: codec != Codec::Utf8,
            unmarked: codec != Codec::Utf8,
            found: codec,
            skipped: 0,
            append: false,
            owners: 1,
        }));
        files.len() as i64 - 1
    })
}
