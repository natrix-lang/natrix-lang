data = bytes(range(250, 256)) + b"ab\x00\xc3\xa9"
for lower in (None, 0, 2, -3, 20):
    for upper in (None, 0, 4, -1, 20):
        print(data[lower:upper], len(data[lower:upper]), end=" ")
    print()
print(data[::2], data[::-1], data[8:2:-3], b""[1:], data[3:][2:4])
part = data[9:]
print(part.decode(), part == b"\xc3\xa9", hash(part) == hash(b"\xc3\xa9"), {part: 1}[b"\xc3\xa9"])
print("aéb"[1:], "abc"[1:2], bytearray(data)[2:4])
