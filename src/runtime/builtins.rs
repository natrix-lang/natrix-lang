// What `id` and the attributes of generators need.

/// `id(x)`. Values that are no objects here have a number that depends on the value. It is
/// odd, unlike the address of any object.
#[no_mangle]
pub unsafe extern "C" fn py_id(kind: i64, value: u64) -> i64 {
    let (kind, value) = resolve(kind, value);
    let number = |value: u64, kind: i64| ((value << 5 | (kind as u64 & 15) << 1 | 1) & i64::MAX as u64) as i64;
    match kind {
        KIND_NONE => number(1, 15),
        KIND_FLOAT => number(value ^ value >> 32, kind),
        KIND_INT | KIND_BOOL => number(value, kind),
        KIND_BIG if is_small(value) => number((value as i64 >> 1) as u64, KIND_INT),
        _ => value as i64,
    }
}

/// The name of a generator. Other iterators have none of its attributes.
unsafe fn generator_name(this: *const PyGenerator, attribute: &str, line: i64) -> &'static str {
    let name = generator_description(this).strip_prefix("generator object ");
    name.unwrap_or_else(|| raise(line, &format!("AttributeError: '{}' object has no attribute '{attribute}'", generator_type_name(this))))
}

/// Whether a generator has not started (0), runs (1), has ended (2) or waits (3).
#[no_mangle]
pub unsafe extern "C" fn py_generator_state(this: *const PyGenerator, line: i64) -> i64 {
    guard(|| {
        generator_name(this, "gi_running", line);
        match ((*this).running != 0, (*this).state) {
            (true, _) => 1,
            (_, FINISHED) => 2,
            (_, 0) => 0,
            _ => 3,
        }
    })
}

/// `generator.__qualname__`, or only the last part, which is `__name__`.
#[no_mangle]
pub unsafe extern "C" fn py_generator_name(this: *const PyGenerator, whole: i64, line: i64) -> *const PyStr {
    guard(|| {
        let name = generator_name(this, if whole != 0 { "__qualname__" } else { "__name__" }, line);
        new_str(if whole != 0 { name } else { name.rsplit('.').next().unwrap_or(name) })
    })
}

/// `ascii(x)` of what `repr(x)` gives.
#[no_mangle]
pub unsafe extern "C" fn py_str_ascii(repr: *const PyStr, _line: i64) -> *const PyStr {
    new_str(&ascii(text(repr)))
}
