// ---- Values of several types ----

// The runtime is one file, so this continues `rt.rs`.

/// A value that says itself what it is, where the compiler only knows a few
/// possible types. None is a null pointer. Compiled code reads `kind` like the
/// length of a list, and the value like the first item of a tuple.
#[repr(C)]
pub struct PyMixed {
    refs: i64,
    kind: usize,
    #[cfg(target_pointer_width = "64")]
    gap: u64,
    #[cfg(target_pointer_width = "32")]
    gap: [u32; 3],
    value: u64,
}

/// What a mixed value really is. It stays a function of its own, so that
/// `resolve` can be inlined where values are not mixed.
#[cold]
#[inline(never)]
unsafe fn unmix(value: u64) -> (i64, u64) {
    if value == 0 {
        return (KIND_NONE, 0);
    }
    let mixed = value as *const PyMixed;
    check_alive(mixed);
    resolve((*mixed).kind as i64, (*mixed).value)
}

/// Takes ownership of the value.
#[no_mangle]
pub extern "C" fn py_mixed_new(kind: i64, value: u64) -> *mut PyMixed {
    if kind == KIND_OBJECT && value == 0 {
        return std::ptr::null_mut();
    }
    #[cfg(natrix_check)]
    LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mixed = heap::allocate_block(size_of::<PyMixed>()) as *mut PyMixed;
    unsafe { mixed.write(PyMixed { refs: 1, kind: kind as usize, gap: Default::default(), value }) };
    mixed
}

/// Like [`py_mixed_new`], for a number that the caller will store in a variable
/// instead of `old`. If nothing else has `old`, it gets the number and another
/// owner, which the caller removes as usual.
#[no_mangle]
pub unsafe extern "C" fn py_mixed_renew(old: *mut PyMixed, kind: i64, value: u64) -> *mut PyMixed {
    if !old.is_null() {
        check_alive(old);
        let is_plain = match (*old).kind as i64 {
            KIND_INT | KIND_FLOAT | KIND_BOOL => true,
            KIND_BIG => is_small((*old).value),
            _ => false,
        };
        if (*old).refs == 1 && is_plain {
            ((*old).refs, (*old).kind, (*old).value) = (2, kind as usize, value);
            return old;
        }
    }
    py_mixed_new(kind, value)
}

