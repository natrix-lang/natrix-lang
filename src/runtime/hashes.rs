// ---- Checksums for hashlib ----

// The runtime is one file, so this continues `rt.rs`.

/// The first 64 bits after the point of the cube roots of the first primes.
/// SHA-256 uses the upper half of the first 64.
const SHA2_KEYS: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

/// The same for the square roots, with which SHA-512 starts, and then SHA-384.
const SHA2_START: [u64; 16] = [
    0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
    0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
    0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939,
    0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4,
];

/// The sines of 1 to 64, times 2**32.
const MD5_KEYS: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

const KECCAK_KEYS: [u64; 24] = [
    0x0000000000000001, 0x0000000000008082, 0x800000000000808a, 0x8000000080008000,
    0x000000000000808b, 0x0000000080000001, 0x8000000080008081, 0x8000000000008009,
    0x000000000000008a, 0x0000000000000088, 0x0000000080008009, 0x000000008000000a,
    0x000000008000808b, 0x800000000000008b, 0x8000000000008089, 0x8000000000008003,
    0x8000000000008002, 0x8000000000000080, 0x000000000000800a, 0x800000008000000a,
    0x8000000080008081, 0x8000000000008080, 0x0000000080000001, 0x8000000080008008,
];

/// The algorithms, in the order of `_NAMES` in the library module.
#[derive(Clone, Copy, PartialEq)]
enum Algorithm {
    Md5,
    Sha1,
    /// With 32 bits for each word.
    Sha2Short,
    Sha2Long,
    Sha3,
    Blake2Long,
    Blake2Short,
    /// Gives as many bytes as the caller wants.
    Shake,
}

/// The algorithm, the size of a block and that of the result.
fn algorithm(number: i64) -> (Algorithm, usize, usize) {
    match number {
        0 => (Algorithm::Md5, 64, 16),
        1 => (Algorithm::Sha1, 64, 20),
        2 => (Algorithm::Sha2Short, 64, 28),
        3 => (Algorithm::Sha2Short, 64, 32),
        4 => (Algorithm::Sha2Long, 128, 48),
        5 => (Algorithm::Sha2Long, 128, 64),
        6 => (Algorithm::Sha3, 144, 28),
        7 => (Algorithm::Sha3, 136, 32),
        8 => (Algorithm::Sha3, 104, 48),
        9 => (Algorithm::Sha3, 72, 64),
        10 => (Algorithm::Blake2Long, 128, 64),
        11 => (Algorithm::Blake2Short, 64, 32),
        12 => (Algorithm::Shake, 168, 0),
        _ => (Algorithm::Shake, 136, 0),
    }
}

fn first_state(number: i64) -> Vec<u64> {
    let short = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    match number {
        0 => short[..4].to_vec(),
        1 => short.to_vec(),
        // SHA-224 uses the other half of the roots.
        2 => SHA2_START[8..].iter().map(|root| root & 0xffff_ffff).collect(),
        3 => SHA2_START[..8].iter().map(|root| root >> 32).collect(),
        4 => SHA2_START[8..].to_vec(),
        5 => SHA2_START[..8].to_vec(),
        // With the usual parameters: the size of the result, no key, and no tree. The last
        // word counts the bytes.
        10 | 11 => {
            let (shift, size) = if number == 10 { (0, 64) } else { (32, 32) };
            let mut state: Vec<u64> = SHA2_START[..8].iter().map(|root| root >> shift).collect();
            state[0] ^= 0x0101_0000 | size;
            state.push(0);
            state
        }
        _ => vec![0; 25],
    }
}

fn md5_block(state: &mut [u64], block: &[u8]) {
    const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let words: Vec<u32> = block.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
    let [mut a, mut b, mut c, mut d] = [0, 1, 2, 3].map(|i| state[i] as u32);
    for i in 0..64 {
        let (mixed, place) = match i / 16 {
            0 => (b & c | !b & d, i),
            1 => (d & b | !d & c, 5 * i + 1),
            2 => (b ^ c ^ d, 3 * i + 5),
            _ => (c ^ (b | !d), 7 * i),
        };
        let sum = a.wrapping_add(mixed).wrapping_add(MD5_KEYS[i]).wrapping_add(words[place % 16]);
        (a, d, c, b) = (d, c, b, b.wrapping_add(sum.rotate_left(TURNS[i / 16][i % 4])));
    }
    for (old, new) in state.iter_mut().zip([a, b, c, d]) {
        *old = (*old as u32).wrapping_add(new) as u64;
    }
}

