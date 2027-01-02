import hashlib

data = bytes(range(256)) * 5
for n in (0, 1, 63, 64, 65, 127, 128, 129, 135, 136, 137, 167, 168, 169, 256, 1000):
    d = data[:n]
    print(n, hashlib.blake2b(d).hexdigest()[:32], hashlib.blake2s(d).hexdigest()[:32], hashlib.shake_128(d).hexdigest(20), hashlib.shake_256(d).hexdigest(20))
h = hashlib.blake2b(b"one", digest_size=20, key=b"secret", salt=b"salt", person=b"me")
h.update(b"two" * 100)
c = h.copy()
h.update(b"x")
print(h.hexdigest(), c.hexdigest(), h.digest_size, h.block_size, h.name)
print(hashlib.blake2s(b"q", digest_size=7, key=b"k" * 32, fanout=2, depth=3, leaf_size=99, node_offset=5, node_depth=1, inner_size=32).hexdigest())
print(hashlib.shake_128(b"abc").hexdigest(500))
print(hashlib.new("blake2s", b"abc").hexdigest(), hashlib.new("shake_256", b"abc").digest(5), hashlib.sha256(b"abc").hexdigest())
parts = hashlib.blake2b()
for i in range(50):
    parts.update(data[i * 7:i * 20])
print(parts.hexdigest())
for bad in (0, 65):
    try:
        hashlib.blake2b(digest_size=bad)
    except ValueError as e:
        print("ValueError")
print("shake_128" in hashlib.algorithms_available, hashlib.shake_128().digest_size)
