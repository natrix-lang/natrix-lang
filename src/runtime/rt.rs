// The runtime library linked into every compiled program.
//
// The driver compiles this file on its own, as a library that is linked with
// the object file holding the program's code. It must use only the standard library, and its function
// signatures must match the table in `mod.rs`.

use std::cmp::Ordering;
use std::io::Write;
use std::sync::Mutex;

extern "C" {
    /// The program's top-level code. Calls fail with a RecursionError once the
    /// stack pointer drops below `stack_limit`.
    fn py_main(stack_limit: usize);
}

const STACK_SIZE: usize = 256 << 20;
/// Stack kept free for the runtime's own functions.
const STACK_RESERVE: usize = 1 << 20;

/// Runs the program. Called by the `main` that the driver generates.
pub fn start() -> ! {
    let program = std::thread::Builder::new().stack_size(STACK_SIZE).spawn(run_program);
    let code = program.expect("cannot start the main thread").join().unwrap_or(101);
    flush();
    system::exit(code);
}

/// Returns the exit code.
fn run_program() -> i32 {
    let marker = 0u8;
    let top = &marker as *const u8 as usize;
    let mut code = 0;
    unsafe {
        // Programs in a browser count their calls instead.
        py_main(top.wrapping_sub(STACK_SIZE - STACK_RESERVE));
        let raised = py_take_raised();
        if !raised.is_null() {
            code = report(raised);
            py_object_release(raised);
        }
        if code == 0 {
            code = *ENDED_WITH.0.get();
        }
        release_postponed();
        #[cfg(natrix_check)]
        {
            run_finalizers();
            collect_circles();
        }
    }
    close_files();
    check_leaks();
    code
}

// ---- Output ----

static OUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn flush() {
    let mut out = OUT.lock().unwrap();
    if let Some(target) = redirected(1) {
        let text = std::mem::take(&mut *out);
        drop(out);
        return write_redirected(target, &text);
    }
    #[cfg(natrix_module)]
    {
        // Python code can run now, and use this again.
        let text = std::mem::take(&mut *out);
        drop(out);
        python::print(&text);
    }
    #[cfg(not(natrix_module))]
    {
        if system::print(&out).is_err() {
            // Nobody is reading any more, for example after `| head`.
            system::exit(1);
        }
        out.clear();
    }
}

fn write(text: &str) {
    write_bytes(text.as_bytes());
}

fn write_bytes(data: &[u8]) {
    static TERMINAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let mut out = OUT.lock().unwrap();
    out.extend_from_slice(data);
    let full = out.len() >= 1 << 16;
    drop(out);
    if full || (data.contains(&b'\n') && *TERMINAL.get_or_init(|| system::is_terminal())) {
        flush();
    }
}

/// Prints a message and ends the program.
fn fatal(message: &str) -> ! {
    close_files();
    flush();
    print_error(format!("{message}\n").as_bytes());
    system::exit(1);
}

// ---- Errors ----

/// State that only the thread that runs the program uses.
struct Single<T>(std::cell::UnsafeCell<T>);
unsafe impl<T> Sync for Single<T> {}

// If nothing in the program can catch errors, the first one ends it. Otherwise
// an error becomes the pending exception. Compiled code looks for one after
// every call that can fail, and ignores the result of the call if there is one.
//
// Inside the runtime, errors travel by unwinding, but only up to the `guard`
// of the function that compiled code called: there is no way to unwind through
// compiled code.

extern "C" {
    /// The exception on its way to a handler, or null. The program owns it.
    /// Defined by the code generator.
    static mut py_raised: *mut PyObject;
}

static CATCHING: Single<bool> = Single(std::cell::UnsafeCell::new(false));

/// What unwinding carries; the exception itself is pending.
struct Raised;

/// Called first if the program can catch errors.
#[no_mangle]
pub unsafe extern "C" fn py_catch_errors() {
    *CATCHING.0.get() = true;
}

/// Like [`raise`], for use below a [`guard`].
#[cold]
fn fail(line: i64, message: &str) -> ! {
    raise::<()>(line, message);
    resume_unwind(Raised)
}

fn resume_unwind(raised: Raised) -> ! {
    std::panic::resume_unwind(Box::new(raised))
}

/// Stops an error that travels by unwinding.
fn catch<T>(run: impl FnOnce() -> T) -> Result<T, Raised> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).map_err(|payload| match payload.downcast::<Raised>() {
        Ok(raised) => *raised,
        // A bug in the runtime, which has already been reported.
        Err(_) => system::exit(101),
    })
}

/// Encloses functions that can fail and that compiled code calls. The result
/// has no meaning after an error.
fn guard<T>(run: impl FnOnce() -> T) -> T {
    catch(run).unwrap_or_else(|_| unsafe { std::mem::zeroed() })
}

/// Must follow calls of compiled code.
unsafe fn check_raised() {
    if !py_raised.is_null() {
        resume_unwind(Raised);
    }
}

/// The upper bits of a line are the number of its file, see `error.rs`.
const LINE_BITS: u32 = 20;
const LIBRARY_FILES: i64 = 2048;
/// The names of imported files.
static FILE_NAMES: Single<Vec<(i64, String)>> = Single(std::cell::UnsafeCell::new(Vec::new()));
/// Where the program last called a library module.
static LIBRARY_CALL: Single<i64> = Single(std::cell::UnsafeCell::new(0));

#[no_mangle]
pub unsafe extern "C" fn py_file_name(number: i64, name: *const PyStr) {
    (*FILE_NAMES.0.get()).push((number, text(name).to_string()));
}

#[no_mangle]
pub unsafe extern "C" fn py_library_call(line: i64) {
    *LIBRARY_CALL.0.get() = line;
}

/// Errors in a library module are reported where the program called it.
fn real_line(line: i64) -> i64 {
    if line >> LINE_BITS >= LIBRARY_FILES { unsafe { *LIBRARY_CALL.0.get() } } else { line }
}

fn located(line: i64, message: &str) -> String {
    if line <= 0 {
        return message.to_string();
    }
    let (file, line) = (line >> LINE_BITS, line & ((1 << LINE_BITS) - 1));
    match unsafe { &*FILE_NAMES.0.get() }.iter().find(|(number, _)| *number == file) {
        Some((_, name)) => format!("{name}, line {line}: {message}"),
        None => format!("line {line}: {message}"),
    }
}

/// The type of an exception, as an object of the class `class`.
#[no_mangle]
pub unsafe extern "C" fn py_exception_type(exception: *const PyObject, class: i64) -> *mut PyObject {
    let name = class_name(exception);
    // The class for types is the last one that is not from the program.
    let full = full_name(exception, class as usize);
    let result = py_object_new(class);
    *attributes(result).add(TYPE_NAME) = new_str(name) as u64;
    *attributes(result).add(TYPE_TEXT) = new_str(&format!("<class '{full}'>")) as u64;
    result
}

#[no_mangle]
pub unsafe extern "C" fn py_object_type_name(object: *const PyObject) -> *const PyStr {
    new_str(class_name(object))
}

fn overflow<T>(line: i64) -> T {
    raise(line, "OverflowError: Python int too large to convert to C ssize_t")
}

#[no_mangle]
pub extern "C" fn py_overflow(line: i64) {
    overflow(line)
}

#[no_mangle]
pub unsafe extern "C" fn py_unbound(name: *const PyStr, is_local: u8, line: i64) {
    // Attributes of functions are variables, too.
    if let Some((attribute, _)) = text(name).strip_prefix("attribute ").and_then(|rest| rest.split_once(" of ")) {
        return raise(line, &format!("AttributeError: 'function' object has no attribute '{attribute}'"));
    }
    let error = if is_local != 0 { "UnboundLocalError" } else { "NameError" };
    raise(line, &format!("{error}: '{}' is used before it is assigned", text(name)))
}

#[no_mangle]
pub extern "C" fn py_recursion() {
    // A generator can be resumed with an exception.
    unsafe { py_object_release(py_take_raised()) };
    raise(0, "RecursionError: maximum recursion depth exceeded")
}

// ---- Strings ----

/// The header of a string; `capacity` bytes of storage follow it, of which the
/// first `len` hold UTF-8. Must match `codegen::compile`.
///
/// Strings are reference counted. Runtime functions borrow their arguments
/// unless noted otherwise, and hand ownership of their result to the caller.
#[repr(C)]
pub struct PyStr {
    /// The number of owners, or [`IMMORTAL`] for literals, which live in
    /// read-only memory. The program has one thread, so no atomics are needed.
    refs: i64,
    len: usize,
    /// For literals, the hash.
    capacity: usize,
    /// The number of characters. Equal to `len` if the text is all ASCII, which
    /// makes indexing fast.
    chars: usize,
}

const IMMORTAL: i64 = -1;
/// Marks a freed string in checked builds.
#[cfg(natrix_check)]
const DEAD: i64 = i64::MIN;
const HEADER: usize = size_of::<PyStr>();

unsafe fn bytes(s: *const PyStr) -> *mut u8 {
    s.add(1) as *mut u8
}

unsafe fn text<'a>(s: *const PyStr) -> &'a str {
    check_alive(s);
    std::str::from_utf8_unchecked(std::slice::from_raw_parts(bytes(s), (*s).len))
}

/// Allocation of string storage. Small blocks are kept for reuse in one free
/// list per size, because programs make and drop short strings all the time.
mod heap {
    use super::*;
    use std::alloc::{alloc, dealloc, handle_alloc_error, realloc, Layout};
    use std::cell::UnsafeCell;

    /// Small blocks come in multiples of this size.
    const STEP: usize = 16;
    const CLASSES: usize = 32;

    /// The first free block of each size; each block starts with the next one.
    struct FreeLists(UnsafeCell<[*mut PyStr; CLASSES + 1]>);
    // Only the thread that runs the program uses strings.
    unsafe impl Sync for FreeLists {}
    static FREE: FreeLists = FreeLists(UnsafeCell::new([std::ptr::null_mut(); CLASSES + 1]));

    fn layout(capacity: usize) -> Layout {
        match capacity.checked_add(HEADER).and_then(|size| Layout::from_size_align(size, 8).ok()) {
            Some(layout) => layout,
            None => fatal("MemoryError: string is too long"),
        }
    }

    /// Allocates a multiple of [`STEP`] bytes, uninitialized.
    pub fn allocate_block(size: usize) -> *mut u8 {
        let class = size / STEP;
        unsafe {
            if class <= CLASSES {
                let head = &mut (*FREE.0.get())[class];
                let block = *head;
                if !block.is_null() {
                    *head = *(block as *mut *mut PyStr);
                    return block as *mut u8;
                }
            }
            let layout = Layout::from_size_align_unchecked(size, 8);
            let block = alloc(layout);
            if block.is_null() {
                handle_alloc_error(layout);
            }
            block
        }
    }

    #[cfg(not(natrix_check))]
    pub unsafe fn free_block(block: *mut u8, size: usize) {
        let class = size / STEP;
        if class <= CLASSES {
            let head = &mut (*FREE.0.get())[class];
            *(block as *mut *mut PyStr) = *head;
            *head = block as *mut PyStr;
        } else {
            dealloc(block, Layout::from_size_align_unchecked(size, 8));
        }
    }

    /// Returns an empty string with one owner and at least `capacity` bytes.
    pub fn allocate(capacity: usize) -> *mut PyStr {
        // Rounding up makes the block fit its size class exactly.
        let size = layout(capacity).size().next_multiple_of(STEP);
        unsafe {
            let block = allocate_block(size) as *mut PyStr;
            block.write(PyStr { refs: 1, len: 0, capacity: size - HEADER, chars: 0 });
            #[cfg(natrix_check)]
            LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            block
        }
    }

    /// Grows a string that has one owner. The old pointer becomes invalid.
    pub unsafe fn grow(s: *mut PyStr, capacity: usize) -> *mut PyStr {
        let old = layout((*s).capacity);
        // Checked builds always move, to expose stale pointers.
        if old.size() <= STEP * CLASSES || cfg!(natrix_check) {
            let new = allocate(capacity);
            std::ptr::copy_nonoverlapping(bytes(s), bytes(new), (*s).len);
            (*new).len = (*s).len;
            (*new).chars = (*s).chars;
            free(s);
            return new;
        }
        forget_positions(s);
        let new = realloc(s as *mut u8, old, layout(capacity).size()) as *mut PyStr;
        if new.is_null() {
            handle_alloc_error(layout(capacity));
        }
        (*new).capacity = capacity;
        new
    }

    #[cfg(not(natrix_check))]
    pub unsafe fn free(s: *mut PyStr) {
        forget_positions(s);
        free_block(s as *mut u8, layout((*s).capacity).size());
    }