fn sha1_block(state: &mut [u64], block: &[u8]) {
    let mut words: Vec<u32> = block.chunks(4).map(|word| u32::from_be_bytes(word.try_into().unwrap())).collect();
    for i in 16..80 {
        words.push((words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16]).rotate_left(1));
    }
    let [mut a, mut b, mut c, mut d, mut e] = [0, 1, 2, 3, 4].map(|i| state[i] as u32);
    for (i, word) in words.into_iter().enumerate() {
        let (mixed, key) = match i / 20 {
            0 => (b & c | !b & d, 0x5a827999),
            1 => (b ^ c ^ d, 0x6ed9eba1),
            2 => (b & c | b & d | c & d, 0x8f1bbcdc_u32),
            _ => (b ^ c ^ d, 0xca62c1d6),
        };
        let sum = a.rotate_left(5).wrapping_add(mixed).wrapping_add(e).wrapping_add(key).wrapping_add(word);
        (a, b, c, d, e) = (sum, a, b.rotate_left(30), c, d);
    }
    for (old, new) in state.iter_mut().zip([a, b, c, d, e]) {
        *old = (*old as u32).wrapping_add(new) as u64;
    }
}

/// SHA-256 and SHA-512 only differ in the size of the words, the number of rounds
/// and by how much they rotate.
macro_rules! sha2 {
    ($name:ident, $word:ty, $rounds:literal, $key:expr, $a:expr, $b:expr, $c:expr, $d:expr) => {
        fn $name(state: &mut [u64], block: &[u8]) {
            let turned = |x: $word, by: [u32; 3]| x.rotate_right(by[0]) ^ x.rotate_right(by[1]) ^ x.rotate_right(by[2]);
            let shifted = |x: $word, by: [u32; 3]| x.rotate_right(by[0]) ^ x.rotate_right(by[1]) ^ (x >> by[2]);
            let mut words = [0 as $word; $rounds];
            for (word, bytes) in words.iter_mut().zip(block.chunks(size_of::<$word>())) {
                *word = <$word>::from_be_bytes(bytes.try_into().unwrap());
            }
            for i in 16..$rounds {
                let (near, far) = (shifted(words[i - 2], $d), shifted(words[i - 15], $c));
                words[i] = words[i - 16].wrapping_add(far).wrapping_add(words[i - 7]).wrapping_add(near);
            }
            let mut v = [0 as $word; 8];
            v.iter_mut().zip(&*state).for_each(|(v, old)| *v = *old as $word);
            for i in 0..$rounds {
                let chosen = v[4] & v[5] ^ !v[4] & v[6];
                let most = v[0] & v[1] ^ v[0] & v[2] ^ v[1] & v[2];
                let key: fn(u64) -> $word = $key;
                let first = v[7].wrapping_add(turned(v[4], $b)).wrapping_add(chosen).wrapping_add(key(SHA2_KEYS[i])).wrapping_add(words[i]);
                let second = turned(v[0], $a).wrapping_add(most);
                v = [first.wrapping_add(second), v[0], v[1], v[2], v[3].wrapping_add(first), v[4], v[5], v[6]];
            }
            for (old, new) in state.iter_mut().zip(v) {
                *old = (*old as $word).wrapping_add(new) as u64;
            }
        }
    };
}

sha2!(sha256_block, u32, 64, |key| (key >> 32) as u32, [2, 13, 22], [6, 11, 25], [7, 18, 3], [17, 19, 10]);
sha2!(sha512_block, u64, 80, |key| key, [28, 34, 39], [14, 18, 41], [1, 8, 7], [19, 61, 6]);

