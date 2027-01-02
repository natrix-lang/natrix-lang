# The runtime does the work, see `src/runtime/hashes.rs`.

# The place in this list is the number of the algorithm.
_NAMES = ["md5", "sha1", "sha224", "sha256", "sha384", "sha512", "sha3_224", "sha3_256", "sha3_384", "sha3_512",
          "blake2b", "blake2s", "shake_128", "shake_256"]
_SIZES = [16, 20, 28, 32, 48, 64, 28, 32, 48, 64, 64, 32, 0, 0]
_BLOCKS = [64, 64, 64, 64, 128, 128, 144, 136, 104, 72, 128, 64, 168, 136]

algorithms_guaranteed = set(_NAMES)
algorithms_available = set(_NAMES)


class _Hash:
    def __init__(self, number, data):
        self._number = number
        self.name = _NAMES[number]
        self.digest_size = _SIZES[number]
        self.block_size = _BLOCKS[number]
        # What the whole blocks so far have led to, the data after them, and the
        # number of all bytes.
        self._state = b""
        self._rest = b""
        self._size = 0
        self.update(data)

    def update(self, data, /):
        if isinstance(data, str):
            raise TypeError("Strings must be encoded before hashing")
        else:
            self._add(bytes(data))

    def _add(self, data):
        self._size += len(data)
        if self._rest:
            data = self._rest + data
        whole = len(data) - len(data) % self.block_size
        if whole == len(data) and self._number in (10, 11):
            # BLAKE2 must know which block is the last one.
            whole -= self.block_size
        if whole > 0:
            self._state = __hash_add(self._number, self._state, data, whole)
            data = data[whole:]
        self._rest = data

    def digest(self, length=None, /):
        if self._number < 12:
            if length is not None:
                raise TypeError("digest() takes no arguments (1 given)")
            found = __hash_end(self._number, self._state, self._rest, self._size)
            return found if len(found) == self.digest_size else found[:self.digest_size]
        if length is None:
            raise TypeError("digest() missing required argument 'length' (pos 1)")
        if length < 0:
            raise ValueError("value must be positive")
        return __hash_end(self._number, self._state, self._rest, length)

    def hexdigest(self, length=None, /):
        return self.digest(length).hex()

    def copy(self):
        new = _Hash(self._number, b"")
        new._state = self._state
        new._rest = self._rest
        new._size = self._size
        new.digest_size = self.digest_size
        return new


def new(name, data=b"", *, usedforsecurity=True):
    known = name.lower().replace("-", "")
    if known not in _NAMES:
        raise ValueError(f"unsupported hash type {name}")
    return _Hash(_NAMES.index(known), data)


def md5(string=b"", *, usedforsecurity=True):
    return _Hash(0, string)


def sha1(string=b"", *, usedforsecurity=True):
    return _Hash(1, string)


def sha224(string=b"", *, usedforsecurity=True):
    return _Hash(2, string)


def sha256(string=b"", *, usedforsecurity=True):
    return _Hash(3, string)


def sha384(string=b"", *, usedforsecurity=True):
    return _Hash(4, string)


def sha512(string=b"", *, usedforsecurity=True):
    return _Hash(5, string)


def sha3_224(data=b"", *, usedforsecurity=True):
    return _Hash(6, data)


def sha3_256(data=b"", *, usedforsecurity=True):
    return _Hash(7, data)


def sha3_384(data=b"", *, usedforsecurity=True):
    return _Hash(8, data)


def sha3_512(data=b"", *, usedforsecurity=True):
    return _Hash(9, data)


def shake_128(data=b"", *, usedforsecurity=True):
    return _Hash(12, data)


def shake_256(data=b"", *, usedforsecurity=True):
    return _Hash(13, data)


# The first 64 bits after the point of the square roots of the first primes
_ROOTS = [0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
          0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179]


def _blake_state(number, size, key, fanout, depth, leaf, offset, node_depth, inner, salt, person):
    # RFC 7693, and the parameters for trees from the paper on BLAKE2
    wide = number == 10
    part = 16 if wide else 8
    block = bytes([size, key, fanout, depth]) + leaf.to_bytes(4, "little") + offset.to_bytes(8 if wide else 6, "little")
    block += bytes([node_depth, inner]) + bytes(14 if wide else 0) + salt + bytes(part - len(salt)) + person + bytes(part - len(person))
    word = 8 if wide else 4
    out = b""
    for i in range(8):
        root = _ROOTS[i] if wide else _ROOTS[i] >> 32
        out += (root ^ int.from_bytes(block[i * word:(i + 1) * word], "little")).to_bytes(8, "little")
    return out + bytes(8)


