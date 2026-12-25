"""Prints pseudorandom inputs for comparing two implementations.

Usage: python3 generate.py cbor|records COUNT [SEED]
"""

import json
import random
import sys
from pathlib import Path

VECTORS = Path(__file__).resolve().parents[2] / "docs/spec/vectors"
# First bytes that select unusual paths in a CBOR decoder.
MARKERS = bytes.fromhex("00171819 1a1b1c1f 20373839 3b404158 5b5f6061 787f8081 989b9fa0 a1b8bbbf"
                        "c0d8f4f5 f6f7f8f9 fafbff")  # fmt: skip


def head(rng, major, n):
    """Encodes a number, now and then in a longer form than needed."""
    sizes = [size for size in (0, 1, 2, 4, 8) if n < (24 if size == 0 else 1 << 8 * size)]
    size = sizes[0] if rng.random() < 0.98 else rng.choice(sizes)
    if size == 0:
        return bytes([major << 5 | n])
    return bytes([major << 5 | {1: 24, 2: 25, 4: 26, 8: 27}[size]]) + n.to_bytes(size, "big")


def number(rng):
    if rng.random() < 0.5:
        return rng.randrange(30)
    n = (1 << rng.choice([8, 16, 32, 53, 63, 64])) + rng.randrange(-2, 2)
    return min(n, 2**64 - 1)


def text(rng):
    letters = "abc-.\0é😀"
    raw = "".join(rng.choices(letters, k=rng.choice([0, 1, 2, 3, 23, 24]))).encode()
    return raw[:-1] if rng.random() < 0.02 else raw


def item(rng, depth=1):
    kind = rng.randrange(8 if depth < 9 else 5)
    if kind < 2:
        return head(rng, kind, number(rng))
    if kind == 2:
        raw = rng.randbytes(rng.choice([0, 1, 23, 24, 32]))
        return head(rng, 2, len(raw)) + raw
    if kind == 3:
        raw = text(rng)
        return head(rng, 3, len(raw)) + raw
    if kind == 4:
        return rng.choice([b"\xf4", b"\xf5", b"\xf6"] * 20 + [b"\xf7", b"\xf9\0\0", b"\xe0", b"\xc0\0"])
    count = rng.choice([0, 1, 1, 2, 3])
    if kind == 5:
        return head(rng, 4, count) + b"".join(item(rng, depth + 1) for _ in range(count))
    major = rng.choice([0, 3])
    keys = []
    for _ in range(count):
        raw = text(rng)
        keys.append(head(rng, 0, number(rng)) if major == 0 else head(rng, 3, len(raw)) + raw)
    if rng.random() < 0.95:
        keys = sorted(set(keys))
    return head(rng, 5, len(keys)) + b"".join(key + item(rng, depth + 1) for key in keys)


def mutate(rng, data):
    data = bytearray(data)
    for _ in range(rng.choice([1, 1, 1, 2, 4])):
        at = rng.randrange(len(data) + 1)
        end = min(len(data), at + rng.choice([1, 1, 2, 8, 32]))
        action = rng.randrange(6)
        if action == 0 and at < len(data):
            data[at] ^= 1 << rng.randrange(8)
        elif action == 1 and at < len(data):
            data[at] = rng.choice(MARKERS)
        elif action == 2:
            del data[at:end]
        elif action == 3:
            data[at:at] = data[at:end]
        elif action == 4:
            data[at:at] = bytes([rng.choice(MARKERS)])
        else:
            del data[at:]
    return bytes(data)


def main():
    mode, count = sys.argv[1], int(sys.argv[2])
    rng = random.Random(int(sys.argv[3]) if len(sys.argv) > 3 else 1)
    if mode == "cbor":
        seeds = [bytes.fromhex(case["cbor"]) for case in json.load(open(VECTORS / "cbor.json"))]
    elif mode == "records":
        scenarios = json.load(open(VECTORS / "records.json"))
        seeds = [bytes.fromhex(step["wire"]) for case in scenarios for step in case["steps"]]
    else:
        sys.exit(__doc__)
    for seed in seeds:
        print(seed.hex())
    for _ in range(count):
        if mode == "cbor" and rng.random() < 0.7:
            data = item(rng)
            if rng.random() < 0.3:
                data = mutate(rng, data)
        else:
            data = mutate(rng, rng.choice(seeds))
        print(data.hex())


if __name__ == "__main__":
    main()