/// One round of SHA-3 from one array into another. Two rounds after each other can use the
/// same two arrays in turn, so that nothing has to be copied back.
macro_rules! keccak_round {
    ($from:ident, $to:ident) => {
        let sum = |x: usize| $from[x] ^ $from[x + 5] ^ $from[x + 10] ^ $from[x + 15] ^ $from[x + 20];
        let (c0, c1, c2, c3, c4) = (sum(0), sum(1), sum(2), sum(3), sum(4));
        let turned = |x: u64, y: u64| x ^ y.rotate_left(1);
        let (d0, d1, d2, d3, d4) = (turned(c4, c1), turned(c0, c2), turned(c1, c3), turned(c2, c4), turned(c3, c0));
        // Each word moves to the place of the next one, and is rotated by 1, 3, 6, ...
        // This is a row of the result: where its words come from, and by how much they turn.
        macro_rules! row {
            ($row:literal: $one:literal $by1:literal, $two:literal $by2:literal, $three:literal $by3:literal, $four:literal $by4:literal, $five:literal $by5:literal; $e1:ident $e2:ident $e3:ident $e4:ident $e5:ident) => {
                let b0 = ($from[$one] ^ $e1).rotate_left($by1);
                let b1 = ($from[$two] ^ $e2).rotate_left($by2);
                let b2 = ($from[$three] ^ $e3).rotate_left($by3);
                let b3 = ($from[$four] ^ $e4).rotate_left($by4);
                let b4 = ($from[$five] ^ $e5).rotate_left($by5);
                $to[$row] = b0 ^ !b1 & b2;
                $to[$row + 1] = b1 ^ !b2 & b3;
                $to[$row + 2] = b2 ^ !b3 & b4;
                $to[$row + 3] = b3 ^ !b4 & b0;
                $to[$row + 4] = b4 ^ !b0 & b1;
            };
        }
        row!(0: 0 0, 6 44, 12 43, 18 21, 24 14; d0 d1 d2 d3 d4);
        row!(5: 3 28, 9 20, 10 3, 16 45, 22 61; d3 d4 d0 d1 d2);
        row!(10: 1 1, 7 6, 13 25, 19 8, 20 18; d1 d2 d3 d4 d0);
        row!(15: 4 27, 5 36, 11 10, 17 15, 23 56; d4 d0 d1 d2 d3);
        row!(20: 2 62, 8 55, 14 39, 15 41, 21 2; d2 d3 d4 d0 d1);
    };
}

#[inline(always)]
fn sha3_block(state: &mut [u64], block: &[u8]) {
    for (word, bytes) in state.iter_mut().zip(block.chunks_exact(8)) {
        *word ^= u64::from_le_bytes(bytes.try_into().unwrap());
    }
    let mut a: [u64; 25] = (&*state).try_into().unwrap();
    let mut next = [0; 25];
    for keys in KECCAK_KEYS.chunks_exact(2) {
        keccak_round!(a, next);
        next[0] ^= keys[0];
        keccak_round!(next, a);
        a[0] ^= keys[1];
    }
    state.copy_from_slice(&a);
}

