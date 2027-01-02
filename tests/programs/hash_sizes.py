# Data of many sizes, because whole blocks and the rest take different ways, and there are
# special instructions of processors for whole blocks.
import hashlib

data = bytes([(i * 7 + i // 256) % 256 for i in range(5000)])
sizes = list(range(4)) + [55, 56, 63, 64, 65, 71, 72, 104, 111, 112, 127, 128, 129, 135, 136, 137, 168, 256, 257, 384, 1000, 2048, 5000]
for name in ("md5", "sha1", "sha256", "sha512", "sha3_224", "sha3_256", "sha3_384", "sha3_512", "blake2b", "blake2s"):
    print(name, [hashlib.new(name, data[:size]).hexdigest()[:12] for size in sizes])
    parts = hashlib.new(name)
    for i in range(0, 5000, 77):
        parts.update(data[i:i + 77])
    print(parts.hexdigest() == hashlib.new(name, data).hexdigest(), parts.hexdigest())
for size in sizes:
    print(size, hashlib.shake_128(data[:size]).hexdigest(9), hashlib.shake_256(data[:size]).hexdigest(200)[-9:])
    print(hashlib.blake2b(data[:size], key=b"key", digest_size=20).hexdigest(), hashlib.blake2s(data[:size], digest_size=8).hexdigest())
print(hashlib.blake2b(data, fanout=2, depth=2).hexdigest(), hashlib.blake2s(data, digest_size=32).hexdigest())
print(bytes(range(256)).hex(), b"".hex(), bytearray(b"\x00\xff").hex())
