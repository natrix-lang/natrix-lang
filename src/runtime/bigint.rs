
// ---- Integers of any size ----

// A value that fits into 63 bits is not a pointer but `value * 2 + 1`. Others
// are objects like strings: the storage holds the digits in base 2^64, starting
// with the lowest one, and `chars` is 1 if the number is negative. None is a null
// pointer.

/// A number, without its sign, as digits in base 2^64. There are no zeros at the
/// end.
type Digits = Vec<u64>;

struct Big<'a> {
    negative: bool,
    digits: std::borrow::Cow<'a, [u64]>,
}

fn small(value: i64) -> Option<u64> {
    ((value << 1) >> 1 == value).then_some((value as u64) << 1 | 1)
}

fn is_small(word: u64) -> bool {
    word & 1 != 0
}

unsafe fn big<'a>(word: u64) -> Big<'a> {
    if is_small(word) {
        let value = word as i64 >> 1;
        let digits = if value == 0 { Vec::new() } else { vec![value.unsigned_abs()] };
        return Big { negative: value < 0, digits: digits.into() };
    }
    let object = word as *const PyStr;
    check_alive(object);
    let digits = std::slice::from_raw_parts(bytes(object) as *const u64, (*object).len / 8);
    Big { negative: (*object).chars != 0, digits: digits.into() }
}

/// The number if it fits into 64 bits.
unsafe fn big_as_int(word: u64) -> Option<i64> {
    if is_small(word) {
        return Some(word as i64 >> 1);
    }
    let Big { negative, digits } = big(word);
    if digits.len() > 1 {
        return None;
    }
    let size = -(digits[0] as i128);
    i64::try_from(if negative { size } else { -size }).ok()
}

fn trim(digits: &mut Digits) {
    while digits.last() == Some(&0) {
        digits.pop();
    }
}

fn new_big(negative: bool, mut digits: Digits) -> u64 {
    trim(&mut digits);
    if digits.len() <= 1 {
        let size = digits.first().map_or(0, |digit| *digit as i128);
        let value = i64::try_from(if negative { -size } else { size }).ok();
        if let Some(word) = value.and_then(small) {
            return word;
        }
    }
    big_object(negative, &digits)
}

fn big_object(negative: bool, digits: &[u64]) -> u64 {
    let object = heap::allocate(digits.len() * 8);
    unsafe {
        std::ptr::copy_nonoverlapping(digits.as_ptr(), bytes(object) as *mut u64, digits.len());
        ((*object).len, (*object).chars) = (digits.len() * 8, negative as usize);
    }
    object as u64
}

fn big_of_i128(value: i128) -> u64 {
    if let Some(word) = i64::try_from(value).ok().and_then(small) {
        return word;
    }
    let size = value.unsigned_abs();
    let digits = [size as u64, (size >> 64) as u64];
    big_object(value < 0, if digits[1] == 0 { &digits[..1] } else { &digits })
}

/// The number if it has less than 127 bits. Many operations are faster then.
unsafe fn big_as_i128(word: u64) -> Option<i128> {
    if is_small(word) {
        return Some((word as i64 >> 1) as i128);
    }
    let object = word as *const PyStr;
    check_alive(object);
    let digits = bytes(object) as *const u64;
    let size = match (*object).len {
        8 => *digits as i128,
        16 if *digits.add(1) < 1 << 62 => (*digits.add(1) as i128) << 64 | *digits as i128,
        _ => return None,
    };
    Some(if (*object).chars != 0 { -size } else { size })
}