/// The order in which the rounds of BLAKE2 use the words of a block.
#[cfg(not(target_arch = "aarch64"))]
const BLAKE2_ORDER: [[usize; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

/// BLAKE2b and BLAKE2s differ like the two kinds of SHA-2. The last of the nine words
/// of the state is the number of bytes so far.
#[cfg(not(target_arch = "aarch64"))]
macro_rules! blake2 {
    ($name:ident, $word:ty, [$($round:literal)*], $start:expr, $turns:expr) => {
        #[inline(always)]
        fn $name(state: &mut [u64], block: &[u8], bytes: u64, is_last: bool) {
            let mut words = [0 as $word; 16];
            for (word, bytes) in words.iter_mut().zip(block.chunks(size_of::<$word>())) {
                *word = <$word>::from_le_bytes(bytes.try_into().unwrap());
            }
            state[8] += bytes;
            let start: fn(u64) -> $word = $start;
            let mut v = [0 as $word; 16];
            for i in 0..8 {
                v[i] = state[i] as $word;
                v[i + 8] = start(SHA2_START[i]);
            }
            v[12] ^= state[8] as $word;
            v[13] ^= (state[8] as u128 >> <$word>::BITS) as $word;
            if is_last {
                v[14] = !v[14];
            }
            macro_rules! mixed {
                ($a:literal, $b:literal, $c:literal, $d:literal, $first:expr, $second:expr) => {
                    v[$a] = v[$a].wrapping_add(v[$b]).wrapping_add(words[$first & 15]);
                    v[$d] = (v[$d] ^ v[$a]).rotate_right($turns[0]);
                    v[$c] = v[$c].wrapping_add(v[$d]);
                    v[$b] = (v[$b] ^ v[$c]).rotate_right($turns[1]);
                    v[$a] = v[$a].wrapping_add(v[$b]).wrapping_add(words[$second & 15]);
                    v[$d] = (v[$d] ^ v[$a]).rotate_right($turns[2]);
                    v[$c] = v[$c].wrapping_add(v[$d]);
                    v[$b] = (v[$b] ^ v[$c]).rotate_right($turns[3]);
                };
            }
            // Each round is written out, so that the places of its words are known in advance.
            $({
                const ORDER: [usize; 16] = BLAKE2_ORDER[$round % 10];
                // First the columns, then the diagonals
                mixed!(0, 4, 8, 12, ORDER[0], ORDER[1]);
                mixed!(1, 5, 9, 13, ORDER[2], ORDER[3]);
                mixed!(2, 6, 10, 14, ORDER[4], ORDER[5]);
                mixed!(3, 7, 11, 15, ORDER[6], ORDER[7]);
                mixed!(0, 5, 10, 15, ORDER[8], ORDER[9]);
                mixed!(1, 6, 11, 12, ORDER[10], ORDER[11]);
                mixed!(2, 7, 8, 13, ORDER[12], ORDER[13]);
                mixed!(3, 4, 9, 14, ORDER[14], ORDER[15]);
            })*
            for i in 0..8 {
                state[i] ^= (v[i] ^ v[i + 8]) as u64;
            }
        }
    };
}

#[cfg(not(target_arch = "aarch64"))]
blake2!(blake2b_block, u64, [0 1 2 3 4 5 6 7 8 9 10 11], |root| root, [32, 24, 16, 63]);
#[cfg(not(target_arch = "aarch64"))]
blake2!(blake2s_block, u32, [0 1 2 3 4 5 6 7 8 9], |root| (root >> 32) as u32, [16, 12, 8, 7]);

/// The same as `blake2b_block` and `blake2s_block`, for ARM processors. The compiler runs out
/// of registers there and keeps some of the 16 words in memory. Here, they are always in the
/// registers 0 to 15, and only the words of the block are loaded.
#[cfg(target_arch = "aarch64")]
macro_rules! blake2_by_hand {
    ($name:ident, $r:literal, $size:literal, [$t1:literal $t2:literal $t3:literal $t4:literal], $([$($word:literal)*])*) => {
        fn $name(state: &mut [u64], block: &[u8], bytes: u64, is_last: bool) {
            assert!(state.len() == 9 && block.len() == if $size == "8" { 128 } else { 64 });
            state[8] += bytes;
            let mut second = [0u64; 8];
            let shift = if $size == "8" { 0 } else { 32 };
            for i in 0..8 {
                second[i] = SHA2_START[i] >> shift;
            }
            if shift == 0 {
                second[4] ^= state[8];
            } else {
                second[4] ^= state[8] & 0xffff_ffff;
                second[5] ^= state[8] >> 32;
            }
            if is_last {
                second[6] ^= u64::MAX >> shift;
            }
            // Half of `mixed` above, for four groups of words at once. `b` is ready last, so
            // it is added last.
            macro_rules! half {
                ($one:literal $two:literal $d1:literal $d2:literal $d3:literal $d4:literal $b1:literal $b2:literal $b3:literal $b4:literal $c1:literal $c2:literal $c3:literal $c4:literal; $m1:literal $m2:literal $m3:literal $m4:literal) => {
                    concat!(
                        "ldr ", $r, "16, [x23, #", $size, "*", $m1, "]\n ldr ", $r, "17, [x23, #", $size, "*", $m2, "]\n",
                        "ldr ", $r, "20, [x23, #", $size, "*", $m3, "]\n ldr ", $r, "21, [x23, #", $size, "*", $m4, "]\n",
                        half!(add "0", "16"), half!(add "1", "17"), half!(add "2", "20"), half!(add "3", "21"),
                        half!(add "0", $b1), half!(add "1", $b2), half!(add "2", $b3), half!(add "3", $b4),
                        half!(turn $d1, "0", $one), half!(turn $d2, "1", $one), half!(turn $d3, "2", $one), half!(turn $d4, "3", $one),
                        half!(add $c1, $d1), half!(add $c2, $d2), half!(add $c3, $d3), half!(add $c4, $d4),
                        half!(turn $b1, $c1, $two), half!(turn $b2, $c2, $two), half!(turn $b3, $c3, $two), half!(turn $b4, $c4, $two),
                    )
                };
                (add $to:literal, $other:literal) => { concat!("add ", $r, $to, ", ", $r, $to, ", ", $r, $other, "\n") };
                (turn $to:literal, $other:literal, $by:literal) => {
                    concat!("eor ", $r, $to, ", ", $r, $to, ", ", $r, $other, "\n ror ", $r, $to, ", ", $r, $to, ", #", $by, "\n")
                };
            }
            macro_rules! round {
                ($m0:literal $m1:literal $m2:literal $m3:literal $m4:literal $m5:literal $m6:literal $m7:literal $m8:literal $m9:literal $m10:literal $m11:literal $m12:literal $m13:literal $m14:literal $m15:literal) => {
                    concat!(
                        // First the columns, then the diagonals
                        half!($t1 $t2 "12" "13" "14" "15" "4" "5" "6" "7" "8" "9" "10" "11"; $m0 $m2 $m4 $m6),
                        half!($t3 $t4 "12" "13" "14" "15" "4" "5" "6" "7" "8" "9" "10" "11"; $m1 $m3 $m5 $m7),
                        half!($t1 $t2 "15" "12" "13" "14" "5" "6" "7" "4" "10" "11" "8" "9"; $m8 $m10 $m12 $m14),
                        half!($t3 $t4 "15" "12" "13" "14" "5" "6" "7" "4" "10" "11" "8" "9"; $m9 $m11 $m13 $m15),
                    )
                };
            }
            // SAFETY: this reads a block and `second`, and writes the first 8 words of `state`.
            // All registers that it changes are listed.
            unsafe {
                std::arch::asm!(
                    "ldp x0, x1, [x22]",
                    "ldp x2, x3, [x22, #16]",
                    "ldp x4, x5, [x22, #32]",
                    "ldp x6, x7, [x22, #48]",
                    "ldp x8, x9, [x24]",
                    "ldp x10, x11, [x24, #16]",
                    "ldp x12, x13, [x24, #32]",
                    "ldp x14, x15, [x24, #48]",
                    $(round!($($word)*),)*
                    // Both halves go into the state.
                    "eor x0, x0, x8",
                    "eor x1, x1, x9",
                    "eor x2, x2, x10",
                    "eor x3, x3, x11",
                    "eor x4, x4, x12",
                    "eor x5, x5, x13",
                    "eor x6, x6, x14",
                    "eor x7, x7, x15",
                    "ldp x8, x9, [x22]",
                    "ldp x10, x11, [x22, #16]",
                    "ldp x12, x13, [x22, #32]",
                    "ldp x14, x15, [x22, #48]",
                    "eor x0, x0, x8",
                    "eor x1, x1, x9",
                    "eor x2, x2, x10",
                    "eor x3, x3, x11",
                    "eor x4, x4, x12",
                    "eor x5, x5, x13",
                    "eor x6, x6, x14",
                    "eor x7, x7, x15",
                    "stp x0, x1, [x22]",
                    "stp x2, x3, [x22, #16]",
                    "stp x4, x5, [x22, #32]",
                    "stp x6, x7, [x22, #48]",
                    in("x22") state.as_mut_ptr(), in("x23") block.as_ptr(), in("x24") second.as_ptr(),
                    out("x0") _, out("x1") _, out("x2") _, out("x3") _, out("x4") _, out("x5") _, out("x6") _, out("x7") _,
                    out("x8") _, out("x9") _, out("x10") _, out("x11") _, out("x12") _, out("x13") _, out("x14") _, out("x15") _,
                    out("x16") _, out("x17") _, out("x20") _, out("x21") _,
                    options(nostack),
                );
            }
        }
    };
}

// The words of the block in each round are those of `BLAKE2_ORDER`.
#[cfg(target_arch = "aarch64")]
blake2_by_hand!(blake2b_block, "x", "8", ["32" "24" "16" "63"],
        [0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15]
        [14 10 4 8 9 15 13 6 1 12 0 2 11 7 5 3]
        [11 8 12 0 5 2 15 13 10 14 3 6 7 1 9 4]
        [7 9 3 1 13 12 11 14 2 6 5 10 4 0 15 8]
        [9 0 5 7 2 4 10 15 14 1 11 12 6 8 3 13]
        [2 12 6 10 0 11 8 3 4 13 7 5 15 14 1 9]
        [12 5 1 15 14 13 4 10 0 7 6 3 9 2 8 11]
        [13 11 7 14 12 1 3 9 5 0 15 4 8 6 2 10]
        [6 15 14 9 11 3 0 8 12 2 13 7 1 4 10 5]
        [10 2 8 4 7 6 1 5 15 11 9 14 3 12 13 0]
        [0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15]
        [14 10 4 8 9 15 13 6 1 12 0 2 11 7 5 3]
);
#[cfg(target_arch = "aarch64")]
blake2_by_hand!(blake2s_block, "w", "4", ["16" "12" "8" "7"],
        [0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15]
        [14 10 4 8 9 15 13 6 1 12 0 2 11 7 5 3]
        [11 8 12 0 5 2 15 13 10 14 3 6 7 1 9 4]
        [7 9 3 1 13 12 11 14 2 6 5 10 4 0 15 8]
        [9 0 5 7 2 4 10 15 14 1 11 12 6 8 3 13]
        [2 12 6 10 0 11 8 3 4 13 7 5 15 14 1 9]
        [12 5 1 15 14 13 4 10 0 7 6 3 9 2 8 11]
        [13 11 7 14 12 1 3 9 5 0 15 4 8 6 2 10]
        [6 15 14 9 11 3 0 8 12 2 13 7 1 4 10 5]
        [10 2 8 4 7 6 1 5 15 11 9 14 3 12 13 0]
);


fn add_blocks(number: i64, state: &mut [u64], data: &[u8]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("bmi1") && std::arch::is_x86_feature_detected!("bmi2") {
        return unsafe { add_blocks_quickly(number, state, data) };
    }
    #[cfg(target_arch = "aarch64")]
    if let (Algorithm::Sha3 | Algorithm::Shake, block, _) = algorithm(number) {
        if std::arch::is_aarch64_feature_detected!("sha3") {
            return unsafe { sha3_blocks_quickly(state, data, block) };
        }
    }
    add_blocks_with(number, state, data);
}

/// Does the same as `sha3_block` for all blocks, with the instructions that ARM processors
/// have for it. Each word is in the lower half of a register. All of them stay in registers
/// from the first block to the last one, so no index may depend on a variable.
///
/// The compiler needs about 84 instructions for a round and uses memory. These are 67: the
/// registers are chosen so that each word is back in its own one after every round. First come
/// the sums of the columns (`eor3`, `rax1`), then each word moves to another place and is
/// rotated (`xar`), and then the rows (`bcax`).
///
/// The order matters: this one took 16.3 µs for 20 KB on a Mac, and the first one 17.3 µs. It
/// is the best of more than 30,000 that a search tried there.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon,sha3")]
unsafe fn sha3_blocks_quickly(state: &mut [u64], data: &[u8], block: usize) {
    use std::arch::aarch64::*;
    macro_rules! all {
        ($($i:literal)*) => { [$(vdupq_n_u64(state[$i])),*] };
    }
    let mut a = all!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24);
    for block in data.chunks_exact(block) {
        macro_rules! add {
            ($($i:literal)*) => { $(a[$i] = veorq_u64(a[$i], vdupq_n_u64(block.as_ptr().add(8 * $i).cast::<u64>().read_unaligned()));)* };
        }
        // The sizes of blocks are 9, 13, 17, 18, and 21 words.
        add!(0 1 2 3 4 5 6 7 8);
        if block.len() >= 104 {
            add!(9 10 11 12);
        }
        if block.len() >= 136 {
            add!(13 14 15 16);
        }
        if block.len() >= 144 {
            add!(17);
        }
        if block.len() >= 168 {
            add!(18 19 20);
        }
        // SAFETY: this only reads the keys, and all registers that it changes are listed.
        std::arch::asm!(
            ".p2align 5",
            "2:",
            "eor3 v25.16b, v0.16b, v5.16b, v10.16b",
            "eor3 v28.16b, v3.16b, v8.16b, v13.16b",
            "eor3 v26.16b, v1.16b, v6.16b, v11.16b",
            "eor3 v29.16b, v4.16b, v9.16b, v14.16b",
            "eor3 v27.16b, v2.16b, v7.16b, v12.16b",
            "eor3 v26.16b, v26.16b, v16.16b, v21.16b",
            "eor3 v28.16b, v28.16b, v18.16b, v23.16b",
            "eor3 v25.16b, v25.16b, v15.16b, v20.16b",
            "eor3 v27.16b, v27.16b, v17.16b, v22.16b",
            "rax1 v31.2d, v26.2d, v28.2d",
            "eor3 v29.16b, v29.16b, v19.16b, v24.16b",
            "rax1 v28.2d, v28.2d, v25.2d",
            "rax1 v30.2d, v25.2d, v27.2d",
            "rax1 v27.2d, v27.2d, v29.2d",
            "rax1 v29.2d, v29.2d, v26.2d",
            "xar v26.2d, v2.2d, v31.2d, #2",
            "xar v2.2d, v12.2d, v31.2d, #21",
            "xar v12.2d, v13.2d, v27.2d, #39",
            "xar v13.2d, v19.2d, v28.2d, #56",
            "xar v19.2d, v23.2d, v27.2d, #8",
            "xar v23.2d, v15.2d, v29.2d, #23",
            "xar v15.2d, v7.2d, v31.2d, #58",
            "xar v7.2d, v10.2d, v29.2d, #61",
            "xar v10.2d, v3.2d, v27.2d, #36",
            "xar v3.2d, v18.2d, v27.2d, #43",
            "xar v27.2d, v8.2d, v27.2d, #9",
            "xar v8.2d, v16.2d, v30.2d, #19",
            "xar v16.2d, v9.2d, v28.2d, #44",
            "xar v18.2d, v17.2d, v31.2d, #49",
            "xar v9.2d, v22.2d, v31.2d, #3",
            "xar v31.2d, v6.2d, v30.2d, #20",
            "xar v22.2d, v14.2d, v28.2d, #25",
            "xar v25.2d, v1.2d, v30.2d, #63",
            "xar v17.2d, v11.2d, v30.2d, #54",
            "xar v14.2d, v20.2d, v29.2d, #46",
            "bcax v11.16b, v15.16b, v13.16b, v12.16b",
            "bcax v6.16b, v16.16b, v8.16b, v7.16b",
            "xar v20.2d, v4.2d, v28.2d, #37",
            "xar v4.2d, v24.2d, v28.2d, #50",
            "xar v24.2d, v21.2d, v30.2d, #62",
            "eor v30.16b, v0.16b, v29.16b",
            "xar v21.2d, v5.2d, v29.2d, #28",
            "bcax v5.16b, v10.16b, v7.16b, v16.16b",
            "bcax v7.16b, v7.16b, v9.16b, v8.16b",
            "bcax v8.16b, v8.16b, v10.16b, v9.16b",
            "bcax v9.16b, v9.16b, v16.16b, v10.16b",
            "bcax v0.16b, v30.16b, v2.16b, v31.16b",
            "bcax v1.16b, v31.16b, v3.16b, v2.16b",
            "bcax v10.16b, v25.16b, v12.16b, v15.16b",
            "bcax v12.16b, v12.16b, v14.16b, v13.16b",
            "bcax v2.16b, v2.16b, v4.16b, v3.16b",
            "bcax v13.16b, v13.16b, v25.16b, v14.16b",
            "bcax v3.16b, v3.16b, v30.16b, v4.16b",
            "bcax v14.16b, v14.16b, v15.16b, v25.16b",
            "bcax v4.16b, v4.16b, v31.16b, v30.16b",
            "ldr d25, [{keys}], #8",
            "eor v0.16b, v0.16b, v25.16b",
            "bcax v16.16b, v21.16b, v18.16b, v17.16b",
            "bcax v15.16b, v20.16b, v17.16b, v21.16b",
            "bcax v17.16b, v17.16b, v19.16b, v18.16b",
            "bcax v18.16b, v18.16b, v20.16b, v19.16b",
            "bcax v19.16b, v19.16b, v21.16b, v20.16b",
            "bcax v21.16b, v27.16b, v23.16b, v22.16b",
            "bcax v20.16b, v26.16b, v22.16b, v27.16b",
            "bcax v22.16b, v22.16b, v24.16b, v23.16b",
            "bcax v23.16b, v23.16b, v26.16b, v24.16b",
            "bcax v24.16b, v24.16b, v27.16b, v26.16b",
            "subs {rounds:w}, {rounds:w}, #1",
            "b.ne 2b",
            keys = inout(reg) KECCAK_KEYS.as_ptr() => _,
            rounds = inout(reg) KECCAK_KEYS.len() => _,
            inout("v0") a[0], inout("v1") a[1], inout("v2") a[2], inout("v3") a[3], inout("v4") a[4],
            inout("v5") a[5], inout("v6") a[6], inout("v7") a[7], inout("v8") a[8], inout("v9") a[9],
            inout("v10") a[10], inout("v11") a[11], inout("v12") a[12], inout("v13") a[13], inout("v14") a[14],
            inout("v15") a[15], inout("v16") a[16], inout("v17") a[17], inout("v18") a[18], inout("v19") a[19],
            inout("v20") a[20], inout("v21") a[21], inout("v22") a[22], inout("v23") a[23], inout("v24") a[24],
            out("v25") _, out("v26") _, out("v27") _, out("v28") _, out("v29") _, out("v30") _, out("v31") _,
            options(readonly, nostack),
        );
    }
    for (word, new) in state.iter_mut().zip(a) {
        *word = vgetq_lane_u64::<0>(new);
    }
}

/// The same, translated for processors with more instructions.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,bmi1,bmi2")]
unsafe fn add_blocks_quickly(number: i64, state: &mut [u64], data: &[u8]) {
    add_blocks_with(number, state, data);
}

#[inline(always)]
fn add_blocks_with(number: i64, state: &mut [u64], data: &[u8]) {
    let (algorithm, block, _) = algorithm(number);
    let blocks = data.chunks_exact(block);
    match algorithm {
        Algorithm::Md5 => blocks.for_each(|block| md5_block(state, block)),
        Algorithm::Sha1 => blocks.for_each(|block| sha1_block(state, block)),
        Algorithm::Sha2Short => blocks.for_each(|block| sha256_block(state, block)),
        Algorithm::Sha2Long => blocks.for_each(|block| sha512_block(state, block)),
        Algorithm::Sha3 | Algorithm::Shake => {
            for block in blocks {
                sha3_block(state, block);
            }
        }
        Algorithm::Blake2Long => {
            for block in blocks {
                blake2b_block(state, block, 128, false);
            }
        }
        Algorithm::Blake2Short => {
            for block in blocks {
                blake2s_block(state, block, 64, false);
            }
        }
    }
}

fn state_of(number: i64, state: &[u8]) -> Vec<u64> {
    if state.is_empty() {
        return first_state(number);
    }
    state.chunks(8).map(|word| u64::from_le_bytes(word.try_into().unwrap())).collect()
}

/// Continues with the first bytes of the data, which must be whole blocks. A new state is
/// empty.
#[no_mangle]
pub unsafe extern "C" fn py_hash_add(number: i64, state: *const PyStr, data: *const PyStr, whole: i64, _line: i64) -> *const PyStr {
    let mut state = state_of(number, raw(state));
    add_blocks(number, &mut state, &raw(data)[..whole as usize]);
    new_bytes(&state.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<u8>>())
}

/// The result, with the rest of the data, which is less than a block, and the
/// number of all bytes. For BLAKE2 the rest can be a whole block, and for SHAKE the
/// number is that of the bytes in the result.
#[no_mangle]
pub unsafe extern "C" fn py_hash_end(number: i64, state: *const PyStr, rest: *const PyStr, size: i64, _line: i64) -> *const PyStr {
    let (algorithm, block, result) = algorithm(number);
    let mut state = state_of(number, raw(state));
    let mut last = raw(rest).to_vec();
    if let Algorithm::Blake2Long | Algorithm::Blake2Short = algorithm {
        let bytes = last.len() as u64;
        last.resize(block, 0);
        let mut out: Vec<u8> = if algorithm == Algorithm::Blake2Long {
            blake2b_block(&mut state, &last, bytes, true);
            state[..8].iter().flat_map(|word| word.to_le_bytes()).collect()
        } else {
            blake2s_block(&mut state, &last, bytes, true);
            state[..8].iter().flat_map(|word| (*word as u32).to_le_bytes()).collect()
        };
        out.truncate(result);
        return new_bytes(&out);
    }
    if let Algorithm::Sha3 | Algorithm::Shake = algorithm {
        last.push(if algorithm == Algorithm::Sha3 { 6 } else { 31 });
        last.resize(block, 0);
        last[block - 1] |= 128;
    } else {
        // The number of bits goes to the end.
        let (length, bits) = (block / 8, size as u128 * 8);
        last.push(128);
        while last.len() % block != block - length {
            last.push(0);
        }
        match algorithm {
            Algorithm::Md5 => last.extend((bits as u64).to_le_bytes()),
            _ => last.extend(&bits.to_be_bytes()[16 - length..]),
        }
    }
    add_blocks(number, &mut state, &last);
    if algorithm == Algorithm::Shake {
        let size = size as usize;
        let mut out = Vec::with_capacity(size + block);
        loop {
            out.extend(state[..block / 8].iter().flat_map(|word| word.to_le_bytes()));
            if out.len() >= size {
                out.truncate(size);
                return new_bytes(&out);
            }
            sha3_block(&mut state, &[]);
        }
    }
    let mut bytes: Vec<u8> = match algorithm {
        Algorithm::Md5 => state.iter().flat_map(|word| (*word as u32).to_le_bytes()).collect(),
        Algorithm::Sha1 | Algorithm::Sha2Short => state.iter().flat_map(|word| (*word as u32).to_be_bytes()).collect(),
        Algorithm::Sha2Long => state.iter().flat_map(|word| word.to_be_bytes()).collect(),
        _ => state.iter().flat_map(|word| word.to_le_bytes()).collect(),
    };
    bytes.truncate(result);
    new_bytes(&bytes)
}