def _blake(number, data, size, key, salt, person, fanout, depth, leaf, offset, node_depth, inner, last_node):
    most = _SIZES[number]
    part = most // 4
    if not 0 < size <= most:
        raise ValueError(f"digest_size for {'Blake2b' if number == 10 else 'Blake2s'} must be between 1 and {most} bytes, here it is {size}")
    if len(key) > most:
        raise ValueError(f"maximum key length is {most} bytes")
    if len(salt) > part:
        raise ValueError(f"maximum salt length is {part} bytes")
    if len(person) > part:
        raise ValueError(f"maximum person length is {part} bytes")
    if not 0 <= fanout <= 255:
        raise ValueError("fanout must be between 0 and 255")
    if not 1 <= depth <= 255:
        raise ValueError("depth must be between 1 and 255")
    if leaf < 0 or offset < 0:
        raise ValueError("value must be positive")
    if leaf > 0xFFFFFFFF:
        raise OverflowError("leaf_size is too large")
    if number == 11 and offset > 0xFFFFFFFFFFFF:
        raise OverflowError("node_offset is too large")
    if not 0 <= node_depth <= 255:
        raise ValueError("node_depth must be between 0 and 255")
    if not 0 <= inner <= most:
        raise ValueError(f"inner_size must be between 0 and is {most}")
    if last_node:
        raise NotImplementedError("natrix does not support last_node")
    found = _Hash(number, b"")
    found.digest_size = size
    # The runtime knows how the usual ones start.
    if size != most or key or salt or person or fanout != 1 or depth != 1 or leaf or offset or node_depth or inner:
        found._state = _blake_state(number, size, len(key), fanout, depth, leaf, offset, node_depth, inner, bytes(salt), bytes(person))
    if key:
        found._add(bytes(key) + bytes(found.block_size - len(key)))
    found.update(data)
    return found


def blake2b(data=b"", /, *, digest_size=64, key=b"", salt=b"", person=b"", fanout=1, depth=1, leaf_size=0, node_offset=0,
            node_depth=0, inner_size=0, last_node=False, usedforsecurity=True):
    return _blake(10, data, digest_size, key, salt, person, fanout, depth, leaf_size, node_offset, node_depth, inner_size, last_node)


def blake2s(data=b"", /, *, digest_size=32, key=b"", salt=b"", person=b"", fanout=1, depth=1, leaf_size=0, node_offset=0,
            node_depth=0, inner_size=0, last_node=False, usedforsecurity=True):
    return _blake(11, data, digest_size, key, salt, person, fanout, depth, leaf_size, node_offset, node_depth, inner_size, last_node)


def file_digest(fileobj, digest, /):
    found = new(digest) if isinstance(digest, str) else digest()
    while True:
        part = fileobj.read(262144)
        if not part:
            return found
        found.update(part)


def pbkdf2_hmac(hash_name, password, salt, iterations, dklen=None):
    if iterations < 1:
        raise ValueError("iteration value must be great than 0.")
    start = new(hash_name)
    size = start.digest_size if dklen is None else dklen
    if size < 1:
        raise ValueError("key length must be greater than 0.")
    key = bytes(password)
    if len(key) > start.block_size:
        key = new(hash_name, key).digest()
    key += bytes(start.block_size - len(key))
    inner = new(hash_name, bytes([c ^ 0x36 for c in key]))
    outer = new(hash_name, bytes([c ^ 0x5C for c in key]))
    out = b""
    block = 0
    while len(out) < size:
        block += 1
        last = bytes(salt) + block.to_bytes(4, "big")
        total = 0
        for _ in range(iterations):
            first = inner.copy()
            first._add(last)
            second = outer.copy()
            second._add(first.digest())
            last = second.digest()
            total ^= int.from_bytes(last, "big")
        out += total.to_bytes(start.digest_size, "big")
    return out[:size]