#[no_mangle]
pub unsafe extern "C" fn py_mixed_release(mixed: *mut PyMixed) {
    if mixed.is_null() {
        return;
    }
    check_alive(mixed);
    (*mixed).refs -= 1;
    if (*mixed).refs > 0 {
        return;
    }
    // Freeing a list can free others in it, and those yet others. If there are
    // many, they have to wait their turn.
    struct Waiting {
        depth: usize,
        values: Vec<(i64, u64)>,
    }
    static WAITING: Single<Waiting> = Single(std::cell::UnsafeCell::new(Waiting { depth: 0, values: Vec::new() }));
    let (kind, value) = ((*mixed).kind as i64, (*mixed).value);
    if let KIND_INT | KIND_BIG | KIND_FLOAT | KIND_BOOL | KIND_STR = kind {
        release_values(kind, [&value]);
    } else {
        let waiting = WAITING.0.get();
        if (*waiting).depth > 1000 {
            (*waiting).values.push((kind, value));
        } else {
            (*waiting).depth += 1;
            release_values(kind, [&value]);
            (*waiting).depth -= 1;
            while (*waiting).depth == 0 {
                let Some((kind, value)) = (*waiting).values.pop() else { break };
                (*waiting).depth += 1;
                release_values(kind, [&value]);
                (*waiting).depth -= 1;
            }
        }
    }
    #[cfg(not(natrix_check))]
    heap::free_block(mixed as *mut u8, size_of::<PyMixed>());
    #[cfg(natrix_check)]
    {
        // Kept, so that later use is noticed.
        (*mixed).refs = DEAD;
        LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_mixed_to_str(mixed: *const PyMixed) -> *const PyStr {
    guard(|| match unmix(mixed as u64) {
        (KIND_STR, value) => {
            py_retain(value as *mut PyStr);
            value as *const PyStr
        }
        (KIND_OBJECT, value) => object_to_str(value as *mut PyObject),
        (kind, value) => {
            let mut out = String::new();
            value_repr(kind, value, &mut out);
            new_str(&out)
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_mixed_type_name(mixed: *const PyMixed) -> *const PyStr {
    let (kind, value) = unmix(mixed as u64);
    new_str(type_name(kind, value))
}

#[no_mangle]
pub unsafe extern "C" fn py_mixed_truthy(mixed: *const PyMixed, line: i64) -> u8 {
    guard(|| {
        let (kind, value) = unmix(mixed as u64);
        value_truthy(kind, value, line) as u8
    })
}

/// Raises an error with a text in which `{}` stands for the type of the value.
#[no_mangle]
pub unsafe extern "C" fn py_mixed_fail(message: *const PyStr, mixed: *const PyMixed, line: i64) {
    let (kind, value) = unmix(mixed as u64);
    raise(line, &text(message).replace("{}", type_name(kind, value)))
}

/// `a op b` for values of any kinds. `op` is a `CompareOp` as an integer.
#[no_mangle]
pub unsafe extern "C" fn py_values_compare(first: i64, a: u64, second: i64, b: u64, op: i64, line: i64) -> u8 {
    match (resolve(first, a), resolve(second, b)) {
        ((KIND_INT, a), (KIND_INT, b)) => return satisfies(Some((a as i64).cmp(&(b as i64))), op),
        ((KIND_FLOAT, a), (KIND_FLOAT, b)) => return satisfies(f64::from_bits(a).partial_cmp(&f64::from_bits(b)), op),
        _ => {}
    }
    guard(|| {
        if op < 2 {
            // Unlike in containers, objects are asked about themselves too.
            let can_be_object = |kind: i64, value: u64| {
                kind == KIND_OBJECT || kind == KIND_MIXED && value != 0 && (*(value as *const PyMixed)).kind as i64 == KIND_OBJECT
            };
            let equal = if can_be_object(first, a) && can_be_object(second, b) {
                match (resolve_value(first, a), resolve_value(second, b)) {
                    ((KIND_OBJECT, a), (KIND_OBJECT, b)) => objects_equal(a as *mut PyObject, b as *mut PyObject),
                    ((first, a), (second, b)) => kinds_equal(first, a, second, b),
                }
            } else {
                kinds_equal(first, a, second, b)
            };
            return (equal == (op == 0)) as u8;
        }
        if let ((KIND_SET | KIND_FROZENSET, a), (KIND_SET | KIND_FROZENSET, b)) = (resolve(first, a), resolve(second, b)) {
            let code = [PROPER_SUBSET, SUBSET, PROPER_SUPERSET, SUPERSET][op as usize - 2];
            return compare_sets(a as *const PySet, b as *const PySet, code) as u8;
        }
        satisfies(compare_kinds(first, a, second, b, Rule::compare(op, line)), op)
    })
}

/// Adds up numbers of different types. As in Python, the sum is an int until
/// the first float. If `big` is set, that int has any size.
#[no_mangle]
pub unsafe extern "C" fn py_list_sum_mixed(list: *const PyList, line: i64) -> *mut PyMixed {
    guard(|| {
        let mut whole = 0i64;
        // Takes over once `whole` overflows.
        let mut large = None;
        let mut float = None::<(f64, f64)>;
        let mut total = None::<(f64, f64)>;
        for item in items(list) {
            let (kind, value) = resolve((*list).kind, *item);
            if kind == KIND_COMPLEX && total.is_none() {
                // From here on, the sum is complex.
                let real = match (float.take(), large.take()) {
                    (Some((sum, lost)), _) => if lost != 0.0 && lost.is_finite() { sum + lost } else { sum },
                    (_, Some(sum)) => {
                        let real = py_big_to_float(sum, line);
                        py_big_release(sum);
                        check_raised();
                        real
                    }
                    _ => whole as f64,
                };
                total = Some((real, 0.0));
            }
            let number = match kind {
                KIND_COMPLEX => 0.0,
                KIND_INT | KIND_BOOL => value as i64 as f64,
                KIND_BIG => py_big_to_float(value, line),
                KIND_FLOAT => f64::from_bits(value),
                _ => {
                    let sum = if total.is_some() { "complex" } else if float.is_some() { "float" } else { "int" };
                    let name = type_name(kind, value);
                    fail(line, &format!("TypeError: unsupported operand type(s) for +: '{sum}' and '{name}'"))
                }
            };
            if let Some((real, imag)) = &mut total {
                let (x, y) = if kind == KIND_COMPLEX { complex(value as *const PyStr) } else { (number, 0.0) };
                (*real, *imag) = (*real + x, *imag + y);
            } else if let (Some((sum, lost)), KIND_FLOAT) = (&mut float, kind) {
                let next = *sum + number;
                *lost += if sum.abs() >= number.abs() { (*sum - next) + number } else { (number - next) + *sum };
                *sum = next;
            } else if let Some((sum, _)) = &mut float {
                *sum += number;
            } else if kind == KIND_FLOAT {
                let start = match large.take() {
                    None => whole as f64,
                    Some(sum) => {
                        let start = py_big_to_float(sum, line);
                        py_big_release(sum);
                        start
                    }
                };
                // Goes on like above.
                let next = start + number;
                let lost = if start.abs() >= number.abs() { (start - next) + number } else { (number - next) + start };
                float = Some((next, lost));
            } else if let (None, Some(sum)) = (large, whole.checked_add(value as i64).filter(|_| kind != KIND_BIG)) {
                whole = sum;
            } else {
                let sum = large.unwrap_or_else(|| py_big_from_int(whole));
                let item = if kind == KIND_BIG { value } else { py_big_from_int(value as i64) };
                large = Some(py_big_add(sum, item));
                py_big_release(sum);
                if kind != KIND_BIG {
                    py_big_release(item);
                }
            }
        }
        if let Some(total) = total {
            return py_mixed_new(KIND_COMPLEX, new_complex(total) as u64);
        }
        match (float, large) {
            (Some((sum, lost)), _) => {
                let sum = if lost != 0.0 && lost.is_finite() { sum + lost } else { sum };
                py_mixed_new(KIND_FLOAT, sum.to_bits())
            }
            (_, Some(sum)) => py_mixed_new(KIND_BIG, sum),
            _ => py_mixed_new(KIND_INT, whole as u64),
        }
    })
}