fn order_digits(a: &[u64], b: &[u64]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

/// `a += b << (64 * from)`, where `a` is long enough for the result.
fn add_to(a: &mut [u64], b: &[u64], from: usize) {
    let mut carry = false;
    for (i, digit) in a[from..].iter_mut().enumerate() {
        if i >= b.len() && !carry {
            break;
        }
        let (sum, first) = digit.overflowing_add(b.get(i).copied().unwrap_or(0));
        let (sum, second) = sum.overflowing_add(carry as u64);
        (*digit, carry) = (sum, first || second);
    }
}

/// `a -= b`, where `a` is not less than `b`.
fn subtract_from(a: &mut [u64], b: &[u64]) {
    let mut borrow = false;
    for (i, digit) in a.iter_mut().enumerate() {
        if i >= b.len() && !borrow {
            break;
        }
        let (rest, first) = digit.overflowing_sub(b.get(i).copied().unwrap_or(0));
        let (rest, second) = rest.overflowing_sub(borrow as u64);
        (*digit, borrow) = (rest, first || second);
    }
}

fn add_digits(a: &[u64], b: &[u64]) -> Digits {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut result = Vec::with_capacity(long.len() + 1);
    result.extend_from_slice(long);
    result.push(0);
    add_to(&mut result, short, 0);
    result
}

/// `x * y + more + carry` as the low and the high digit. This cannot overflow.
#[inline(always)]
fn multiply_add(x: u64, y: u64, more: u64, carry: u64) -> (u64, u64) {
    if WASM {
        // The function that the Rust compiler calls for 128-bit products is slower.
        const LOW: u64 = 0xffff_ffff;
        let (x_low, x_high, y_low, y_high) = (x & LOW, x >> 32, y & LOW, y >> 32);
        let low = x_low * y_low + (more & LOW) + (carry & LOW);
        let first = x_high * y_low + (low >> 32) + (more >> 32);
        let second = x_low * y_high + (first & LOW) + (carry >> 32);
        return (second << 32 | low & LOW, x_high * y_high + (first >> 32) + (second >> 32));
    }
    let sum = x as u128 * y as u128 + more as u128 + carry as u128;
    (sum as u64, (sum >> 64) as u64)
}

/// WebAssembly has no 128-bit products and no carry, so there it is faster to split
/// longer numbers into pieces of 28 bits. See [`add_products`].
const WASM: bool = cfg!(target_family = "wasm");
/// From this size on, numbers are split into pieces.
const PIECES: usize = if WASM { 32 } else { usize::MAX };
const PIECES_SQUARE: usize = if WASM { 12 } else { usize::MAX };
/// Below this size, the simple method is faster than Karatsuba's. More than 110 digits
/// would be too many for the sums of [`add_products`].
const KARATSUBA: usize = if WASM { 80 } else { 40 };
/// The same for squares, whose simple method is faster than that for products.
const KARATSUBA_SQUARE: usize = if WASM { 110 } else { 64 };

fn multiply(a: &[u64], b: &[u64]) -> Digits {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    if std::ptr::eq(a, b) {
        return square(a);
    }
    let mut result = vec![0; long.len() + short.len()];
    if (PIECES..KARATSUBA).contains(&short.len()) {
        let (short, long) = (pieces(short), pieces(long));
        let mut sums = vec![0; short.len() + long.len()];
        add_products(&short, &long, &mut sums);
        join_pieces(&sums, &mut result);
    } else if short.len() < KARATSUBA {
        for (i, x) in short.iter().enumerate() {
            let mut carry = 0;
            for (y, digit) in long.iter().zip(&mut result[i..]) {
                (*digit, carry) = multiply_add(*x, *y, *digit, carry);
            }
            result[i + long.len()] = carry;
        }
    } else if short.len() * 2 <= long.len() {
        for (i, part) in long.chunks(short.len()).enumerate() {
            add_to(&mut result, &multiply(part, short), i * short.len());
        }
    } else {
        let half = long.len().div_ceil(2);
        let ((a, b), (c, d)) = (long.split_at(half), short.split_at(half));
        let (low, high) = (multiply(a, c), multiply(b, d));
        let mut middle = multiply(&add_digits(a, b), &add_digits(c, d));
        subtract_from(&mut middle, &low);
        subtract_from(&mut middle, &high);
        trim(&mut middle);
        add_to(&mut result, &low, 0);
        add_to(&mut result, &high, 2 * half);
        add_to(&mut result, &middle, half);
    }
    result
}

/// Divides two digits by one without a division, which is slow for 128 bits. As in
/// "Improved division by invariant integers" by Möller and Granlund.
#[derive(Clone, Copy)]
struct Divisor {
    /// Its highest bit is set.
    by: u64,
    inverse: u64,
}

impl Divisor {
    const fn new(by: u64) -> Divisor {
        Divisor { by, inverse: (u128::MAX / by as u128) as u64 }
    }

    /// Quotient and remainder. `high` must be less than the divisor.
    #[inline]
    fn divide(self, high: u64, low: u64) -> (u64, u64) {
        let (guess, more) = multiply_add(self.inverse, high, low, 0);
        let mut quotient = more.wrapping_add(high).wrapping_add(1);
        let mut rest = low.wrapping_sub(quotient.wrapping_mul(self.by));
        if rest > guess {
            quotient = quotient.wrapping_sub(1);
            rest = rest.wrapping_add(self.by);
        }
        if rest >= self.by {
            quotient = quotient.wrapping_add(1);
            rest -= self.by;
        }
        (quotient, rest)
    }
}

/// Divides in place, and returns the remainder.
fn divide_by(digits: &mut [u64], by: u64) -> u64 {
    if by >> 32 == 0 && (WASM || digits.len() < 4) {
        // Half digits need no 128 bits. For more digits, preparing the divisor pays off.
        let mut rest = 0;
        for digit in digits.iter_mut().rev() {
            let high = rest << 32 | *digit >> 32;
            let low = (high % by) << 32 | *digit & 0xffff_ffff;
            *digit = (high / by) << 32 | low / by;
            rest = low % by;
        }
        return rest;
    }
    let shift = by.leading_zeros();
    if shift == 0 {
        return divide_by_large(digits, Divisor::new(by));
    }
    let divisor = Divisor::new(by << shift);
    let mut rest = 0;
    for digit in digits.iter_mut().rev() {
        // The remainder is less than `by`, so these bits have room.
        let high = rest << shift | *digit >> (64 - shift);
        let (quotient, left) = divisor.divide(high, *digit << shift);
        (*digit, rest) = (quotient, left >> shift);
    }
    rest
}

fn divide_by_large(digits: &mut [u64], divisor: Divisor) -> u64 {
    let mut rest = 0;
    for digit in digits.iter_mut().rev() {
        (*digit, rest) = divisor.divide(rest, *digit);
    }
    rest
}

/// Quotient and remainder of numbers that are not negative.
fn divide(a: &[u64], b: &[u64]) -> (Digits, Digits) {
    if order_digits(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    if let [by] = b {
        let mut quotient = a.to_vec();
        let rest = divide_by(&mut quotient, *by);
        return (quotient, vec![rest]);
    }
    // The divisor must have its highest bit set.
    let shift = b[b.len() - 1].leading_zeros() as usize;
    let (mut rest, by) = (shift_left(a, shift), shift_left(b, shift));
    let quotient = divide_long(&mut rest, &by, Divisor::new(by[by.len() - 1]));
    (quotient, shift_right(&rest, shift))
}

/// Long division, as in Knuth's "The Art of Computer Programming". It leaves the
/// remainder in `rest`. `by` has at least two digits, and its highest bit is set.
fn divide_long(rest: &mut Digits, by: &[u64], divisor: Divisor) -> Digits {
    let (count, top, second) = (by.len(), by[by.len() - 1], by[by.len() - 2]);
    if rest.len() < count {
        return Vec::new();
    }
    rest.push(0);
    let mut quotient = vec![0; rest.len() - count];
    for at in (0..quotient.len()).rev() {
        let part = &mut rest[at..=at + count];
        let (high, low, next) = (part[count], part[count - 1], part[count - 2]);
        // The guess is at most two too large.
        let (mut guess, mut left) = if high == top {
            // The largest digit is the most that is possible.
            let (left, is_large) = low.overflowing_add(top);
            (u64::MAX, (!is_large).then_some(left))
        } else {
            let (guess, left) = divisor.divide(high, low);
            (guess, Some(left))
        };
        while let Some(size) = left {
            let (low, high) = multiply_add(guess, second, 0, 0);
            if (high, low) <= (size, next) {
                break;
            }
            guess -= 1;
            left = size.checked_add(top);
        }
        let mut carry = 0;
        for (digit, by) in part.iter_mut().zip(by) {
            let (low, high) = multiply_add(guess, *by, carry, 0);
            let (difference, borrow) = digit.overflowing_sub(low);
            (*digit, carry) = (difference, high + borrow as u64);
        }
        let (difference, borrow) = part[count].overflowing_sub(carry);
        part[count] = difference;
        if borrow {
            // The guess was one too large.
            guess -= 1;
            let mut carry = false;
            for (digit, by) in part.iter_mut().zip(by) {
                let (sum, first) = digit.overflowing_add(*by);
                let (sum, second) = sum.overflowing_add(carry as u64);
                (*digit, carry) = (sum, first || second);
            }
            part[count] = part[count].wrapping_add(carry as u64);
        }
        quotient[at] = guess;
    }
    trim(rest);
    trim(&mut quotient);
    quotient
}

fn shift_left(digits: &[u64], count: usize) -> Digits {
    let (whole, bits) = (count / 64, count % 64);
    let mut result = vec![0; whole];
    let mut carry = 0;
    for digit in digits {
        result.push(digit << bits | carry);
        carry = if bits == 0 { 0 } else { digit >> (64 - bits) };
    }
    result.push(carry);
    trim(&mut result);
    result
}

fn shift_right(digits: &[u64], count: usize) -> Digits {
    let (whole, bits) = (count / 64, count % 64);
    let rest = digits.get(whole..).unwrap_or(&[]);
    let next = |i: usize| if bits == 0 { 0 } else { rest.get(i + 1).map_or(0, |digit| digit << (64 - bits)) };
    let mut result: Digits = rest.iter().enumerate().map(|(i, digit)| digit >> bits | next(i)).collect();
    trim(&mut result);
    result
}

fn bit_length(digits: &[u64]) -> usize {
    digits.last().map_or(0, |top| digits.len() * 64 - top.leading_zeros() as usize)
}

/// Whether any of the lowest bits is set.
fn has_low_bits(digits: &[u64], count: usize) -> bool {
    let whole = (count / 64).min(digits.len());
    let rest = digits.get(whole).filter(|_| count / 64 == whole).map_or(0, |digit| digit & ((1 << (count % 64)) - 1));
    rest != 0 || digits[..whole].iter().any(|digit| *digit != 0)
}

impl Big<'_> {
    fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    fn plus(&self, other: &Big, minus: bool) -> u64 {
        let other_negative = other.negative != minus;
        if self.negative == other_negative {
            return new_big(self.negative, add_digits(&self.digits, &other.digits));
        }
        let (negative, long, short) = match order_digits(&self.digits, &other.digits) {
            Ordering::Less => (other_negative, &other.digits, &self.digits),
            _ => (self.negative, &self.digits, &other.digits),
        };
        let mut result = long.to_vec();
        subtract_from(&mut result, short);
        new_big(negative, result)
    }

    fn times(&self, other: &Big) -> u64 {
        new_big(self.negative != other.negative, multiply(&self.digits, &other.digits))
    }

    /// Rounds towards minus infinity.
    fn divided_by(&self, other: &Big) -> (u64, u64) {
        let (mut quotient, mut rest) = divide(&self.digits, &other.digits);
        trim(&mut rest);
        if self.negative != other.negative && !rest.is_empty() {
            quotient.push(0);
            add_to(&mut quotient, &[1], 0);
            let mut result = other.digits.to_vec();
            subtract_from(&mut result, &rest);
            rest = result;
        }
        (new_big(self.negative != other.negative, quotient), new_big(other.negative, rest))
    }

    /// The digits in two's complement, with at least `len` digits.
    fn complement(&self, len: usize) -> Digits {
        let mut result = self.digits.to_vec();
        result.resize(len, 0);
        if self.negative {
            negate_digits(&mut result);
        }
        result
    }

    fn bits(&self, other: &Big, combine: fn(u64, u64) -> u64) -> u64 {
        let len = self.digits.len().max(other.digits.len()) + 1;
        let digits = self.complement(len).into_iter().zip(other.complement(len));
        let mut result: Digits = digits.map(|(a, b)| combine(a, b)).collect();
        let negative = result[len - 1] >> 63 != 0;
        if negative {
            negate_digits(&mut result);
        }
        new_big(negative, result)
    }

    /// The nearest float, or the even one of two. Infinite if it is too large.
    fn to_float(&self) -> f64 {
        let size = float_of(&self.digits, false, 0);
        if self.negative { -size } else { size }
    }
}

fn negate_digits(digits: &mut [u64]) {
    digits.iter_mut().for_each(|digit| *digit = !*digit);
    add_to(digits, &[1], 0);
}

/// `digits * 2 ** exponent`, rounded once. `more` says that the real number is a
/// bit larger; there must then be at least 64 bits.
fn float_of(digits: &[u64], more: bool, exponent: i64) -> f64 {
    let bits = bit_length(digits);
    if bits == 0 {
        return 0.0;
    }
    // Of the highest 64 bits, the last one stands for all that follow.
    let mut top = if bits <= 64 { digits[0] << (64 - bits) } else { shift_right(digits, bits - 64)[0] };
    top |= (more || bits > 64 && has_low_bits(digits, bits - 64)) as u64;
    // The number is `top * 2 ** power`.
    let power = exponent + bits as i64 - 64;
    // Very small numbers have fewer bits.
    let drop = (-1074 - power).max(11);
    if drop > 64 {
        return 0.0;
    }
    let (kept, rest) = if drop == 64 { (0, top) } else { (top >> drop, top << (64 - drop)) };
    let half = 1 << 63;
    let kept = kept + (rest > half || rest == half && kept & 1 != 0) as u64;
    let power = power + drop;
    if power > 1000 {
        return kept as f64 * 2f64.powi(971) * 2f64.powi((power - 971).min(1000) as i32);
    }
    if power < -1000 { kept as f64 * 2f64.powi(-500) * 2f64.powi(power as i32 + 500) } else { kept as f64 * 2f64.powi(power as i32) }
}

unsafe fn big_float(word: u64, line: i64) -> f64 {
    if let Some(value) = big_as_int(word) {
        return value as f64;
    }
    let result = big(word).to_float();
    if result.is_infinite() {
        fail(line, "OverflowError: int too large to convert to float");
    }
    result
}

fn big_of_float(value: f64) -> u64 {
    if value.abs() < 9e18 {
        return big_of_i128(value as i128);
    }
    let bits = value.abs().to_bits();
    let mantissa = bits & ((1 << 52) - 1) | 1 << 52;
    new_big(value < 0.0, shift_left(&[mantissa], (bits >> 52) as usize - 1075))
}

/// The most decimal digits that are converted, see `sys` in Python. 0 means any
/// number.
static MOST_DIGITS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(4300);

fn most_digits() -> usize {
    match MOST_DIGITS.load(std::sync::atomic::Ordering::Relaxed) {
        0 => usize::MAX,
        most => most as usize,
    }
}

const LIMIT_ADVICE: &str = "use sys.set_int_max_str_digits() to increase the limit";

/// The largest power of ten in one digit.
const BY_TENS: Divisor = Divisor::new(10 * TENS_TOP);
const TENS_TOP: u64 = 1_000_000_000_000_000_000;

const TENS_LEN: usize = 19;
/// Numbers with up to this many digits are not split.
const UNSPLIT: usize = 20;
/// The number of decimal digits in the smallest parts of other numbers.
const PART_LEN: usize = 8 * TENS_LEN;

/// A power of ten that splits a number in two.
struct Splitter {
    /// The power times a power of two, so that the highest bit is set.
    by: Digits,
    shift: usize,
    /// How many of its lowest digits are zero. Division can leave them out.
    zeros: usize,
    divisor: Divisor,
}

impl Splitter {
    fn new(power: &[u64]) -> Splitter {
        let shift = power[power.len() - 1].leading_zeros() as usize;
        let by = shift_left(power, shift);
        let zeros = by.iter().take_while(|digit| **digit == 0).count().min(by.len() - 2);
        Splitter { shift, zeros, divisor: Divisor::new(by[by.len() - 1]), by }
    }

    fn split(&self, digits: &[u64]) -> (Digits, Digits) {
        let mut low = shift_left(digits, self.shift);
        if low.len() < self.by.len() {
            return (Vec::new(), digits.to_vec());
        }
        let mut rest = low.split_off(self.zeros);
        let high = divide_long(&mut rest, &self.by[self.zeros..], self.divisor);
        low.extend(rest);
        trim(&mut low);
        (high, shift_right(&low, self.shift))
    }
}

thread_local! {
    /// Each splits numbers that are twice as long as those of the one before. They are
    /// kept, because many programs print more than one long number.
    static SPLITTERS: std::cell::RefCell<Vec<Splitter>> = const { std::cell::RefCell::new(Vec::new()) };
}
/// Longer ones are not kept, as they need much memory.
const MOST_KEPT: usize = 1000;

/// Adds the decimal digits, or nothing for 0.
fn write_decimal(digits: Digits, out: &mut String) {
    if digits.len() <= UNSPLIT {
        let len = (digits.len() * 64 * 100 / 332 / TENS_LEN + 1) * TENS_LEN;
        return write_parts(digits, &[], len, out);
    }
    SPLITTERS.with_borrow_mut(|splitters| {
        if splitters.is_empty() {
            splitters.push(Splitter::new(&power_of(&[10], PART_LEN as u64)));
        }
        let mut count = 1;
        // The square has at least this many digits.
        while 2 * splitters[count - 1].by.len() - 1 <= digits.len() {
            if count == splitters.len() {
                let last = &splitters[count - 1];
                let mut power = square(&shift_right(&last.by, last.shift));
                trim(&mut power);
                splitters.push(Splitter::new(&power));
            }
            count += 1;
        }
        write_parts(digits, &splitters[..count], PART_LEN << count, out);
        splitters.retain(|splitter| splitter.by.len() <= MOST_KEPT);
    });
}

fn write_parts(digits: Digits, splitters: &[Splitter], len: usize, out: &mut String) {
    let mut text = vec![b'0'; len];
    write_padded(digits, splitters, &mut text);
    let zeros = text.iter().take_while(|digit| **digit == b'0').count();
    out.push_str(std::str::from_utf8(&text[zeros..]).expect("only decimal digits"));
}

/// Writes the decimal digits to the end of `text`, which only has zeros.
fn write_padded(mut digits: Digits, splitters: &[Splitter], text: &mut [u8]) {
    if digits.is_empty() {
        return;
    }
    if let [others @ .., splitter] = splitters {
        let (high, low) = splitter.split(&digits);
        let (start, end) = text.split_at_mut(text.len() / 2);
        write_padded(high, others, start);
        return write_padded(low, others, end);
    }
    for text in text.rchunks_exact_mut(TENS_LEN) {
        if digits.is_empty() {
            break;
        }
        let part = divide_by_large(&mut digits, BY_TENS);
        trim(&mut digits);
        // Smaller numbers are faster to divide.
        text[0] += (part / TENS_TOP) as u8;
        write_nine((part / 1_000_000_000 % 1_000_000_000) as u32, &mut text[1..10]);
        write_nine((part % 1_000_000_000) as u32, &mut text[10..]);
    }
}

/// The texts from 00 to 99.
static PAIRS: [[u8; 2]; 100] = {
    let mut pairs = [[0; 2]; 100];
    let mut i = 0;
    while i < 100 {
        pairs[i] = [b'0' + i as u8 / 10, b'0' + i as u8 % 10];
        i += 1;
    }
    pairs
};

fn write_nine(mut number: u32, text: &mut [u8]) {
    for pair in text.rchunks_exact_mut(2) {
        pair.copy_from_slice(&PAIRS[(number % 100) as usize]);
        number /= 100;
    }
    text[0] = b'0' + number as u8;
}

unsafe fn big_repr(word: u64, out: &mut String) {
    let Big { negative, digits } = big(word);
    let start = out.len();
    if negative {
        out.push('-');
    }
    // A number with many bits has many digits, so do not even start.
    let most = most_digits();
    let too_long = || -> ! { fail(0, &format!("ValueError: Exceeds the limit ({most} digits) for integer string conversion; {LIMIT_ADVICE}")) };
    if most != usize::MAX && bit_length(&digits) / 4 > most {
        too_long();
    }
    let before = out.len();
    write_decimal(digits.into_owned(), out);
    if out.len() == before {
        out.push('0');
    }
    if out.len() - before > most {
        out.truncate(start);
        too_long();
    }
}

/// Squares from the highest bit of the exponent to the lowest, as CPython does. So all
/// other factors are the base itself, which is usually small.
fn power_of(base: &[u64], exponent: u64) -> Digits {
    if exponent == 0 {
        return vec![1];
    }
    if let (&[digit], 2..) = (base, exponent) {
        // Starts with the largest power that is one digit.
        let (mut power, mut count) = (digit, 1);
        while let Some(more) = power.checked_mul(digit).filter(|_| count < exponent) {
            (power, count) = (more, count + 1);
        }
        if count > 1 {
            let mut result = power_of(&[power], exponent / count);
            multiply_by(&mut result, digit.pow((exponent % count) as u32));
            return result;
        }
    }
    // Both have room for the result, so that no step needs new memory.
    let room = (bit_length(base) as u64).saturating_mul(exponent) / 64 + 3;
    let (mut result, mut next) = (Vec::with_capacity(room as usize), Vec::with_capacity(room as usize));
    result.extend_from_slice(base);
    for bit in (0..63 - exponent.leading_zeros()).rev() {
        if result.len() < KARATSUBA_SQUARE {
            square_to(&result, &mut next);
            std::mem::swap(&mut result, &mut next);
        } else {
            result = square(&result);
        }
        trim(&mut result);
        if exponent >> bit & 1 != 0 {
            if let [digit] = base {
                multiply_by(&mut result, *digit);
            } else {
                result = multiply(&result, base);
                trim(&mut result);
            }
        }
    }
    result
}

/// Multiplies in place.
fn multiply_by(digits: &mut Digits, by: u64) {
    if by == 1 {
        return;
    }
    let mut carry = 0;
    for digit in digits.iter_mut() {
        (*digit, carry) = multiply_add(*digit, by, carry, 0);
    }
    if carry != 0 {
        digits.push(carry);
    }
}

const PIECE_BITS: usize = 28;

fn pieces(digits: &[u64]) -> Vec<u32> {
    let mut pieces = Vec::with_capacity(digits.len() * 64 / PIECE_BITS + 1);
    let (mut bits, mut count) = (0u128, 0);
    for digit in digits {
        bits |= (*digit as u128) << count;
        count += 64;
        while count >= PIECE_BITS {
            pieces.push(bits as u32 & ((1 << PIECE_BITS) - 1));
            bits >>= PIECE_BITS;
            count -= PIECE_BITS;
        }
    }
    if count > 0 {
        pieces.push(bits as u32);
    }
    pieces
}

/// Makes digits from sums of products, which can be larger than a piece.
fn join_pieces(sums: &[u64], digits: &mut [u64]) {
    let (mut bits, mut count, mut carry) = (0u128, 0, 0);
    let mut digits = digits.iter_mut();
    for sum in sums {
        let sum = sum + carry;
        carry = sum >> PIECE_BITS;
        bits |= ((sum & ((1 << PIECE_BITS) - 1)) as u128) << count;
        count += PIECE_BITS;
        if count >= 64 {
            if let Some(digit) = digits.next() {
                *digit = bits as u64;
            }
            bits >>= 64;
            count -= 64;
        }
    }
    if let Some(digit) = digits.next() {
        *digit = bits as u64;
    }
}

/// Adds the product to `sums`. A product of two pieces has 56 bits, so 255 of them fit
/// into 64 bits, and nothing has to be carried.
fn add_products(short: &[u32], long: &[u32], sums: &mut [u64]) {
    let product = |x: u32, y: u32| x as u64 * y as u64;
    let len = long.len();
    // Four rows at once load and store the sums less often.
    let rows = if len < 4 { 0 } else { short.len() / 4 * 4 };
    for (at, x) in short[..rows].chunks_exact(4).enumerate() {
        let sums = &mut sums[4 * at..][..len + 3];
        for (i, x) in x.iter().enumerate() {
            for j in (0..3 - i).chain(len - i..len) {
                sums[i + j] += product(*x, long[j]);
            }
        }
        let long = long[3..].iter().zip(&long[2..]).zip(&long[1..]).zip(long);
        for ((((a, b), c), d), sum) in long.zip(&mut sums[3..]) {
            *sum += product(x[0], *a) + product(x[1], *b) + product(x[2], *c) + product(x[3], *d);
        }
    }
    for (i, x) in short.iter().enumerate().skip(rows) {
        for (y, sum) in long.iter().zip(&mut sums[i..]) {
            *sum += product(*x, *y);
        }
    }
}

fn square_pieces(pieces: &[u32], result: &mut [u64]) {
    let mut sums = vec![0; 2 * pieces.len()];
    // Products of different pieces count twice, so they are only calculated once.
    for (at, row) in pieces.chunks(4).enumerate() {
        let (start, end) = (4 * at, 4 * at + row.len());
        for i in 0..row.len() {
            add_products(&row[i..=i], &row[i + 1..], &mut sums[2 * (start + i) + 1..]);
        }
        add_products(row, &pieces[end..], &mut sums[start + end..]);
    }
    for (pair, piece) in sums.chunks_exact_mut(2).zip(pieces) {
        pair[0] = 2 * pair[0] + *piece as u64 * *piece as u64;
        pair[1] *= 2;
    }
    join_pieces(&sums, result);
}

fn square(digits: &[u64]) -> Digits {
    let mut result = Vec::new();
    if digits.len() < KARATSUBA_SQUARE {
        square_to(digits, &mut result);
        return result;
    }
    let half = digits.len().div_ceil(2);
    let (a, b) = digits.split_at(half);
    let (low, high, mut middle) = (square(a), square(b), square(&add_digits(a, b)));
    subtract_from(&mut middle, &low);
    subtract_from(&mut middle, &high);
    trim(&mut middle);
    result.resize(2 * digits.len(), 0);
    result[..low.len()].copy_from_slice(&low);
    result[2 * half..].copy_from_slice(&high);
    add_to(&mut result, &middle, half);
    result
}

/// Puts the square into `result`, whose memory is used again.
fn square_to(digits: &[u64], result: &mut Digits) {
    let len = digits.len();
    result.clear();
    result.resize(2 * len, 0);
    if len >= PIECES_SQUARE {
        return square_pieces(&pieces(digits), result);
    }
    // Products of different digits count twice, so they are only calculated once.
    for (i, x) in digits.iter().enumerate() {
        let mut carry = 0;
        for (y, digit) in digits[i + 1..].iter().zip(&mut result[2 * i + 1..]) {
            (*digit, carry) = multiply_add(*x, *y, *digit, carry);
        }
        result[i + len] = carry;
    }
    let (mut high_bit, mut carry) = (0, 0u64);
    for (x, pair) in digits.iter().zip(result.chunks_exact_mut(2)) {
        let square = multiply_add(*x, *x, carry, 0);
        let twice = [pair[0] << 1 | high_bit, pair[1] << 1 | pair[0] >> 63];
        high_bit = pair[1] >> 63;
        let (low, more) = twice[0].overflowing_add(square.0);
        let (high, first) = twice[1].overflowing_add(square.1);
        let (high, second) = high.overflowing_add(more as u64);
        (pair[0], pair[1], carry) = (low, high, first as u64 + second as u64);
    }
}

/// Reads digits that are known to be valid.
fn read_digits(text: &[u8], base: u32) -> Digits {
    let value = |byte: u8| (byte as char).to_digit(36).expect("checked") as u64;
    if text.len() > 2000 {
        let (high, low) = text.split_at(text.len() / 2);
        let mut result = multiply(&read_digits(high, base), &power_of(&[base as u64], low.len() as u64));
        result.push(0);
        add_to(&mut result, &read_digits(low, base), 0);
        trim(&mut result);
        return result;
    }
    let mut result = Vec::new();
    for part in text.chunks(12) {
        let (mut factor, mut carry) = (1, 0);
        for byte in part {
            (factor, carry) = (factor * base as u64, carry * base as u64 + value(*byte));
        }
        for digit in &mut result {
            let sum = *digit as u128 * factor as u128 + carry as u128;
            (*digit, carry) = (sum as u64, (sum >> 64) as u64);
        }
        if carry > 0 {
            result.push(carry);
        }
    }
    result
}

#[no_mangle]
pub extern "C" fn py_big_from_int(value: i64) -> u64 {
    small(value).unwrap_or_else(|| new_big(value < 0, vec![value.unsigned_abs()]))
}

#[no_mangle]
pub unsafe extern "C" fn py_big_retain(word: u64) {
    if word != 0 && !is_small(word) {
        py_retain(word as *mut PyStr);
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_big_release(word: u64) {
    if !is_small(word) {
        py_release(word as *mut PyStr);
    }
}

/// `rule` says what happens if a number does not fit into 64 bits: 0 is an
/// OverflowError, 1 takes the nearest one that does, 2 is an IndexError, and 3 is the
/// OverflowError of a repetition.
#[no_mangle]
pub unsafe extern "C" fn py_big_to_int(word: u64, rule: i64, line: i64) -> i64 {
    match big_as_int(word) {
        Some(value) => value,
        None if rule == 1 => if big(word).negative { i64::MIN } else { i64::MAX },
        None if rule == 3 => raise(line, "OverflowError: cannot fit 'int' into an index-sized integer"),
        None if rule == 2 => raise(line, "IndexError: cannot fit 'int' into an index-sized integer"),
        None => raise(line, "OverflowError: Python int too large to convert to C ssize_t"),
    }
}

#[no_mangle]
pub unsafe extern "C" fn py_big_to_float(word: u64, line: i64) -> f64 {
    guard(|| big_float(word, line))
}

#[no_mangle]
pub extern "C" fn py_float_to_big(value: f64, line: i64) -> u64 {
    if value.is_nan() {
        return raise(line, "ValueError: cannot convert float NaN to integer");
    }
    if value.is_infinite() {
        return raise(line, "OverflowError: cannot convert float infinity to integer");
    }
    big_of_float(value)
}

/// The numerator or denominator of the fraction that a float is.
#[no_mangle]
pub extern "C" fn py_float_ratio(value: f64, denominator: u8, line: i64) -> u64 {
    if value.is_nan() {
        return raise(line, "ValueError: cannot convert NaN to integer ratio");
    }
    if value.is_infinite() {
        return raise(line, "OverflowError: cannot convert Infinity to integer ratio");
    }
    // It is the mantissa times a power of two.
    let bits = value.to_bits();
    let (fraction, exponent) = (bits & ((1 << 52) - 1), (bits >> 52 & 0x7ff) as i32);
    let mantissa = if exponent == 0 { fraction } else { fraction | 1 << 52 };
    let halves = (1075 - exponent.max(1)).max(0) as u32;
    if mantissa == 0 || halves <= mantissa.trailing_zeros() {
        return if denominator == 0 { big_of_float(value) } else { big_of_i128(1) };
    }
    let common = mantissa.trailing_zeros();
    if denominator == 0 {
        let size = (mantissa >> common) as i128;
        return big_of_i128(if value < 0.0 { -size } else { size });
    }
    match halves - common {
        power @ 0..=100 => big_of_i128(1 << power),
        power => new_big(false, shift_left(&[1], power as usize)),
    }
}

#[no_mangle]
pub extern "C" fn py_float_is_integer(value: f64) -> u8 {
    (value.is_finite() && value.fract() == 0.0) as u8
}

#[no_mangle]
pub unsafe extern "C" fn py_big_add(a: u64, b: u64) -> u64 {
    if a & b & 1 != 0 {
        return big_of_i128((a as i64 >> 1) as i128 + (b as i64 >> 1) as i128);
    }
    if let (Some(a), Some(b)) = (big_as_i128(a), big_as_i128(b)) {
        return big_of_i128(a + b);
    }
    big(a).plus(&big(b), false)
}

#[no_mangle]
pub unsafe extern "C" fn py_big_sub(a: u64, b: u64) -> u64 {
    if a & b & 1 != 0 {
        return big_of_i128((a as i64 >> 1) as i128 - (b as i64 >> 1) as i128);
    }
    if let (Some(a), Some(b)) = (big_as_i128(a), big_as_i128(b)) {
        return big_of_i128(a - b);
    }
    big(a).plus(&big(b), true)
}

#[no_mangle]
pub unsafe extern "C" fn py_big_mul(a: u64, b: u64) -> u64 {
    if a & b & 1 != 0 {
        return big_of_i128((a as i64 >> 1) as i128 * (b as i64 >> 1) as i128);
    }
    if let (Some(a), Some(b)) = (big_as_i128(a), big_as_i128(b)) {
        if let Some(result) = a.checked_mul(b) {
            return big_of_i128(result);
        }
    }
    if is_small(b) {
        return times_small(a, b as i64 >> 1);
    }
    if is_small(a) {
        return times_small(b, a as i64 >> 1);
    }
    big(a).times(&big(b))
}

/// Writes the product directly into the new number. `a` has at least two digits.
unsafe fn times_small(a: u64, by: i64) -> u64 {
    if by == 0 {
        return 1;
    }
    let object = a as *const PyStr;
    check_alive(object);
    let len = (*object).len / 8;
    let digits = std::slice::from_raw_parts(bytes(object) as *const u64, len);
    let result = heap::allocate((len + 1) * 8);
    let out = bytes(result) as *mut u64;
    let (size, mut carry) = (by.unsigned_abs(), 0);
    for (i, digit) in digits.iter().enumerate() {
        let (low, high) = multiply_add(*digit, size, carry, 0);
        out.add(i).write(low);
        carry = high;
    }
    out.add(len).write(carry);
    (*result).len = (len + (carry != 0) as usize) * 8;
    (*result).chars = (((*object).chars != 0) != (by < 0)) as usize;
    result as u64
}

/// `a // b` and `a % b`
unsafe fn big_divmod(a: u64, b: u64, line: i64, message: &str) -> (u64, u64) {
    if b == 1 {
        fail(line, message);
    }
    if let (Some(a), Some(b)) = (big_as_i128(a), big_as_i128(b)) {
        // Numbers with 64 bits are much faster.
        let (quotient, rest) = match (i64::try_from(a), i64::try_from(b)) {
            (Ok(a), Ok(b)) if b != -1 => ((a / b) as i128, (a % b) as i128),
            _ => (a / b, a % b),
        };
        let fix = rest != 0 && (rest < 0) != (b < 0);
        return (big_of_i128(quotient - fix as i128), big_of_i128(if fix { rest + b } else { rest }));
    }
    big(a).divided_by(&big(b))
}

const BIG_FLOOR_DIV: i64 = 0;
const BIG_MOD: i64 = 1;
const BIG_POW: i64 = 2;
const BIG_SHL: i64 = 3;
const BIG_SHR: i64 = 4;

/// Larger numbers would not fit into memory.
const MOST_BITS: u64 = 1 << 36;

macro_rules! big_operators {
    ($($name:ident = $op:ident;)*) => {
        $(#[no_mangle]
        pub unsafe extern "C" fn $name(a: u64, b: u64, line: i64) -> u64 {
            big_op(a, b, $op, line)
        })*
    };
}

big_operators! {
    py_big_floor_div = BIG_FLOOR_DIV;
    py_big_mod = BIG_MOD;
    py_big_pow = BIG_POW;
    py_big_shl = BIG_SHL;
    py_big_shr = BIG_SHR;
}

#[no_mangle]
pub unsafe extern "C" fn py_big_and(a: u64, b: u64) -> u64 {
    big(a).bits(&big(b), |a, b| a & b)
}

#[no_mangle]
pub unsafe extern "C" fn py_big_or(a: u64, b: u64) -> u64 {
    big(a).bits(&big(b), |a, b| a | b)
}

#[no_mangle]
pub unsafe extern "C" fn py_big_xor(a: u64, b: u64) -> u64 {
    big(a).bits(&big(b), |a, b| a ^ b)
}

unsafe fn big_op(a: u64, b: u64, op: i64, line: i64) -> u64 {
    let zero_division = if op == BIG_MOD {
        "ZeroDivisionError: integer modulo by zero"
    } else {
        "ZeroDivisionError: integer division or modulo by zero"
    };
    guard(|| match op {
        BIG_FLOOR_DIV => {
            let (quotient, rest) = big_divmod(a, b, line, zero_division);
            py_big_release(rest);
            quotient
        }
        BIG_MOD => {
            let (quotient, rest) = big_divmod(a, b, line, zero_division);
            py_big_release(quotient);
            rest
        }
        BIG_POW => {
            let (base, exponent) = (big(a), big(b));
            if exponent.negative {
                fail(line, "ValueError: a negative exponent gives a float; write a float base such as 2.0");
            }
            let odd = exponent.digits.first().is_some_and(|digit| digit & 1 != 0);
            if base.digits.len() <= 1 && base.digits.first().is_none_or(|digit| *digit == 1) {
                // 0, 1 and -1
                let is_one = !base.is_zero() || exponent.is_zero();
                return new_big(base.negative && odd, vec![is_one as u64]);
            }
            let count = big_as_int(b).unwrap_or(i64::MAX) as u64;
            if count.saturating_mul(bit_length(&base.digits) as u64) > MOST_BITS {
                fail(line, "MemoryError");
            }
            new_big(base.negative && odd, power_of(&base.digits, count))
        }
        _ => {
            let (number, count) = (big(a), big(b));
            if count.negative {
                fail(line, "ValueError: negative shift count");
            }
            let count = big_as_int(b).unwrap_or(i64::MAX) as u64;
            if op == BIG_SHL {
                if number.is_zero() {
                    return 1;
                }
                if count > MOST_BITS {
                    fail(line, "OverflowError: too many digits in integer");
                }
                return new_big(number.negative, shift_left(&number.digits, count as usize));
            }
            let mut result = shift_right(&number.digits, count as usize);
            if number.negative && has_low_bits(&number.digits, count as usize) {
                result.push(0);
                add_to(&mut result, &[1], 0);
            }
            new_big(number.negative, result)
        }
    })
}

/// `a / b`, rounded once.
#[no_mangle]
pub unsafe extern "C" fn py_big_div(a: u64, b: u64, line: i64) -> f64 {
    if b == 1 {
        return raise(line, "ZeroDivisionError: division by zero");
    }
    if let (Some(a), Some(b)) = (big_as_int(a), big_as_int(b)) {
        return py_int_div(a, b, line);
    }
    let (a, b) = (big(a), big(b));
    // Makes sure that the quotient has more than 64 bits.
    let shift = 66 + bit_length(&b.digits) as i64 - bit_length(&a.digits) as i64;
    let (n, d) = match usize::try_from(shift) {
        Ok(shift) => (shift_left(&a.digits, shift), b.digits.to_vec()),
        Err(_) => (a.digits.to_vec(), shift_left(&b.digits, -shift as usize)),
    };
    let (mut quotient, mut rest) = divide(&n, &d);
    trim(&mut quotient);
    trim(&mut rest);
    let result = float_of(&quotient, !rest.is_empty(), -shift);
    if result.is_infinite() {
        return raise(line, "OverflowError: integer division result too large for a float");
    }
    if a.negative != b.negative { -result } else { result }
}

unsafe fn order_bigs(a: u64, b: u64) -> Ordering {
    if a & b & 1 != 0 {
        return (a as i64).cmp(&(b as i64));
    }
    let (a, b) = (big(a), big(b));
    match (a.negative, b.negative) {
        (false, false) => order_digits(&a.digits, &b.digits),
        (true, true) => order_digits(&b.digits, &a.digits),
        (negative, _) => if negative { Ordering::Less } else { Ordering::Greater },
    }
}

/// As in CPython, see `hash_value`.
unsafe fn big_hash(word: u64) -> i64 {
    let Big { negative, digits } = big(word);
    let rest = digits.iter().rev().fold(0, |rest, digit| {
        ((rest as u128) << 64 | *digit as u128).rem_euclid(HASH_PRIME as u128) as u64
    });
    match if negative { -(rest as i64) } else { rest as i64 } {
        -1 => -2,
        hash => hash,
    }
}

/// Rounds to a power of ten if `digits` is negative; a tie goes to the even one.
#[no_mangle]
pub unsafe extern "C" fn py_round_int(word: u64, digits: i64) -> u64 {
    let number = big(word);
    if digits >= 0 {
        py_big_retain(word);
        return word;
    }
    if digits.unsigned_abs() > number.digits.len() as u64 * 20 {
        return py_big_from_int(0);
    }
    let unit = Big { negative: false, digits: power_of(&[10], digits.unsigned_abs()).into() };
    let (mut quotient, rest) = number.divided_by(&unit);
    let twice = py_big_add(rest, rest);
    let is_odd = big(quotient).digits.first().is_some_and(|digit| digit & 1 != 0);
    let order = order_digits(&big(twice).digits, &unit.digits);
    if order == Ordering::Greater || (order == Ordering::Equal && is_odd) {
        let next = py_big_add(quotient, 3);
        py_big_release(quotient);
        quotient = next;
    }
    let result = big(quotient).times(&unit);
    [quotient, rest, twice].into_iter().for_each(|word| py_big_release(word));
    result
}

/// Less than 0, 0, or more than 0
#[no_mangle]
pub unsafe extern "C" fn py_big_compare(a: u64, b: u64) -> i64 {
    order_bigs(a, b) as i64
}

#[no_mangle]
pub unsafe extern "C" fn py_big_int_compare(a: u64, b: i64) -> i64 {
    let order = match big_as_int(a) {
        Some(a) => a.cmp(&b),
        None => if big(a).negative { Ordering::Less } else { Ordering::Greater },
    };
    order as i64
}

unsafe fn order_big_float(a: u64, b: f64) -> Option<Ordering> {
    if let Some(a) = big_as_int(a) {
        return int_float_order(a, b);
    }
    if b.is_nan() {
        return None;
    }
    if b.is_infinite() {
        return Some(if b > 0.0 { Ordering::Less } else { Ordering::Greater });
    }
    let whole = big_of_float(b);
    let order = order_bigs(a, whole);
    py_big_release(whole);
    Some(order.then(0.0f64.partial_cmp(&b.fract()).unwrap()))
}

#[no_mangle]
pub unsafe extern "C" fn py_big_float_compare(a: u64, b: f64, op: i64) -> u8 {
    satisfies(order_big_float(a, b), op)
}

#[no_mangle]
pub unsafe extern "C" fn py_big_neg(word: u64) -> u64 {
    let Big { negative, digits } = big(word);
    new_big(!negative && !digits.is_empty(), digits.into_owned())
}

#[no_mangle]
pub unsafe extern "C" fn py_big_abs(word: u64) -> u64 {
    new_big(false, big(word).digits.into_owned())
}

#[no_mangle]
pub unsafe extern "C" fn py_big_to_str(word: u64) -> *const PyStr {
    guard(|| {
        let mut out = String::new();
        big_repr(word, &mut out);
        new_str(&out)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_str_to_big(s: *const PyStr, base: i64, line: i64) -> u64 {
    guard(|| {
        if base != 0 && !(2..=36).contains(&base) {
            fail(line, "ValueError: int() base must be >= 2 and <= 36, or 0");
        }
        match parse_int(text(s), base as u32) {
            Ok(value) => return py_big_from_int(value),
            Err(true) => {}
            Err(false) => return py_str_to_int(s, base, line) as u64,
        }
        // It is a number, but a large one.
        let mut digits: Vec<u8> = Vec::new();
        for c in text(s).trim_matches(is_space).chars() {
            match decimal_value(c) {
                Some(value) => digits.push(b'0' + value as u8),
                None if c.is_ascii_alphanumeric() || c == '-' => digits.push(c as u8),
                None => {}
            }
        }
        let negative = digits.first() == Some(&b'-');
        let mut rest = &digits[negative as usize..];
        let mut base = base as u32;
        if rest[0] == b'0' && rest.len() > 1 {
            let prefix = match rest[1] | 0x20 {
                b'x' => 16,
                b'o' => 8,
                b'b' => 2,
                _ => 0,
            };
            if prefix != 0 && (base == 0 || base == prefix) {
                (base, rest) = (prefix, &rest[2..]);
            }
        }
        if base == 0 {
            base = 10;
        }
        let (count, most) = (rest.len(), most_digits());
        if count > most && !base.is_power_of_two() {
            fail(line, &format!("ValueError: Exceeds the limit ({most} digits) for integer string conversion: value has {count} digits; {LIMIT_ADVICE}"));
        }
        new_big(negative, read_digits(rest, base))
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_format_big(word: u64, spec: *const PyStr, line: i64) -> *const PyStr {
    if let Some(value) = big_as_int(word) {
        return py_format_int(value, spec, line);
    }
    guard(|| {
        if text(spec).is_empty() {
            return py_big_to_str(word);
        }
        with_spec(spec, "int", line, |spec| {
            let prefix = match spec.kind {
                'e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%' => return format_float(big_float(word, line), spec, line),
                'c' => fail(line, "OverflowError: Python int too large to convert to C long"),
                'b' => "0b",
                'o' => "0o",
                'x' => "0x",
                'X' => "0X",
                _ => "",
            };
            if spec.precision.is_some() {
                fail(line, "ValueError: Precision not allowed in integer format specifier");
            }
            if spec.no_negative_zero {
                fail(line, "ValueError: Negative zero coercion (z) not allowed in format specifier for integers");
            }
            let group = if prefix.is_empty() { 3 } else { 4 };
            let (negative, digits) = big_digits(word, spec.kind);
            spec.number(negative, if spec.alternate { prefix } else { "" }, &digits, "", group)
        })
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_list_sum_big(list: *const PyList, line: i64) -> u64 {
    let mut sum = 1;
    for item in items(list) {
        match resolve((*list).kind, *item) {
            (KIND_NONE, _) => {
                py_big_release(sum);
                return raise(line, "TypeError: unsupported operand type(s) for +: 'int' and 'NoneType'");
            }
            (kind, value) => {
                let item = if kind == KIND_BIG { value } else { py_big_from_int(value as i64) };
                let new = py_big_add(sum, item);
                if kind != KIND_BIG {
                    py_big_release(item);
                }
                py_big_release(sum);
                sum = new;
            }
        }
    }
    sum
}

/// The digits of a number that does not fit into 64 bits, for a format such as
/// `x`, and whether it is negative.
unsafe fn big_digits(word: u64, code: char) -> (bool, String) {
    // The first digit of the number has no zeros in front.
    let all = |digits: &[u64], first: fn(u64) -> String, other: fn(u64) -> String| -> String {
        let print = |(i, digit): (usize, &u64)| if i == 0 { first(*digit) } else { other(*digit) };
        digits.iter().rev().enumerate().map(print).collect()
    };
    let Big { negative, digits } = big(word);
    let text = match code {
        'b' => all(&digits, |d| format!("{d:b}"), |d| format!("{d:064b}")),
        'o' => {
            // 63 bits are 21 octal digits.
            let count = bit_length(&digits).div_ceil(63);
            let part = |i| shift_right(&digits, i * 63).first().map_or(0, |digit| digit & !(1 << 63));
            let parts: Digits = (0..count).map(part).collect();
            all(&parts, |d| format!("{d:o}"), |d| format!("{d:021o}"))
        }
        'x' => all(&digits, |d| format!("{d:x}"), |d| format!("{d:016x}")),
        'X' => big_digits(word, 'x').1.to_uppercase(),
        _ => {
            let mut text = String::new();
            big_repr(word, &mut text);
            text.trim_start_matches('-').to_string()
        }
    };
    (negative, text)
}

/// `pow(base, exponent, modulus)`
#[no_mangle]
pub unsafe extern "C" fn py_big_pow_mod(base: u64, exponent: u64, modulus: u64, line: i64) -> u64 {
    if base & exponent & modulus & 1 != 0 {
        // This is much faster.
        return py_big_from_int(py_pow_mod(base as i64 >> 1, exponent as i64 >> 1, modulus as i64 >> 1, line));
    }
    guard(|| {
        if modulus == 1 {
            fail(line, "ValueError: pow() 3rd argument cannot be 0");
        }
        let (modulus, exponent) = (big(modulus), big(exponent));
        let size = Big { negative: false, digits: modulus.digits.clone() };
        let reduce = |word: u64| {
            let (quotient, rest) = big(word).divided_by(&size);
            py_big_release(quotient);
            py_big_release(word);
            rest
        };
        py_big_retain(base);
        let mut base = reduce(base);
        if exponent.negative {
            // Euclid's algorithm finds the inverse.
            let (mut a, mut b, mut x, mut y) = (base, new_big(false, size.digits.to_vec()), py_big_from_int(1), py_big_from_int(0));
            while !big(b).is_zero() {
                let (quotient, rest) = big(a).divided_by(&big(b));
                let product = py_big_mul(quotient, y);
                let next = py_big_sub(x, product);
                [quotient, product, a, x].into_iter().for_each(|word| py_big_release(word));
                (a, b, x, y) = (b, rest, y, next);
            }
            let is_one = a == 3;
            [a, b, y].into_iter().for_each(|word| py_big_release(word));
            if !is_one {
                py_big_release(x);
                fail(line, "ValueError: base is not invertible for the given modulus");
            }
            base = reduce(x);
        }
        let mut result = reduce(py_big_from_int(1));
        for at in 0..bit_length(&exponent.digits) {
            if exponent.digits[at / 64] >> (at % 64) & 1 != 0 {
                let next = reduce(py_big_mul(result, base));
                py_big_release(result);
                result = next;
            }
            let next = reduce(py_big_mul(base, base));
            py_big_release(base);
            base = next;
        }
        py_big_release(base);
        if modulus.negative && !big(result).is_zero() {
            let next = big(result).plus(&modulus, false);
            py_big_release(result);
            result = next;
        }
        result
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_math_isqrt_big(word: u64, line: i64) -> u64 {
    let number = big(word);
    if number.negative {
        return raise(line, "ValueError: isqrt() argument must be nonnegative");
    }
    if number.is_zero() {
        return 1;
    }
    // Newton's method, from above.
    let mut root = new_big(false, shift_left(&[1], bit_length(&number.digits).div_ceil(2)));
    loop {
        let (quotient, rest) = number.divided_by(&big(root));
        let sum = py_big_add(root, quotient);
        let next = new_big(false, shift_right(&big(sum).digits, 1));
        [quotient, rest, sum].into_iter().for_each(|word| py_big_release(word));
        if order_bigs(next, root) != Ordering::Less {
            py_big_release(next);
            return root;
        }
        py_big_release(root);
        root = next;
    }
}

/// A logarithm of a number that may be too large for a float, from its first
/// digits and the number of others.
unsafe fn big_log(word: u64, line: i64, log: fn(f64) -> f64) -> f64 {
    let number = big(word);
    if number.negative || number.is_zero() {
        return raise(line, "ValueError: expected a positive input");
    }
    let whole = number.to_float();
    if whole.is_finite() {
        return log(whole);
    }
    let bits = bit_length(&number.digits);
    log(float_of(&number.digits, false, -(bits as i64))) + log(2.0) * bits as f64
}

#[no_mangle]
pub unsafe extern "C" fn py_math_log_big(word: u64, line: i64) -> f64 {
    big_log(word, line, f64::ln)
}

#[no_mangle]
pub unsafe extern "C" fn py_math_log2_big(word: u64, line: i64) -> f64 {
    big_log(word, line, f64::log2)
}

#[no_mangle]
pub unsafe extern "C" fn py_math_log10_big(word: u64, line: i64) -> f64 {
    big_log(word, line, f64::log10)
}

#[no_mangle]
pub extern "C" fn py_sys_most_digits(_line: i64) -> i64 {
    MOST_DIGITS.load(std::sync::atomic::Ordering::Relaxed)
}

#[no_mangle]
pub extern "C" fn py_sys_set_most_digits(count: i64, line: i64) {
    if count != 0 && count < 640 {
        return raise(line, "ValueError: maxdigits must be 0 or larger than 640");
    }
    MOST_DIGITS.store(count, std::sync::atomic::Ordering::Relaxed);
}

/// `n.bit_length()`, or `n.bit_count()`
#[no_mangle]
pub unsafe extern "C" fn py_big_bits(word: u64, ones: u8) -> i64 {
    let number = big(word);
    if ones != 0 {
        return number.digits.iter().map(|digit| digit.count_ones() as i64).sum();
    }
    bit_length(&number.digits) as i64
}

#[no_mangle]
pub unsafe extern "C" fn py_big_to_bytes(
    word: u64, len: i64, order: *const PyStr, signed: u8, line: i64,
) -> *const PyStr {
    guard(|| {
        if len < 0 {
            fail(line, "ValueError: length argument must be non-negative");
        }
        let little = is_little(order, line);
        let number = big(word);
        if number.negative && signed == 0 {
            fail(line, "OverflowError: can't convert negative int to unsigned");
        }
        let len = len as usize;
        let bits = bit_length(&number.digits);
        let is_least = number.negative && !has_low_bits(&number.digits, bits - 1);
        let needed = if signed != 0 && !number.is_zero() { bits + 1 - is_least as usize } else { bits };
        if needed > len * 8 {
            fail(line, "OverflowError: int too big to convert");
        }
        let digits = number.complement(len / 8 + 1);
        let mut data: Vec<u8> = digits.iter().flat_map(|digit| digit.to_le_bytes()).take(len).collect();
        if !little {
            data.reverse();
        }
        new_bytes(&data)
    })
}

#[no_mangle]
pub unsafe extern "C" fn py_big_from_bytes(data: *const PyStr, order: *const PyStr, signed: u8, line: i64) -> u64 {
    guard(|| {
        let mut data = raw(data).to_vec();
        if !is_little(order, line) {
            data.reverse();
        }
        let negative = signed != 0 && data.last().is_some_and(|byte| byte & 0x80 != 0);
        data.resize(data.len().next_multiple_of(8), if negative { 0xFF } else { 0 });
        let mut digits: Digits = data.chunks(8).map(|part| u64::from_le_bytes(part.try_into().unwrap())).collect();
        if negative {
            negate_digits(&mut digits);
        }
        new_big(negative, digits)
    })
}