    /// Checked builds keep freed strings, marked as dead, so that any later
    /// use is noticed.
    #[cfg(natrix_check)]
    pub unsafe fn free(s: *mut PyStr) {
        let _ = dealloc as unsafe fn(*mut u8, Layout);
        forget_positions(s);
        (*s).refs = DEAD;
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(natrix_check)]
static LIVE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

#[cfg(natrix_check)]
fn check_leaks() {
    let live = LIVE.load(std::sync::atomic::Ordering::Relaxed);
    if live != 0 {
        fatal(&format!("reference counting bug: {live} object(s) leaked"));
    }
}

#[cfg(not(natrix_check))]
fn check_leaks() {}

/// Works for all objects, since each starts with its reference count.
unsafe fn check_alive<T>(_object: *const T) {
    #[cfg(natrix_check)]
    if matches!(*(_object as *const i64), DEAD | 0) {
        fatal("reference counting bug: a freed object was used");
    }
}

/// Adds an owner to a string or list.
#[no_mangle]
pub unsafe extern "C" fn py_retain(s: *mut PyStr) {
    check_alive(s);
    if (*s).refs != IMMORTAL {
        (*s).refs += 1;
    }
}

/// Like [`py_retain`], for a value that may be None.
#[no_mangle]
pub unsafe extern "C" fn py_retain_or_none(s: *mut PyStr) {
    if !s.is_null() {
        py_retain(s);
    }
}

/// Raises an error that is known when compiling.
#[no_mangle]
pub unsafe extern "C" fn py_fail(message: *const PyStr, line: i64) {
    raise(line, text(message))
}

/// Removes an owner. Null stands for a variable that was never assigned.
#[no_mangle]
pub unsafe extern "C" fn py_release(s: *mut PyStr) {
    if s.is_null() {
        return;
    }
    check_alive(s);
    if (*s).refs == IMMORTAL {
        return;
    }
    (*s).refs -= 1;
    if (*s).refs == 0 {
        heap::free(s);
    }
}

/// Appends text of `chars` characters for which there must be room.
unsafe fn push(s: *mut PyStr, text: &str, chars: usize) {
    debug_assert!((*s).len + text.len() <= (*s).capacity);
    std::ptr::copy_nonoverlapping(text.as_ptr(), bytes(s).add((*s).len), text.len());
    (*s).len += text.len();
    (*s).chars += chars;
}

/// For texts such as numbers, in which each byte is a character.
fn new_ascii(text: &str) -> *const PyStr {
    let s = heap::allocate(text.len());
    unsafe { push(s, text, text.len()) };
    s
}

fn new_str(text: &str) -> *const PyStr {
    let s = heap::allocate(text.len());
    unsafe { push(s, text, text.chars().count()) };
    s
}

#[no_mangle]
pub extern "C" fn py_str_buffer(capacity: i64) -> *const PyStr {
    heap::allocate(capacity as usize)
}

#[no_mangle]
pub unsafe extern "C" fn py_str_repr(s: *const PyStr) -> *const PyStr {
    let mut out = String::new();
    str_repr(text(s), &mut out);
    new_str(&out)
}

/// Concatenates. Takes ownership of `a` and extends it in place if nobody else
/// owns it, so that building a string piece by piece takes linear time.
#[no_mangle]
pub unsafe extern "C" fn py_str_append(a: *mut PyStr, b: *const PyStr) -> *const PyStr {
    let (left, right) = (text(a), text(b));
    let (left_chars, right_chars) = ((*a).chars, (*b).chars);
    // Neither length can exceed isize::MAX, so this cannot overflow.
    let len = left.len() + right.len();
    if (*a).refs == 1 {
        let mut target = a;
        if len > (*a).capacity {
            target = heap::grow(a, len.max((*a).capacity.saturating_mul(2)));
        }
        push(target, right, right_chars);
        return target;
    }
    let result = heap::allocate(len);
    push(result, left, left_chars);
    push(result, right, right_chars);
    py_release(a);
    result
}

/// Appends an integer to a string that has one owner, and takes ownership.
#[no_mangle]
pub unsafe extern "C" fn py_str_append_int(s: *mut PyStr, n: i64) -> *const PyStr {
    check_alive(s);
    let mut buffer = [0; 20];
    let digits = int_repr(n, &mut buffer);
    let len = (*s).len + digits.len();
    let target = if len > (*s).capacity { heap::grow(s, len.saturating_mul(2)) } else { s };
    push(target, digits, digits.len());
    target
}

#[no_mangle]
pub unsafe extern "C" fn py_str_repeat(s: *const PyStr, count: i64, line: i64) -> *const PyStr {
    let text = text(s);
    let count = if text.is_empty() { 0 } else { repetitions(count) };
    guard(|| {
        let len = text.len().checked_mul(count).filter(|len| *len <= isize::MAX as usize);
        let len = len.unwrap_or_else(|| fail(line, "OverflowError: repeated string is too long"));
        check_room(len, line);
        let result = heap::allocate(len);
        for _ in 0..count {
            push(result, text, (*s).chars);
        }
        result
    })
}

/// How often to repeat something. In a browser, a number can be too large even for that.
fn repetitions(count: i64) -> usize {
    usize::try_from(count.max(0)).unwrap_or(usize::MAX)
}

/// Fails if so much memory is not available. Asking is only worth it for a lot of memory.
fn check_room(size: usize, line: i64) {
    if size > 1 << 24 && Vec::<u8>::new().try_reserve_exact(size).is_err() {
        fail(line, "MemoryError");
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_str_len(s: *const PyStr) -> i64 {
    check_alive(s);
    (*s).chars as i64
}

#[no_mangle]
pub unsafe extern "C" fn py_str_truthy(s: *const PyStr) -> u8 {
    !text(s).is_empty() as u8
}

#[no_mangle]
pub unsafe extern "C" fn py_str_compare(a: *const PyStr, b: *const PyStr) -> i64 {
    // UTF-8 byte order is code point order, which is what Python uses.
    text(a).cmp(text(b)) as i64
}

/// Formats an integer into `buffer`, which fits even the longest one.
fn int_repr(n: i64, buffer: &mut [u8; 20]) -> &str {
    let mut rest = n.unsigned_abs();
    let mut start = buffer.len();
    loop {
        start -= 1;
        buffer[start] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if n < 0 {
        start -= 1;
        buffer[start] = b'-';
    }
    std::str::from_utf8(&buffer[start..]).unwrap()
}

#[no_mangle]
pub extern "C" fn py_int_to_str(n: i64) -> *const PyStr {
    new_ascii(int_repr(n, &mut [0; 20]))
}

#[no_mangle]
pub extern "C" fn py_float_to_str(n: f64) -> *const PyStr {
    new_ascii(float_repr(n, &mut [0; 32]))
}

#[no_mangle]
pub extern "C" fn py_bool_to_str(b: u8) -> *const PyStr {
    new_str(bool_repr(b))
}

fn bool_repr(b: u8) -> &'static str {
    if b != 0 { "True" } else { "False" }
}

/// Text on the stack that numbers are written to.
struct NumberText {
    bytes: [u8; 32],
    len: usize,
}

impl std::fmt::Write for NumberText {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let end = self.len + text.len();
        self.bytes.get_mut(self.len..end).ok_or(std::fmt::Error)?.copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// The digits of a positive number without the point, and the exponent of the first.
fn shortest_digits(n: f64, digits: &mut [u8; 20]) -> (usize, i32) {
    use std::fmt::Write;
    let read = |text: &[u8], digits: &mut [u8; 20]| {
        let (mut count, mut at) = (0, 0);
        while text[at] != b'e' {
            if text[at] != b'.' {
                digits[count] = text[at];
                count += 1;
            }
            at += 1;
        }
        let negative = text[at + 1] == b'-';
        let size = text[at + 1 + negative as usize..].iter().fold(0, |sum, digit| sum * 10 + (digit - b'0') as i32);
        (count, if negative { -size } else { size })
    };
    let mut text = NumberText { bytes: [0; 32], len: 0 };
    write!(text, "{n:e}").expect("fits");
    let (count, exponent) = read(&text.bytes[..text.len], digits);
    // Rust and Python agree on how many digits are needed. When two such decimals
    // are equally close, Python takes the even one, which is also how Rust rounds
    // to a given precision. The number is then an odd multiple of half of the last
    // place, 10 ** place / 2, and so it has exactly `place - 1` factors of two.
    let place = exponent - (count as i32 - 1);
    let bits = n.to_bits();
    let (power, fraction) = ((bits >> 52) as i32, bits & ((1 << 52) - 1));
    let twos = match power {
        0 => fraction.trailing_zeros() as i32 - 1074,
        _ => (fraction | 1 << 52).trailing_zeros() as i32 + power - 1075,
    };
    if twos == place - 1 {
        let even = format!("{n:.*e}", count - 1);
        if even.parse() == Ok(n) {
            return read(even.as_bytes(), digits);
        }
    }
    (count, exponent)
}

/// Formats like Python's `repr`: the shortest digits that round-trip, with an
/// exponent when it is below -4 or at least 16.
fn float_repr(n: f64, buffer: &mut [u8; 32]) -> &str {
    if n.is_nan() {
        return "nan";
    }
    if n.is_infinite() {
        return if n > 0.0 { "inf" } else { "-inf" };
    }
    let mut len = 0;
    let mut put = |bytes: &[u8]| {
        buffer[len..len + bytes.len()].copy_from_slice(bytes);
        len += bytes.len();
    };
    if n.is_sign_negative() {
        put(b"-");
    }
    let size = n.abs();
    if size < 1e15 && size == size as i64 as f64 {
        put(int_repr(size as i64, &mut [0; 20]).as_bytes());
        put(b".0");
    } else {
        let mut digits = [0; 20];
        let (count, exponent) = shortest_digits(size, &mut digits);
        let digits = &digits[..count];
        if !(-4..16).contains(&exponent) {
            put(&digits[..1]);
            if count > 1 {
                put(b".");
                put(&digits[1..]);
            }
            put(if exponent < 0 { b"e-" } else { b"e+" });
            if exponent.abs() < 10 {
                put(b"0");
            }
            put(int_repr(exponent.abs() as i64, &mut [0; 20]).as_bytes());
        } else if exponent < 0 {
            put(&b"0.000"[..(1 - exponent) as usize]);
            put(digits);
        } else {
            let whole = exponent as usize + 1;
            put(&digits[..whole.min(count)]);
            put(&b"0000000000000000"[..whole.saturating_sub(count)]);
            put(b".");
            put(if count > whole { &digits[whole..] } else { b"0" });
        }
    }
    std::str::from_utf8(&buffer[..len]).unwrap()
}

/// `n` with a few decimals, rounded as Python does it: exactly, and halves to even.
/// For numbers whose digits fit in an integer.
fn fixed_digits(n: f64, decimals: usize) -> Option<i64> {
    let bits = n.to_bits();
    // The number is `fraction` / 2 ** `shift`.
    let shift = 1075 - (bits >> 52) as i32;
    if !(1..=120).contains(&shift) {
        return None;
    }
    let fraction = bits & ((1 << 52) - 1) | 1 << 52;
    if decimals > 10 {
        return None;
    }
    let scaled = fraction as u128 * 10u64.pow(decimals as u32) as u128;
    let digits = i64::try_from(scaled >> shift).ok().filter(|digits| *digits < i64::MAX)?;
    let (rest, half) = (scaled & ((1 << shift) - 1), 1 << (shift - 1));
    Some(digits + (rest > half || rest == half && digits & 1 == 1) as i64)
}

#[no_mangle]
pub extern "C" fn py_print_int(n: i64) {
    write(int_repr(n, &mut [0; 20]));
}

#[no_mangle]
pub extern "C" fn py_print_float(n: f64) {
    write(float_repr(n, &mut [0; 32]));
}

#[no_mangle]
pub extern "C" fn py_print_bool(b: u8) {
    write(bool_repr(b));
}

#[no_mangle]
pub unsafe extern "C" fn py_print_str(s: *const PyStr) {
    write(text(s));
}

#[no_mangle]
pub unsafe extern "C" fn py_str_contains(s: *const PyStr, part: *const PyStr) -> u8 {
    text(s).contains(text(part)) as u8
}

/// The strings of one ASCII character, which are needed so often that they
/// exist in advance. Never written to, because they are immortal.
#[repr(C)]
struct AsciiChar {
    header: PyStr,
    text: [u8; 8],
}

static ASCII: [AsciiChar; 128] = {
    const EMPTY: AsciiChar = AsciiChar { header: PyStr { refs: IMMORTAL, len: 1, capacity: 1, chars: 1 }, text: [0; 8] };
    let mut table = [EMPTY; 128];
    let mut i = 0;
    while i < 128 {
        table[i].text[0] = i as u8;
        i += 1;
    }
    table
};

fn char_str(c: char) -> *const PyStr {
    match ASCII.get(c as usize) {
        Some(ascii) => ascii as *const AsciiChar as *const PyStr,
        None => new_str(c.encode_utf8(&mut [0; 4])),
    }
}

/// The character at a byte offset.
#[no_mangle]
pub unsafe extern "C" fn py_str_char(s: *const PyStr, offset: i64) -> *const PyStr {
    char_str(text(s)[offset as usize..].chars().next().unwrap())
}

#[no_mangle]
pub unsafe extern "C" fn py_str_index(s: *const PyStr, index: i64, line: i64) -> *const PyStr {
    let (text, chars) = (text(s), (*s).chars);
    let index = if index < 0 { index + chars as i64 } else { index };
    if !(0..chars as i64).contains(&index) {
        return raise(line, "IndexError: string index out of range");
    }
    let index = index as usize;
    let ascii = chars == text.len();
    char_str(if ascii { text.as_bytes()[index] as char } else { text[char_offset(s, index)..].chars().next().unwrap() })
}

/// Where characters begin in the texts that were read by index last. Characters take one
/// to four bytes, so finding one means counting from the start, except in ASCII texts.
struct Positions {
    /// Only for comparing. `forget_positions` clears it when the text is freed or moves.
    text: *const PyStr,
    /// The offset of every [`Positions::STEP`]th character.
    offsets: Vec<usize>,
}

impl Positions {
    const STEP: usize = 16;
}

/// Four, because programs that compare texts read several in turns.
struct LastTexts(std::cell::UnsafeCell<([Positions; 4], usize)>);
// Only the thread that runs the program uses strings.
unsafe impl Sync for LastTexts {}
static LAST_TEXTS: LastTexts = {
    const NONE: Positions = Positions { text: std::ptr::null(), offsets: Vec::new() };
    LastTexts(std::cell::UnsafeCell::new(([NONE; 4], 0)))
};

/// The byte offset of a character, or the length of the text for the end.
unsafe fn char_offset(s: *const PyStr, index: usize) -> usize {
    let (text, chars) = (text(s), (*s).chars);
    if chars == text.len() {
        return index.min(chars);
    }
    if index >= chars {
        return text.len();
    }
    let walk = |start: usize, count: usize| text[start..].char_indices().nth(count).map_or(text.len(), |(i, _)| start + i);
    if index < 2 * Positions::STEP {
        return walk(0, index);
    }
    let (last, next) = &mut *LAST_TEXTS.0.get();
    let known = last.iter().position(|positions| positions.text == s).unwrap_or_else(|| {
        let oldest = *next;
        *next = (oldest + 1) % last.len();
        last[oldest].text = s;
        last[oldest].offsets.clear();
        oldest
    });
    let offsets = &mut last[known].offsets;
    // A text can only grow at its end, so the offsets found earlier stay right.
    while offsets.len() <= index / Positions::STEP {
        let next = offsets.last().map_or(0, |start| walk(*start, Positions::STEP));
        offsets.push(next);
    }
    walk(offsets[index / Positions::STEP], index % Positions::STEP)
}

/// For a text that is freed or moves.
#[inline(always)]
unsafe fn forget_positions(s: *const PyStr) {
    // Others are never in the table.
    if (*s).chars != (*s).len {
        for positions in &mut (*LAST_TEXTS.0.get()).0 {
            if positions.text == s {
                *positions = Positions { text: std::ptr::null(), offsets: Vec::new() };
            }
        }
    }
}

/// Resolves the bounds of a slice. An empty one may have them in any order.
fn slice_bounds(lower: i64, upper: i64, len: usize) -> std::ops::Range<usize> {
    let clamp = |i: i64| (if i < 0 { i + len as i64 } else { i }).clamp(0, len as i64) as usize;
    let (lower, upper) = (clamp(lower), clamp(upper));
    lower..upper.max(lower)
}

#[no_mangle]
pub unsafe extern "C" fn py_str_slice(s: *const PyStr, lower: i64, upper: i64) -> *const PyStr {
    let chars = (*s).chars;
    let range = slice_bounds(lower, upper, chars);
    // This is a text of ASCII, or bytes.
    if chars == (*s).len {
        return new_bytes(&raw(s)[range]);
    }
    let text = text(s);
    new_str(&text[char_offset(s, range.start)..char_offset(s, range.end)])
}

/// The positions that a slice with a step takes. `omitted` tells which bounds
/// are missing: 1 for the lower one plus 2 for the upper one.
fn slice_steps(lower: i64, upper: i64, step: i64, omitted: i64, len: usize, line: i64) -> impl Iterator<Item = usize> {
    if step == 0 {
        fail(line, "ValueError: slice step cannot be zero");
    }
    let (len, step) = (len as i128, step as i128);
    // Going backwards, the bounds are one place further to the left.
    let (first, last) = if step > 0 { (0, len) } else { (-1, len - 1) };
    let resolve = |bound: i64| {
        let bound = bound as i128;
        (if bound < 0 { bound + len } else { bound }).clamp(first, last)
    };
    let (start, end) = if step > 0 { (first, last) } else { (last, first) };
    let start = if omitted & 1 != 0 { start } else { resolve(lower) };
    let end = if omitted & 2 != 0 { end } else { resolve(upper) };
    let inside = move |at: &i128| if step > 0 { *at < end } else { *at > end };
    std::iter::successors(Some(start), move |at| Some(at + step)).take_while(inside).map(|at| at as usize)
}

#[no_mangle]
pub unsafe extern "C" fn py_str_slice_step(
    s: *const PyStr, lower: i64, upper: i64, step: i64, omitted: i64, line: i64,
) -> *const PyStr {
    guard(|| {
        let (text, chars) = (text(s), (*s).chars);
        let steps = slice_steps(lower, upper, step, omitted, chars, line);
        if chars == text.len() {
            let bytes = text.as_bytes();
            return new_str(&steps.map(|at| bytes[at] as char).collect::<String>());
        }
        let all: Vec<char> = text.chars().collect();
        new_str(&steps.map(|at| all[at]).collect::<String>())
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_str_upper(s: *const PyStr) -> *const PyStr {
    let text = text(s);
    if text.is_ascii() {
        return new_str(&text.to_ascii_uppercase());
    }
    new_str(&change_case(text, 0x20, |_, c, out| push_upper(c, out)))
}

#[no_mangle]
pub unsafe extern "C" fn py_str_lower(s: *const PyStr) -> *const PyStr {
    let text = text(s);
    if text.is_ascii() {
        return new_str(&text.to_ascii_lowercase());
    }
    new_str(&change_case(text, 0, |i, c, out| push_lower(text, i, c, out)))
}

/// Changes the case of a text. Letters that Latin and Cyrillic texts have, and ASCII, change
/// here, at the same place and with the same size. `other` appends all others, each with its
/// offset. `from` is 0x20 to get capitals, and otherwise 0.
fn change_case(text: &str, from: u32, mut other: impl FnMut(usize, char, &mut String)) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(bytes.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte < 0x80 {
            // SAFETY: an ASCII character stays one.
            unsafe { out.as_mut_vec() }.push(if (byte ^ from as u8 ^ 0x20).wrapping_sub(0x61) < 26 { byte ^ 0x20 } else { byte });
            i += 1;
            continue;
        }
        if matches!(byte, 0xc3 | 0xd0 | 0xd1) {
            let code = (byte as u32 & 31) << 6 | (bytes[i + 1] as u32 & 63);
            let found = match code {
                // ÷ and × are no letters, and ß and ÿ have no capital nearby.
                0xd7 | 0xf7 => Some(code),
                0xdf | 0xff if from != 0 => None,
                0xc0..=0xff => Some(code & !0x20 | (from ^ 0x20)),
                // А to я, and then the other letters of Slavic languages.
                0x410..=0x44f => Some(0x410 + ((code - 0x410) & 0x1f) + (from ^ 0x20)),
                0x400..=0x40f => Some(if from != 0 { code } else { code + 0x50 }),
                0x450..=0x45f => Some(if from != 0 { code - 0x50 } else { code }),
                _ => None,
            };
            // `ß` is in lower case already, and one bit away from `ÿ`.
            let found = if code == 0xdf && from == 0 { Some(code) } else { found };
            if let Some(code) = found {
                // SAFETY: these are the two bytes of a character below 0x800.
                unsafe { out.as_mut_vec() }.extend_from_slice(&[0xc0 | (code >> 6) as u8, 0x80 | (code & 63) as u8]);
                i += 2;
                continue;
            }
        }
        let c = text[i..].chars().next().expect("there are more bytes");
        other(i, c, &mut out);
        i += c.len_utf8();
    }
    out
}

/// What Python regards as white space, which is slightly more than Rust does.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

#[no_mangle]
pub unsafe extern "C" fn py_str_strip(s: *const PyStr, sides: i64) -> *const PyStr {
    let mut text = text(s);
    if sides & 1 != 0 {
        text = text.trim_start_matches(is_space);
    }
    if sides & 2 != 0 {
        text = text.trim_end_matches(is_space);
    }
    new_str(text)
}

fn str_list<'a>(parts: impl Iterator<Item = &'a str>) -> *mut PyList {
    new_list(KIND_STR, parts.map(|part| new_str(part) as u64).collect())
}

/// Splits at white space, at most `most` times unless it is negative.
#[no_mangle]
pub unsafe extern "C" fn py_str_split(s: *const PyStr, most: i64, from_right: u8) -> *mut PyList {
    let mut rest = text(s);
    if most < 0 {
        if (*s).chars == rest.len() {
            let space = |byte: &u8| matches!(byte, b' ' | b'\t'..=b'\r' | 0x1c..=0x1f);
            let parts = rest.as_bytes().split(space).filter(|part| !part.is_empty());
            return new_list(KIND_STR, parts.map(|part| new_ascii(std::str::from_utf8_unchecked(part)) as u64).collect());
        }
        return str_list(rest.split(is_space).filter(|part| !part.is_empty()));
    }
    let mut parts = Vec::new();
    loop {
        rest = if from_right != 0 { rest.trim_end_matches(is_space) } else { rest.trim_start_matches(is_space) };
        if rest.is_empty() {
            break;
        }
        let split = if parts.len() as i64 == most {
            None
        } else if from_right != 0 {
            rest.rsplit_once(is_space)
        } else {
            rest.split_once(is_space).map(|(part, rest)| (rest, part))
        };
        let (next, part) = split.unwrap_or(("", rest));
        parts.push(part);
        rest = next;
    }
    if from_right != 0 {
        parts.reverse();
    }
    str_list(parts.into_iter())
}

#[no_mangle]
pub unsafe extern "C" fn py_str_split_on(
    s: *const PyStr, separator: *const PyStr, most: i64, from_right: u8, line: i64,
) -> *mut PyList {
    guard(|| {
        let (text, separator) = (text(s), text(separator));
        if separator.is_empty() {
            fail(line, "ValueError: empty separator");
        }
        let parts = usize::try_from(most).map_or(usize::MAX, |most| most.saturating_add(1));
        if from_right == 0 {
            return str_list(text.splitn(parts, separator));
        }
        let mut parts: Vec<&str> = text.rsplitn(parts, separator).collect();
        parts.reverse();
        str_list(parts.into_iter())
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_str_lines(s: *const PyStr, keep_ends: u8) -> *mut PyList {
    let mut rest = text(s);
    let mut lines = Vec::new();
    while !rest.is_empty() {
        let is_end = |c| matches!(c, '\n'..='\r' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        let len = rest.find(is_end).unwrap_or(rest.len());
        let end = if rest[len..].starts_with("\r\n") { 2 } else { rest[len..].chars().next().map_or(0, char::len_utf8) };
        lines.push(&rest[..if keep_ends != 0 { len + end } else { len }]);
        rest = &rest[len + end..];
    }
    str_list(lines.into_iter())
}

/// Returns a tuple of what is before the separator, the separator, and the rest.
#[no_mangle]
pub unsafe extern "C" fn py_str_partition(
    s: *const PyStr, separator: *const PyStr, from_right: u8, line: i64,
) -> *mut PyTuple {
    guard(|| {
        let (whole, separator) = (text(s), text(separator));
        if separator.is_empty() {
            fail(line, "ValueError: empty separator");
        }
        let found = if from_right != 0 { whole.rsplit_once(separator) } else { whole.split_once(separator) };
        let parts = match found {
            Some((before, after)) => [before, separator, after],
            None if from_right != 0 => ["", "", whole],
            None => [whole, "", ""],
        };
        let tuple = new_tuple([KIND_STR as u8; 3].as_ptr(), 3);
        for (i, part) in parts.into_iter().enumerate() {
            *(tuple.add(1) as *mut u64).add(i) = new_str(part) as u64;
        }
        tuple
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_str_join(separator: *const PyStr, parts: *const PyList, line: i64) -> *const PyStr {
    let between = text(separator);
    let parts = items(parts);
    if let Some(i) = parts.iter().position(|part| *part == 0) {
        return raise(line, &format!("TypeError: sequence item {i}: expected str instance, NoneType found"));
    }
    let size: usize = parts.iter().map(|part| text(*part as *const PyStr).len() + between.len()).sum();
    let result = heap::allocate(size);
    // Most separators are a single byte, which takes no call to copy.
    let single = if let [byte] = between.as_bytes() { Some(*byte) } else { None };
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            if let Some(byte) = single {
                *bytes(result).add((*result).len) = byte;
                (*result).len += 1;
                (*result).chars += 1;
            } else {
                push(result, between, (*separator).chars);
            }
        }
        let part = *part as *const PyStr;
        push(result, text(part), (*part).chars);
    }
    result
}

#[no_mangle]
pub unsafe extern "C" fn py_str_replace(
    s: *const PyStr, old: *const PyStr, new: *const PyStr, most: i64,
) -> *const PyStr {
    let (s, old, new) = (text(s), text(old), text(new));
    new_str(&usize::try_from(most).map_or_else(|_| s.replace(old, new), |most| s.replacen(old, new, most)))
}

#[no_mangle]
pub unsafe extern "C" fn py_str_remove(s: *const PyStr, part: *const PyStr, suffix: u8) -> *const PyStr {
    let (s, part) = (text(s), text(part));
    let rest = if suffix != 0 { s.strip_suffix(part) } else { s.strip_prefix(part) };
    new_str(rest.unwrap_or(s))
}

#[no_mangle]
pub unsafe extern "C" fn py_str_starts_with(s: *const PyStr, part: *const PyStr) -> u8 {
    text(s).starts_with(text(part)) as u8
}

#[no_mangle]
pub unsafe extern "C" fn py_str_ends_with(s: *const PyStr, part: *const PyStr) -> u8 {
    text(s).ends_with(text(part)) as u8
}

/// The characters from `start` to `end`, and the position of the first one.
/// `None` if the start is behind the end, where not even "" can be found.
unsafe fn char_range<'a>(s: *const PyStr, start: i64, end: i64) -> Option<(usize, &'a str)> {
    let (text, chars) = (text(s), (*s).chars as i64);
    let resolve = |bound: i64| (if bound < 0 { bound + chars } else { bound }).max(0);
    let (start, end) = (resolve(start), resolve(end).min(chars));
    if start > end {
        return None;
    }
    let (start, end) = (start as usize, end as usize);
    if text.len() == chars as usize {
        return Some((start, &text[start..end]));
    }
    let offset = |at: usize| text.char_indices().nth(at).map_or(text.len(), |(i, _)| i);
    Some((start, &text[offset(start)..offset(end)]))
}

/// `mode` is 1 to start on the right, plus 2 to fail if nothing is found.
#[no_mangle]
pub unsafe extern "C" fn py_str_find(
    s: *const PyStr, part: *const PyStr, start: i64, end: i64, mode: i64, line: i64,
) -> i64 {
    guard(|| {
        let part = text(part);
        let found = char_range(s, start, end).and_then(|(first, text)| {
            let offset = if mode & 1 != 0 { text.rfind(part) } else { text.find(part) }?;
            Some((first + text[..offset].chars().count()) as i64)
        });
        if found.is_none() && mode & 2 != 0 {
            fail(line, if mode & 4 != 0 { "ValueError: subsection not found" } else { "ValueError: substring not found" });
        }
        found.unwrap_or(-1)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_str_count(s: *const PyStr, part: *const PyStr, start: i64, end: i64) -> i64 {
    char_range(s, start, end).map_or(0, |(_, range)| range.matches(text(part)).count() as i64)
}

#[no_mangle]
pub unsafe extern "C" fn py_str_strip_of(s: *const PyStr, chars: *const PyStr, sides: i64) -> *const PyStr {
    let (mut s, chars) = (text(s), text(chars));
    if sides & 1 != 0 {
        s = s.trim_start_matches(|c| chars.contains(c));
    }
    if sides & 2 != 0 {
        s = s.trim_end_matches(|c| chars.contains(c));
    }
    new_str(s)
}

/// Pads on the sides given by `sides`: 1 for the left, 2 for the right, 3 for both.
#[no_mangle]
pub unsafe extern "C" fn py_str_pad(
    s: *const PyStr, width: i64, fill: *const PyStr, sides: i64, line: i64,
) -> *const PyStr {
    guard(|| {
        if (*fill).chars != 1 {
            fail(line, "TypeError: The fill character must be exactly one character long");
        }
        let missing = width.saturating_sub((*s).chars as i64).max(0);
        let left = match sides {
            1 => missing,
            2 => 0,
            // Python's way of rounding.
            _ => missing / 2 + (missing & width & 1),
        };
        pad(text(s), text(fill), left as usize, (missing - left) as usize)
    })
}

fn pad(s: &str, fill: &str, left: usize, right: usize) -> *const PyStr {
    let result = heap::allocate(fill.len().saturating_mul(left + right).saturating_add(s.len()));
    unsafe {
        (0..left).for_each(|_| push(result, fill, 1));
        push(result, s, s.chars().count());
        (0..right).for_each(|_| push(result, fill, 1));
    }
    result
}

#[no_mangle]
pub unsafe extern "C" fn py_str_zeros(s: *const PyStr, width: i64) -> *const PyStr {
    let missing = width.saturating_sub((*s).chars as i64).max(0) as usize;
    let s = text(s);
    let (sign, digits) = s.split_at(s.starts_with(['+', '-']) as usize);
    let result = heap::allocate(s.len().saturating_add(missing));
    push(result, sign, sign.len());
    (0..missing).for_each(|_| push(result, "0", 1));
    push(result, digits, digits.chars().count());
    result
}

/// Whether the library of Rust can know something about a letter that Python does not,
/// because it has a newer version of Unicode. Common alphabets are complete.
fn can_be_newer(c: char) -> bool {
    !matches!(c as u32, 0..=0x17f | 0x370..=0x52f | 0x1e00..=0x1fff)
}

fn is_upper(c: char) -> bool {
    if let Some(lower) = quick_case(c, false) {
        return lower != c;
    }
    c.is_uppercase() && (!can_be_newer(c) || is_printable(c))
}

fn is_lower(c: char) -> bool {
    c.is_lowercase() && (!can_be_newer(c) || is_printable(c)) || c == '\u{295}'
}

fn is_cased(c: char) -> bool {
    if let (Some(lower), Some(upper)) = (quick_case(c, false), quick_case(c, true)) {
        return lower != upper || c == 'ß';
    }
    is_lower(c) || is_upper(c) || is_title(c)
}

/// Two letters in one character, of which only the first is a capital.
fn is_title(c: char) -> bool {
    matches!(c as u32, 0x1c5 | 0x1c8 | 0x1cb | 0x1f2 | 0x1f88..=0x1f8f | 0x1f98..=0x1f9f | 0x1fa8..=0x1faf | 0x1fbc | 0x1fcc | 0x1ffc)
}

/// Whether Rust knows another case of a character, but Python does not, because one of
/// them is newer.
fn is_newer_case(c: char) -> bool {
    can_be_newer(c) && c.to_uppercase().chain(c.to_lowercase()).any(|other| other != c && !(is_printable(c) && is_printable(other)))
}

/// The other case of letters in common alphabets, where it is easy to find. Letters
/// without one stay as they are.
#[inline]
fn quick_case(c: char, upper: bool) -> Option<char> {
    let code = c as u32;
    let other = match code {
        0..=0x7f => return Some(if upper { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }),
        0xc0..=0xd6 | 0xd8..=0xde | 0x410..=0x42f if !upper => code + 32,
        0xe0..=0xf6 | 0xf8..=0xfe | 0x430..=0x44f if upper => code - 32,
        0xc0..=0xde | 0x410..=0x42f if upper => code,
        0xdf..=0xff | 0x430..=0x44f if !upper => code,
        0x4e00..=0x9fff | 0xac00..=0xd7a3 => code,
        _ => return None,
    };
    char::from_u32(other)
}

fn push_upper(c: char, out: &mut String) {
    if let Some(other) = quick_case(c, true) {
        return out.push(other);
    }
    if is_newer_case(c) { out.push(c) } else { out.extend(c.to_uppercase()) }
}

/// Appends a character as it looks at the start of a word: "ß" becomes "Ss".
fn push_title(c: char, out: &mut String) {
    if let Some(other) = quick_case(c, true) {
        return out.push(other);
    }
    if is_newer_case(c) {
        return out.push(c);
    }
    let code = c as u32;
    let special = match code {
        0x1c4..=0x1cc => 0x1c5 + (code - 0x1c4) / 3 * 3,
        0x1f1..=0x1f3 => 0x1f2,
        // Georgian has capitals, but not for this.
        0x10d0..=0x10ff => code,
        0x1f80..=0x1faf => code | 8,
        0x1fb3 | 0x1fc3 | 0x1ff3 => code + 9,
        0x1fbc | 0x1fcc | 0x1ffc => code,
        _ => 0,
    };
    if special != 0 {
        return out.extend(char::from_u32(special));
    }
    if c == 'ŉ' {
        return out.push_str("ʼN");
    }
    let mut upper = c.to_uppercase();
    out.extend(upper.next());
    // The iota below some Greek letters stays there.
    let is_greek = (0x1f00..=0x1fff).contains(&code);
    out.extend(upper.flat_map(char::to_lowercase).map(|c| if is_greek && c == 'ι' { '\u{345}' } else { c }));
}

/// Appends the character at `offset` in lower case. A sigma has another form at
/// the end of a word.
fn push_lower(text: &str, offset: usize, c: char, out: &mut String) {
    if let Some(other) = quick_case(c, false) {
        return out.push(other);
    }
    // Punctuation that can be part of a word.
    let ignored = |c: &char| matches!(c, '\'' | '.' | ':' | '^' | '`' | '\u{b7}' | '\u{2019}');
    let cased = |c: Option<char>| c.is_some_and(is_cased);
    let is_final = || {
        let after = &text[offset + c.len_utf8()..];
        cased(text[..offset].chars().rev().find(|c| !ignored(c))) && !cased(after.chars().find(|c| !ignored(c)))
    };
    if c == 'Σ' && is_final() {
        out.push('ς');
    } else if is_newer_case(c) {
        out.push(c);
    } else {
        out.extend(c.to_lowercase());
    }
}

/// 0 for `title`, 1 for `capitalize`, 2 for `swapcase`.
#[no_mangle]
pub unsafe extern "C" fn py_str_case(s: *const PyStr, which: i64) -> *const PyStr {
    let text = text(s);
    let mut out = String::with_capacity(text.len());
    let mut in_word = false;
    for (i, c) in text.char_indices() {
        let starts = if which == 0 { !in_word } else { i == 0 };
        in_word = is_cased(c);
        match which {
            2 => match quick_case(c, true) {
                Some(upper) if upper != c => out.push(upper),
                _ if is_title(c) => out.push(c),
                _ if !is_upper(c) => push_upper(c, &mut out),
                _ => push_lower(text, i, c, &mut out),
            },
            0 | 1 if starts => push_title(c, &mut out),
            _ => push_lower(text, i, c, &mut out),
        }
    }
    new_str(&out)
}

/// The value of a decimal digit in any script.
fn decimal_value(c: char) -> Option<u32> {
    /// The zeros; the other digits always follow in order.
    const ZEROS: [u32; 67] = [
        0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6, 0xe50, 0xed0, 0xf20,
        0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90, 0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0,
        0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10, 0x104a0, 0x10d30, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0,
        0x11450, 0x114d0, 0x11650, 0x116c0, 0x11730, 0x118e0, 0x11950, 0x11c50, 0x11d50, 0x11da0, 0x11f50, 0x16a60,
        0x16ac0, 0x16b50, 0x1d7ce, 0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e950, 0x1fbf0,
    ];
    if c.is_ascii() {
        return c.to_digit(10);
    }
    let zero = ZEROS.partition_point(|zero| *zero <= c as u32).checked_sub(1)?;
    Some(c as u32 - ZEROS[zero]).filter(|value| *value < 10)
}

/// Digits also include those in circles, superscripts and the like.
fn is_digit(c: char) -> bool {
    decimal_value(c).is_some()
        || matches!(c as u32, 0xb2..=0xb3 | 0xb9 | 0x1369..=0x1371 | 0x19da | 0x2070 | 0x2074..=0x2079 | 0x2080..=0x2089
            | 0x2460..=0x2468 | 0x2474..=0x247c | 0x2488..=0x2490 | 0x24ea | 0x24f5..=0x24fd | 0x24ff | 0x2776..=0x277e
            | 0x2780..=0x2788 | 0x278a..=0x2792 | 0x10a40..=0x10a43 | 0x10e60..=0x10e68 | 0x11052..=0x1105a
            | 0x1f100..=0x1f10a)
}

/// Answers the questions `isdigit`, `isdecimal`, `isnumeric`, `isalpha`,
/// `isalnum`, `isspace`, `isupper`, `islower`, `istitle`, `isascii`,
/// `isidentifier` and `isprintable`.
#[no_mangle]
pub unsafe extern "C" fn py_str_is(s: *const PyStr, which: i64) -> u8 {
    let text = text(s);
    let all = |test: fn(char) -> bool| !text.is_empty() && text.chars().all(test);
    let result = match which {
        0 => all(is_digit),
        1 => all(|c| decimal_value(c).is_some()),
        2 => all(|c| if c.is_ascii() { c.is_ascii_digit() } else { is_in(&NUMERIC, c) }),
        3 => all(|c| if c.is_ascii() { c.is_ascii_alphabetic() } else { is_in(&ALPHABETIC, c) }),
        4 => all(|c| if c.is_ascii() { c.is_ascii_alphanumeric() } else { is_in(&ALPHANUMERIC, c) }),
        5 => all(is_space),
        6 => text.chars().any(is_upper) && !text.chars().any(|c| is_lower(c) || is_title(c)),
        7 => text.chars().any(is_lower) && !text.chars().any(|c| is_upper(c) || is_title(c)),
        8 => {
            let mut after_cased = false;
            let fits = |c: char| {
                let fine = if after_cased { !is_upper(c) && !is_title(c) } else { !is_lower(c) };
                after_cased = is_cased(c);
                fine
            };
            text.chars().all(fits) && text.chars().any(is_cased)
        }
        9 => text.is_ascii(),
        10 => is_identifier(text),
        _ => text.chars().all(is_printable),
    };
    result as u8
}

// ---- Between text and numbers ----

/// Removes the underscores between digits. `None` if there are others.
fn without_underscores(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut after_digit = false;
    while let Some(c) = chars.next() {
        if c == '_' {
            if !after_digit || !chars.peek().is_some_and(char::is_ascii_alphanumeric) {
                return None;
            }
            after_digit = false;
        } else {
            after_digit = c.is_ascii_alphanumeric();
            out.push(c);
        }
    }
    Some(out)
}

/// White space around numbers is ignored, except for the separators from 0x1c to
/// 0x1f. Digits can be of any script.
fn number_text(text: &str) -> String {
    let digit = |c: char| decimal_value(c).map_or(c, |value| (b'0' + value as u8) as char);
    text.trim_matches(char::is_whitespace).chars().map(digit).collect()
}

/// Reads the usual integers of up to 18 digits quickly. `None` says nothing.
fn parse_short_int(text: &str) -> Option<i64> {
    let bytes = text.trim_ascii().as_bytes();
    let (negative, digits) = match bytes {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, bytes),
    };
    if !(1..=18).contains(&digits.len()) || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let size = digits.iter().fold(0, |sum, digit| sum * 10 + (digit - b'0') as i64);
    Some(if negative { -size } else { size })
}

/// Reads an integer. The error is `true` if it is only too large.
fn parse_int(text: &str, mut base: u32) -> Result<i64, bool> {
    if base == 10 {
        if let Some(value) = parse_short_int(text) {
            return Ok(value);
        }
    }
    let text = number_text(text);
    let (negative, mut digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(&text)),
    };
    let prefix = digits.get(..2).map(str::to_ascii_lowercase);
    let prefix = match prefix.as_deref() {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => 0,
    };
    if prefix != 0 && (base == prefix || base == 0) {
        base = prefix;
        digits = &digits[2..];
        digits = digits.strip_prefix('_').unwrap_or(digits);
    }
    let digits = without_underscores(digits).ok_or(false)?;
    if base == 0 {
        if digits.starts_with('0') && digits.contains(|c| c != '0') {
            return Err(false);
        }
        base = 10;
    }
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(base)) {
        return Err(false);
    }
    let sign = if negative { "-" } else { "" };
    i64::from_str_radix(&(sign.to_string() + &digits), base).map_err(|_| true)
}

#[no_mangle]
pub unsafe extern "C" fn py_str_to_int(s: *const PyStr, base: i64, line: i64) -> i64 {
    guard(|| {
        if base != 0 && !(2..=36).contains(&base) {
            fail(line, "ValueError: int() base must be >= 2 and <= 36, or 0");
        }
        parse_int(text(s), base as u32).unwrap_or_else(|too_large| {
            if too_large {
                overflow::<()>(line);
            resume_unwind(Raised);
            }
            let mut message = format!("ValueError: invalid literal for int() with base {base}: ");
            str_repr(text(s), &mut message);
            fail(line, &message)
        })
    })
}

/// The upper half of the bits of a NaN that a program makes with `float("nan")`. In Python
/// that is an object, which containers find although it is not equal to itself. Here each
/// one gets a number of its own in the lower half.
const NAMED_NAN: u64 = 0x7ff8_6e61;

fn is_named_nan(bits: u64) -> bool {
    bits >> 32 & 0x7fff_ffff == NAMED_NAN
}

/// All of them in JSON are the same object.
const JSON_NAN: u64 = NAMED_NAN << 32 | u32::MAX as u64;

fn named_nan(negative: bool) -> f64 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    f64::from_bits((negative as u64) << 63 | NAMED_NAN << 32 | number as u64)
}

/// The value as Python has it, without a number of its own.
fn plain_nan(value: f64) -> f64 {
    let bits = value.to_bits();
    if is_named_nan(bits) { f64::from_bits(bits & 1 << 63 | f64::NAN.to_bits()) } else { value }
}

#[no_mangle]
pub unsafe extern "C" fn py_str_to_float(s: *const PyStr, line: i64) -> f64 {
    guard(|| {
        // Most texts have nothing special, not even `inf` or underscores.
        let plain = text(s).trim_ascii();
        if plain.bytes().all(|c| matches!(c, b'0'..=b'9' | b'.' | b'-' | b'+' | b'e' | b'E')) {
            if let Ok(value) = plain.parse() {
                return value;
            }
        }
        let digits = number_text(text(s));
        // Only digits can have underscores between them, unlike the "e".
        let misplaced = digits.contains('_') && digits.contains(|c: char| c.is_ascii_alphabetic() && !matches!(c, 'e' | 'E'))
            || ["_e", "_E", "e_", "E_"].iter().any(|pair| digits.contains(pair));
        let value = without_underscores(&digits).filter(|_| !misplaced).and_then(|digits| digits.parse().ok());
        value.map(|value: f64| if value.is_nan() { named_nan(value.is_sign_negative()) } else { value }).unwrap_or_else(|| {
            let mut message = "ValueError: could not convert string to float: ".to_string();
            str_repr(text(s), &mut message);
            fail(line, &message)
        })
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_ord(s: *const PyStr, line: i64) -> i64 {
    guard(|| {
        let mut chars = text(s).chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => c as i64,
            _ => fail(line, &format!("TypeError: ord() expected a character, but string of length {} found", (*s).chars)),
        }
    })
}

#[no_mangle]
pub extern "C" fn py_chr(code: i64, line: i64) -> *const PyStr {
    guard(|| {
        match u32::try_from(code).ok().map(char::from_u32) {
            Some(Some(c)) => char_str(c),
            Some(None) if code < 0x110000 => fail(line, "ValueError: chr() of a surrogate is not supported"),
            _ => fail(line, "ValueError: chr() arg not in range(0x110000)"),
        }
    })
}

/// Prints a prompt and reads a line.
#[no_mangle]
pub unsafe extern "C" fn py_input(prompt: *const PyStr, line: i64) -> *const PyStr {
    guard(|| {
        write(text(prompt));
        flush();
        let (file, part) = file_line(0, line);
        let mut bytes = file.buffer[part].to_vec();
        if bytes.is_empty() {
            fail(line, "EOFError: EOF when reading a line");
        }
        if bytes.ends_with(b"\n") {
            bytes.pop();
            if bytes.ends_with(b"\r") {
                bytes.pop();
            }
        }
        new_str(&String::from_utf8_lossy(&bytes))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_str_chars(s: *const PyStr) -> *mut PyList {
    new_list(KIND_STR, text(s).chars().map(|c| char_str(c) as u64).collect())
}

// ---- Values of any type ----

// Types are identified by a "kind" of eight bits. Containers store the kinds of
// their contents. Values are 64 bits each: an int, the bits
// of a float, a bool as 0 or 1, 0 for None, or a pointer. Where a value can also
// be None, that is a null pointer, or one of the special values below.
const KIND_INT: i64 = 0;
const KIND_FLOAT: i64 = 1;
const KIND_BOOL: i64 = 2;
const KIND_STR: i64 = 3;
const KIND_BYTES: i64 = 20;
/// Integers of any size. In a value that `resolve` gives, one that does not fit
/// into 64 bits.
const KIND_BIG: i64 = 21;
const KIND_COMPLEX: i64 = 22;
const KIND_LIST: i64 = 5;
const KIND_DICT: i64 = 6;
const KIND_TUPLE: i64 = 7;
const KIND_OBJECT: i64 = 8;
const KIND_NONE: i64 = 4;
const KIND_INT_OR_NONE: i64 = 16;
const KIND_FLOAT_OR_NONE: i64 = 17;
const KIND_BOOL_OR_NONE: i64 = 18;
const KIND_SET: i64 = 19;
/// The value is a [`PySet`] too.
const KIND_FROZENSET: i64 = 24;
/// A [`PyMixed`], which has a kind of its own. `resolve` never gives it.
const KIND_MIXED: i64 = 23;

/// None among ints, floats and bools. The compiler makes sure that the int is
/// never a number. The float is a NaN that no operation results in.
const NONE_INT: u64 = i64::MIN as u64;
const NONE_FLOAT: u64 = 0x7ff8_6e6f_6e65_0000;
const NONE_BOOL: u64 = 2;

/// The actual kind of a value that may be None, and the value.
#[inline]
fn resolve(kind: i64, value: u64) -> (i64, u64) {
    let (kind, none) = match kind & 255 {
        KIND_INT_OR_NONE => (KIND_INT, NONE_INT),
        KIND_FLOAT_OR_NONE => (KIND_FLOAT, NONE_FLOAT),
        KIND_BOOL_OR_NONE => (KIND_BOOL, NONE_BOOL),
        KIND_STR => (KIND_STR, 0),
        KIND_BYTES => (KIND_BYTES, 0),
        KIND_COMPLEX => (KIND_COMPLEX, 0),
        KIND_BIG if value != 0 => {
            return match unsafe { big_as_int(value) } {
                Some(value) => (KIND_INT, value as u64),
                None => (KIND_BIG, value),
            };
        }
        KIND_BIG => (KIND_BIG, 0),
        KIND_LIST => (KIND_LIST, 0),
        KIND_DICT => (KIND_DICT, 0),
        KIND_TUPLE => (KIND_TUPLE, 0),
        kind @ (KIND_ITEMS..=KIND_TASK | KIND_SET | KIND_FROZENSET) => (kind, 0),
        KIND_MIXED => return unsafe { unmix(value) },
        kind => return (kind, value),
    };
    if value == none { (KIND_NONE, 0) } else { (kind, value) }
}

/// Converts a value to a kind that includes it, such as `KIND_INT_OR_NONE`.
fn convert(from: i64, value: u64, to: i64, line: i64) -> u64 {
    if from & 255 == to & 255 {
        return value;
    }
    if to & 255 == KIND_MIXED {
        return match resolve(from, value) {
            (KIND_NONE, _) => 0,
            // It could be a big integer that is small.
            _ if from & 255 == KIND_BIG => py_mixed_new(KIND_BIG, value) as u64,
            (kind, value) => py_mixed_new(kind, value) as u64,
        };
    }
    match (resolve(from, value), to & 255) {
        ((KIND_NONE, _), KIND_INT_OR_NONE) => NONE_INT,
        ((KIND_NONE, _), KIND_FLOAT_OR_NONE) => NONE_FLOAT,
        ((KIND_NONE, _), KIND_BOOL_OR_NONE) => NONE_BOOL,
        ((KIND_INT, NONE_INT), KIND_INT_OR_NONE) => overflow(line),
        // This is a new object.
        ((KIND_INT | KIND_BOOL, value), KIND_BIG) => py_big_from_int(value as i64),
        ((_, value), _) => value,
    }
}

/// How values are ordered.
#[derive(Clone, Copy)]
struct Rule {
    /// Whether NaN counts as the largest float.
    total: bool,
    /// The operator, for error messages.
    symbol: &'static str,
    line: i64,
}

impl Rule {
    fn sort(line: i64) -> Rule {
        Rule { total: true, symbol: "<", line }
    }

    /// For a `CompareOp` as an integer.
    fn compare(op: i64, line: i64) -> Rule {
        Rule { total: false, symbol: ["==", "!=", "<", "<=", ">", ">="][op as usize], line }
    }

    fn extreme(max: u8, line: i64) -> Rule {
        Rule { total: false, symbol: if max != 0 { ">" } else { "<" }, line }
    }
}
/// Views, whose value is the dict.
const KIND_ITEMS: i64 = 10;
const KIND_KEYS: i64 = 11;
const KIND_VALUES: i64 = 12;
/// Generators, coroutines and other iterators.
const KIND_GENERATOR: i64 = 13;
const KIND_TASK: i64 = 14;

unsafe fn retain_values<'a>(kind: i64, values: impl IntoIterator<Item = &'a u64>) {
    if kind & 255 == KIND_OBJECT {
        return values.into_iter().for_each(|value| py_object_retain(*value as *mut PyObject));
    }
    if kind & 255 == KIND_BIG {
        return values.into_iter().for_each(|value| py_big_retain(*value));
    }
    if matches!(kind & 255, KIND_STR | KIND_BYTES | KIND_COMPLEX | KIND_LIST | KIND_DICT | KIND_TUPLE | KIND_ITEMS..=KIND_TASK | KIND_SET | KIND_FROZENSET | KIND_MIXED) {
        for value in values.into_iter().filter(|value| **value != 0) {
            py_retain(*value as *mut PyStr);
        }
    }
}

unsafe fn release_values<'a>(kind: i64, values: impl IntoIterator<Item = &'a u64>) {
    let values = values.into_iter();
    match kind & 255 {
        KIND_STR | KIND_BYTES | KIND_COMPLEX | KIND_SHOWN => values.for_each(|value| py_release(*value as *mut PyStr)),
        KIND_BIG => values.for_each(|value| py_big_release(*value)),
        KIND_LIST => values.for_each(|value| py_list_release(*value as *mut PyList)),
        KIND_DICT | KIND_ITEMS | KIND_KEYS | KIND_VALUES => {
            values.for_each(|value| py_dict_release(*value as *mut PyDict));
        }
        KIND_GENERATOR => values.for_each(|value| py_generator_release(*value as *mut PyGenerator)),
        KIND_TASK => values.for_each(|value| py_task_release(*value as *mut PyTask)),
        KIND_TUPLE => values.for_each(|value| py_tuple_release(*value as *mut PyTuple)),
        KIND_SET | KIND_FROZENSET => values.for_each(|value| py_set_release(*value as *mut PySet)),
        KIND_MIXED => values.for_each(|value| py_mixed_release(*value as *mut PyMixed)),
        KIND_OBJECT => values.for_each(|value| py_object_release(*value as *mut PyObject)),
        _ => {}
    }
}

/// Like [`resolve`], but the members of an `IntEnum` or `StrEnum` become numbers
/// and texts. Only for comparing and hashing.
#[inline]
unsafe fn resolve_value(kind: i64, value: u64) -> (i64, u64) {
    let (kind, value) = resolve(kind, value);
    if kind == KIND_OBJECT && value != 0 {
        let object = value as *mut PyObject;
        let class = class_data((*object).class);
        if let Some(field) = class.counts_as {
            return resolve(class.fields[field], *attributes(object).add(field));
        }
    }
    (kind, value)
}

#[inline]
unsafe fn values_equal(kind: i64, a: u64, b: u64) -> bool {
    if kind & 255 == KIND_STR && a != 0 && b != 0 {
        return a == b || raw(a as *const PyStr) == raw(b as *const PyStr);
    }
    kinds_equal(kind, a, kind, b)
}

/// Whether two values of any kinds are equal.
unsafe fn kinds_equal(first: i64, a: u64, second: i64, b: u64) -> bool {
    if first == KIND_INT && second == KIND_INT {
        return a == b;
    }
    let ((first, a), (second, b)) = (resolve_value(first, a), resolve_value(second, b));
    match (first, second) {
        (KIND_INT | KIND_BOOL, KIND_INT | KIND_BOOL) => a == b,
        (KIND_FLOAT, KIND_FLOAT) => f64::from_bits(a) == f64::from_bits(b) || a == b && is_named_nan(a),
        (KIND_FLOAT, KIND_INT | KIND_BOOL) => py_int_float_compare(b as i64, f64::from_bits(a), 0) != 0,
        (KIND_INT | KIND_BOOL, KIND_FLOAT) => py_int_float_compare(a as i64, f64::from_bits(b), 0) != 0,
        (KIND_BIG, KIND_FLOAT) => py_big_float_compare(a, f64::from_bits(b), 0) != 0,
        (KIND_FLOAT, KIND_BIG) => py_big_float_compare(b, f64::from_bits(a), 0) != 0,
        (KIND_BIG, KIND_BIG) => order_bigs(a, b).is_eq(),
        (KIND_COMPLEX, KIND_COMPLEX) => complex(a as *const PyStr) == complex(b as *const PyStr),
        (KIND_COMPLEX, KIND_INT | KIND_BIG | KIND_BOOL | KIND_FLOAT) => {
            let (real, imag) = complex(a as *const PyStr);
            imag == 0.0 && kinds_equal(KIND_FLOAT, real.to_bits(), second, b)
        }
        (KIND_INT | KIND_BIG | KIND_BOOL | KIND_FLOAT, KIND_COMPLEX) => kinds_equal(second, b, first, a),
        // Containers look whether it is the same object first.
        (KIND_OBJECT, KIND_OBJECT) => a == b || objects_equal(a as *mut PyObject, b as *mut PyObject),
        // Both can be None.
        (KIND_OBJECT, KIND_NONE) => a == b || object_equals(a, second, b),
        (KIND_NONE, KIND_OBJECT) => a == b || object_equals(b, first, a),
        (KIND_SET | KIND_FROZENSET, KIND_SET | KIND_FROZENSET) => compare_sets(a as *const PySet, b as *const PySet, EQUAL),
        (KIND_OBJECT, _) => object_equals(a, second, b),
        (_, KIND_OBJECT) => object_equals(b, first, a),
        _ if first != second => false,
        (KIND_STR | KIND_BYTES, _) => a == b || raw(a as *const PyStr) == raw(b as *const PyStr),
        (KIND_LIST, _) => lists_equal(a as *const PyList, b as *const PyList),
        (KIND_DICT, _) => dicts_equal(a as *const PyDict, b as *const PyDict),
        (KIND_TUPLE, _) => tuples_equal(a as *const PyTuple, b as *const PyTuple),
        _ => a == b,
    }
}

/// Whether an object is equal to a value that is not an object of a class.
#[cold]
unsafe fn object_equals(object: u64, kind: i64, value: u64) -> bool {
    object != 0 && ask_equal(object as *mut PyObject, kind, value) == Some(true)
}

/// Asks the `__eq__` of an object about any value. `None` if it has none, or if that
/// returns NotImplemented.
unsafe fn ask_equal(object: *mut PyObject, kind: i64, value: u64) -> Option<bool> {
    let class = class_data((*object).class);
    let (usual, owner) = class.hooks[HOOK_EQ]?;
    let (owner, takes_none) = (owner & !TAKES_NONE, owner & TAKES_NONE != 0);
    let is_none = kind == KIND_NONE || kind == KIND_OBJECT && value == 0;
    let is_related = kind == KIND_OBJECT && !is_none && is_subclass((*(value as *const PyObject)).class, owner);
    let (function, is_mixed) = match &class.equality {
        _ if is_related => (usual, false),
        Equality::Never => return None,
        Equality::Tuple(_) => {
            let own: Vec<(i64, u64)> = named_items(object)?.collect();
            let others: Vec<(i64, u64)> = match kind {
                KIND_TUPLE => {
                    let tuple = value as *const PyTuple;
                    tuple_items(tuple).iter().enumerate().map(|(i, item)| (tuple_kind(tuple, i), *item)).collect()
                }
                KIND_OBJECT if !is_none => named_items(value as *const PyObject)?.collect(),
                _ => return None,
            };
            return Some(own.len() == others.len() && own.iter().zip(others).all(|((first, a), (second, b))| kinds_equal(*first, *a, second, b)));
        }
        Equality::Asks(other) if is_none || other.accepts(kind, value) => (other.function, other.is_mixed),
        _ if is_none && takes_none => (usual, false),
        _ if is_none => return None,
        _ => {
            let (first, second) = (type_name(KIND_OBJECT, object as u64), type_name(kind, value));
            fail(0, &format!("NotImplementedError: natrix cannot compare {first} with {second} in a container; use only one of them there"))
        }
    };
    // Compiled functions own their arguments.
    py_object_retain(object);
    retain_values(kind, [&value]);
    let other = if is_mixed && !is_none { py_mixed_new(kind, value) as u64 } else { value };
    let function: unsafe extern "C" fn(*mut PyObject, *mut u8) -> u8 = std::mem::transmute(function);
    let result = function(object, other as usize as *mut u8) != 0;
    if !py_raised.is_null() && class_data((*py_raised).class).name == "@NotImplemented" {
        // This is how compiled methods return NotImplemented.
        py_object_release(std::mem::replace(&mut py_raised, std::ptr::null_mut()));
        return None;
    }
    check_raised();
    Some(result)
}

impl OtherEqual {
    unsafe fn accepts(&self, kind: i64, value: u64) -> bool {
        self.accepts.iter().any(|(wanted, detail)| {
            // A small number can be an int of any size too.
            let same = *wanted == kind || *wanted == KIND_BIG && kind == KIND_INT;
            same && match kind {
                KIND_OBJECT => *detail as usize == (*(value as *const PyObject)).class,
                KIND_LIST => items(value as *const PyList).is_empty() || (*(value as *const PyList)).kind & 255 == *detail,
                KIND_DICT => (*(value as *const PyDict)).len == 0 || (*(value as *const PyDict)).kind & 0xffff == *detail,
                KIND_SET | KIND_FROZENSET => set(value as *const PySet).len == 0 || set(value as *const PySet).kind & 255 == *detail,
                _ => true,
            }
        })
    }
}

/// Whether this is a `Fraction` or `Decimal`.
unsafe fn is_library_number(object: u64) -> bool {
    object != 0 && matches!(class_data((*(object as *mut PyObject)).class).name.as_str(), "fractions\u{a6}Fraction" | "decimal\u{a6}Decimal")
}

/// The sign, the digits without zeros at both ends, and the exponent of a decimal number.
fn decimal_parts(text: &str) -> Option<(bool, String, i64)> {
    let (text, negative) = text.strip_prefix('-').map_or((text, false), |rest| (rest, true));
    let (digits, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let exponent: i64 = exponent.trim_start_matches('+').parse().ok()?;
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let all = format!("{whole}{fraction}");
    if all.is_empty() || !all.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let found = all.trim_end_matches('0');
    let exponent = exponent - fraction.len() as i64 + (all.len() - found.len()) as i64;
    let found = found.trim_start_matches('0');
    Some(if found.is_empty() { (false, String::new(), 0) } else { (negative, found.into(), exponent) })
}

/// Compares two values. The outcome is `None` if a NaN decides it, unless the
/// rule has a place for them.
unsafe fn compare_values(kind: i64, a: u64, b: u64, rule: Rule) -> Option<Ordering> {
    compare_kinds(kind, a, kind, b, rule)
}

unsafe fn compare_kinds(first: i64, a: u64, second: i64, b: u64, rule: Rule) -> Option<Ordering> {
    if first == KIND_INT && second == KIND_INT {
        return Some((a as i64).cmp(&(b as i64)));
    }
    let ((first, a), (second, b)) = (resolve_value(first, a), resolve_value(second, b));
    match (first, second) {
        (KIND_INT | KIND_BOOL, KIND_INT | KIND_BOOL) => Some((a as i64).cmp(&(b as i64))),
        (KIND_FLOAT, KIND_FLOAT) => {
            let (a, b) = (f64::from_bits(a), f64::from_bits(b));
            a.partial_cmp(&b).or_else(|| rule.total.then(|| a.is_nan().cmp(&b.is_nan())))
        }
        (KIND_INT | KIND_BOOL, KIND_FLOAT) => int_float_order(a as i64, f64::from_bits(b)),
        (KIND_FLOAT, KIND_INT | KIND_BOOL) => int_float_order(b as i64, f64::from_bits(a)).map(Ordering::reverse),
        (KIND_BIG, KIND_BIG) => Some(order_bigs(a, b)),
        (KIND_BIG, KIND_INT | KIND_BOOL) => Some(py_big_int_compare(a, b as i64).cmp(&0)),
        (KIND_INT | KIND_BOOL, KIND_BIG) => Some(0.cmp(&py_big_int_compare(b, a as i64))),
        (KIND_BIG, KIND_FLOAT) => order_big_float(a, f64::from_bits(b)),
        (KIND_FLOAT, KIND_BIG) => order_big_float(b, f64::from_bits(a)).map(Ordering::reverse),
        (KIND_STR, KIND_STR) | (KIND_BYTES, KIND_BYTES) => Some(raw(a as *const PyStr).cmp(raw(b as *const PyStr))),
        (KIND_LIST, KIND_LIST) => {
            let (a, b) = (a as *const PyList, b as *const PyList);
            compare_items(items(a), items(b), |_| ((*a).kind, (*b).kind), rule)
        }
        (KIND_TUPLE, KIND_TUPLE) => {
            let (a, b) = (a as *const PyTuple, b as *const PyTuple);
            compare_items(tuple_items(a), tuple_items(b), |i| (tuple_kind(a, i), tuple_kind(b, i)), rule)
        }
        (KIND_OBJECT, KIND_OBJECT) => {
            let (a, b) = (a as *mut PyObject, b as *mut PyObject);
            Some(if object_order(a, b, HOOK_LT, rule.line) {
                Ordering::Less
            } else if object_order(b, a, HOOK_LT, rule.line) {
                Ordering::Greater
            } else {
                Ordering::Equal
            })
        }
        _ => {
            let (first, second) = (type_name(first, a), type_name(second, b));
            let symbol = rule.symbol;
            fail(rule.line, &format!("TypeError: '{symbol}' not supported between instances of '{first}' and '{second}'"))
        }
    }
}

/// The first items that differ decide, or else the lengths.
unsafe fn compare_items(a: &[u64], b: &[u64], kinds: impl Fn(usize) -> (i64, i64), rule: Rule) -> Option<Ordering> {
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let (first, second) = kinds(i);
        // None has no order, but it is equal to itself.
        let has_order = first == second && first != KIND_MIXED && (first == KIND_INT || !matches!(resolve(first, *x), (KIND_NONE | KIND_DICT, _)));
        if !has_order && kinds_equal(first, *x, second, *y) {
            continue;
        }
        match compare_kinds(first, *x, second, *y, rule) {
            Some(Ordering::Equal) => {}
            decided => return decided,
        }
    }
    Some(a.len().cmp(&b.len()))
}

/// The order used for sorting.
unsafe fn order_values(kind: i64, a: u64, b: u64, line: i64) -> Ordering {
    compare_values(kind, a, b, Rule::sort(line)).unwrap_or(Ordering::Equal)
}

unsafe fn value_repr(kind: i64, value: u64, out: &mut String) {
    let (kind, value) = resolve(kind, value);
    match kind {
        KIND_INT => out.push_str(int_repr(value as i64, &mut [0; 20])),
        KIND_FLOAT => out.push_str(float_repr(f64::from_bits(value), &mut [0; 32])),
        KIND_BOOL => out.push_str(bool_repr(value as u8)),
        KIND_STR => str_repr(text(value as *const PyStr), out),
        KIND_SHOWN => out.push_str(text(value as *const PyStr)),
        KIND_BYTES => bytes_repr(raw(value as *const PyStr), out),
        KIND_BIG => big_repr(value, out),
        KIND_COMPLEX => out.push_str(&complex_repr(complex(value as *const PyStr))),
        KIND_LIST => list_repr(value as *const PyList, out),
        KIND_DICT => dict_repr(value as *const PyDict, out),
        KIND_TUPLE => tuple_repr(value as *const PyTuple, out),
        KIND_SET => set_repr(value as *const PySet, out),
        KIND_FROZENSET => {
            out.push_str("frozenset(");
            if set(value as *const PySet).len > 0 {
                set_repr(value as *const PySet, out);
            }
            out.push(')');
        }
        KIND_OBJECT => object_repr(value as *mut PyObject, out),
        KIND_ITEMS | KIND_KEYS | KIND_VALUES => view_repr(kind, value as *const PyDict, out),
        KIND_GENERATOR => {
            let description = generator_description(value as *const PyGenerator);
            out.push_str(&format!("<{description} at 0x{value:016X}>"));
        }
        KIND_TASK => out.push_str(&task_repr(value as *const PyTask)),
        _ => out.push_str("None"),
    }
}

unsafe fn value_truthy(kind: i64, value: u64, line: i64) -> bool {
    let (kind, value) = resolve(kind, value);
    match kind {
        KIND_FLOAT => f64::from_bits(value) != 0.0,
        KIND_COMPLEX => py_complex_truthy(value as *const PyStr) != 0,
        KIND_STR | KIND_BYTES => py_str_truthy(value as *const PyStr) != 0,
        KIND_LIST => !items(value as *const PyList).is_empty(),
        KIND_DICT | KIND_ITEMS | KIND_KEYS | KIND_VALUES => dict(value as *const PyDict).len != 0,
        KIND_SET | KIND_FROZENSET => set(value as *const PySet).len != 0,
        KIND_TUPLE => !tuple_items(value as *const PyTuple).is_empty(),
        KIND_OBJECT => object_truthy(value as *mut PyObject, line),
        _ => value != 0,
    }
}

// ---- Lists ----

/// A list. Compiled code reads `len` and `items` directly, so their offsets
/// must match the constants in the code generator.
///
/// All items have the same type, so a list can never contain itself, not even
/// indirectly, except through an object. The same goes for dicts.
#[repr(C)]
pub struct PyList {
    refs: i64,
    len: usize,
    capacity: usize,
    items: *mut u64,
    /// The kind of the items.
    kind: i64,
}

unsafe fn items<'a>(list: *const PyList) -> &'a [u64] {
    check_alive(list);
    std::slice::from_raw_parts((*list).items, (*list).len)
}

/// Changes a list through a `Vec` that temporarily takes over its storage.
unsafe fn edit<R>(list: *mut PyList, change: impl FnOnce(&mut Vec<u64>) -> R) -> R {
    check_alive(list);
    let list = &mut *list;
    let mut vec = std::mem::ManuallyDrop::new(Vec::from_raw_parts(list.items, list.len, list.capacity));
    let result = change(&mut vec);
    (list.items, list.len, list.capacity) = (vec.as_mut_ptr(), vec.len(), vec.capacity());
    result
}

/// Takes ownership of the items.
fn new_list(kind: i64, items: Vec<u64>) -> *mut PyList {
    #[cfg(natrix_check)]
    LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut items = std::mem::ManuallyDrop::new(items);
    let (len, capacity) = (items.len(), items.capacity());
    Box::into_raw(Box::new(PyList { refs: 1, len, capacity, items: items.as_mut_ptr(), kind }))
}

#[no_mangle]
pub extern "C" fn py_list_new(kind: i64, capacity: i64) -> *mut PyList {
    new_list(kind, Vec::with_capacity(capacity as usize))
}

#[no_mangle]
pub unsafe extern "C" fn py_list_release(list: *mut PyList) {
    if list.is_null() {
        return;
    }
    check_alive(list);
    (*list).refs -= 1;
    if (*list).refs > 0 {
        return;
    }
    let kind = (*list).kind;
    let items = Vec::from_raw_parts((*list).items, (*list).len, (*list).capacity);
    // Like CPython, which shows if the items have a `__del__`.
    release_values(kind, items.iter().rev());
    #[cfg(not(natrix_check))]
    drop(Box::from_raw(list));
    #[cfg(natrix_check)]
    {
        // Kept, marked as dead and without items, so that later use is noticed.
        (*list).refs = DEAD;
        (*list).len = 0;
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[no_mangle]
pub extern "C" fn py_index_error(write: u8, line: i64) {
    let what = if write != 0 { "list assignment index" } else { "list index" };
    raise(line, &format!("IndexError: {what} out of range"))
}

#[no_mangle]
pub unsafe extern "C" fn py_list_append(list: *mut PyList, item: u64) {
    check_alive(list);
    if (*list).len < (*list).capacity {
        *(*list).items.add((*list).len) = item;
        (*list).len += 1;
    } else {
        edit(list, |items| items.push(item));
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_list_pop(list: *mut PyList, index: i64, line: i64) -> u64 {
    let len = items(list).len() as i64;
    if len == 0 {
        return raise(line, "IndexError: pop from empty list");
    }
    let index = if index < 0 { index + len } else { index };
    if !(0..len).contains(&index) {
        return raise(line, "IndexError: pop index out of range");
    }
    edit(list, |items| items.remove(index as usize))
}

#[no_mangle]
pub unsafe extern "C" fn py_list_extend(list: *mut PyList, other: *const PyList) {
    retain_values((*list).kind, items(other));
    if std::ptr::eq(list, other) {
        edit(list, |own| own.extend_from_within(..));
    } else {
        edit(list, |own| own.extend_from_slice(items(other)));
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_list_concat(a: *const PyList, b: *const PyList) -> *mut PyList {
    let joined = [items(a), items(b)].concat();
    retain_values((*a).kind, &joined);
    new_list((*a).kind, joined)
}

#[no_mangle]
pub unsafe extern "C" fn py_list_repeat(list: *const PyList, count: i64, line: i64) -> *mut PyList {
    let count = if items(list).is_empty() { 0 } else { repetitions(count) };
    guard(|| {
        match items(list).len().checked_mul(count) {
            Some(len) if len <= isize::MAX as usize / 8 => check_room(len * 8, line),
            _ => fail(line, "MemoryError"),
        }
        let repeated = items(list).repeat(count);
        retain_values((*list).kind, &repeated);
        new_list((*list).kind, repeated)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_slice(list: *const PyList, lower: i64, upper: i64) -> *mut PyList {
    let items = items(list);
    let part = items[slice_bounds(lower, upper, items.len())].to_vec();
    retain_values((*list).kind, &part);
    new_list((*list).kind, part)
}

#[no_mangle]
pub unsafe extern "C" fn py_list_equal(a: *const PyList, b: *const PyList) -> u8 {
    guard(|| lists_equal(a, b) as u8)
}

/// Like `kinds_equal`, for what a list of floats holds, which can be None.
#[inline]
unsafe fn floats_equal(a: u64, b: u64) -> bool {
    f64::from_bits(a) == f64::from_bits(b) || a == b && kinds_equal(KIND_FLOAT, a, KIND_FLOAT, b)
}

/// The same for integers without a limit.
#[inline]
unsafe fn bigs_equal(a: u64, b: u64) -> bool {
    a == b || !(is_small(a) && is_small(b)) && kinds_equal(KIND_BIG, a, KIND_BIG, b)
}

unsafe fn lists_equal(a: *const PyList, b: *const PyList) -> bool {
    let (x, y) = (items(a), items(b));
    match ((*a).kind, (*b).kind) {
        (KIND_INT, KIND_INT) => return x == y,
        (KIND_BIG, KIND_BIG) => return x.len() == y.len() && x.iter().zip(y).all(|(x, y)| bigs_equal(*x, *y)),
        (KIND_FLOAT, KIND_FLOAT) => return x.len() == y.len() && x.iter().zip(y).all(|(x, y)| floats_equal(*x, *y)),
        _ => {}
    }
    let _inside = if (*a).kind & 255 == KIND_MIXED { Inside::compare() } else { Inside::PLAIN };
    // The same items are equal in Python, even those that are NaN.
    a == b || x.len() == y.len() && x.iter().zip(y).all(|(x, y)| kinds_equal((*a).kind, *x, (*b).kind, *y))
}

#[no_mangle]
pub unsafe extern "C" fn py_list_contains(list: *const PyList, item: u64) -> u8 {
    guard(|| {
        position(list, item).is_some() as u8
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_compare(a: *const PyList, b: *const PyList, op: i64, line: i64) -> u8 {
    guard(|| {
        satisfies(compare_values(KIND_LIST, a as u64, b as u64, Rule::compare(op, line)), op)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_unpack(list: *const PyList, count: i64, line: i64) {
    let len = items(list).len() as i64;
    if len < count {
        return raise(line, &format!("ValueError: not enough values to unpack (expected {count}, got {len})"));
    }
    if len > count {
        return raise(line, &format!("ValueError: too many values to unpack (expected {count})"));
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_list_unpack_rest(list: *const PyList, least: i64, line: i64) {
    let len = items(list).len() as i64;
    if len < least {
        return raise(line, &format!("ValueError: not enough values to unpack (expected at least {least}, got {len})"));
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_list_slice_step(
    list: *const PyList, lower: i64, upper: i64, step: i64, omitted: i64, line: i64,
) -> *mut PyList {
    guard(|| {
        let items = items(list);
        let part: Vec<u64> = slice_steps(lower, upper, step, omitted, items.len(), line).map(|at| items[at]).collect();
        retain_values((*list).kind, &part);
        new_list((*list).kind, part)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_reversed(list: *const PyList) -> *mut PyList {
    let copy = py_list_copy(list);
    py_list_reverse(copy);
    copy
}

/// Whether some item counts as true, or as false.
unsafe fn has_item(list: *const PyList, wanted: bool, line: i64) -> bool {
    check_alive(list);
    // A `__bool__` method could change the list, so look at it anew each time.
    let mut index = 0;
    while index < (*list).len {
        if value_truthy((*list).kind, *(*list).items.add(index), line) == wanted {
            return true;
        }
        index += 1;
    }
    false
}

#[no_mangle]
pub unsafe extern "C" fn py_list_any(list: *const PyList, line: i64) -> u8 {
    guard(|| has_item(list, true, line) as u8)
}

#[no_mangle]
pub unsafe extern "C" fn py_list_all(list: *const PyList, line: i64) -> u8 {
    guard(|| !has_item(list, false, line) as u8)
}

/// Quotes a string like Python's `repr`.
fn str_repr(text: &str, out: &mut String) {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    out.push(quote);
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            c if c == quote => out.extend(['\\', c]),
            '\0'..='\x1f' | '\x7f' => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if is_printable(c) => out.push(c),
            c => out.push_str(&ascii(c.encode_utf8(&mut [0; 4]))),
        }
    }
    out.push(quote);
}

unsafe fn list_repr(list: *const PyList, out: &mut String) {
    let inside = if (*list).kind & 255 == KIND_MIXED { Inside::show(list as usize) } else { Some(Inside::PLAIN) };
    let Some(_inside) = inside else { return out.push_str("[...]") };
    out.push('[');
    for (i, item) in items(list).iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        value_repr((*list).kind, *item, out);
    }
    out.push(']');
}

#[no_mangle]
pub unsafe extern "C" fn py_list_to_str(list: *const PyList) -> *const PyStr {
    guard(|| {
        let mut out = String::new();
        list_repr(list, &mut out);
        new_str(&out)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_print(list: *const PyList) {
    guard(|| {
        let mut out = String::new();
        list_repr(list, &mut out);
        write(&out);
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_sort(list: *mut PyList, reverse: u8, line: i64) {
    guard(|| sort_list(list, reverse, line))
}

/// Sorts items whose keys are numbers, or texts without None. Returns false for other
/// kinds. The order is as in `order_values`, but nothing has to look at each kind.
unsafe fn sort_plain<T>(kind: i64, items: &mut [T], reverse: bool, key: impl Fn(&T) -> u64) -> bool {
    // Equal items keep their order, also in reverse.
    fn sort<T>(items: &mut [T], reverse: bool, order: impl Fn(&T, &T) -> Ordering) {
        if reverse {
            items.sort_by(|a, b| order(b, a));
        } else {
            items.sort_by(order);
        }
    }
    match kind & 255 {
        KIND_INT => sort(items, reverse, |a, b| (key(a) as i64).cmp(&(key(b) as i64))),
        KIND_BIG => sort(items, reverse, |a, b| order_bigs(key(a), key(b))),
        KIND_FLOAT => sort(items, reverse, |a, b| {
            let (a, b) = (f64::from_bits(key(a)), f64::from_bits(key(b)));
            a.partial_cmp(&b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
        }),
        KIND_STR if items.iter().all(|item| key(item) != 0) => {
            sort(items, reverse, |a, b| raw(key(a) as *const PyStr).cmp(raw(key(b) as *const PyStr)))
        }
        _ => return false,
    }
    true
}

unsafe fn sort_list(list: *mut PyList, reverse: u8, line: i64) {
    let kind = (*list).kind;
    if (kind & 255 != KIND_INT || reverse != 0) && edit(list, |items| sort_plain(kind, items, reverse != 0, |item| *item)) {
        return;
    }
    if items(list).iter().any(|item| holds_objects(kind, *item)) {
        return sort_objects(list, reverse != 0, line);
    }
    if kind & 255 != KIND_NONE {
        check_none(items(list), kind, reverse != 0, line);
    }
    edit(list, |items| {
        if kind & 255 == KIND_INT && reverse == 0 {
            // Equal ints cannot be told apart, so a faster sort will do.
            items.sort_unstable_by_key(|item| *item as i64);
        } else if reverse == 0 {
            items.sort_by(|a, b| order_values(kind, *a, *b, line));
        } else {
            items.sort_by(|a, b| order_values(kind, *b, *a, line));
        }
    });
}

/// Reports the first comparison with None that sorting would lead to.
unsafe fn check_none(items: &[u64], kind: i64, reverse: bool, line: i64) {
    let name = |i: usize| {
        let (kind, value) = resolve(kind, items[if reverse { items.len() - 1 - i } else { i }]);
        type_name(kind, value)
    };
    if items.len() > 1 && items.iter().any(|item| resolve(kind, *item).0 == KIND_NONE) {
        let first = (0..items.len()).position(|i| name(i) == "NoneType").unwrap_or(0).max(1);
        let (a, b) = (name(first), name(first - 1));
        fail(line, &format!("TypeError: '<' not supported between instances of '{a}' and '{b}'"));
    }
}

/// Whether comparing a value calls methods of the program.
unsafe fn holds_objects(kind: i64, value: u64) -> bool {
    let (kind, value) = resolve(kind, value);
    match kind {
        KIND_OBJECT => true,
        KIND_LIST => {
            let list = value as *const PyList;
            items(list).iter().any(|item| holds_objects((*list).kind, *item))
        }
        KIND_TUPLE => {
            let tuple = value as *const PyTuple;
            tuple_items(tuple).iter().enumerate().any(|(i, item)| holds_objects(tuple_kind(tuple, i), *item))
        }
        _ => false,
    }
}

/// A stable merge sort. The program's own `__lt__` may contradict itself, which
/// the standard library's sort does not always accept. As in Python, the list
/// looks empty in the meantime.
unsafe fn sort_objects(list: *mut PyList, reverse: bool, line: i64) {
    let kind = (*list).kind;
    let mut from = edit(list, std::mem::take);
    let mut to = Vec::with_capacity(from.len());
    let mut width = 1;
    // After an error, the list gets its items back in the order so far.
    let result = catch(|| while width < from.len() {
        to.clear();
        for part in from.chunks(2 * width) {
            let (mut left, mut right) = part.split_at(width.min(part.len()));
            while let (Some(a), Some(b)) = (left.first(), right.first()) {
                let (x, y) = if reverse { (*a, *b) } else { (*b, *a) };
                // Equal items keep their order.
                let less = if kind == KIND_OBJECT {
                    object_order(x as *mut PyObject, y as *mut PyObject, HOOK_LT, line)
                } else {
                    order_values(kind, x, y, line) == Ordering::Less
                };
                let side = if less { &mut right } else { &mut left };
                to.push(side[0]);
                *side = &side[1..];
            }
            to.extend_from_slice(left);
            to.extend_from_slice(right);
        }
        std::mem::swap(&mut from, &mut to);
        width *= 2;
    });
    let added = edit(list, |items| std::mem::replace(items, from));
    release_values(kind, &added);
    if let Err(raised) = result {
        resume_unwind(raised);
    }
}

/// The order that sorts `keys`. Unlike the standard library's sort, this accepts
/// methods of the program that contradict themselves.
unsafe fn sorted_indexes(keys: *const PyList, reverse: bool, line: i64) -> Vec<usize> {
    let kind = (*keys).kind;
    if matches!(kind & 255, KIND_INT | KIND_BIG | KIND_FLOAT | KIND_STR) {
        let mut pairs: Vec<(u64, usize)> = items(keys).iter().copied().zip(0..).collect();
        if sort_plain(kind, &mut pairs, reverse, |pair| pair.0) {
            return pairs.into_iter().map(|pair| pair.1).collect();
        }
    }
    let keys = items(keys).to_vec();
    let mut from: Vec<usize> = (0..keys.len()).collect();
    if !keys.iter().any(|key| holds_objects(kind, *key)) {
        check_none(&keys, kind, reverse, line);
        // Equal keys keep their order, also in reverse.
        from.sort_by(|a, b| {
            let (a, b) = if reverse { (*b, *a) } else { (*a, *b) };
            order_values(kind, keys[a], keys[b], line)
        });
        return from;
    }
    let less = |a: usize, b: usize| match kind {
        KIND_OBJECT => object_order(keys[a] as *mut PyObject, keys[b] as *mut PyObject, HOOK_LT, line),
        _ => order_values(kind, keys[a], keys[b], line) == Ordering::Less,
    };
    let mut to = Vec::with_capacity(from.len());
    let mut width = 1;
    while width < from.len() {
        to.clear();
        for part in from.chunks(2 * width) {
            let (mut left, mut right) = part.split_at(width.min(part.len()));
            while let (Some(a), Some(b)) = (left.first(), right.first()) {
                let (x, y) = if reverse { (*a, *b) } else { (*b, *a) };
                let side = if less(x, y) { &mut right } else { &mut left };
                to.push(side[0]);
                *side = &side[1..];
            }
            to.extend_from_slice(left);
            to.extend_from_slice(right);
        }
        std::mem::swap(&mut from, &mut to);
        width *= 2;
    }
    from
}

/// Sorts a list by keys that were computed from its items. As in Python, the
/// list looks empty in the meantime. After an error, it is as before.
unsafe fn sort_by(list: *mut PyList, keys: *const PyList, reverse: bool, line: i64) {
    let mut old = edit(list, std::mem::take);
    let order = catch(|| {
        let order = sorted_indexes(keys, reverse, line);
        if order.len() != old.len() {
            fail(line, "ValueError: list modified during sort");
        }
        order
    });
    if let Ok(order) = &order {
        old = order.iter().map(|i| old[*i]).collect();
    }
    let added = edit(list, |items| std::mem::replace(items, old));
    release_values((*list).kind, &added);
    if let Err(raised) = order {
        resume_unwind(raised);
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_list_sort_by(list: *mut PyList, keys: *const PyList, reverse: u8, line: i64) {
    guard(|| sort_by(list, keys, reverse != 0, line))
}

#[no_mangle]
pub unsafe extern "C" fn py_list_sorted_by(list: *const PyList, keys: *const PyList, reverse: u8, line: i64) -> *mut PyList {
    let copy = py_list_copy(list);
    guard(|| {
        catch(|| sort_by(copy, keys, reverse != 0, line)).unwrap_or_else(|raised| {
            py_list_release(copy);
            resume_unwind(raised)
        });
        copy
    })
}

/// Finds the first item whose key is the smallest or largest.
#[no_mangle]
pub unsafe extern "C" fn py_list_extreme_by(list: *const PyList, keys: *const PyList, max: u8, line: i64) -> u64 {
    guard(|| {
        let wanted = if max != 0 { Ordering::Greater } else { Ordering::Less };
        let (kind, keys) = ((*keys).kind, items(keys));
        let better = |best: usize, i: usize| {
            if compare_values(kind, keys[i], keys[best], Rule::extreme(max, line)) == Some(wanted) { i } else { best }
        };
        let Some(best) = (0..keys.len()).reduce(better).and_then(|best| items(list).get(best).copied()) else {
            let name = if max != 0 { "max" } else { "min" };
            fail(line, &format!("ValueError: {name}() iterable argument is empty"));
        };
        retain_values((*list).kind, &[best]);
        best
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_copy(list: *const PyList) -> *mut PyList {
    let copy = items(list).to_vec();
    retain_values((*list).kind, &copy);
    new_list((*list).kind, copy)
}

#[no_mangle]
pub unsafe extern "C" fn py_list_sorted(list: *const PyList, reverse: u8, line: i64) -> *mut PyList {
    let copy = py_list_copy(list);
    guard(|| {
        catch(|| sort_list(copy, reverse, line)).unwrap_or_else(|raised| {
            py_list_release(copy);
            resume_unwind(raised)
        });
        copy
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_reverse(list: *mut PyList) {
    edit(list, |items| items.reverse());
}

#[no_mangle]
pub unsafe extern "C" fn py_list_insert(list: *mut PyList, index: i64, item: u64) {
    let at = slice_bounds(index, i64::MAX, items(list).len()).start;
    retain_values((*list).kind, &[item]);
    edit(list, |items| items.insert(at, item));
}

unsafe fn position(list: *const PyList, item: u64) -> Option<usize> {
    check_alive(list);
    match (*list).kind {
        KIND_INT => return items(list).iter().position(|x| *x == item),
        KIND_BIG => return items(list).iter().position(|x| bigs_equal(*x, item)),
        KIND_FLOAT => return items(list).iter().position(|x| floats_equal(*x, item)),
        _ => {}
    }
    // An `__eq__` method could change the list, so look at it anew each time.
    let mut index = 0;
    while index < (*list).len {
        if values_equal((*list).kind, *(*list).items.add(index), item) {
            return Some(index);
        }
        index += 1;
    }
    None
}

unsafe fn remove_at(list: *mut PyList, index: usize) {
    let removed = edit(list, |items| items.remove(index));
    release_values((*list).kind, &[removed]);
}

#[no_mangle]
pub unsafe extern "C" fn py_list_remove(list: *mut PyList, item: u64, line: i64) {
    guard(|| {
        match position(list, item) {
            Some(index) => remove_at(list, index),
            None => fail(line, "ValueError: list.remove(x): x not in list"),
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_delete(list: *mut PyList, index: i64, line: i64) {
    let len = items(list).len() as i64;
    let index = if index < 0 { index + len } else { index };
    if !(0..len).contains(&index) {
        return py_index_error(1, line);
    }
    remove_at(list, index as usize);
}

#[no_mangle]
pub unsafe extern "C" fn py_list_index(list: *const PyList, item: u64, line: i64) -> i64 {
    guard(|| {
        match position(list, item) {
            Some(index) => index as i64,
            None => {
                let mut message = "ValueError: ".to_string();
                value_repr((*list).kind, item, &mut message);
                fail(line, &(message + " is not in list"))
            }
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_count(list: *const PyList, item: u64) -> i64 {
    guard(|| {
        items(list).iter().filter(|other| values_equal((*list).kind, **other, item)).count() as i64
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_clear(list: *mut PyList) {
    let removed = edit(list, std::mem::take);
    release_values((*list).kind, removed.iter().rev());
}

#[no_mangle]
pub unsafe extern "C" fn py_list_sum_int(list: *const PyList, line: i64) -> i64 {
    if items(list).iter().any(|item| resolve((*list).kind, *item).0 == KIND_NONE) {
        return raise(line, "TypeError: unsupported operand type(s) for +: 'int' and 'NoneType'");
    }
    let sum = items(list).iter().try_fold(0i64, |sum, item| sum.checked_add(*item as i64));
    sum.unwrap_or_else(|| overflow(line))
}

/// Adds with compensation for rounding errors, as Python does since 3.12.
#[no_mangle]
pub unsafe extern "C" fn py_list_sum_float(list: *const PyList, line: i64) -> f64 {
    if let Some(i) = items(list).iter().position(|item| resolve((*list).kind, *item).0 == KIND_NONE) {
        let sum = if i == 0 { "int" } else { "float" };
        return raise(line, &format!("TypeError: unsupported operand type(s) for +: '{sum}' and 'NoneType'"));
    }
    let (mut sum, mut lost) = (0.0f64, 0.0f64);
    for item in items(list) {
        let item = f64::from_bits(*item);
        let next = sum + item;
        lost += if sum.abs() >= item.abs() { (sum - next) + item } else { (item - next) + sum };
        sum = next;
    }
    if lost != 0.0 && lost.is_finite() { sum + lost } else { sum }
}

/// Finds the first smallest or largest item.
#[no_mangle]
pub unsafe extern "C" fn py_list_extreme(list: *const PyList, max: u8, line: i64) -> u64 {
    guard(|| {
        let kind = (*list).kind;
        let wanted = if max != 0 { Ordering::Greater } else { Ordering::Less };
        let best = items(list).iter().copied().reduce(|best, item| {
            if compare_values(kind, item, best, Rule::extreme(max, line)) == Some(wanted) { item } else { best }
        });
        let Some(best) = best else {
            let name = if max != 0 { "max" } else { "min" };
            fail(line, &format!("ValueError: {name}() iterable argument is empty"));
        };
        retain_values(kind, &[best]);
        best
    })
}

// ---- Tuples ----

/// The header of a tuple; the items follow it, 64 bits each. Compiled code reads
/// `len` and the items directly.
#[repr(C)]
pub struct PyTuple {
    refs: i64,
    len: usize,
    /// The kinds of the items, one byte each. They are never freed.
    kinds: *const u8,
    /// Compiled code expects the items at the same place everywhere.
    #[cfg(target_pointer_width = "32")]
    gap: u64,
}

fn tuple_size(len: usize) -> usize {
    (size_of::<PyTuple>() + 8 * len).next_multiple_of(16)
}

unsafe fn tuple_items<'a>(tuple: *const PyTuple) -> &'a [u64] {
    check_alive(tuple);
    std::slice::from_raw_parts(tuple.add(1) as *const u64, (*tuple).len)
}

unsafe fn tuple_kind(tuple: *const PyTuple, index: usize) -> i64 {
    *(*tuple).kinds.add(index) as i64
}

/// The kinds are the characters of a literal. The caller must store the items at
/// once.
#[no_mangle]
pub unsafe extern "C" fn py_tuple_new(kinds: *const PyStr, len: i64) -> *mut PyTuple {
    new_tuple(bytes(kinds), len)
}

unsafe fn new_tuple(kinds: *const u8, len: i64) -> *mut PyTuple {
    #[cfg(natrix_check)]
    LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tuple = heap::allocate_block(tuple_size(len as usize)) as *mut PyTuple;
    tuple.write(PyTuple {
        refs: 1,
        len: len as usize,
        kinds,
        #[cfg(target_pointer_width = "32")]
        gap: 0,
    });
    tuple
}

#[no_mangle]
pub unsafe extern "C" fn py_tuple_release(tuple: *mut PyTuple) {
    if tuple.is_null() {
        return;
    }
    check_alive(tuple);
    (*tuple).refs -= 1;
    if (*tuple).refs > 0 {
        return;
    }
    // Not through `tuple_items`, which would complain about the count of 0.
    let len = (*tuple).len;
    for (i, item) in std::slice::from_raw_parts(tuple.add(1) as *const u64, len).iter().enumerate().rev() {
        release_values(tuple_kind(tuple, i), [item]);
    }
    #[cfg(not(natrix_check))]
    heap::free_block(tuple as *mut u8, tuple_size(len));
    #[cfg(natrix_check)]
    {
        // Kept, marked as dead and empty, so that later use is noticed.
        (*tuple).refs = DEAD;
        (*tuple).len = 0;
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_tuple_equal(a: *const PyTuple, b: *const PyTuple) -> u8 {
    guard(|| tuples_equal(a, b) as u8)
}

unsafe fn tuples_equal(a: *const PyTuple, b: *const PyTuple) -> bool {
    let (x, y) = (tuple_items(a), tuple_items(b));
    let same = |i: usize| kinds_equal(tuple_kind(a, i), x[i], tuple_kind(b, i), y[i]);
    x.len() == y.len() && (0..x.len()).all(same)
}

#[no_mangle]
pub unsafe extern "C" fn py_tuple_compare(a: *const PyTuple, b: *const PyTuple, op: i64, line: i64) -> u8 {
    guard(|| {
        satisfies(compare_values(KIND_TUPLE, a as u64, b as u64, Rule::compare(op, line)), op)
    })
}

/// The item at an index that is only known now. All items have the same type, or
/// can be None. `kind` includes them all.
#[no_mangle]
pub unsafe extern "C" fn py_tuple_index(tuple: *const PyTuple, index: i64, kind: i64, line: i64) -> u64 {
    let items = tuple_items(tuple);
    let at = if index < 0 { index + items.len() as i64 } else { index };
    let Some((at, item)) = usize::try_from(at).ok().and_then(|at| Some((at, items.get(at)?))) else {
        return raise(line, "IndexError: tuple index out of range");
    };
    retain_values(tuple_kind(tuple, at), [item]);
    guard(|| convert(tuple_kind(tuple, at), *item, kind, line))
}

/// `kind` is that of the items of the list, and includes those of the tuple.
#[no_mangle]
pub unsafe extern "C" fn py_tuple_to_list(tuple: *const PyTuple, kind: i64, line: i64) -> *mut PyList {
    let items = tuple_items(tuple);
    guard(|| {
        let item = |(i, item): (usize, &u64)| {
            retain_values(tuple_kind(tuple, i), [item]);
            convert(tuple_kind(tuple, i), *item, kind, line)
        };
        let items: Vec<u64> = items.iter().enumerate().map(item).collect();
        new_list(kind, items)
    })
}

/// The kinds of `len` items that all have the same kind. Like those of other
/// tuples, they are never freed, so longer ones are made only for lengths that
/// have doubled.
fn same_kinds(kind: i64, len: usize) -> *const u8 {
    thread_local! {
        static KINDS: std::cell::RefCell<Vec<&'static [u8]>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    KINDS.with_borrow_mut(|known| {
        let kind = (kind & 255) as usize;
        if known.len() <= kind {
            known.resize(kind + 1, &[]);
        }
        if known[kind].len() < len {
            known[kind] = vec![kind as u8; len.next_power_of_two().max(16)].leak();
        }
        known[kind].as_ptr()
    })
}

/// A tuple of values that all have the same kind. It takes ownership of them.
unsafe fn tuple_of(kind: i64, items: &[u64]) -> *mut PyTuple {
    let tuple = new_tuple(same_kinds(kind, items.len()), items.len() as i64);
    std::ptr::copy_nonoverlapping(items.as_ptr(), tuple.add(1) as *mut u64, items.len());
    tuple
}

/// Finds something in the list of a tuple's items.
#[no_mangle]
pub unsafe extern "C" fn py_tuple_find(list: *const PyList, item: u64, line: i64) -> i64 {
    guard(|| match position(list, item) {
        Some(index) => index as i64,
        None => fail(line, "ValueError: tuple.index(x): x not in tuple"),
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_to_tuple(list: *const PyList) -> *mut PyTuple {
    let values = items(list);
    retain_values((*list).kind, values);
    tuple_of((*list).kind, values)
}

/// The items at one place of all lists in a list, or None if one of them has no such place.
#[no_mangle]
pub unsafe extern "C" fn py_lists_row(lists: *const PyList, index: i64) -> *mut PyTuple {
    let lists = items(lists);
    let column = |list: &u64| *list as *const PyList;
    let Some(first) = lists.first().map(column) else { return std::ptr::null_mut() };
    if lists.iter().any(|list| items(column(list)).len() <= index as usize) {
        return std::ptr::null_mut();
    }
    let kind = (*first).kind;
    let tuple = new_tuple(same_kinds(kind, lists.len()), lists.len() as i64);
    for (i, list) in lists.iter().enumerate() {
        *(tuple.add(1) as *mut u64).add(i) = items(column(list))[index as usize];
    }
    retain_values(kind, tuple_items(tuple));
    tuple
}

/// `tuple(list[lower:upper])`
#[no_mangle]
pub unsafe extern "C" fn py_list_slice_to_tuple(list: *const PyList, lower: i64, upper: i64) -> *mut PyTuple {
    let items = items(list);
    let part = &items[slice_bounds(lower, upper, items.len())];
    retain_values((*list).kind, part);
    tuple_of((*list).kind, part)
}

/// Makes a tuple of parts of others. All its items get the same kind.
unsafe fn join_tuples(parts: &[(*const PyTuple, std::ops::Range<usize>)], kind: i64, line: i64) -> *mut PyTuple {
    guard(|| {
        let len = parts.iter().map(|(_, range)| range.len()).sum();
        let kinds = same_kinds(kind, len);
        // Only this conversion can fail.
        if kind & 255 == KIND_INT_OR_NONE {
            let items = parts.iter().flat_map(|(tuple, range)| range.clone().map(|i| (tuple_kind(*tuple, i), tuple_items(*tuple)[i])));
            items.for_each(|(from, item)| {
                convert(from, item, kind, line);
            });
        }
        let result = new_tuple(kinds, len as i64);
        let mut to = result.add(1) as *mut u64;
        for (tuple, range) in parts {
            let items = tuple_items(*tuple);
            for i in range.clone() {
                let from = tuple_kind(*tuple, i);
                retain_values(from, [&items[i]]);
                to.write(convert(from, items[i], kind, line));
                to = to.add(1);
            }
        }
        result
    })
}

/// A tuple with the same values, whose kind becomes `kind`.
#[no_mangle]
pub unsafe extern "C" fn py_tuple_convert(tuple: *const PyTuple, kind: i64, line: i64) -> *mut PyTuple {
    join_tuples(&[(tuple, 0..tuple_items(tuple).len())], kind, line)
}

#[no_mangle]
pub unsafe extern "C" fn py_tuple_slice(tuple: *const PyTuple, lower: i64, upper: i64, kind: i64, line: i64) -> *mut PyTuple {
    join_tuples(&[(tuple, slice_bounds(lower, upper, tuple_items(tuple).len()))], kind, line)
}

#[no_mangle]
pub unsafe extern "C" fn py_tuple_concat(a: *const PyTuple, b: *const PyTuple, kind: i64, line: i64) -> *mut PyTuple {
    join_tuples(&[a, b].map(|tuple| (tuple, 0..tuple_items(tuple).len())), kind, line)
}

unsafe fn tuple_repr(tuple: *const PyTuple, out: &mut String) {
    let items = tuple_items(tuple);
    out.push('(');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        value_repr(tuple_kind(tuple, i), *item, out);
    }
    out.push_str(if items.len() == 1 { ",)" } else { ")" });
}

#[no_mangle]
pub unsafe extern "C" fn py_tuple_to_str(tuple: *const PyTuple) -> *const PyStr {
    guard(|| {
        let mut out = String::new();
        tuple_repr(tuple, &mut out);
        new_str(&out)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_tuple_print(tuple: *const PyTuple) {
    guard(|| {
        let mut out = String::new();
        tuple_repr(tuple, &mut out);
        write(&out);
    })
}

// ---- Objects ----

/// The header of an object; its attributes follow it, 64 bits each. Compiled
/// code reads `class` and the attributes directly. Null stands for None.
#[repr(C)]
pub struct PyObject {
    refs: i64,
    class: usize,
    /// One bit for each attribute that has been assigned, as far as the
    /// compiler is not sure of it anyway. The bits of those after the first 64
    /// follow the attributes.
    assigned: u64,
}

struct ClassData {
    name: String,
    /// How to print it, if this is not a class but a function.
    function: Option<String>,
    /// The only value of a function that captures nothing. It is never freed.
    value: *mut PyObject,
    /// All classes that it derives from.
    bases: Vec<usize>,
    /// Whether objects can be dict keys.
    is_hashable: bool,
    /// Whether objects can refer to themselves through others.
    is_tracked: bool,
    /// Whether something happens when an object is freed: it has a `__del__`, or there
    /// can be weak references to it. Such objects are always tracked.
    is_watched: bool,
    /// How many bytes objects have in front of them, see [`hidden`] and [`watched`].
    hidden: usize,
    special: Special,
    /// The kinds of the attributes.
    fields: Vec<i64>,
    /// The positions and kinds of those that have to be released.
    owning: Vec<(usize, i64)>,
    /// The attribute with the number or text that an object counts as, for the
    /// members of an `IntEnum` or `StrEnum`.
    counts_as: Option<usize>,
    /// Methods that the runtime calls, with the classes that a second operand must have.
    hooks: [Option<(*const u8, usize)>; 12],
    /// For what the `__eq__` there does not accept.
    equality: Equality,
}

/// How the objects of a class compare with what its usual `__eq__` does not accept.
enum Equality {
    /// The compiler did not expect this, or could not compile it.
    Unknown,
    Never,
    /// The attributes that hold the items of a named tuple.
    Tuple(Vec<usize>),
    Asks(OtherEqual),
}

struct OtherEqual {
    function: *const u8,
    /// Whether it takes a mixed value, or just a pointer.
    is_mixed: bool,
    /// The kinds that it accepts, each with the number of a class or the kinds of items.
    accepts: Vec<(i64, i64)>,
}

// The positions in `HOOKS` in the type analysis.
const HOOK_REPR: usize = 0;
const HOOK_STR: usize = 1;
const HOOK_EQ: usize = 2;
const HOOK_LT: usize = 3;
const HOOK_LE: usize = 4;
const HOOK_GT: usize = 5;
const HOOK_GE: usize = 6;
const HOOK_LEN: usize = 7;
const HOOK_BOOL: usize = 8;
const HOOK_HASH: usize = 9;
const HOOK_DEL: usize = 10;
/// Of weak references, for when their object has been freed.
const HOOK_LOST: usize = 11;

static CLASSES: Single<Vec<ClassData>> = Single(std::cell::UnsafeCell::new(Vec::new()));

/// Classes are only added before the program starts.
unsafe fn class_data(id: usize) -> &'static ClassData {
    &(&*CLASSES.0.get())[id]
}

#[no_mangle]
pub unsafe extern "C" fn py_class_define(id: i64, name: *const PyStr) {
    let name = text(name);
    let special = special_name(id, name);
    let class = ClassData {
        name: name.to_string(),
        function: None,
        value: std::ptr::null_mut(),
        bases: Vec::new(),
        is_hashable: true,
        is_tracked: false,
        is_watched: false,
        hidden: 0,
        special,
        fields: Vec::new(),
        owning: Vec::new(),
        counts_as: None,
        hooks: [None; 12],
        equality: Equality::Unknown,
    };
    (*CLASSES.0.get()).push(class);
}

#[no_mangle]
pub unsafe extern "C" fn py_class_base(id: i64, base: i64) {
    let special = class_data(base as usize).special;
    let class = &mut (&mut *CLASSES.0.get())[id as usize];
    class.bases.push(base as usize);
    // The base classes of an OSError come after it.
    if matches!(class.special, Special::No | Special::Plain) && special != Special::No {
        class.special = special;
    }
}

/// Adds 1 if objects cannot be dict keys, 2 if they can refer to each other
/// in a circle, and 4 if something happens when one is freed.
#[no_mangle]
pub unsafe extern "C" fn py_class_flags(id: i64, flags: i64) {
    let class = &mut (&mut *CLASSES.0.get())[id as usize];
    (class.is_hashable, class.is_tracked, class.is_watched) = (flags & 1 == 0, flags & 6 != 0, flags & 4 != 0);
    class.hidden = if class.is_watched { 2 * HIDDEN } else if class.is_tracked { HIDDEN } else { 0 };
}

#[no_mangle]
pub unsafe extern "C" fn py_class_field(id: i64, kind: i64) {
    let class = &mut (&mut *CLASSES.0.get())[id as usize];
    if !matches!(kind & 255, KIND_INT | KIND_FLOAT | KIND_BOOL | KIND_NONE) {
        class.owning.push((class.fields.len(), kind));
    }
    class.fields.push(kind);
}

#[no_mangle]
pub unsafe extern "C" fn py_class_value(id: i64, field: i64) {
    (&mut *CLASSES.0.get())[id as usize].counts_as = Some(field as usize);
}

#[no_mangle]
pub unsafe extern "C" fn py_class_hook(id: i64, hook: i64, function: *const u8, owner: i64) {
    (&mut *CLASSES.0.get())[id as usize].hooks[hook as usize] = Some((function, owner as usize));
}

#[no_mangle]
pub unsafe extern "C" fn py_class_equality_never(id: i64) {
    (&mut *CLASSES.0.get())[id as usize].equality = Equality::Never;
}

#[no_mangle]
pub unsafe extern "C" fn py_class_equality_tuple(id: i64) {
    (&mut *CLASSES.0.get())[id as usize].equality = Equality::Tuple(Vec::new());
}

#[no_mangle]
pub unsafe extern "C" fn py_class_equality_field(id: i64, field: i64) {
    if let Equality::Tuple(fields) = &mut (&mut *CLASSES.0.get())[id as usize].equality {
        fields.push(field as usize);
    }
}

/// The kinds and values of the items, if an object is a named tuple.
unsafe fn named_items(object: *const PyObject) -> Option<impl Iterator<Item = (i64, u64)>> {
    let class = class_data((*object).class);
    let Equality::Tuple(fields) = &class.equality else { return None };
    Some(fields.iter().map(move |field| (class.fields[*field], *attributes(object as *mut PyObject).add(*field))))
}

#[no_mangle]
pub unsafe extern "C" fn py_class_equality(id: i64, function: *const u8, is_mixed: i64) {
    let equality = OtherEqual { function, is_mixed: is_mixed != 0, accepts: Vec::new() };
    (&mut *CLASSES.0.get())[id as usize].equality = Equality::Asks(equality);
}

#[no_mangle]
pub unsafe extern "C" fn py_class_equality_with(id: i64, kind: i64, detail: i64) {
    if let Equality::Asks(equality) = &mut (&mut *CLASSES.0.get())[id as usize].equality {
        equality.accepts.push((kind, detail));
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_function_define(id: i64, name: *const PyStr, description: *const PyStr) {
    py_class_define(id, name);
    (&mut *CLASSES.0.get())[id as usize].function = Some(text(description).to_string());
}

#[no_mangle]
pub unsafe extern "C" fn py_function_static(id: i64) -> *mut PyObject {
    let class = &mut (&mut *CLASSES.0.get())[id as usize];
    if class.value.is_null() {
        class.value = Box::leak(Box::new(PyObject { refs: 1, class: id as usize, assigned: 0 }));
    }
    (*class.value).refs += 1;
    class.value
}

#[no_mangle]
pub unsafe extern "C" fn py_function_name(function: *const PyObject, line: i64) -> *const PyStr {
    if function.is_null() {
        return raise(line, "AttributeError: 'NoneType' object has no attribute '__name__'");
    }
    check_alive(function);
    new_str(class_name(function))
}

#[no_mangle]
pub extern "C" fn py_not_callable(line: i64) {
    raise(line, "TypeError: 'NoneType' object is not callable")
}

/// Descriptions that end in "of" or "at" lack the object or the address.
unsafe fn function_repr(function: *mut PyObject, description: &str) -> String {
    if description.ends_with(" of") {
        let mut object = String::new();
        object_repr(*attributes(function) as *mut PyObject, &mut object);
        return format!("<{description} {object}>");
    }
    if description.ends_with(" at") {
        return format!("<{description} 0x{:016X}>", function as usize);
    }
    format!("<{description}>")
}

/// How many words hold the attributes and the bits of those after the first 64.
fn attribute_words(fields: usize) -> usize {
    fields + fields.saturating_sub(1) / 64
}

fn object_size(fields: usize) -> usize {
    (size_of::<PyObject>() + 8 * attribute_words(fields)).next_multiple_of(16)
}

/// The word with the bit that says whether an attribute has been assigned.
unsafe fn assigned_bits(object: *mut PyObject, attribute: usize) -> *mut u64 {
    if attribute < 64 {
        return &mut (*object).assigned;
    }
    attributes(object).add(class_data((*object).class).fields.len() + attribute / 64 - 1)
}

unsafe fn attributes(object: *mut PyObject) -> *mut u64 {
    object.add(1) as *mut u64
}

#[no_mangle]
pub unsafe extern "C" fn py_object_new(class: i64) -> *mut PyObject {
    #[cfg(natrix_check)]
    LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let class = class as usize;
    let data = class_data(class);
    let fields = data.fields.len();
    let object = if data.is_tracked {
        collect_if_due();
        heap::allocate_block(object_size(fields) + data.hidden).add(data.hidden) as *mut PyObject
    } else {
        heap::allocate_block(object_size(fields)) as *mut PyObject
    };
    object.write(PyObject { refs: 1, class, assigned: 0 });
    std::ptr::write_bytes(attributes(object), 0, attribute_words(fields));
    if data.is_tracked {
        track(object);
    }
    if data.is_watched {
        watch(object);
    }
    object
}

#[no_mangle]
pub unsafe extern "C" fn py_object_retain(object: *mut PyObject) {
    if !object.is_null() {
        check_alive(object);
        (*object).refs += 1;
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_object_release(object: *mut PyObject) {
    if object.is_null() {
        return;
    }
    check_alive(object);
    (*object).refs -= 1;
    if (*object).refs > 0 {
        return;
    }
    // Freeing an object can free others, and those yet others. A long linked
    // list would need too much stack, so they have to wait their turn.
    let waiting = WAITING.0.get();
    if (*waiting).busy {
        return (*waiting).objects.push(object);
    }
    (*waiting).busy = true;
    free_object(object);
    if (*waiting).objects.is_empty() {
        (*waiting).busy = false;
        return;
    }
    let mut done = 0;
    loop {
        // The first one that was added comes next, with all that it leads to.
        (&mut (*waiting).objects)[done..].reverse();
        let Some(next) = (*waiting).objects.pop() else { break };
        done = (*waiting).objects.len();
        free_object(next);
    }
    (*waiting).busy = false;
}

/// Objects without owners, which are freed once the current one is.
struct Waiting {
    busy: bool,
    objects: Vec<*mut PyObject>,
}

static WAITING: Single<Waiting> = Single(std::cell::UnsafeCell::new(Waiting { busy: false, objects: Vec::new() }));

unsafe fn free_object(object: *mut PyObject) {
    let ClassData { fields, owning, is_tracked, is_watched, hidden, .. } = class_data((*object).class);
    if *is_watched && !may_end(object) {
        return;
    }
    close_with(object);
    if *is_tracked {
        untrack(object);
    }
    for (i, kind) in owning {
        release_values(*kind, [&*attributes(object).add(*i)]);
    }
    #[cfg(not(natrix_check))]
    {
        heap::free_block((object as *mut u8).sub(*hidden), object_size(fields.len()) + hidden);
    }
    #[cfg(natrix_check)]
    {
        let _ = (fields, hidden);
        // Kept and marked as dead, so that later use is noticed.
        (*object).refs = DEAD;
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_object_has(object: *const PyObject, attribute: i64) -> u8 {
    check_alive(object);
    (*assigned_bits(object as *mut PyObject, attribute as usize) >> (attribute % 64) & 1) as u8
}

#[no_mangle]
pub unsafe extern "C" fn py_object_mark(object: *mut PyObject, attribute: i64) {
    check_alive(object);
    *assigned_bits(object, attribute as usize) |= 1 << (attribute % 64);
}

/// Changes the text with the order in which an object got its attributes.
unsafe fn change_order(object: *mut PyObject, slot: i64, change: impl FnOnce(&str) -> Option<String>) {
    check_alive(object);
    let place = attributes(object).add(slot as usize) as *mut *const PyStr;
    let old = *place;
    if let Some(new) = change(if old.is_null() { "" } else { text(old) }) {
        *place = new_str(&new);
        py_release(old as *mut PyStr);
    }
}

/// Notes that an object has an attribute, whose character is `mark`, from now on.
#[no_mangle]
pub unsafe extern "C" fn py_object_order(object: *mut PyObject, slot: i64, mark: i64) {
    let mark = char::from_u32_unchecked(mark as u32);
    change_order(object, slot, |order| (!order.contains(mark)).then(|| format!("{order}{mark}")));
}

#[no_mangle]
pub unsafe extern "C" fn py_object_unorder(object: *mut PyObject, slot: i64, mark: i64) {
    let mark = char::from_u32_unchecked(mark as u32);
    change_order(object, slot, |order| Some(order.replace(mark, "")));
}

/// Makes sure that `del` finds the attribute, and marks it as missing.
#[no_mangle]
pub unsafe extern "C" fn py_object_unmark(object: *mut PyObject, attribute: i64, name: *const PyStr, line: i64) {
    guard(|| {
        if py_object_has(object, attribute) == 0 {
            fail(line, &format!("AttributeError: '{}' object has no attribute '{}'", class_name(object), text(name)));
        }
        *assigned_bits(object, attribute as usize) &= !(1 << (attribute % 64));
    })
}

/// Comes after the module of an imported class, see `with_module` in the compiler.
const MODULE_MARK: char = '¦';

/// What `type(object).__name__` gives.
unsafe fn class_name(object: *const PyObject) -> &'static str {
    // The names of the module and of the classes around it come first.
    marked_name(object).rsplit(['.', MODULE_MARK]).next().unwrap_or("")
}

/// The name of the class with those of the classes around it, and after the name
/// of its module and a [`MODULE_MARK`], if that is not the main file.
unsafe fn marked_name(object: *const PyObject) -> &'static str {
    if object.is_null() { "NoneType" } else { class_data((*object).class).name.trim_start_matches('@') }
}

/// The same as Python shows it, but without `__main__`.
unsafe fn qualified_name(object: *const PyObject) -> String {
    let name = marked_name(object);
    // The class `object` belongs to no module, and exception groups are builtins in Python.
    let name = name.strip_prefix("_object").and_then(|name| name.strip_prefix(MODULE_MARK)).unwrap_or(name);
    name.strip_prefix("_groups\u{a6}").unwrap_or(name).replace(MODULE_MARK, ".")
}

/// The name of a class with its module. Up to the class `last_builtin`, classes
/// have none.
unsafe fn full_name(object: *const PyObject, last_builtin: usize) -> String {
    let class = (*object).class;
    if last_builtin > 0 && class <= last_builtin || marked_name(object).contains(MODULE_MARK) {
        return qualified_name(object);
    }
    format!("__main__.{}", qualified_name(object))
}

#[no_mangle]
pub unsafe extern "C" fn py_no_attribute(object: *const PyObject, name: *const PyStr, line: i64) {
    // In some cases the compiler already knows the message.
    if text(name).contains(": ") {
        return raise(line, text(name));
    }
    raise(line, &format!("AttributeError: '{}' object has no attribute '{}'", class_name(object), text(name)))
}

/// The method of an object that the runtime can call.
unsafe fn hook(object: *const PyObject, hook: usize) -> Option<(*const u8, usize)> {
    if object.is_null() {
        return None;
    }
    check_alive(object);
    class_data((*object).class).hooks[hook]
}

unsafe fn is_subclass(class: usize, of: usize) -> bool {
    class == of || class_data(class).bases.contains(&of)
}

/// Compares with the method `index` of `a`, or else with `reflected` of `b`,
/// which goes first if `b` is of a subclass. `None` if neither works.
unsafe fn compare_objects(a: *mut PyObject, b: *mut PyObject, index: usize, reflected: usize) -> Option<bool> {
    let b_first = !a.is_null() && !b.is_null() && (*a).class != (*b).class && is_subclass((*b).class, (*a).class);
    if b_first {
        if let Some(result) = call_comparison(b, a, reflected) {
            return Some(result);
        }
    }
    call_comparison(a, b, index).or_else(|| if b_first { None } else { call_comparison(b, a, reflected) })
}

/// In the class that a comparison method accepts, if the method can also get None.
const TAKES_NONE: usize = 1 << 30;

/// Calls a comparison method. `None` if there is none that accepts `other`.
unsafe fn call_comparison(object: *mut PyObject, other: *mut PyObject, index: usize) -> Option<bool> {
    let (function, owner) = hook(object, index)?;
    let takes_none = owner & TAKES_NONE != 0;
    if if other.is_null() { !takes_none } else { !is_subclass((*other).class, owner & !TAKES_NONE) } {
        return None;
    }
    // Compiled functions own their arguments.
    py_object_retain(object);
    py_object_retain(other);
    let function: unsafe extern "C" fn(*mut PyObject, *mut PyObject) -> u8 = std::mem::transmute(function);
    let result = function(object, other) != 0;
    if !py_raised.is_null() && class_data((*py_raised).class).name == "@NotImplemented" {
        // This is how compiled methods return NotImplemented.
        py_object_release(std::mem::replace(&mut py_raised, std::ptr::null_mut()));
        return None;
    }
    check_raised();
    Some(result)
}

unsafe fn objects_equal(a: *mut PyObject, b: *mut PyObject) -> bool {
    if let (Some((first, name)), Some((second, other))) = (bound_method(a), bound_method(b)) {
        return first == second && name == other;
    }
    let ask = |object: *mut PyObject, other: *mut PyObject| if object.is_null() { None } else { ask_equal(object, KIND_OBJECT, other as u64) };
    let b_first = !a.is_null() && !b.is_null() && (*a).class != (*b).class && is_subclass((*b).class, (*a).class);
    let (first, second) = if b_first { (b, a) } else { (a, b) };
    ask(first, second).or_else(|| ask(second, first)).unwrap_or(std::ptr::eq(a, b))
}

/// Evaluates an ordering such as `a < b`, given the index of its method.
unsafe fn object_order(a: *mut PyObject, b: *mut PyObject, index: usize, line: i64) -> bool {
    let (symbol, reflected) = match index {
        HOOK_LT => ("<", HOOK_GT),
        HOOK_LE => ("<=", HOOK_GE),
        HOOK_GT => (">", HOOK_LT),
        _ => (">=", HOOK_LE),
    };
    compare_objects(a, b, index, reflected).unwrap_or_else(|| {
        let (a, b) = (class_name(a), class_name(b));
        fail(line, &format!("TypeError: '{symbol}' not supported between instances of '{a}' and '{b}'"))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_object_compare(a: *mut PyObject, b: *mut PyObject, op: i64, line: i64) -> u8 {
    guard(|| {
        let result = match op {
            0 => objects_equal(a, b),
            1 => !objects_equal(a, b),
            2 => object_order(a, b, HOOK_LT, line),
            3 => object_order(a, b, HOOK_LE, line),
            4 => object_order(a, b, HOOK_GT, line),
            _ => object_order(a, b, HOOK_GE, line),
        };
        result as u8
    })
}

unsafe fn call_len(object: *mut PyObject, line: i64) -> Option<i64> {
    let (function, _) = hook(object, HOOK_LEN)?;
    py_object_retain(object);
    let function: unsafe extern "C" fn(*mut PyObject) -> i64 = std::mem::transmute(function);
    let len = function(object);
    check_raised();
    if len < 0 {
        fail(line, "ValueError: __len__() should return >= 0");
    }
    Some(len)
}

#[no_mangle]
pub unsafe extern "C" fn py_object_len(object: *mut PyObject, line: i64) -> i64 {
    guard(|| {
        call_len(object, line)
            .unwrap_or_else(|| fail(line, &format!("TypeError: object of type '{}' has no len()", class_name(object))))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_object_truthy(object: *mut PyObject, line: i64) -> u8 {
    guard(|| object_truthy(object, line) as u8)
}

unsafe fn object_truthy(object: *mut PyObject, line: i64) -> bool {
    if let Some((function, _)) = hook(object, HOOK_BOOL) {
        py_object_retain(object);
        let function: unsafe extern "C" fn(*mut PyObject) -> u8 = std::mem::transmute(function);
        let result = function(object);
        check_raised();
        return result != 0;
    }
    call_len(object, line).map_or(!object.is_null(), |len| len != 0)
}

unsafe fn call_to_str(object: *mut PyObject, index: usize) -> Option<*const PyStr> {
    let (function, _) = hook(object, index)?;
    py_object_retain(object);
    let function: unsafe extern "C" fn(*mut PyObject) -> *const PyStr = std::mem::transmute(function);
    let result = function(object);
    check_raised();
    Some(result)
}

#[no_mangle]
pub unsafe extern "C" fn py_object_repr(object: *mut PyObject) -> *const PyStr {
    guard(|| object_to_repr(object))
}

unsafe fn object_to_repr(object: *mut PyObject) -> *const PyStr {
    if object.is_null() {
        return new_str("None");
    }
    if let Some(description) = &class_data((*object).class).function {
        return new_str(&function_repr(object, description));
    }
    call_to_str(object, HOOK_REPR).unwrap_or_else(|| {
        if special(object) != Special::No {
            return new_str(&exception_repr(object));
        }
        new_str(&format!("<{} object at 0x{:016X}>", full_name(object, 0), object as usize))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_object_to_str(object: *mut PyObject) -> *const PyStr {
    guard(|| object_to_str(object))
}

unsafe fn object_to_str(object: *mut PyObject) -> *const PyStr {
    call_to_str(object, HOOK_STR).unwrap_or_else(|| {
        if special(object) != Special::No {
            return new_str(&exception_text(object));
        }
        object_to_repr(object)
    })
}

unsafe fn object_repr(object: *mut PyObject, out: &mut String) {
    let repr = object_to_repr(object);
    out.push_str(text(repr));
    py_release(repr as *mut PyStr);
}

#[no_mangle]
pub unsafe extern "C" fn py_object_print(object: *mut PyObject) {
    guard(|| {
        let text = object_to_str(object);
        py_print_str(text);
        py_release(text as *mut PyStr);
    })
}

// ---- Circles of objects ----

// Reference counting does not free objects that refer to each other in a
// circle. The compiler knows which classes and functions can be part of one.
// Their objects are tracked, and searched for circles whenever there are many
// more of them than after the last search. An object that has more references
// than those from tracked objects is in use, and so is everything it refers to.
// All other tracked objects are garbage.

/// Tracked objects have so many bytes in front of them, see [`hidden`].
const HIDDEN: usize = 16;

struct Tracked {
    objects: Vec<*mut PyObject>,
    /// How many objects there can be before the next search.
    limit: usize,
}

const FEW_OBJECTS: usize = 10_000;

/// Whether the program lets the search run by itself, see `gc.disable`.
static COLLECTS: Single<bool> = Single(std::cell::UnsafeCell::new(true));

static TRACKED: Single<Tracked> =
    Single(std::cell::UnsafeCell::new(Tracked { objects: Vec::new(), limit: FEW_OBJECTS }));

/// The position of a tracked object in the list, and during a search, how many
/// of its references are not explained yet.
unsafe fn hidden<'a>(object: *mut PyObject) -> &'a mut (usize, i64) {
    &mut *((object as *mut u8).sub(HIDDEN) as *mut (usize, i64))
}

unsafe fn track(object: *mut PyObject) {
    let objects = &mut (*TRACKED.0.get()).objects;
    *hidden(object) = (objects.len(), 0);
    objects.push(object);
}

unsafe fn untrack(object: *mut PyObject) {
    let objects = &mut (*TRACKED.0.get()).objects;
    let place = hidden(object).0;
    objects.swap_remove(place);
    if let Some(moved) = objects.get(place) {
        hidden(*moved).0 = place;
    }
}

unsafe fn collect_if_due() {
    let tracked = TRACKED.0.get();
    if (*tracked).objects.len() >= (*tracked).limit {
        if *RUNS_CODE.0.get() {
            // It could run code of the program, so it has to wait.
            return *IS_PENDING.0.get() = true;
        }
        collect_circles();
        note_collected();
    }
}

/// Sets how many objects there can be before the next search.
unsafe fn note_collected() {
    let tracked = TRACKED.0.get();
    (*tracked).limit = match *COLLECTS.0.get() {
        true => ((*tracked).objects.len() * 2).max(FEW_OBJECTS),
        false => usize::MAX,
    };
}

/// The marker for a tracked object that is in use.
const IN_USE: i64 = -1;

/// A search for circles.
#[derive(Default)]
struct Search {
    /// The lists, dicts and tuples that were found: how many of their references
    /// are not explained, or [`IN_USE`].
    containers: std::collections::HashMap<u64, i64>,
    waiting: Vec<(i64, u64)>,
}

/// Calls `visit` for all values in a value of the given kind.
unsafe fn visit_parts(kind: i64, value: u64, mut visit: impl FnMut(i64, u64)) {
    match kind & 255 {
        KIND_LIST => {
            let list = value as *const PyList;
            items(list).iter().for_each(|item| visit((*list).kind, *item));
        }
        KIND_DICT => {
            let dict = dict(value as *const PyDict);
            for entry in dict.live() {
                visit(dict.kind, entry.key);
                visit(dict.value_kind(), entry.value);
            }
        }
        KIND_SET | KIND_FROZENSET => {
            let set = set(value as *const PySet);
            set.live().for_each(|place| visit(set.kind, place.key));
        }
        KIND_TUPLE => {
            let tuple = value as *const PyTuple;
            tuple_items(tuple).iter().enumerate().for_each(|(i, item)| visit(tuple_kind(tuple, i), *item));
        }
        KIND_OBJECT => {
            let object = value as *mut PyObject;
            let fields = &class_data((*object).class).fields;
            fields.iter().enumerate().for_each(|(i, kind)| visit(*kind, *attributes(object).add(i)));
            let kept = (*KEPT.0.get()).as_ref().and_then(|kept| kept.get(&value));
            kept.into_iter().flatten().for_each(|(kind, value)| visit(*kind, *value));
        }
        KIND_GENERATOR => {
            let generator = value as *mut PyGenerator;
            let places = generator.add(1) as *const u64;
            for (place, kind) in owned_places(generator) {
                visit(kind, *places.add(place));
            }
            if (*generator).has_value != 0 {
                visit(if (*generator).state == FINISHED { (*generator).result_kind } else { (*generator).item_kind }, (*generator).value);
            }
            if (*generator).has_sent != 0 {
                visit((*generator).sent_kind, (*generator).sent);
            }
        }
        KIND_TASK => visit_task(value as *const PyTask, &mut visit),
        KIND_MIXED if value != 0 => visit((*(value as *const PyMixed)).kind as i64, (*(value as *const PyMixed)).value),
        _ => {}
    }
}

/// Whether a value can lead to a tracked object.
unsafe fn may_lead_on(kind: i64, value: u64) -> bool {
    let holds = |kind: i64| matches!(kind & 255, KIND_GENERATOR | KIND_TASK | KIND_LIST | KIND_DICT | KIND_SET | KIND_FROZENSET | KIND_TUPLE | KIND_OBJECT | KIND_MIXED);
    if value == 0 {
        return false;
    }
    match kind & 255 {
        KIND_LIST => holds((*(value as *const PyList)).kind),
        KIND_SET | KIND_FROZENSET => holds((*(value as *const PySet)).kind),
        KIND_DICT => holds((*(value as *const PyDict)).kind) || holds((*(value as *const PyDict)).kind >> 8),
        KIND_TUPLE => {
            let tuple = value as *const PyTuple;
            (0..(*tuple).len).any(|i| holds(tuple_kind(tuple, i)))
        }
        KIND_MIXED => holds((*(value as *const PyMixed)).kind as i64),
        KIND_GENERATOR => (*(value as *const PyGenerator)).is_coroutine <= 1,
        KIND_TASK => true,
        // The compiler makes sure that no circle leads through others.
        KIND_OBJECT => class_data((*(value as *const PyObject)).class).is_tracked,
        _ => false,
    }
}

impl Search {
    /// Notes that a tracked object, or a container it refers to, has a reference
    /// to this value.
    unsafe fn explain(&mut self, kind: i64, value: u64) {
        if !may_lead_on(kind, value) {
            return;
        }
        if kind & 255 == KIND_OBJECT {
            hidden(value as *mut PyObject).1 -= 1;
            return;
        }
        let waiting = &mut self.waiting;
        *self.containers.entry(value).or_insert_with(|| {
            waiting.push((kind, value));
            // Every heap object starts with the number of its references.
            *(value as *const i64)
        }) -= 1;
    }

    unsafe fn use_value(&mut self, kind: i64, value: u64) {
        if !may_lead_on(kind, value) {
            return;
        }
        let state = if kind & 255 == KIND_OBJECT {
            &mut hidden(value as *mut PyObject).1
        } else {
            self.containers.get_mut(&value).expect("the first pass finds all containers")
        };
        if *state != IN_USE {
            *state = IN_USE;
            self.waiting.push((kind, value));
        }
    }
}

/// Tracked objects and containers that nothing outside of circles refers to.
unsafe fn find_garbage() -> (Vec<*mut PyObject>, Vec<(i64, u64)>) {
    let objects = (*TRACKED.0.get()).objects.clone();
    let mut search = Search::default();
    let mut containers = Vec::new();
    for object in &objects {
        hidden(*object).1 = (**object).refs;
    }
    for object in &objects {
        visit_parts(KIND_OBJECT, *object as u64, |kind, value| search.explain(kind, value));
        while let Some((kind, value)) = search.waiting.pop() {
            containers.push((kind, value));
            visit_parts(kind, value, |kind, value| search.explain(kind, value));
        }
    }
    let objects_in_use = objects.iter().map(|object| (KIND_OBJECT, *object as u64));
    let objects_in_use: Vec<_> = objects_in_use.filter(|(_, object)| hidden(*object as *mut PyObject).1 > 0).collect();
    let containers_in_use: Vec<_> = containers.iter().copied().filter(|(_, value)| search.containers[value] > 0).collect();
    for (kind, value) in objects_in_use.into_iter().chain(containers_in_use) {
        search.use_value(kind, value);
        while let Some((kind, value)) = search.waiting.pop() {
            visit_parts(kind, value, |kind, value| search.use_value(kind, value));
        }
    }
    containers.retain(|(_, value)| search.containers[value] != IN_USE);
    (objects.into_iter().filter(|object| hidden(*object).1 != IN_USE).collect(), containers)
}

/// Frees tracked objects that nothing outside of circles refers to. Returns how many
/// objects and containers there were.
unsafe fn collect_circles() -> usize {
    let mut count = 0;
    loop {
        let (mut garbage, containers) = find_garbage();
        // They must all stay until none of them refers to another one any more.
        garbage.iter().for_each(|object| (**object).refs += 1);
        let is_open = |(kind, value): &&(i64, u64)| *kind == KIND_GENERATOR && (*(*value as *const PyGenerator)).state != FINISHED;
        let generators: Vec<_> = containers.iter().filter(is_open).map(|(_, value)| *value as *mut PyGenerator).collect();
        for generator in &generators {
            (**generator).refs += 1;
        }
        let watched = garbage.iter().copied().filter(|object| class_data((**object).class).is_watched);
        let watched = in_order(watched.collect());
        watched.iter().for_each(|object| lose(*object, true));
        let unfinished: Vec<_> = watched.into_iter().filter(|object| has_finalizer(*object)).collect();
        // CPython has no boxes for values of several types.
        let found = garbage.len() + containers.iter().filter(|(kind, _)| kind & 255 != KIND_MIXED).count();
        if !unfinished.is_empty() || !generators.is_empty() {
            let is_plain = |generator: &*mut PyGenerator| (**generator).state == 0 || !generator_description(*generator).starts_with("generator");
            if unfinished.is_empty() && generators.iter().all(is_plain) {
                // Python finalizes only real generators, and this frees others.
                count = found;
            }
            // These can do anything, such as using one of the objects again.
            unfinished.into_iter().for_each(|object| finalize(object));
            for generator in generators {
                if finish_generator(generator) {
                    py_generator_release(generator);
                }
            }
            garbage.into_iter().for_each(|object| py_object_release(object));
            run_finalizers();
            continue;
        }
        count = count.max(found);
        for object in &garbage {
            for (i, kind) in class_data((**object).class).fields.iter().enumerate() {
                let old = std::mem::replace(&mut *attributes(*object).add(i), 0);
                count += is_simple_container(*kind, old) as usize;
                release_values(*kind, [&old]);
            }
            let kept = (*KEPT.0.get()).as_mut().and_then(|kept| kept.remove(&(*object as u64)));
            kept.into_iter().flatten().for_each(|(kind, value)| release_values(kind, [&value]));
        }
        garbage.drain(..).for_each(|object| py_object_release(object));
        return count;
    }
}

/// Whether CPython counts a value as garbage of its own that [`may_lead_on`] leaves out.
unsafe fn is_simple_container(kind: i64, value: u64) -> bool {
    value != 0 && matches!(kind & 255, KIND_LIST | KIND_SET) && *(value as *const i64) == 1 && !may_lead_on(kind, value)
}

// ---- Dicts ----

/// A dict. The entries are kept in insertion order, and a hash table holds
/// their indexes. Compiled code reads `len` directly.
#[repr(C)]
pub struct PyDict {
    refs: i64,
    /// The number of entries that are in use.
    len: usize,
    /// The kind of the keys, and above it that of the values.
    kind: i64,
    /// Removed entries stay, with a hash of 0, until the table is rebuilt.
    entries: Vec<Entry>,
    /// All entries before this one have been removed.
    first: usize,
    /// Open addressing with linear probing: 0 for a free place, or else the
    /// index of an entry plus 1. The size is a power of two, or 0 as long as there
    /// are at most [`SMALL_DICT`] entries, which are searched one by one.
    table: Vec<u32>,
    /// Whether this is a copy of `object.__dict__`. Only [`py_dict_check_lock`] looks at it.
    locked: bool,
}

const SMALL_DICT: usize = 8;

#[derive(Clone, Copy)]
struct Entry {
    hash: u64,
    key: u64,
    value: u64,
}

/// Hashes a key. The result is never 0.
///
/// This can call `__hash__`, and looking for a key `__eq__`. These can fail, and
/// even change the dict.
unsafe fn hash_key(kind: i64, key: u64) -> u64 {
    if kind & 255 == KIND_INT {
        return mix(1, key) | 1 << 63;
    }
    let (kind, key) = resolve_value(kind, key);
    let hash = match kind {
        KIND_STR | KIND_BYTES => {
            let text = key as *const PyStr;
            // Constants of the program have their hash here.
            #[cfg(target_pointer_width = "64")]
            if (*text).capacity >> 63 != 0 {
                return (*text).capacity as u64;
            }
            hash_bytes(raw(text))
        }
        KIND_TUPLE => {
            let tuple = key as *const PyTuple;
            tuple_items(tuple).iter().enumerate().fold(1, |hash, (i, item)| mix(hash, hash_key(tuple_kind(tuple, i), *item)))
        }
        // Equal to an int, which must have the same hash.
        KIND_FLOAT if f64::from_bits(key) as i64 as f64 == f64::from_bits(key) => mix(1, f64::from_bits(key) as i64 as u64),
        KIND_NONE => mix(1, NONE_HASH as u64),
        // A large float can be equal to one.
        KIND_BIG => mix(1, big_hash(key) as u64),
        KIND_COMPLEX => match complex(key as *const PyStr) {
            (real, 0.0) => hash_key(KIND_FLOAT, real.to_bits()),
            number => mix(1, complex_hash(number) as u64),
        },
        KIND_FLOAT if !f64::from_bits(key).is_nan() => mix(1, hash_value(KIND_FLOAT, key) as u64),
        KIND_FROZENSET => mix(1, frozenset_hash(key as *const PySet) as u64),
        // The same as for the tuple that it is equal to.
        KIND_OBJECT if key != 0 && matches!(class_data((*(key as *const PyObject)).class).equality, Equality::Tuple(_)) => {
            let items = named_items(key as *const PyObject).into_iter().flatten();
            items.fold(1, |hash, (kind, item)| mix(hash, hash_key(kind, item)))
        }
        KIND_OBJECT => match hash_object(key as *mut PyObject) {
            // -1 and -2 have the same one, but the keys -1 and -2 do not.
            -2 if is_library_number(key) => {
                let mut written = String::new();
                value_text(KIND_OBJECT, key, &mut written);
                mix(1, if decimal_parts(&written) == decimal_parts("-1") { -1 } else { -2_i64 } as u64)
            }
            hash => mix(1, hash as u64),
        },
        KIND_LIST | KIND_DICT | KIND_SET => unhashable(kind),
        _ => mix(1, key),
    };
    hash | 1 << 63
}

/// Only values that say themselves what they are can turn out to be these.
#[cold]
fn unhashable(kind: i64) -> ! {
    let name = match kind & 255 {
        KIND_LIST => "list",
        KIND_DICT => "dict",
        _ => "set",
    };
    fail(0, &format!("TypeError: unhashable type: '{name}'"))
}

/// Runs something that looks for a key. Only objects need the guard.
unsafe fn with_key<T>(this: *const PyDict, run: impl FnOnce() -> T) -> T {
    check_alive(this);
    guard_keys((*this).kind, run)
}

/// Runs something that compares keys of this kind.
unsafe fn guard_keys<T>(kind: i64, run: impl FnOnce() -> T) -> T {
    if keys_call(kind) { guard(run) } else { run() }
}

/// The hash of an object, as `hash` gives it.
/// Of None, like in CPython.
const NONE_HASH: i64 = 0xFCA8_6420;

/// The object and the name of the method, if this is a value of `object.method`.
unsafe fn bound_method(value: *mut PyObject) -> Option<(u64, &'static str)> {
    if value.is_null() {
        return None;
    }
    let class = class_data((*value).class);
    let description = class.function.as_ref()?;
    let is_bound = description.ends_with(" of") || (description.starts_with("built-in method ") && description.ends_with(" object at"));
    is_bound.then(|| (*attributes(value), &class.name[..]))
}

unsafe fn hash_object(object: *mut PyObject) -> i64 {
    if let Some((object, name)) = bound_method(object) {
        return (object >> 4) as i64 ^ name.len() as i64;
    }
    if object.is_null() {
        return NONE_HASH;
    }
    if let Some((function, _)) = hook(object, HOOK_HASH) {
        py_object_retain(object);
        let function: unsafe extern "C" fn(*mut PyObject) -> i64 = std::mem::transmute(function);
        let hash = function(object);
        check_raised();
        return if hash == -1 { -2 } else { hash };
    }
    if !class_data((*object).class).is_hashable {
        fail(0, &format!("TypeError: unhashable type: '{}'", class_name(object)));
    }
    object as i64 >> 4
}

/// CPython calculates with this prime number.
const HASH_PRIME: u64 = (1 << 61) - 1;

/// The same hash as in CPython, except for strings, which have a different one
/// there each time.
unsafe fn hash_value(kind: i64, value: u64) -> i64 {
    let (kind, value) = resolve_value(kind, value);
    let signed = |hash: u64, negative: bool| match if negative { -(hash as i64) } else { hash as i64 } {
        -1 => -2,
        hash => hash,
    };
    match kind & 255 {
        KIND_INT | KIND_BOOL => signed((value as i64).unsigned_abs() % HASH_PRIME, (value as i64) < 0),
        KIND_FLOAT => {
            let number = f64::from_bits(value);
            if number.is_infinite() {
                return if number > 0.0 { 314_159 } else { -314_159 };
            }
            if number.is_nan() || number == 0.0 {
                return 0;
            }
            // number = mantissa * 2 ** exponent, and 2 ** 61 counts as 1.
            let bits = number.abs().to_bits();
            let (fraction, power) = (bits & ((1 << 52) - 1), (bits >> 52) as i64);
            let mantissa = if power == 0 { fraction } else { fraction | 1 << 52 };
            let shift = (power.max(1) - 1075).rem_euclid(61);
            signed((((mantissa as u128) << shift) % HASH_PRIME as u128) as u64, number < 0.0)
        }
        KIND_BIG => big_hash(value),
        KIND_COMPLEX => complex_hash(complex(value as *const PyStr)),
        KIND_STR | KIND_BYTES if raw(value as *const PyStr).is_empty() => 0,
        KIND_TUPLE => {
            let tuple = value as *const PyTuple;
            let mut hash = 2_870_177_450_012_600_261_u64;
            for (i, item) in tuple_items(tuple).iter().enumerate() {
                let part = hash_value(tuple_kind(tuple, i), *item) as u64;
                hash = hash.wrapping_add(part.wrapping_mul(14_029_467_366_897_019_727));
                hash = hash.rotate_left(31).wrapping_mul(11_400_714_785_074_694_791);
            }
            hash = hash.wrapping_add((*tuple).len as u64 ^ 2_870_177_450_012_600_261 ^ 3_527_539);
            if hash == u64::MAX { 1_546_275_796 } else { hash as i64 }
        }
        KIND_FROZENSET => frozenset_hash(value as *const PySet),
        KIND_OBJECT => hash_object(value as *mut PyObject),
        KIND_LIST | KIND_DICT | KIND_SET => unhashable(kind & 255),
        KIND_STR | KIND_BYTES => (hash_key(kind, value) << 1 >> 2) as i64,
        // None
        _ => NONE_HASH,
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_hash(kind: i64, value: u64) -> i64 {
    guard(|| hash_value(kind, value))
}

impl PyDict {
    fn value_kind(&self) -> i64 {
        self.kind >> 8
    }

    fn live(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|entry| entry.hash != 0)
    }

    unsafe fn find(this: *const PyDict, hash: u64, key: u64) -> Option<usize> {
        // Comparing these runs no code of the program.
        match (*this).kind & 255 {
            KIND_INT => dict(this).find_plain(hash, |other| other == key),
            KIND_STR if key != 0 => {
                let bytes = raw(key as *const PyStr);
                dict(this).find_plain(hash, |other| other == key || other != 0 && raw(other as *const PyStr) == bytes)
            }
            _ => Self::find_kind::<true>(this, hash, (*this).kind, key),
        }
    }

    #[inline(always)]
    fn find_plain(&self, hash: u64, is_key: impl Fn(u64) -> bool) -> Option<usize> {
        let is_found = |entry: &Entry| entry.hash == hash && is_key(entry.key);
        if self.table.is_empty() {
            return self.entries.iter().position(is_found);
        }
        let mask = self.table.len() - 1;
        let mut place = hash as usize & mask;
        loop {
            let index = (self.table[place] as usize).checked_sub(1)?;
            if is_found(&self.entries[index]) {
                return Some(index);
            }
            place = (place + 1) & mask;
        }
    }

    /// Like [`Self::find`], for a key of a kind that keys in the dict may not
    /// have, unless `SAME` says that they do.
    unsafe fn find_kind<const SAME: bool>(this: *const PyDict, hash: u64, kind: i64, key: u64) -> Option<usize> {
        let size = dict(this).table.len();
        let mask = size.wrapping_sub(1);
        // For a small dict, this is the index of an entry.
        let mut place = if size == 0 { 0 } else { hash as usize & mask };
        loop {
            // Comparing objects can change the dict, so nothing is kept.
            let now = dict(this);
            let index = if size == 0 { place } else { (now.table[place] as usize).checked_sub(1)? };
            let entry = if size == 0 { *now.entries.get(index)? } else { now.entries[index] };
            if entry.hash == hash {
                let equal = if SAME {
                    values_equal(now.kind, entry.key, key)
                } else {
                    kinds_equal(now.kind & 255, entry.key, kind & 255, key)
                };
                let now = dict(this);
                let same = now.table.len() == size
                    && now.entries.get(index).is_some_and(|now| (now.hash, now.key) == (hash, entry.key));
                if !same {
                    return Self::find_kind::<SAME>(this, hash, kind, key);
                }
                if equal {
                    return Some(index);
                }
            }
            place = (place + 1) & mask;
        }
    }

    fn place(table: &mut [u32], hash: u64, index: usize) {
        let mask = table.len() - 1;
        let mut place = hash as usize & mask;
        while table[place] != 0 {
            place = (place + 1) & mask;
        }
        table[place] = index as u32 + 1;
    }

    /// Makes room for `more` entries and drops the removed ones.
    fn rebuild(&mut self, more: usize) {
        let size = if self.len + more <= SMALL_DICT { 0 } else { ((self.len + more) * 2).next_power_of_two() };
        if size > u32::MAX as usize {
            fatal("MemoryError: dict is too large");
        }
        self.entries.retain(|entry| entry.hash != 0);
        self.first = 0;
        self.table.clear();
        if size == 0 {
            return;
        }
        self.table.resize(size, 0);
        for (index, entry) in self.entries.iter().enumerate() {
            Self::place(&mut self.table, entry.hash, index);
        }
    }

    /// Adds a key that is not there yet. Takes ownership of key and value.
    fn insert(&mut self, hash: u64, key: u64, value: u64) -> &mut Entry {
        // Two thirds full, counting removed entries.
        let is_full = match self.table.len() {
            0 => self.entries.len() == SMALL_DICT,
            size => (self.entries.len() + 1) * 3 > size * 2,
        };
        if is_full {
            // Large dicts grow in larger steps.
            self.rebuild(if self.table.is_empty() { 1 } else { self.len + 1 });
        }
        let index = self.entries.len();
        if !self.table.is_empty() {
            Self::place(&mut self.table, hash, index);
        }
        self.entries.push(Entry { hash, key, value });
        self.len += 1;
        &mut self.entries[index]
    }

    /// The index of the last entry in use. There must be one.
    fn last(&mut self) -> usize {
        let end = self.entries.len() - 1;
        let mut index = end;
        while self.entries[index].hash == 0 {
            index = self.entries[index].key as usize;
        }
        if index < end {
            // The next search skips what this one has seen.
            self.entries[end].key = index as u64;
        }
        index
    }

    /// Removes an entry and returns its value, which the caller then owns.
    unsafe fn remove(&mut self, index: usize) -> u64 {
        let entry = self.entries[index];
        // The key says where `last` goes on.
        self.entries[index] = Entry { hash: 0, key: index.wrapping_sub(1) as u64, value: 0 };
        self.len -= 1;
        if self.len == 0 {
            self.entries.clear();
            self.table.clear();
            self.first = 0;
        } else if index == self.first {
            // Each entry is passed once, however many are removed.
            while self.entries[self.first].hash == 0 {
                self.first += 1;
            }
        }
        release_values(self.kind, &[entry.key]);
        entry.value
    }
}

unsafe fn dict<'a>(dict: *const PyDict) -> &'a PyDict {
    check_alive(dict);
    &*dict
}

unsafe fn dict_mut<'a>(dict: *mut PyDict) -> &'a mut PyDict {
    check_alive(dict);
    &mut *dict
}

fn new_dict(kind: i64, len: usize, entries: Vec<Entry>, first: usize, table: Vec<u32>) -> *mut PyDict {
    #[cfg(natrix_check)]
    LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Box::into_raw(Box::new(PyDict { refs: 1, len, kind, entries, first, table, locked: false }))
}

#[no_mangle]
pub extern "C" fn py_dict_new(kind: i64, capacity: i64) -> *mut PyDict {
    let result = new_dict(kind, 0, Vec::new(), 0, Vec::new());
    if capacity > 0 {
        unsafe { (*result).rebuild(capacity as usize) };
    }
    result
}

unsafe fn release_entries(kind: i64, entries: &[Entry]) {
    let live = || entries.iter().filter(|entry| entry.hash != 0);
    release_values(kind, live().map(|entry| &entry.key));
    release_values(kind >> 8, live().map(|entry| &entry.value));
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_release(this: *mut PyDict) {
    if this.is_null() {
        return;
    }
    check_alive(this);
    (*this).refs -= 1;
    if (*this).refs > 0 {
        return;
    }
    let kind = (*this).kind;
    release_entries(kind, &std::mem::take(&mut (*this).entries));
    #[cfg(not(natrix_check))]
    drop(Box::from_raw(this));
    #[cfg(natrix_check)]
    {
        // Kept, marked as dead and empty, so that later use is noticed.
        (*this).refs = DEAD;
        (*this).len = 0;
        (*this).table = Vec::new();
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The address of the value for a key that must exist.
#[no_mangle]
pub unsafe extern "C" fn py_dict_item(this: *const PyDict, key: u64, line: i64) -> *const u64 {
    with_key(this, || match PyDict::find(this, hash_key((*this).kind, key), key) {
        Some(index) => &dict(this).entries[index].value as *const u64,
        None => guard(|| key_error((*this).kind, key, line)),
    })
}

/// The address of the value for a key, which is added if necessary. The caller
/// must store a value there; a new one is 0.
#[no_mangle]
pub unsafe extern "C" fn py_dict_slot(this: *mut PyDict, key: u64) -> *mut u64 {
    with_key(this, || dict_slot(this, key))
}

unsafe fn dict_slot(this: *mut PyDict, key: u64) -> *mut u64 {
    let hash = hash_key((*this).kind, key);
    let found = PyDict::find(this, hash, key);
    let this = dict_mut(this);
    if let Some(index) = found {
        return &mut this.entries[index].value;
    }
    retain_values(this.kind, &[key]);
    &mut this.insert(hash, key, 0).value
}

/// The index of the next entry of a loop at or after `from`, or -1 at the end.
#[no_mangle]
pub unsafe extern "C" fn py_dict_next(this: *const PyDict, from: i64, len: i64, line: i64) -> i64 {
    let this = dict(this);
    if this.len as i64 != len {
        return raise(line, "RuntimeError: dictionary changed size during iteration");
    }
    let from = (from as usize).max(this.first);
    let rest = this.entries.get(from..).unwrap_or(&[]);
    rest.iter().position(|entry| entry.hash != 0).map_or(-1, |skipped| (from + skipped) as i64)
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_entry_key(this: *const PyDict, index: i64) -> u64 {
    dict(this).entries[index as usize].key
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_entry_value(this: *const PyDict, index: i64) -> u64 {
    dict(this).entries[index as usize].value
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_contains(this: *const PyDict, key: u64) -> u8 {
    with_key(this, || PyDict::find(this, hash_key((*this).kind, key), key).is_some() as u8)
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_equal(a: *const PyDict, b: *const PyDict) -> u8 {
    guard(|| dicts_equal(a, b) as u8)
}

unsafe fn dicts_equal(a: *const PyDict, b: *const PyDict) -> bool {
    let _inside = if (*a).kind >> 8 & 255 == KIND_MIXED { Inside::compare() } else { Inside::PLAIN };
    let (a, b) = (dict(a), dict(b));
    let same = |entry: &Entry| match PyDict::find_kind::<false>(b, entry.hash, a.kind, entry.key) {
        Some(index) => kinds_equal(a.value_kind(), entry.value, b.value_kind(), b.entries[index].value),
        None => false,
    };
    a.len == b.len && a.live().all(same)
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_get(this: *const PyDict, key: u64, default: u64) -> u64 {
    with_key(this, || {
        let found = PyDict::find(this, hash_key((*this).kind, key), key);
        let this = dict(this);
        let value = found.map_or(default, |index| this.entries[index].value);
        retain_values(this.value_kind(), &[value]);
        value
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_pop(this: *mut PyDict, key: u64, line: i64) -> u64 {
    with_key(this, || match PyDict::find(this, hash_key((*this).kind, key), key) {
        Some(index) => dict_mut(this).remove(index),
        None => guard(|| key_error((*this).kind, key, line)),
    })
}

/// Removes the last entry and returns it as a tuple, whose kinds are the
/// characters of a literal.
#[no_mangle]
pub unsafe extern "C" fn py_dict_pop_item(this: *mut PyDict, kinds: *const PyStr, line: i64) -> *mut PyTuple {
    let this = dict_mut(this);
    if this.len == 0 {
        return raise(line, "KeyError: 'popitem(): dictionary is empty'");
    }
    let index = this.last();
    let entry = this.entries[index];
    let tuple = new_tuple(bytes(kinds), 2);
    std::ptr::copy_nonoverlapping([entry.key, entry.value].as_ptr(), tuple.add(1) as *mut u64, 2);
    retain_values(this.kind, &[entry.key]);
    this.remove(index);
    tuple
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_pop_or(this: *mut PyDict, key: u64, default: u64) -> u64 {
    with_key(this, || {
        let found = PyDict::find(this, hash_key((*this).kind, key), key);
        let this = dict_mut(this);
        if let Some(index) = found {
            return this.remove(index);
        }
        retain_values(this.value_kind(), &[default]);
        default
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_set_default(this: *mut PyDict, key: u64, default: u64) -> u64 {
    with_key(this, || {
        let hash = hash_key((*this).kind, key);
        let found = PyDict::find(this, hash, key);
        let this = dict_mut(this);
        let value = match found {
            Some(index) => this.entries[index].value,
            None => {
                retain_values(this.kind, &[key]);
                retain_values(this.value_kind(), &[default]);
                this.insert(hash, key, default).value
            }
        };
        retain_values(this.value_kind(), &[value]);
        value
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_update(this: *mut PyDict, other: *const PyDict) {
    if std::ptr::eq(this, other) {
        return;
    }
    let kind = (*this).kind;
    with_key(this, || {
        let mut index = 0;
        // Methods of the keys could change the other dict.
        while let Some(entry) = dict(other).entries.get(index).copied() {
            index += 1;
            if entry.hash == 0 {
                continue;
            }
            retain_values(kind, &[entry.key]);
            retain_values(kind >> 8, &[entry.value]);
            let slot = catch(|| dict_slot(this, entry.key));
            release_values(kind, &[entry.key]);
            let slot = slot.unwrap_or_else(|raised| {
                release_values(kind >> 8, &[entry.value]);
                resume_unwind(raised)
            });
            let old = std::mem::replace(&mut *slot, entry.value);
            // The value of a new key is 0, a null pointer.
            release_values(kind >> 8, &[old]);
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_clear(this: *mut PyDict) {
    let this = dict_mut(this);
    let entries = std::mem::take(&mut this.entries);
    this.table.clear();
    (this.len, this.first) = (0, 0);
    release_entries(this.kind, &entries);
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_add_rest(this: *mut PyDict, other: *const PyDict, names: *const PyStr) {
    let kind = (*this).kind;
    for entry in dict(other).live() {
        if !text(names).split(',').any(|name| name == text(entry.key as *const PyStr)) {
            let slot = py_dict_slot(this, entry.key);
            retain_values(kind >> 8, &[entry.value]);
            *slot = entry.value;
        }
    }
}

/// The names of missing arguments, as Python lists them.
fn missing(function: &str, what: &str, names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("'{name}'")).collect();
    let list = match &quoted[..] {
        [name] => name.clone(),
        [a, b] => format!("{a} and {b}"),
        [all @ .., last] => format!("{}, and {last}", all.join(", ")),
        [] => String::new(),
    };
    let plural = if names.len() == 1 { "" } else { "s" };
    format!("TypeError: {function}() missing {} required {what} argument{plural}: {list}", names.len())
}

/// Checks whether `*list` fits a function. The rule has the parts
/// `function|before|least|most|names|problem|needs`: how many arguments come
/// before the list, how many the function takes in total, the names of all
/// parameters, what is wrong if there are more, unless it is just the number,
/// and the least number to show, because a dict can also give some of them.
#[no_mangle]
pub unsafe extern "C" fn py_check_items(list: *const PyList, rule: *const PyStr, line: i64) {
    guard(|| check_items(list, text(rule), line))
}

unsafe fn check_items(list: *const PyList, rule: &str, line: i64) {
    {
        let parts: Vec<&str> = rule.split('|').collect();
        let number = |i: usize| parts[i].parse::<usize>().unwrap_or(0);
        let (function, least, most) = (parts[0], number(2), number(3));
        let got = number(1) + items(list).len();
        if got < least {
            let names: Vec<&str> = parts[4].split(',').skip(got).take(least - got).collect();
            fail(line, &missing(function, "positional", &names));
        }
        if got > most {
            if !parts[5].is_empty() {
                fail(line, &format!("TypeError: {function}() {}", parts[5]));
            }
            let needs = number(6);
            let takes = if needs == most { most.to_string() } else { format!("from {needs} to {most}") };
            let plural = if (needs, most) == (1, 1) { "" } else { "s" };
            let were = if got == 1 { "was" } else { "were" };
            fail(line, &format!("TypeError: {function}() takes {takes} positional argument{plural} but {got} {were} given"));
        }
    }
}

/// Checks whether `**dict` fits a function. The rule has the parts
/// `function|positional|keyword-only|optional|taken|unfit|rest`: names that must
/// be there, by kind, names that can be there, names that already have a value,
/// names for which the values have the wrong type, and `*` if the function
/// accepts any other name.
#[no_mangle]
pub unsafe extern "C" fn py_check_options(options: *const PyDict, rule: *const PyStr, line: i64) {
    guard(|| check_options(options, text(rule), &[], line))
}

/// Checks whether `*list, **dict` fits a function. The rule has three lines:
/// what the other two checks need, and the names of the parameters that the
/// list can give a value, in order.
#[no_mangle]
pub unsafe extern "C" fn py_check_both(list: *const PyList, options: *const PyDict, rule: *const PyStr, line: i64) {
    guard(|| {
        let parts: Vec<&str> = text(rule).split('\n').collect();
        let names: Vec<&str> = parts[2].split(',').filter(|name| !name.is_empty()).take(items(list).len()).collect();
        check_options(options, parts[1], &names, line);
        check_items(list, parts[0], line);
    })
}

unsafe fn check_options(options: *const PyDict, rule: &str, given: &[&str], line: i64) {
    {
        let parts: Vec<&str> = rule.split('|').collect();
        let function = parts[0];
        let has = |part: usize, name: &str| parts[part].split(',').any(|known| known == name);
        let names: Vec<&str> = dict(options).live().map(|entry| text(entry.key as *const PyStr)).collect();
        for name in &names {
            if has(4, name) || given.contains(name) {
                fail(line, &format!("TypeError: {function}() got multiple values for argument '{name}'"));
            }
            if has(5, name) {
                fail(line, &format!("TypeError: {function}() cannot take '{name}' from '**' here, because its type differs from its default"));
            }
            if !has(1, name) && !has(2, name) && !has(3, name) && parts[6].is_empty() {
                fail(line, &format!("TypeError: {function}() got an unexpected keyword argument '{name}'"));
            }
        }
        for (part, what) in [(1, "positional"), (2, "keyword-only")] {
            let absent: Vec<&str> = parts[part].split(',').filter(|name| !name.is_empty() && !names.contains(name) && !given.contains(name)).collect();
            if !absent.is_empty() {
                fail(line, &missing(function, what, &absent));
            }
        }
    }
}

/// Marks a copy of `object.__dict__`. Compiled code then asks before it changes a dict.
#[no_mangle]
pub unsafe extern "C" fn py_dict_lock(this: *mut PyDict) {
    dict_mut(this).locked = true;
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_check_lock(this: *const PyDict, line: i64) -> u8 {
    if dict(this).locked {
        return raise(line, "TypeError: this copy of __dict__ cannot be changed; change the object or use dict(obj.__dict__)");
    }
    1
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_copy(this: *const PyDict) -> *mut PyDict {
    let this = dict(this);
    retain_values(this.kind, this.live().map(|entry| &entry.key));
    retain_values(this.value_kind(), this.live().map(|entry| &entry.value));
    new_dict(this.kind, this.len, this.entries.clone(), this.first, this.table.clone())
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_keys(this: *const PyDict) -> *mut PyList {
    let this = dict(this);
    let keys: Vec<u64> = this.live().map(|entry| entry.key).collect();
    retain_values(this.kind, &keys);
    new_list(this.kind & 255, keys)
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_values(this: *const PyDict) -> *mut PyList {
    let this = dict(this);
    let values: Vec<u64> = this.live().map(|entry| entry.value).collect();
    retain_values(this.value_kind(), &values);
    new_list(this.value_kind(), values)
}

unsafe fn dict_repr(this: *const PyDict, out: &mut String) {
    let inside = if (*this).kind >> 8 & 255 == KIND_MIXED { Inside::show(this as usize) } else { Some(Inside::PLAIN) };
    let Some(_inside) = inside else { return out.push_str("{...}") };
    let this = dict(this);
    out.push('{');
    for (i, entry) in this.live().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        value_repr(this.kind, entry.key, out);
        out.push_str(": ");
        value_repr(this.value_kind(), entry.value, out);
    }
    out.push('}');
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_to_str(this: *const PyDict) -> *const PyStr {
    guard(|| {
        let mut out = String::new();
        dict_repr(this, &mut out);
        new_str(&out)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_dict_print(this: *const PyDict) {
    guard(|| {
        let mut out = String::new();
        dict_repr(this, &mut out);
        write(&out);
    })
}

// ---- Sets ----

/// A set. The table works exactly as in CPython, so that sets of numbers have
/// the same order. Compiled code reads `len` directly.
#[repr(C)]
pub struct PySet {
    refs: i64,
    /// The number of items.
    len: usize,
    /// The kind of the items.
    kind: i64,
    /// The size is a power of two.
    table: Vec<Place>,
    /// The number of places that are not free, which includes removed items.
    fill: usize,
    /// Where `pop` continues to search.
    finger: usize,
}

#[derive(Clone, Copy)]
struct Place {
    hash: u64,
    key: u64,
}

/// Hashes that no key has: of a place that is free, and of a removed item.
const FREE: u64 = 1 << 63;
const REMOVED: u64 = u64::MAX;
const FREE_PLACE: Place = Place { hash: FREE, key: 0 };

#[inline]
unsafe fn set_hash(kind: i64, key: u64) -> u64 {
    if kind == KIND_INT && key < HASH_PRIME {
        return key;
    }
    if kind == KIND_STR && !raw(key as *const PyStr).is_empty() {
        return hash_key(KIND_STR, key) << 1 >> 2;
    }
    match hash_value(kind, key) as u64 {
        FREE | REMOVED => 1,
        hash => hash,
    }
}

/// Whether comparing keys of this kind may run methods of the program. They can
/// fail, and even change the container that is being searched.
fn keys_call(kind: i64) -> bool {
    matches!(kind & 255, KIND_OBJECT | KIND_TUPLE | KIND_FROZENSET | KIND_MIXED)
}

/// Keys that stay alive for as long as this does.
struct Held {
    kind: i64,
    places: Vec<Place>,
}

impl Held {
    unsafe fn new(kind: i64, places: Vec<Place>) -> Held {
        retain_values(kind, places.iter().map(|place| &place.key));
        Held { kind, places }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        unsafe { release_values(self.kind, self.places.iter().map(|place| &place.key)) }
    }
}

/// A set that is released if making it fails.
struct Unfinished(*mut PySet);

impl Unfinished {
    fn finish(self) -> *mut PySet {
        let set = self.0;
        std::mem::forget(self);
        set
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        unsafe { py_set_release(self.0) }
    }
}

/// Looks at the places for a hash in order until `found` returns something.
#[inline]
fn search<T>(size: usize, hash: u64, mut found: impl FnMut(usize) -> Option<T>) -> T {
    let mask = size - 1;
    let (mut start, mut rest) = (hash as usize & mask, hash);
    loop {
        // Neighbours come first, except near the end.
        let last = if start + 9 <= mask { start + 9 } else { start };
        for at in start..=last {
            if let Some(result) = found(at) {
                return result;
            }
        }
        rest >>= 5;
        start = start.wrapping_mul(5).wrapping_add(1).wrapping_add(rest as usize) & mask;
    }
}

/// Where a key is, or else a place for it.
enum Spot {
    Found(usize),
    Free(usize),
    /// The set has changed during the search.
    Changed,
}

impl PySet {
    fn live(&self) -> impl Iterator<Item = &Place> {
        self.table.iter().filter(|place| !matches!(place.hash, FREE | REMOVED))
    }

    unsafe fn spot(this: *const PySet, hash: u64, key: u64) -> Spot {
        Self::spot_kind::<true>(this, hash, (*this).kind, key)
    }

    /// Like [`Self::spot`], as [`PyDict::find_kind`] is like `find`.
    unsafe fn spot_kind<const SAME: bool>(this: *const PySet, hash: u64, from: i64, key: u64) -> Spot {
        // Small integers are equal if their words are, and never equal to large ones.
        let is_plain = (*this).kind == KIND_INT && (SAME || from == KIND_INT)
            || (*this).kind == KIND_BIG && (SAME || from == KIND_BIG) && is_small(key);
        loop {
            let (size, kind) = ((*this).table.len(), (*this).kind);
            let mut removed = None;
            let spot = search(size, hash, |at| {
                let place = (&(*this).table)[at];
                if place.hash == FREE {
                    return Some(Spot::Free(removed.unwrap_or(at)));
                }
                if place.hash == REMOVED {
                    removed = Some(at);
                }
                if place.hash != hash {
                    return None;
                }
                if is_plain {
                    return (place.key == key).then_some(Spot::Found(at));
                }
                let equal = if SAME { values_equal(kind, place.key, key) } else { kinds_equal(kind, place.key, from, key) };
                if keys_call(kind) {
                    let now = (&(*this).table).get(at).filter(|_| (*this).table.len() == size);
                    if now.is_none_or(|now| (now.hash, now.key) != (hash, place.key)) {
                        return Some(Spot::Changed);
                    }
                }
                equal.then_some(Spot::Found(at))
            });
            if !matches!(spot, Spot::Changed) {
                return spot;
            }
        }
    }

    unsafe fn find(this: *const PySet, hash: u64, key: u64) -> Option<usize> {
        if let Spot::Found(at) = Self::spot(this, hash, key) { Some(at) } else { None }
    }

    /// Whether a value that is in another set is in this one too.
    unsafe fn has(this: *const PySet, other: *const PySet, place: &Place) -> bool {
        matches!(Self::spot_kind::<false>(this, place.hash, (*other).kind, place.key), Spot::Found(_))
    }

    /// Adds a key, unless it is there. The set then becomes an owner of it.
    unsafe fn add(this: *mut PySet, hash: u64, key: u64) {
        let Spot::Free(at) = Self::spot(this, hash, key) else { return };
        let this = &mut *this;
        retain_values(this.kind, &[key]);
        this.len += 1;
        let was_free = this.table[at].hash == FREE;
        this.table[at] = Place { hash, key };
        if was_free {
            this.fill += 1;
            if this.fill * 5 >= (this.table.len() - 1) * 3 {
                this.resize(this.growth());
            }
        }
    }

    /// Adds the items of a list of a kind for which this runs no method of the program.
    unsafe fn add_all<const KIND: i64>(this: *mut PySet, list: *const PyList) {
        for &key in items(list) {
            let hash = set_hash(KIND, key);
            let set = &mut *this;
            // Most keys belong where the search starts.
            let at = hash as usize & (set.table.len() - 1);
            let place = &mut set.table[at];
            if place.hash != FREE {
                if (place.hash, place.key) != (hash, key) {
                    PySet::add(this, hash, key);
                }
                continue;
            }
            *place = Place { hash, key };
            retain_values(KIND, &[key]);
            (set.len, set.fill) = (set.len + 1, set.fill + 1);
            if set.fill * 5 >= (set.table.len() - 1) * 3 {
                set.resize(set.growth());
            }
        }
    }

    fn growth(&self) -> usize {
        if self.len > 50000 { self.len * 2 } else { self.len * 4 }
    }

    /// Makes the table larger than `least` and forgets removed items.
    fn resize(&mut self, least: usize) {
        let size = (least + 1).next_power_of_two().max(8);
        let old = std::mem::replace(&mut self.table, vec![FREE_PLACE; size]);
        self.fill = self.len;
        for place in old {
            if !matches!(place.hash, FREE | REMOVED) {
                self.put(place);
            }
        }
    }

    /// Adds a key that is certainly not there.
    unsafe fn put_new(&mut self, place: Place) {
        retain_values(self.kind, &[place.key]);
        self.put(place);
        (self.len, self.fill) = (self.len + 1, self.fill + 1);
        if self.fill * 5 >= (self.table.len() - 1) * 3 {
            self.resize(self.growth());
        }
    }

    /// Uses the first free place for a key that is not there.
    fn put(&mut self, place: Place) {
        let at = search(self.table.len(), place.hash, |at| (self.table[at].hash == FREE).then_some(at));
        self.table[at] = place;
    }

    unsafe fn discard(this: *mut PySet, hash: u64, key: u64) -> bool {
        let Some(at) = Self::find(this, hash, key) else { return false };
        let this = &mut *this;
        let key = std::mem::replace(&mut this.table[at], Place { hash: REMOVED, key: 0 }).key;
        this.len -= 1;
        release_values(this.kind, &[key]);
        true
    }

    /// Forgets removed items if there are many.
    fn tidy(&mut self) {
        if self.fill - self.len > (self.table.len() - 1) / 4 {
            self.resize(self.growth());
        }
    }

    /// Prepares for up to `more` items.
    fn reserve(&mut self, more: usize) {
        if (self.fill + more) * 5 >= (self.table.len() - 1) * 3 {
            self.resize((self.len + more) * 2);
        }
    }

    /// Adds the items of another set.
    unsafe fn merge(this: *mut PySet, source: *const PySet) {
        let other = set(source);
        if other.len == 0 {
            return;
        }
        (*this).reserve(other.len);
        let kind = (*this).kind;
        let has_removed = (*this).fill != (*this).len;
        if (*this).fill > 0 && !has_removed && kind == other.kind && matches!(kind, KIND_INT | KIND_BIG) && !std::ptr::eq(this, source) {
            // There is room for all items, and comparing small integers needs only their words.
            for place in other.live() {
                if kind == KIND_BIG && !is_small(place.key) {
                    PySet::add(this, place.hash, place.key);
                    continue;
                }
                let this = &mut *this;
                let free = search(this.table.len(), place.hash, |at| match &this.table[at] {
                    Place { hash: FREE, .. } => Some(Some(at)),
                    found => (found.hash == place.hash && found.key == place.key).then_some(None),
                });
                if let Some(at) = free {
                    this.table[at] = *place;
                    (this.len, this.fill) = (this.len + 1, this.fill + 1);
                }
            }
            return;
        }
        if (*this).fill > 0 {
            each_item(source, 0, |place| {
                PySet::add(this, place.hash, place.key);
                true
            });
            return;
        }
        let this = &mut *this;
        retain_values(this.kind, other.live().map(|place| &place.key));
        (this.fill, this.len) = (other.len, other.len);
        if this.table.len() == other.table.len() && other.fill == other.len {
            this.table.copy_from_slice(&other.table);
        } else {
            other.live().for_each(|place| this.put(*place));
        }
    }

    fn clear(&mut self) -> Vec<Place> {
        (self.len, self.fill, self.finger) = (0, 0, 0);
        std::mem::replace(&mut self.table, vec![FREE_PLACE; 8])
    }
}

unsafe fn set<'a>(set: *const PySet) -> &'a PySet {
    check_alive(set);
    &*set
}

unsafe fn set_mut<'a>(set: *mut PySet) -> &'a mut PySet {
    check_alive(set);
    &mut *set
}

fn new_set(kind: i64) -> *mut PySet {
    #[cfg(natrix_check)]
    LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Box::into_raw(Box::new(PySet { refs: 1, len: 0, kind, table: vec![FREE_PLACE; 8], fill: 0, finger: 0 }))
}

unsafe fn copy_set(other: *const PySet) -> *mut PySet {
    let result = new_set(set(other).kind);
    PySet::merge(result, other);
    result
}

const FROM_CONSTANTS: i64 = 1;
const FROM_DICT: i64 = 2;
const CONSTANT_IN_LOOP: i64 = 3;

/// Makes a set of a list's items. `source` says where they are from.
#[no_mangle]
pub unsafe extern "C" fn py_set_new(list: *const PyList, source: i64) -> *mut PySet {
    guard_keys((*list).kind, || set_of_list(list, source))
}

unsafe fn set_of_list(list: *const PyList, source: i64) -> *mut PySet {
    let kind = (*list).kind;
    let result = Unfinished(new_set(kind));
    if source == FROM_DICT {
        set_mut(result.0).reserve(items(list).len());
    }
    match kind {
        KIND_INT => PySet::add_all::<KIND_INT>(result.0, list),
        KIND_STR => PySet::add_all::<KIND_STR>(result.0, list),
        _ => {
            each_item(list as *const PySet, WITH_LIST, |place| {
                PySet::add(result.0, place.hash, place.key);
                true
            });
        }
    }
    let result = result.finish();
    if !matches!(source, FROM_CONSTANTS | CONSTANT_IN_LOOP) {
        return result;
    }
    // CPython's compiler makes a set of constants, then another one from its
    // items, and copies that when the program runs, unless a loop uses it.
    let second = new_set(kind);
    set(result).live().for_each(|place| set_mut(second).put_new(*place));
    py_set_release(result);
    if source == CONSTANT_IN_LOOP {
        return second;
    }
    let third = copy_set(second);
    py_set_release(second);
    third
}

#[no_mangle]
pub unsafe extern "C" fn py_set_release(this: *mut PySet) {
    if this.is_null() {
        return;
    }
    check_alive(this);
    (*this).refs -= 1;
    if (*this).refs == 0 {
        release_places((*this).kind, &std::mem::take(&mut (*this).table));
        #[cfg(not(natrix_check))]
        drop(Box::from_raw(this));
        #[cfg(natrix_check)]
        {
            // Kept, marked as dead, so that later use is noticed.
            (*this).refs = DEAD;
            LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

unsafe fn release_places(kind: i64, table: &[Place]) {
    let live = table.iter().filter(|place| !matches!(place.hash, FREE | REMOVED));
    release_values(kind, live.map(|place| &place.key));
}

#[no_mangle]
pub unsafe extern "C" fn py_set_add(this: *mut PySet, key: u64) {
    let kind = set(this).kind;
    guard_keys(kind, || PySet::add(this, set_hash(kind, key), key))
}

#[no_mangle]
pub unsafe extern "C" fn py_set_discard(this: *mut PySet, key: u64) {
    let kind = set(this).kind;
    guard_keys(kind, || PySet::discard(this, set_hash(kind, key), key));
}

#[no_mangle]
pub unsafe extern "C" fn py_set_remove(this: *mut PySet, key: u64, line: i64) {
    let kind = set(this).kind;
    guard_keys(kind, || {
        if !PySet::discard(this, set_hash(kind, key), key) {
            guard(|| key_error(kind, key, line))
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_set_pop(this: *mut PySet, line: i64) -> u64 {
    let this = set_mut(this);
    if this.len == 0 {
        return raise(line, "KeyError: 'pop from an empty set'");
    }
    let mask = this.table.len() - 1;
    let mut at = this.finger & mask;
    while matches!(this.table[at].hash, FREE | REMOVED) {
        at = (at + 1) & mask;
    }
    this.finger = at + 1;
    this.len -= 1;
    std::mem::replace(&mut this.table[at], Place { hash: REMOVED, key: 0 }).key
}

#[no_mangle]
pub unsafe extern "C" fn py_set_clear(this: *mut PySet) {
    let kind = set(this).kind;
    let table = set_mut(this).clear();
    release_places(kind, &table);
}

#[no_mangle]
pub unsafe extern "C" fn py_set_copy(this: *const PySet) -> *mut PySet {
    copy_set(this)
}

#[no_mangle]
pub unsafe extern "C" fn py_set_contains(this: *const PySet, key: u64) -> u8 {
    let kind = set(this).kind;
    guard_keys(kind, || PySet::find(this, set_hash(kind, key), key).is_some() as u8)
}

/// The index of the next item, or -1 at the end.
#[no_mangle]
pub unsafe extern "C" fn py_set_next(this: *const PySet, from: i64, len: i64, line: i64) -> i64 {
    let this = set(this);
    if this.len as i64 != len {
        return raise(line, "RuntimeError: Set changed size during iteration");
    }
    let rest = this.table.get(from as usize..).unwrap_or(&[]);
    match rest.iter().position(|place| !matches!(place.hash, FREE | REMOVED)) {
        Some(offset) => from + offset as i64,
        None => -1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_set_entry(this: *const PySet, index: i64) -> u64 {
    set(this).table[index as usize].key
}

#[no_mangle]
pub unsafe extern "C" fn py_set_items(this: *const PySet) -> *mut PyList {
    let this = set(this);
    let items: Vec<u64> = this.live().map(|place| place.key).collect();
    retain_values(this.kind, &items);
    new_list(this.kind, items)
}

/// What to do with two sets. The second one can also be a list.
const UNION: i64 = 0;
const INTERSECTION: i64 = 1;
const DIFFERENCE: i64 = 2;
const SYMMETRIC: i64 = 3;
const WITH_LIST: i64 = 8;

/// Goes through the items of a set or list with their hashes, until `run` says
/// that it has seen enough. Returns whether it never did.
#[inline]
unsafe fn each_item(other: *const PySet, code: i64, mut run: impl FnMut(Place) -> bool) -> bool {
    if code & WITH_LIST != 0 {
        let list = other as *const PyList;
        let kind = (*list).kind;
        let mut index = 0;
        while let Some(key) = items(list).get(index).copied() {
            index += 1;
            let _held = keys_call(kind).then(|| Held::new(kind, vec![Place { hash: 0, key }]));
            if !run(Place { hash: set_hash(kind, key), key }) {
                return false;
            }
        }
        return true;
    }
    let kind = set(other).kind;
    if keys_call(kind) {
        let held = Held::new(kind, set(other).live().copied().collect());
        return held.places.iter().all(|place| run(*place));
    }
    set(other).live().all(|place| run(*place))
}

/// Changes a set. The other one is a different object.
unsafe fn change_set(this: *mut PySet, other: *const PySet, code: i64) {
    match code {
        UNION => PySet::merge(this, other),
        _ if code == UNION | WITH_LIST && (*(other as *const PyList)).kind == KIND_INT => PySet::add_all::<KIND_INT>(this, other as *const PyList),
        _ if code == UNION | WITH_LIST && (*(other as *const PyList)).kind == KIND_STR => PySet::add_all::<KIND_STR>(this, other as *const PyList),
        _ if code == UNION | WITH_LIST => {
            each_item(other, code, |place| {
                PySet::add(this, place.hash, place.key);
                true
            });
        }
        _ if code & 3 == DIFFERENCE => {
            each_item(other, code, |place| {
                PySet::discard(this, place.hash, place.key);
                true
            });
            set_mut(this).tidy();
        }
        SYMMETRIC => {
            each_item(other, code, |place| {
                if !PySet::discard(this, place.hash, place.key) {
                    PySet::add(this, place.hash, place.key);
                }
                true
            });
        }
        _ if code & 3 == SYMMETRIC => {
            let other = Unfinished(set_of_list(other as *const PyList, 0));
            change_set(this, other.0, SYMMETRIC);
        }
        _ => {
            let result = combine_sets(this, other, code);
            std::mem::swap(set_mut(this), set_mut(result));
            // The number of owners stays with the object.
            std::mem::swap(&mut (*this).refs, &mut (*result).refs);
            py_set_release(result);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_set_update(this: *mut PySet, other: *const PySet, code: i64) {
    match code {
        UNION | INTERSECTION if this as *const PySet == other => {}
        DIFFERENCE | SYMMETRIC if this as *const PySet == other => py_set_clear(this),
        _ => guard_keys(set(this).kind, || change_set(this, other, code)),
    }
}

/// Makes a new set.
#[no_mangle]
pub unsafe extern "C" fn py_set_combine(this: *const PySet, other: *const PySet, code: i64) -> *mut PySet {
    guard_keys(set(this).kind, || combine_sets(this, other, code))
}

unsafe fn combine_sets(this: *const PySet, other: *const PySet, code: i64) -> *mut PySet {
    let is_set = code & WITH_LIST == 0;
    let same = this == other;
    match code & 3 {
        INTERSECTION if same => copy_set(this),
        INTERSECTION => {
            // Go through the smaller one.
            let swap = is_set && set(other).len > set(this).len;
            let (large, small) = if swap { (other, this) } else { (this, other) };
            let result = Unfinished(new_set(set(this).kind));
            // Each item of a set is there once, but comparing objects can do anything.
            let is_new = is_set && !keys_call(set(this).kind);
            each_item(small, code, |place| {
                if PySet::find(large, place.hash, place.key).is_some() {
                    if is_new {
                        set_mut(result.0).put_new(place);
                    } else {
                        PySet::add(result.0, place.hash, place.key);
                    }
                }
                true
            });
            result.finish()
        }
        DIFFERENCE if is_set && set(this).len >> 2 <= set(other).len => {
            let result = Unfinished(new_set(set(this).kind));
            each_item(this, 0, |place| {
                if PySet::find(other, place.hash, place.key).is_none() {
                    PySet::add(result.0, place.hash, place.key);
                }
                true
            });
            result.finish()
        }
        SYMMETRIC => {
            let result = Unfinished(if is_set { copy_set(other) } else { set_of_list(other as *const PyList, 0) });
            if same {
                py_set_clear(result.0);
            } else {
                change_set(result.0, this, SYMMETRIC);
            }
            result.finish()
        }
        _ => {
            let result = Unfinished(copy_set(this));
            if !same {
                change_set(result.0, other, code);
            }
            result.finish()
        }
    }
}

/// Which question about two sets to answer.
const SUBSET: i64 = 0;
const PROPER_SUBSET: i64 = 1;
const SUPERSET: i64 = 2;
const PROPER_SUPERSET: i64 = 3;
const EQUAL: i64 = 5;

#[no_mangle]
pub unsafe extern "C" fn py_set_compare(this: *const PySet, other: *const PySet, code: i64) -> u8 {
    guard_keys(set(this).kind, || compare_sets(this, other, code) as u8)
}

unsafe fn compare_sets(a: *const PySet, b: *const PySet, code: i64) -> bool {
    if code & WITH_LIST != 0 {
        let b = Unfinished(set_of_list(b as *const PyList, 0));
        return compare_sets(a, b.0, code & !WITH_LIST);
    }
    let (a_len, b_len) = (set(a).len, set(b).len);
    let within = |a, b| each_item(a, 0, |place| PySet::has(b, a, &place));
    match code {
        SUBSET => a_len <= b_len && within(a, b),
        PROPER_SUBSET => a_len < b_len && within(a, b),
        SUPERSET => b_len <= a_len && within(b, a),
        PROPER_SUPERSET => b_len < a_len && within(b, a),
        EQUAL => a_len == b_len && within(a, b),
        // Whether they have nothing in common.
        _ => each_item(a, 0, |place| !PySet::has(b, a, &place)),
    }
}

/// The same as in CPython. It does not depend on the order of the items.
unsafe fn frozenset_hash(this: *const PySet) -> i64 {
    let this = set(this);
    let shuffled = this.live().fold(0, |hash, place| {
        hash ^ (place.hash ^ 89_869_747 ^ place.hash << 16).wrapping_mul(3_644_798_167)
    });
    let hash = shuffled ^ (this.len as u64 + 1).wrapping_mul(1_927_868_237);
    let hash = (hash ^ hash >> 11 ^ hash >> 25).wrapping_mul(69_069).wrapping_add(907_133_923);
    if hash == u64::MAX { 590_923_713 } else { hash as i64 }
}

unsafe fn set_repr(this: *const PySet, out: &mut String) {
    let this = set(this);
    if this.len == 0 {
        return out.push_str("set()");
    }
    out.push('{');
    for (i, place) in this.live().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        value_repr(this.kind, place.key, out);
    }
    out.push('}');
}

#[no_mangle]
pub unsafe extern "C" fn py_set_to_str(this: *const PySet) -> *const PyStr {
    guard(|| {
        let mut out = String::new();
        set_repr(this, &mut out);
        new_str(&out)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_set_print(this: *const PySet) {
    guard(|| {
        let mut out = String::new();
        set_repr(this, &mut out);
        write(&out);
    })
}

// ---- Formatting ----

/// A format such as `>8.2f`, see "Format Specification Mini-Language" in the
/// Python documentation.
struct Spec {
    fill: char,
    /// One of `<`, `>`, `^` and `=`, which pads after the sign.
    align: char,
    sign: char,
    no_negative_zero: bool,
    alternate: bool,
    width: usize,
    /// `,` or `_`
    separator: Option<char>,
    precision: Option<usize>,
    /// The type, such as `f`, or a space if there is none.
    kind: char,
}

const MAX_PRECISION: usize = u16::MAX as usize;

impl Spec {
    fn parse(spec: &str, type_name: &str, line: i64) -> Spec {
        let chars: Vec<char> = spec.chars().collect();
        let mut at = 0;
        let is_align = |i: usize| chars.get(i).is_some_and(|c| "<>^=".contains(*c));
        let default_align = if type_name == "str" { '<' } else { '>' };
        let mut result = Spec {
            fill: ' ',
            align: default_align,
            sign: '-',
            no_negative_zero: false,
            alternate: false,
            width: 0,
            separator: None,
            precision: None,
            kind: ' ',
        };
        let (mut has_fill, mut has_align) = (false, false);
        if is_align(1) {
            (result.fill, result.align) = (chars[0], chars[1]);
            (has_fill, has_align) = (true, true);
            at = 2;
        } else if is_align(0) {
            result.align = chars[0];
            has_align = true;
            at = 1;
        }
        let eat = |at: &mut usize, options: &str| {
            let c = chars.get(*at).copied().filter(|c| options.contains(*c));
            *at += c.is_some() as usize;
            c
        };
        let sign = eat(&mut at, " +-");
        result.sign = sign.unwrap_or('-');
        result.no_negative_zero = eat(&mut at, "z").is_some();
        result.alternate = eat(&mut at, "#").is_some();
        if !has_fill && eat(&mut at, "0").is_some() {
            result.fill = '0';
            if !has_align && default_align == '>' {
                result.align = '=';
            }
        }
        let number = |at: &mut usize| {
            let start = *at;
            while chars.get(*at).is_some_and(|c| c.is_ascii_digit()) {
                *at += 1;
            }
            let digits: String = chars[start..*at].iter().collect();
            if digits.is_empty() {
                return None;
            }
            match digits.parse::<i64>() {
                Ok(number) => Some(number as usize),
                Err(_) => fail(line, "ValueError: Too many decimal digits in format string"),
            }
        };
        result.width = number(&mut at).unwrap_or(0);
        result.separator = eat(&mut at, ",_");
        if result.separator.is_some() {
            if let Some(second) = eat(&mut at, ",_") {
                let same = Some(second) == result.separator;
                let what = if same { format!("Cannot specify '{second}' with '{second}'.") } else { "Cannot specify both ',' and '_'.".into() };
                fail(line, &format!("ValueError: {what}"));
            }
        }
        if eat(&mut at, ".").is_some() {
            result.precision = number(&mut at);
            if result.precision.is_none() {
                fail(line, "ValueError: Format specifier missing precision");
            }
        }
        match chars[at..] {
            [] => {}
            [kind] => result.kind = kind,
            _ => fail(line, &format!("ValueError: Invalid format specifier '{spec}' for object of type '{type_name}'")),
        }
        let kind = result.kind;
        let known = match type_name {
            "str" => " s",
            "float" => " eEfFgGn%",
            "complex" => " eEfFgGn",
            _ => " bcdoxXneEfFgG%",
        };
        if !known.contains(kind) {
            fail(line, &format!("ValueError: Unknown format code '{kind}' for object of type '{type_name}'"));
        }
        if let Some(separator) = result.separator {
            let kind = if type_name == "str" { 's' } else { kind };
            if !" deEfFgG%".contains(kind) && !(separator == '_' && "boxX".contains(kind)) {
                fail(line, &format!("ValueError: Cannot specify '{separator}' with '{kind}'."));
            }
        }
        if type_name == "str" {
            let problem = match () {
                _ if sign == Some(' ') => "Space not allowed in string format specifier",
                _ if sign.is_some() => "Sign not allowed in string format specifier",
                _ if result.no_negative_zero => "Negative zero coercion (z) not allowed in string format specifier",
                _ if result.alternate => "Alternate form (#) not allowed in string format specifier",
                _ if result.align == '=' => "'=' alignment not allowed in string format specifier",
                _ => return result,
            };
            fail(line, &format!("ValueError: {problem}"));
        }
        result
    }

    /// Whether numbers only need a sign, and padding in front.
    fn is_simple(&self) -> bool {
        self.separator.is_none()
            && !self.alternate
            && !self.no_negative_zero
            && matches!(self.align, '>' | '=')
            && self.fill.is_ascii()
            && self.width <= 64
    }

    /// Puts together a number: `digits` is its integer part, `rest` what comes
    /// after that.
    fn number(&self, negative: bool, prefix: &str, digits: &str, rest: &str, group: usize) -> *const PyStr {
        let sign = match self.sign {
            _ if negative => "-",
            '+' => "+",
            ' ' => " ",
            _ => "",
        };
        let fixed = sign.len() + prefix.len() + rest.len();
        // Zeros used as padding are grouped like the other digits.
        let zeros = self.fill == '0' && self.align == '=' && !digits.is_empty();
        match self.separator {
            Some(separator) if !digits.is_empty() => {
                let least = if zeros { self.width.saturating_sub(fixed) } else { 0 };
                self.pad(&[sign, prefix], &[&group_digits(digits, separator, group, least), rest])
            }
            _ => self.pad(&[sign, prefix], &[digits, rest]),
        }
    }

    /// Joins the parts and pads them to the width; with the alignment `=`,
    /// between the start and the end.
    fn pad(&self, start: &[&str], end: &[&str]) -> *const PyStr {
        let count = |parts: &[&str]| parts.iter().map(|part| part.chars().count()).sum::<usize>();
        let size: usize = start.iter().chain(end).map(|part| part.len()).sum();
        let chars = count(start) + count(end);
        let missing = self.width.saturating_sub(chars);
        let (left, middle, right) = match self.align {
            '<' => (0, 0, missing),
            '^' => (missing / 2, 0, missing - missing / 2),
            '=' => (0, missing, 0),
            _ => (missing, 0, 0),
        };
        let mut buffer = [0; 4];
        let fill: &str = self.fill.encode_utf8(&mut buffer);
        let result = heap::allocate(size.saturating_add(missing.saturating_mul(fill.len())));
        let repeat = |count| (0..count).for_each(|_| unsafe { push(result, fill, 1) });
        let write = |parts: &[&str]| parts.iter().for_each(|part| unsafe { push(result, part, 0) });
        repeat(left);
        write(start);
        repeat(middle);
        write(end);
        repeat(right);
        unsafe { (*result).chars += chars };
        result
    }
}

/// Calls `format` with a parsed format. The latest one written in the program is
/// remembered for each type, because loops use the same ones over and over.
unsafe fn with_spec(
    spec: *const PyStr,
    type_name: &'static str,
    line: i64,
    format: impl FnOnce(&Spec) -> *const PyStr,
) -> *const PyStr {
    const PLACES: usize = 16;
    struct Cache(std::cell::UnsafeCell<[Option<(*const PyStr, &'static str, Spec)>; PLACES]>);
    // Only the thread that runs the program formats values.
    unsafe impl Sync for Cache {}
    static CACHE: Cache = Cache(std::cell::UnsafeCell::new([const { None }; PLACES]));

    let source = text(spec);
    // Other strings can be freed, and their address used again.
    if (*spec).refs != IMMORTAL {
        return format(&Spec::parse(source, type_name, line));
    }
    let place = &mut (*CACHE.0.get())[spec as usize / 8 % PLACES];
    match place {
        Some((known, name, parsed)) if *known == spec && *name == type_name => format(parsed),
        _ => format(&place.insert((spec, type_name, Spec::parse(source, type_name, line))).2),
    }
}

/// Inserts separators between groups of digits, and leading zeros until the
/// result has at least `least` characters.
fn group_digits(digits: &str, separator: char, group: usize, least: usize) -> String {
    let mut digits = digits.bytes().rev().peekable();
    let mut result = Vec::with_capacity(32);
    loop {
        for i in 0..group {
            // A separator is always followed by a digit.
            if digits.peek().is_some() || result.len() < least || i == 0 {
                result.push(digits.next().unwrap_or(b'0'));
            }
        }
        if digits.peek().is_none() && result.len() >= least {
            break;
        }
        result.push(separator as u8);
    }
    result.reverse();
    String::from_utf8(result).unwrap()
}

/// Writes a number with `decimals` digits after the point directly into a new text.
/// Most formats only need this, and it takes no steps in between. For a spec that
/// [`Spec::is_simple`].
fn simple_number(negative: bool, mut value: u64, decimals: usize, spec: &Spec) -> *const PyStr {
    let sign = match spec.sign {
        _ if negative => b'-',
        '-' => 0,
        sign => sign as u8,
    };
    let mut digits = 1;
    let mut rest = value / 10;
    while rest > 0 {
        digits += 1;
        rest /= 10;
    }
    let size = digits.max(decimals + 1) + (decimals > 0) as usize;
    let total = (size + (sign != 0) as usize).max(spec.width);
    let result = heap::allocate(total);
    unsafe {
        let start = bytes(result) as *mut u8;
        let mut at = total;
        let mut put = |c: u8| {
            at -= 1;
            start.add(at).write(c);
        };
        for i in 0..size {
            if decimals > 0 && i == decimals {
                put(b'.');
            } else {
                put(b'0' + (value % 10) as u8);
                value /= 10;
            }
        }
        let missing = total - size - (sign != 0) as usize;
        if sign != 0 && spec.align == '>' {
            put(sign);
        }
        (0..missing).for_each(|_| put(spec.fill as u8));
        if sign != 0 && spec.align != '>' {
            put(sign);
        }
        ((*result).len, (*result).chars) = (total, total);
    }
    result
}

fn format_int(n: i64, spec: &Spec, line: i64) -> *const PyStr {
    let size = n.unsigned_abs();
    if matches!(spec.kind, ' ' | 'd') && spec.precision.is_none() && spec.is_simple() {
        return simple_number(n < 0, size, 0, spec);
    }
    let mut buffer = [0; 20];
    let text;
    let (prefix, digits) = match spec.kind {
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%' => return format_float(n as f64, spec, line),
        'b' => ("0b", { text = format!("{size:b}"); &text[..] }),
        'o' => ("0o", { text = format!("{size:o}"); &text[..] }),
        'x' => ("0x", { text = format!("{size:x}"); &text[..] }),
        'X' => ("0X", { text = format!("{size:X}"); &text[..] }),
        _ => ("", int_repr(n, &mut buffer).trim_start_matches('-')),
    };
    if spec.precision.is_some() {
        fail(line, "ValueError: Precision not allowed in integer format specifier");
    }
    if spec.no_negative_zero {
        fail(line, "ValueError: Negative zero coercion (z) not allowed in format specifier for integers");
    }
    if spec.kind == 'c' {
        if spec.sign != '-' {
            fail(line, "ValueError: Sign not allowed with integer format specifier 'c'");
        }
        if spec.alternate {
            fail(line, "ValueError: Alternate form (#) not allowed with integer format specifier 'c'");
        }
        let Some(c) = u32::try_from(n).ok().and_then(char::from_u32) else {
            fail(line, "OverflowError: %c arg not in range(0x110000)");
        };
        return spec.pad(&[], &[c.encode_utf8(&mut [0; 4])]);
    }
    let group = if prefix.is_empty() { 3 } else { 4 };
    spec.number(n < 0, if spec.alternate { prefix } else { "" }, digits, "", group)
}

/// Formats with an exponent of at least two digits, as Python does.
fn scientific(n: f64, decimals: usize) -> (String, i32) {
    let text = format!("{n:.decimals$e}");
    let (digits, exponent) = text.split_once('e').unwrap();
    (digits.to_string(), exponent.parse().unwrap())
}

fn exponent_text(exponent: i32) -> String {
    format!("e{}{:02}", if exponent < 0 { '-' } else { '+' }, exponent.abs())
}

fn format_float(n: f64, spec: &Spec, line: i64) -> *const PyStr {
    if spec.precision.is_some_and(|p| p > MAX_PRECISION) {
        fail(line, "ValueError: precision too big");
    }
    if spec.kind == 'f' && spec.is_simple() {
        let decimals = spec.precision.unwrap_or(6);
        if let Some(value) = fixed_digits(n.abs(), decimals) {
            return simple_number(n.is_sign_negative(), value as u64, decimals, spec);
        }
    }
    let percent = spec.kind == '%';
    let size = if percent { n.abs() * 100.0 } else { n.abs() };
    let upper = spec.kind.is_ascii_uppercase();
    let mut negative = n.is_sign_negative() && !n.is_nan();
    if !size.is_finite() {
        let name = if n.is_nan() { "nan" } else { "inf" };
        let name = if upper { name.to_uppercase() } else { name.to_string() };
        return spec.number(negative, "", "", &(name + if percent { "%" } else { "" }), 3);
    }
    let mut exponent = String::new();
    let mut digits = match (spec.kind.to_ascii_lowercase(), spec.precision) {
        ('f' | '%', precision) => {
            let decimals = precision.unwrap_or(6);
            match fixed_digits(size, decimals) {
                Some(value) => {
                    let mut buffer = [b'0'; 20];
                    let len = int_repr(value, &mut buffer).len().max(decimals + 1);
                    let all = std::str::from_utf8(&buffer[20 - len..]).unwrap();
                    let (whole, rest) = all.split_at(len - decimals);
                    let mut text = String::with_capacity(len + 2);
                    text.push_str(whole);
                    if decimals > 0 {
                        text.push('.');
                        text.push_str(rest);
                    }
                    text
                }
                None => format!("{size:.decimals$}"),
            }
        }
        ('e', precision) => {
            let (digits, power) = scientific(size, precision.unwrap_or(6));
            exponent = exponent_text(power);
            digits
        }
        (' ', None) => {
            let mut buffer = [0; 32];
            let text = float_repr(size, &mut buffer);
            let (digits, power) = text.split_once('e').unwrap_or((text, ""));
            if !power.is_empty() {
                exponent = format!("e{power}");
            }
            digits.to_string()
        }
        (kind, precision) => {
            let precision = precision.unwrap_or(6).max(1);
            let (mut digits, power) = scientific(size, precision - 1);
            // Without a type, there is always a digit after the point.
            let limit = precision as i32 - (kind == ' ') as i32;
            let fixed = power >= -4 && power < limit;
            if fixed {
                digits = format!("{size:.*}", (precision as i32 - 1 - power) as usize);
            } else {
                exponent = exponent_text(power);
            }
            if digits.contains('.') && !spec.alternate {
                digits.truncate(digits.trim_end_matches('0').trim_end_matches('.').len());
            }
            if fixed && kind == ' ' && !digits.contains('.') {
                digits.push_str(".0");
            }
            digits
        }
    };
    if spec.alternate && !digits.contains('.') {
        digits.push('.');
    }
    if spec.no_negative_zero && digits.bytes().all(|c| matches!(c, b'0' | b'.')) {
        negative = false;
    }
    let point = digits.find('.').unwrap_or(digits.len());
    if upper {
        exponent.make_ascii_uppercase();
    }
    digits.push_str(&exponent);
    if percent {
        digits.push('%');
    }
    spec.number(negative, "", &digits[..point], &digits[point..], 3)
}

#[no_mangle]
pub unsafe extern "C" fn py_format_int(n: i64, spec: *const PyStr, line: i64) -> *const PyStr {
    guard(|| {
        if text(spec).is_empty() {
            return py_int_to_str(n);
        }
        with_spec(spec, "int", line, |spec| format_int(n, spec, line))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_format_bool(b: u8, spec: *const PyStr, line: i64) -> *const PyStr {
    guard(|| {
        if text(spec).is_empty() {
            return py_bool_to_str(b);
        }
        with_spec(spec, "bool", line, |spec| format_int(b as i64, spec, line))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_format_float(n: f64, spec: *const PyStr, line: i64) -> *const PyStr {
    guard(|| {
        with_spec(spec, "float", line, |spec| format_float(n, spec, line))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_format_str(s: *const PyStr, spec: *const PyStr, line: i64) -> *const PyStr {
    guard(|| {
        let text = text(s);
        with_spec(spec, "str", line, |spec| {
            let end = spec.precision.and_then(|chars| text.char_indices().nth(chars)).map_or(text.len(), |(i, _)| i);
            spec.pad(&[], &[&text[..end]])
        })
    })
}

/// What Python calls the type of a value.
unsafe fn type_name(kind: i64, value: u64) -> &'static str {
    let (kind, value) = resolve(kind, value);
    match kind {
        KIND_INT | KIND_BIG => "int",
        KIND_FLOAT => "float",
        KIND_COMPLEX => "complex",
        KIND_BOOL => "bool",
        KIND_STR => "str",
        KIND_BYTES => "bytes",
        KIND_LIST => "list",
        KIND_DICT => "dict",
        KIND_TUPLE => "tuple",
        KIND_SET => "set",
        KIND_FROZENSET => "frozenset",
        KIND_OBJECT => class_name(value as *const PyObject),
        KIND_ITEMS => "dict_items",
        KIND_KEYS => "dict_keys",
        KIND_VALUES => "dict_values",
        KIND_GENERATOR => generator_type_name(value as *const PyGenerator),
        KIND_TASK => "Task",
        _ => "NoneType",
    }
}

/// `format % values`, where the values are in a tuple.
#[no_mangle]
pub unsafe extern "C" fn py_str_percent(format: *const PyStr, values: *const PyTuple, line: i64) -> *const PyStr {
    percent(format, values, false, line)
}

/// The same for bytes: in `format` and in the result, each character stands for a byte.
#[no_mangle]
pub unsafe extern "C" fn py_bytes_percent(format: *const PyStr, values: *const PyTuple, line: i64) -> *const PyStr {
    percent(format, values, true, line)
}

/// The text in which each byte is a character.
unsafe fn bytes_as_text(data: u64) -> String {
    raw(data as *const PyStr).iter().map(|byte| *byte as char).collect()
}

unsafe fn percent(format: *const PyStr, values: *const PyTuple, for_bytes: bool, line: i64) -> *const PyStr {
    guard(|| {
        let chars: Vec<char> = text(format).chars().collect();
        let (tuple, values) = (values, tuple_items(values));
        let mut out = String::new();
        let (mut at, mut used) = (0, 0);
        // Only a dict has values with names, and then it is the only value.
        let mapping = match values {
            [value] => match resolve(tuple_kind(tuple, 0), *value) {
                (KIND_DICT, value) => Some(dict(value as *const PyDict)),
                _ => None,
            },
            _ => None,
        };
        let mut next = || {
            let Some(value) = values.get(used) else { fail(line, "TypeError: not enough arguments for format string") };
            used += 1;
            resolve(tuple_kind(tuple, used - 1), *value)
        };
        while at < chars.len() {
            let c = chars[at];
            at += 1;
            if c != '%' {
                out.push(c);
                continue;
            }
            let peek = |at: usize| match chars.get(at) {
                Some(c) => *c,
                None => fail(line, "ValueError: incomplete format"),
            };
            let mut named = None;
            if peek(at) == '(' {
                let Some(mapping) = mapping else { fail(line, "TypeError: format requires a mapping") };
                let (start, mut depth) = (at + 1, 1);
                while depth > 0 {
                    at += 1;
                    match chars.get(at) {
                        Some('(') => depth += 1,
                        Some(')') => depth -= 1,
                        Some(_) => {}
                        None => fail(line, "ValueError: incomplete format key"),
                    }
                }
                let key = new_str(&chars[start..at].iter().collect::<String>());
                at += 1;
                let key = if for_bytes {
                    let data = py_bytes_from_text(key);
                    py_release(key as *mut PyStr);
                    data
                } else {
                    key
                };
                let wanted = if for_bytes { KIND_BYTES } else { KIND_STR };
                let found = if mapping.kind & 255 == wanted { PyDict::find(mapping, hash_key(KIND_STR, key as u64), key as u64) } else { None };
                let Some(index) = found else {
                    if for_bytes {
                        missing_bytes(key, line);
                    }
                    let name = text(key).to_string();
                    py_release(key as *mut PyStr);
                    missing_key(&name, line);
                };
                py_release(key as *mut PyStr);
                named = Some(resolve(mapping.value_kind(), mapping.entries[index].value));
            }
            let (mut left, mut zeros, mut alternate, mut sign) = (false, false, false, "");
            loop {
                match peek(at) {
                    '-' => left = true,
                    '0' => zeros = true,
                    '#' => alternate = true,
                    '+' => sign = "+",
                    ' ' if sign.is_empty() => sign = " ",
                    ' ' => {}
                    _ => break,
                }
                at += 1;
            }
            let mut number = |at: &mut usize| {
                if peek(*at) == '*' {
                    *at += 1;
                    return match next() {
                        (KIND_INT | KIND_BOOL, value) => value as i64,
                        _ => fail(line, "TypeError: * wants int"),
                    };
                }
                let mut number = 0i64;
                while let Some(digit) = peek(*at).to_digit(10) {
                    number = number * 10 + digit as i64;
                    if number > i32::MAX as i64 {
                        fail(line, "ValueError: width too big");
                    }
                    *at += 1;
                }
                number
            };
            let width = number(&mut at);
            left |= width < 0;
            let width = width.unsigned_abs() as usize;
            let mut precision = None;
            if peek(at) == '.' {
                at += 1;
                precision = Some(number(&mut at).max(0) as usize);
            }
            while matches!(peek(at), 'h' | 'l' | 'L') {
                at += 1;
            }
            let code = peek(at);
            at += 1;
            if code == '%' {
                out.push('%');
                continue;
            }
            let (kind, value) = named.unwrap_or_else(&mut next);
            let (start, body) = match code {
                's' | 'b' if for_bytes => {
                    if kind != KIND_BYTES {
                        let name = type_name(kind, value);
                        fail(line, &format!("TypeError: %b requires a bytes-like object, or an object that implements __bytes__, not '{name}'"));
                    }
                    let mut body = bytes_as_text(value);
                    if let Some(precision) = precision {
                        body = body.chars().take(precision).collect();
                    }
                    zeros = false;
                    (String::new(), body)
                }
                's' | 'r' | 'a' => {
                    // In bytes, %r means %a.
                    let code = if for_bytes { 'a' } else { code };
                    let mut body = String::new();
                    match kind {
                        KIND_STR if code == 's' => body.push_str(text(value as *const PyStr)),
                        KIND_OBJECT if code == 's' => {
                            let result = object_to_str(value as *mut PyObject);
                            body.push_str(text(result));
                            py_release(result as *mut PyStr);
                        }
                        _ => value_repr(kind, value, &mut body),
                    }
                    if code == 'a' {
                        body = ascii(&body);
                    }
                    if let Some(precision) = precision {
                        body = body.chars().take(precision).collect();
                    }
                    zeros = false;
                    (String::new(), body)
                }
                'c' if for_bytes => {
                    let c = match kind {
                        KIND_INT | KIND_BOOL | KIND_BIG => match u8::try_from(if kind == KIND_BIG { -1 } else { value as i64 }) {
                            Ok(byte) => byte as char,
                            Err(_) => fail(line, "OverflowError: %c arg not in range(256)"),
                        },
                        KIND_BYTES if raw(value as *const PyStr).len() == 1 => raw(value as *const PyStr)[0] as char,
                        _ => fail(line, "TypeError: %c requires an integer in range(256) or a single byte"),
                    };
                    zeros = false;
                    (String::new(), c.to_string())
                }
                'c' => {
                    let c = match kind {
                        KIND_INT | KIND_BOOL => u32::try_from(value as i64).ok().and_then(char::from_u32),
                        KIND_BIG => None,
                        KIND_STR if (*(value as *const PyStr)).chars == 1 => text(value as *const PyStr).chars().next(),
                        _ => fail(line, "TypeError: %c requires int or char"),
                    };
                    let Some(c) = c else { fail(line, "OverflowError: %c arg not in range(0x110000)") };
                    zeros = false;
                    (String::new(), c.to_string())
                }
                'd' | 'i' | 'u' | 'o' | 'x' | 'X' if kind == KIND_BIG => {
                    let (negative, digits) = big_digits(value, code);
                    let prefix = match code {
                        'o' => "0o",
                        'x' => "0x",
                        'X' => "0X",
                        _ => "",
                    };
                    let sign = if negative { "-" } else { sign };
                    let prefix = if alternate { prefix } else { "" };
                    let missing = precision.unwrap_or(0).saturating_sub(digits.len());
                    (format!("{sign}{prefix}"), "0".repeat(missing) + &digits)
                }
                'd' | 'i' | 'u' | 'o' | 'x' | 'X' => {
                    let is_decimal = matches!(code, 'd' | 'i' | 'u');
                    let n = match kind {
                        KIND_INT | KIND_BOOL => value as i64,
                        KIND_FLOAT if is_decimal => {
                            let n = py_float_to_int(f64::from_bits(value), line);
                            check_raised();
                            n
                        }
                        _ => {
                            let wanted = if is_decimal { "a real number" } else { "an integer" };
                            let name = type_name(kind, value);
                            fail(line, &format!("TypeError: %{code} format: {wanted} is required, not {name}"));
                        }
                    };
                    let size = n.unsigned_abs();
                    let (prefix, digits) = match code {
                        'o' => ("0o", format!("{size:o}")),
                        'x' => ("0x", format!("{size:x}")),
                        'X' => ("0X", format!("{size:X}")),
                        _ => ("", size.to_string()),
                    };
                    let sign = if n < 0 { "-" } else { sign };
                    let prefix = if alternate { prefix } else { "" };
                    let missing = precision.unwrap_or(0).saturating_sub(digits.len());
                    (format!("{sign}{prefix}"), "0".repeat(missing) + &digits)
                }
                'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
                    let n = match kind {
                        KIND_INT | KIND_BOOL => value as i64 as f64,
                        KIND_FLOAT => f64::from_bits(value),
                        KIND_BIG => big_float(value, line),
                        _ => fail(line, &format!("TypeError: must be real number, not {}", type_name(kind, value))),
                    };
                    let negative = n.is_sign_negative() && !n.is_nan();
                    let spec = Spec {
                        fill: ' ',
                        align: '>',
                        sign: '-',
                        no_negative_zero: false,
                        alternate,
                        width: 0,
                        separator: None,
                        precision,
                        kind: code,
                    };
                    let result = format_float(if negative { -n } else { n }, &spec, line);
                    let body = text(result).to_string();
                    py_release(result as *mut PyStr);
                    (if negative { "-" } else { sign }.to_string(), body)
                }
                _ => {
                    let place = at - 1;
                    fail(line, &format!("ValueError: unsupported format character '{code}' (0x{:x}) at index {place}", code as u32));
                }
            };
            let missing = width.saturating_sub(start.chars().count() + body.chars().count());
            if !left && !zeros {
                out.extend(std::iter::repeat(' ').take(missing));
            }
            out.push_str(&start);
            if !left && zeros {
                out.extend(std::iter::repeat('0').take(missing));
            }
            out.push_str(&body);
            if left {
                out.extend(std::iter::repeat(' ').take(missing));
            }
        }
        // Python accepts a single list or dict that is not used.
        if used < values.len() && !(values.len() == 1 && matches!(resolve(tuple_kind(tuple, 0), values[0]).0, KIND_LIST | KIND_DICT)) {
            let what = if for_bytes { "bytes" } else { "string" };
            fail(line, &format!("TypeError: not all arguments converted during {what} formatting"));
        }
        new_str(&out)
    })
}

// ---- Integers ----

#[no_mangle]
pub extern "C" fn py_int_shl(a: i64, count: i64, line: i64) -> i64 {
    if count < 0 {
        return raise(line, "ValueError: negative shift count");
    }
    if a == 0 {
        return 0;
    }
    let result = if count < 64 { a.wrapping_shl(count as u32) } else { 0 };
    if count >= 64 || result >> count != a {
        return overflow(line);
    }
    result
}

#[no_mangle]
pub extern "C" fn py_int_shr(a: i64, count: i64, line: i64) -> i64 {
    if count < 0 {
        return raise(line, "ValueError: negative shift count");
    }
    a >> count.min(63)
}

/// `pow(base, exponent, modulus)`. The result has the sign of the modulus.
#[no_mangle]
pub extern "C" fn py_pow_mod(base: i64, exponent: i64, modulus: i64, line: i64) -> i64 {
    guard(|| {
        if modulus == 0 {
            fail(line, "ValueError: pow() 3rd argument cannot be 0");
        }
        let size = (modulus as i128).abs();
        let mut base = (base as i128).rem_euclid(size);
        if exponent < 0 {
            // Euclid's algorithm finds the inverse.
            let (mut a, mut b, mut x, mut y) = (base, size, 1i128, 0i128);
            while b != 0 {
                let quotient = a / b;
                (a, b, x, y) = (b, a - quotient * b, y, x - quotient * y);
            }
            if a != 1 {
                fail(line, "ValueError: base is not invertible for the given modulus");
            }
            base = x.rem_euclid(size);
        }
        let mut rest = exponent.unsigned_abs();
        let mut result = 1 % size;
        while rest != 0 {
            if rest & 1 != 0 {
                result = result * base % size;
            }
            base = base * base % size;
            rest >>= 1;
        }
        (if modulus < 0 && result != 0 { result - size } else { result }) as i64
    })
}

/// The last value of a range that is not empty.
#[no_mangle]
pub extern "C" fn py_range_last(start: i64, step: i64, count: i64) -> i64 {
    start.wrapping_add(step.wrapping_mul(count.wrapping_sub(1)))
}

#[no_mangle]
pub extern "C" fn py_int_float_compare(a: i64, b: f64, op: i64) -> u8 {
    satisfies(int_float_order(a, b), op)
}

/// Compares exactly; converting the int to a float first could round it.
fn int_float_order(a: i64, b: f64) -> Option<Ordering> {
    const LIMIT: f64 = 9223372036854775808.0; // 2**63
    if b.is_nan() {
        None
    } else if b >= LIMIT {
        Some(Ordering::Less)
    } else if b < -LIMIT {
        Some(Ordering::Greater)
    } else {
        let fraction = 0.0f64.partial_cmp(&b.fract()).unwrap();
        Some(a.cmp(&(b.trunc() as i64)).then(fraction))
    }
}

/// Whether the outcome of a comparison makes the given `CompareOp` true.
fn satisfies(order: Option<Ordering>, op: i64) -> u8 {
    let result = match op {
        0 => order == Some(Ordering::Equal),
        1 => order != Some(Ordering::Equal),
        2 => order == Some(Ordering::Less),
        3 => order.is_some_and(Ordering::is_le),
        4 => order == Some(Ordering::Greater),
        _ => order.is_some_and(Ordering::is_ge),
    };
    result as u8
}

#[no_mangle]
pub extern "C" fn py_int_div(a: i64, b: i64, line: i64) -> f64 {
    if b == 0 {
        return raise(line, "ZeroDivisionError: division by zero");
    }
    const EXACT: u64 = 1 << 53;
    if a == 0 || (a.unsigned_abs() <= EXACT && b.unsigned_abs() <= EXACT) {
        return a as f64 / b as f64;
    }
    // Rounding both operands and then the quotient could be off by one digit.
    // Divide with at least 64 quotient bits instead, and round only once.
    let (n, d) = (a.unsigned_abs() as u128, b.unsigned_abs() as u128);
    let shift = n.leading_zeros();
    let n = n << shift;
    let quotient = (n / d) | (n % d != 0) as u128;
    let result = quotient as f64 / 2f64.powi(shift as i32);
    if (a < 0) != (b < 0) { -result } else { result }
}

#[no_mangle]
pub extern "C" fn py_int_floor_div(a: i64, b: i64, line: i64) -> i64 {
    if b == 0 {
        return raise(line, "ZeroDivisionError: integer division or modulo by zero");
    }
    match a.checked_div(b) {
        Some(q) => q - (a % b != 0 && (a < 0) != (b < 0)) as i64,
        None => overflow(line),
    }
}

#[no_mangle]
pub extern "C" fn py_int_mod(a: i64, b: i64, line: i64) -> i64 {
    if b == 0 {
        return raise(line, "ZeroDivisionError: integer modulo by zero");
    }
    let r = a.wrapping_rem(b);
    if r != 0 && (r < 0) != (b < 0) { r + b } else { r }
}

#[no_mangle]
pub extern "C" fn py_int_pow(base: i64, exponent: i64, line: i64) -> i64 {
    if exponent < 0 {
        return raise(line, "ValueError: a negative exponent gives a float; write a float base such as 2.0");
    }
    let result = match base {
        0 | 1 => Some(if exponent == 0 { 1 } else { base }),
        -1 => Some(if exponent % 2 == 0 { 1 } else { -1 }),
        _ => u32::try_from(exponent).ok().and_then(|e| base.checked_pow(e)),
    };
    result.unwrap_or_else(|| overflow(line))
}

/// The number of values in a range, as an unsigned 64-bit integer.
#[no_mangle]
pub extern "C" fn py_range_len(start: i64, stop: i64, step: i64, line: i64) -> i64 {
    if step == 0 {
        return raise(line, "ValueError: range() arg 3 must not be zero");
    }
    let (start, stop, step) = (start as i128, stop as i128, step as i128);
    let (span, step) = if step > 0 { (stop - start, step) } else { (start - stop, -step) };
    if span <= 0 { 0 } else { ((span + step - 1) / step) as u64 as i64 }
}

// ---- Floats ----

#[no_mangle]
pub extern "C" fn py_float_div(a: f64, b: f64, line: i64) -> f64 {
    if b == 0.0 {
        return raise(line, "ZeroDivisionError: float division by zero");
    }
    a / b
}

/// Returns the floored quotient and the modulo, computed as CPython does.
fn div_mod(a: f64, b: f64) -> (f64, f64) {
    let mut modulo = a % b;
    let mut quotient = (a - modulo) / b;
    if modulo == 0.0 {
        modulo = 0f64.copysign(b);
    } else if (b < 0.0) != (modulo < 0.0) {
        modulo += b;
        quotient -= 1.0;
    }
    if quotient == 0.0 {
        return (0f64.copysign(a / b), modulo);
    }
    let floor = quotient.floor();
    (if quotient - floor > 0.5 { floor + 1.0 } else { floor }, modulo)
}

#[no_mangle]
pub extern "C" fn py_float_floor_div(a: f64, b: f64, line: i64) -> f64 {
    if b == 0.0 {
        return raise(line, "ZeroDivisionError: float floor division by zero");
    }
    div_mod(a, b).0
}

#[no_mangle]
pub extern "C" fn py_float_mod(a: f64, b: f64, line: i64) -> f64 {
    if b == 0.0 {
        return raise(line, "ZeroDivisionError: float modulo by zero");
    }
    div_mod(a, b).1
}

/// The `pow` of the system, see `system_function`.
fn pow(a: f64, b: f64) -> f64 {
    type Pow = extern "C" fn(f64, f64) -> f64;
    static POW: std::sync::OnceLock<Option<Pow>> = std::sync::OnceLock::new();
    let function = POW.get_or_init(|| unsafe {
        // A null address becomes `None`.
        std::mem::transmute::<*mut std::ffi::c_void, Option<Pow>>(system_function(c"pow"))
    });
    function.map_or_else(|| a.powf(b), |pow| pow(a, b))
}

#[no_mangle]
pub extern "C" fn py_float_pow(a: f64, b: f64, line: i64) -> f64 {
    if a == 0.0 && b < 0.0 {
        return raise(line, "ZeroDivisionError: 0.0 cannot be raised to a negative power");
    }
    if a < 0.0 && a.is_finite() && b.is_finite() && b.fract() != 0.0 {
        return raise(line, "ValueError: the result is complex, which is not supported");
    }
    let result = pow(a, b);
    if result.is_infinite() && a.is_finite() && b.is_finite() {
        return raise(line, "OverflowError: float result is too large");
    }
    result
}

#[no_mangle]
pub extern "C" fn py_round_float(n: f64, line: i64) -> u64 {
    py_float_to_big(n.round_ties_even(), line)
}

/// Rounds the exact value of `n` to some digits after the point, or before it
/// if `digits` is negative. The result is the float closest to that.
#[no_mangle]
pub extern "C" fn py_round_float_to(n: f64, digits: i64, line: i64) -> f64 {
    // With more digits than this, every float stays as it is.
    if !n.is_finite() || n == 0.0 || digits > 323 {
        return n;
    }
    if digits < -308 {
        return 0f64.copysign(n);
    }
    if digits >= 0 {
        return format!("{n:.*}", digits as usize).parse().unwrap();
    }
    // All digits of the integer part, with a zero to carry into.
    let whole = format!("0{:.0}", n.abs().trunc());
    let cut = whole.len().saturating_sub(digits.unsigned_abs() as usize);
    if cut == 0 {
        return 0f64.copysign(n);
    }
    let (kept, dropped) = whole.split_at(cut);
    let mut kept = kept.as_bytes().to_vec();
    let half = format!("5{}", "0".repeat(dropped.len() - 1));
    let up = match dropped.cmp(&half) {
        Ordering::Equal => n.fract() != 0.0 || (kept[cut - 1] - b'0') % 2 != 0,
        order => order == Ordering::Greater,
    };
    if up {
        for digit in kept.iter_mut().rev() {
            if *digit < b'9' {
                *digit += 1;
                break;
            }
            *digit = b'0';
        }
    }
    let rounded: f64 = format!("{}e{}", String::from_utf8(kept).unwrap(), dropped.len()).parse().unwrap();
    if rounded.is_infinite() {
        return raise(line, "OverflowError: rounded value too large to represent");
    }
    rounded.copysign(n)
}

#[no_mangle]
pub extern "C" fn py_float_to_int(n: f64, line: i64) -> i64 {
    if n.is_nan() {
        return raise(line, "ValueError: cannot convert float NaN to integer");
    }
    if n.is_infinite() {
        return raise(line, "OverflowError: cannot convert float infinity to integer");
    }
    if !(-9223372036854775808.0..9223372036854775808.0).contains(&n) {
        return overflow(line);
    }
    n as i64
}

// ---- Generators ----

/// A generator, coroutine or other iterator. Compiled code reads and writes the
/// fields from `state` to `has_value`, and the places for variables after the
/// header, see `ir::generators`.
#[repr(C)]
pub struct PyGenerator {
    refs: i64,
    /// The number of places for variables.
    len: usize,
    /// Runs the body from where it stopped. Returns whether it yielded a value.
    /// Otherwise it has ended, by itself or with an exception.
    resume: unsafe extern "C" fn(*mut PyGenerator) -> u8,
    #[cfg(target_pointer_width = "32")]
    gap: u64,
    /// Where the body goes on: 0 at the start, or the number of a `yield`.
    state: i64,
    /// The latest value yielded, or the one returned. The generator owns it
    /// until somebody takes it.
    value: u64,
    has_value: i64,
    /// What `send` passes to the body, which takes it.
    sent: u64,
    has_sent: i64,
    description: *const PyStr,
    item_kind: i64,
    sent_kind: i64,
    result_kind: i64,
    /// 0 for a generator, 1 for a coroutine, and more for an asynchronous generator, see
    /// `IS_ASYNC`.
    is_coroutine: u64,
    running: u64,
}

const FINISHED: i64 = -1;

fn generator_size(places: usize) -> usize {
    (size_of::<PyGenerator>() + 8 * places).next_multiple_of(16)
}

/// The caller must store the arguments in the first places at once.
#[no_mangle]
pub unsafe extern "C" fn py_generator_new(
    resume: unsafe extern "C" fn(*mut PyGenerator) -> u8,
    description: *const PyStr,
    places: i64,
    item_kind: i64,
    sent_kind: i64,
    result_kind: i64,
    is_coroutine: i64,
) -> *mut PyGenerator {
    #[cfg(natrix_check)]
    LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let this = heap::allocate_block(generator_size(places as usize)) as *mut PyGenerator;
    this.write(PyGenerator {
        refs: 1,
        len: places as usize,
        resume,
        #[cfg(target_pointer_width = "32")]
        gap: 0,
        state: 0,
        value: 0,
        has_value: 0,
        sent: 0,
        has_sent: 0,
        description,
        item_kind,
        sent_kind,
        result_kind,
        is_coroutine: is_coroutine as u64,
        running: 0,
    });
    this
}

unsafe fn generator_word(this: *const PyGenerator) -> &'static str {
    ["generator", "coroutine", "async generator"][(*this).is_coroutine.min(IS_ASYNC) as usize]
}

/// Releases what a generator owns outside its body.
unsafe fn drop_values(this: *mut PyGenerator) {
    if std::mem::take(&mut (*this).has_value) != 0 {
        let kind = if (*this).state == FINISHED { (*this).result_kind } else { (*this).item_kind };
        release_values(kind, [&(*this).value]);
    }
    py_generator_drop_sent(this);
}

#[no_mangle]
pub unsafe extern "C" fn py_generator_drop_sent(this: *mut PyGenerator) {
    if std::mem::take(&mut (*this).has_sent) != 0 {
        release_values((*this).sent_kind, [&(*this).sent]);
    }
}

/// Runs the body up to the next `yield`. There can be a pending exception
/// before, which is raised in the body, and afterwards.
unsafe fn resume(this: *mut PyGenerator) -> bool {
    (*this).running = 1;
    // The body can drop the last reference to its own generator.
    (*this).refs += 1;
    let depth = enter_blocks(this);
    // If there is not enough stack to begin, the state does not change.
    let more = ((*this).resume)(this) != 0;
    leave_blocks(this, depth);
    (*this).running = 0;
    py_generator_release(this);
    more
}

/// Prepares to resume a generator. Fails if it is running already.
unsafe fn enter_generator(this: *mut PyGenerator, line: i64) -> bool {
    check_alive(this);
    if (*this).running != 0 {
        let what = generator_word(this);
        return raise::<u8>(line, &format!("ValueError: {what} already executing")) != 0;
    }
    if (*this).has_value != 0 {
        // What it returned, which nobody wanted.
        drop_values(this);
    }
    true
}

/// Reports the end of a generator to code that needs another value.
unsafe fn stop_iteration(this: *mut PyGenerator, line: i64) {
    if py_raised.is_null() {
        if (*this).state == FINISHED && std::mem::take(&mut (*this).has_value) != 0 {
            return raise_stop((*this).result_kind, (*this).value, line);
        }
        drop_values(this);
        raise::<()>(line, "StopIteration");
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_generator_next(this: *mut PyGenerator, must: u8, line: i64) -> u8 {
    if !enter_generator(this, line) {
        return 0;
    }
    let more = (*this).state != FINISHED && resume(this);
    if !more && must != 0 {
        stop_iteration(this, line);
    }
    more as u8
}

#[no_mangle]
pub unsafe extern "C" fn py_generator_send(this: *mut PyGenerator, value: u64, line: i64) -> u8 {
    let ready = enter_generator(this, line);
    if ready && (*this).state > 0 {
        ((*this).sent, (*this).has_sent) = (value, 1);
        let more = resume(this);
        if !more {
            stop_iteration(this, line);
        }
        return more as u8;
    }
    release_values((*this).sent_kind, [&value]);
    if ready && (*this).state == 0 {
        raise::<()>(line, "TypeError: can't send non-None value to a just-started generator");
    } else if ready {
        stop_iteration(this, line);
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn py_generator_throw(this: *mut PyGenerator, exception: *mut PyObject, line: i64) -> u8 {
    if !enter_generator(this, line) {
        py_object_release(exception);
        return 0;
    }
    py_raise(exception, line);
    if (*this).state == FINISHED || !py_raised.eq(&exception) {
        return 0;
    }
    let more = resume(this);
    if !more {
        stop_iteration(this, line);
    }
    more as u8
}

#[no_mangle]
pub unsafe extern "C" fn py_generator_close(this: *mut PyGenerator, line: i64) {
    if !enter_generator(this, line) || (*this).state == FINISHED {
        return;
    }
    raise::<()>(0, "GeneratorExit");
    if resume(this) {
        drop_values(this);
        let what = generator_word(this);
        return raise(line, &format!("RuntimeError: {what} ignored GeneratorExit"));
    }
    drop_values(this);
    if !py_raised.is_null() && (*py_raised).class == find_class("GeneratorExit") {
        py_object_release(py_take_raised());
    }
}

/// Runs something that must not disturb a pending exception. An exception that
/// it raises cannot be passed on, so it is only reported.
unsafe fn aside(what: impl Fn() -> String, run: impl FnOnce()) {
    let pending = py_take_raised();
    run();
    let raised = py_take_raised();
    if !raised.is_null() {
        flush();
        print_error(format!("Exception ignored in: {}\n", what()).as_bytes());
        report(raised);
        py_object_release(raised);
    }
    py_raised = pending;
}

/// The one place where the parts of a generator are released. A body that has
/// not ended releases its variables itself.
#[no_mangle]
pub unsafe extern "C" fn py_generator_release(this: *mut PyGenerator) {
    if this.is_null() {
        return;
    }
    check_alive(this);
    (*this).refs -= 1;
    if (*this).refs > 0 {
        return;
    }
    if (*this).state != FINISHED {
        if close_later(this) {
            return;
        }
        if (*this).is_coroutine == 1 && (*this).state == 0 {
            never_awaited(this);
        }
        (*this).refs = 1;
        if !finish_generator(this) {
            return;
        }
        (*this).refs -= 1;
        if (*this).refs > 0 {
            return;
        }
    }
    (*this).refs = 1;
    drop_values(this);
    (*this).refs = 0;
    #[cfg(not(natrix_check))]
    heap::free_block(this as *mut u8, generator_size((*this).len));
    #[cfg(natrix_check)]
    {
        (*this).refs = DEAD;
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
    release_postponed();
}

/// Closes a generator that nobody uses any more, whose last reference the caller has.
/// Returns false if that has to wait, and then also takes the reference.
unsafe fn finish_generator(this: *mut PyGenerator) -> bool {
    if (*this).state != FINISHED {
        let shown = || {
            let mut out = String::new();
            value_repr(KIND_GENERATOR, this as u64, &mut out);
            out
        };
        let mut postponed = false;
        // What the body releases does not belong to what is being freed.
        let waiting = std::mem::replace(&mut *WAITING.0.get(), Waiting { busy: false, objects: Vec::new() });
        aside(shown, || {
            py_generator_close(this, 0);
            // Without any stack left, the body did not run at all.
            postponed = (*this).state != FINISHED && !py_raised.is_null() && (*py_raised).class == find_class("RecursionError");
            if postponed {
                py_object_release(py_take_raised());
            }
        });
        *WAITING.0.get() = waiting;
        if postponed {
            (*POSTPONED.0.get()).push(this);
            return false;
        }
    }
    true
}

#[inline(never)]
unsafe fn never_awaited(this: *const PyGenerator) {
    flush();
    let name = generator_description(this).split_once(" object ").map_or("", |(_, name)| name);
    print_error(format!("RuntimeWarning: coroutine '{name}' was never awaited\n").as_bytes());
}

/// Generators that nobody uses any more, but that still have to be closed.
static POSTPONED: Single<Vec<*mut PyGenerator>> = Single(std::cell::UnsafeCell::new(Vec::new()));

unsafe fn release_postponed() {
    if !(*POSTPONED.0.get()).is_empty() {
        for generator in std::mem::take(&mut *POSTPONED.0.get()) {
            py_generator_release(generator);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_generator_sent(this: *mut PyGenerator, optional: u8, line: i64) -> u64 {
    if std::mem::take(&mut (*this).has_sent) != 0 {
        return (*this).sent;
    }
    if optional == 0 {
        let message = "TypeError: 'yield' received None here, because of next() or a loop, but its value has another type";
        return raise(line, message);
    }
    convert(KIND_NONE, 0, (*this).sent_kind, line)
}

/// Ends a body with the pending exception.
#[no_mangle]
pub unsafe extern "C" fn py_generator_failed(this: *mut PyGenerator) {
    (*this).state = FINISHED;
    let class = (*py_raised).class;
    let is_async = (*this).is_coroutine >= IS_ASYNC && is_subclass(class, find_class("StopAsyncIteration"));
    if is_async || is_subclass(class, find_class("StopIteration")) {
        let raised = py_take_raised();
        let line = *attributes(raised).add(LINE) as i64;
        py_object_release(raised);
        let what = generator_word(this);
        raise::<()>(line, &format!("RuntimeError: {what} raised Stop{}Iteration", if is_async { "Async" } else { "" }));
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_generator_delegate(outer: *mut PyGenerator, inner: *mut PyGenerator, needed: u8, line: i64) -> u8 {
    let more = if !py_raised.is_null() {
        // Raised where the outer generator stopped, so it is for the inner one.
        if (*inner).state == FINISHED || (*inner).running != 0 {
            return 0;
        }
        if (*py_raised).class == find_class("GeneratorExit") {
            let exit = py_take_raised();
            py_generator_close(inner, line);
            if py_raised.is_null() {
                py_raised = exit;
            } else {
                py_object_release(exit);
            }
            return 0;
        }
        resume(inner)
    } else {
        if !enter_generator(inner, line) {
            return 0;
        }
        if (*inner).state == FINISHED {
            if (*inner).is_coroutine != 0 {
                return raise(line, "RuntimeError: cannot reuse already awaited coroutine");
            }
            if needed != 0 {
                return raise(line, "TypeError: this iterator has ended before, so 'yield from' gives None, but its value has another type");
            }
            return 0;
        }
        if std::mem::take(&mut (*outer).has_sent) != 0 {
            if (*inner).state == 0 {
                py_generator_drop_sent(outer);
            } else {
                ((*inner).sent, (*inner).has_sent) = ((*outer).sent, 1);
            }
        }
        resume(inner)
    };
    if more && (*inner).is_coroutine == 0 {
        ((*outer).value, (*outer).has_value) = ((*inner).value, 1);
        (*inner).has_value = 0;
    }
    more as u8
}

/// How a generator is printed, without the address.
unsafe fn generator_description(this: *const PyGenerator) -> &'static str {
    let description = text((*this).description);
    description.split('\0').next().unwrap_or(description)
}

/// The places for variables that own something while a generator waits where it does,
/// with their kinds. The compiler puts them behind the description, by state:
/// `place:kind,place:kind;...`.
unsafe fn owned_places(this: *const PyGenerator) -> Vec<(usize, i64)> {
    if (*this).state == FINISHED || (*this).running != 0 {
        return Vec::new();
    }
    let places = text((*this).description).split('\0').nth(1).unwrap_or("");
    let places = places.split(';').nth((*this).state as usize).unwrap_or("");
    let number = |text: &str| text.parse::<usize>().expect("the compiler writes numbers");
    places.split(',').filter_map(|place| place.split_once(':')).map(|(place, kind)| (number(place), number(kind) as i64)).collect()
}

unsafe fn generator_type_name(this: *const PyGenerator) -> &'static str {
    let description = generator_description(this);
    let name = description.split(' ').next().unwrap_or(description);
    name.rsplit('.').next().unwrap_or(name)
}

#[no_mangle]
pub unsafe extern "C" fn py_generator_type_name(this: *const PyGenerator) -> *const PyStr {
    new_str(generator_type_name(this))
}

#[no_mangle]
pub unsafe extern "C" fn py_value_repr(value: u64, kind: i64) -> *const PyStr {
    guard(|| {
        let mut out = String::new();
        value_repr(kind, value, &mut out);
        new_str(&out)
    })
}

unsafe fn view_repr(kind: i64, this: *const PyDict, out: &mut String) {
    let this = dict(this);
    // The value only matters for objects, but must not look like None.
    out.push_str(type_name(kind, 1));
    out.push_str("([");
    for (i, entry) in this.live().enumerate() {
        out.push_str(match (i, kind) {
            (0, KIND_ITEMS) => "(",
            (0, _) => "",
            (_, KIND_ITEMS) => ", (",
            _ => ", ",
        });
        if kind != KIND_VALUES {
            value_repr(this.kind, entry.key, out);
        }
        if kind == KIND_ITEMS {
            out.push_str(", ");
        }
        if kind != KIND_KEYS {
            value_repr(this.value_kind(), entry.value, out);
        }
        if kind == KIND_ITEMS {
            out.push(')');
        }
    }
    out.push_str("])");
}
