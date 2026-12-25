"""Minimal Ed25519 arithmetic, used only to build edge-case test vectors.

Slow and not constant-time. Never use it with a real key.
"""

import hashlib

P = 2**255 - 19
L = 2**252 + 27742317777372353535851937790883648493
D = -121665 * pow(121666, -1, P) % P
SQRT_M1 = pow(2, (P - 1) // 4, P)
IDENTITY = (0, 1)


def add(a, b):
    (x1, y1), (x2, y2) = a, b
    t = D * x1 * x2 * y1 * y2 % P
    return (
        (x1 * y2 + x2 * y1) * pow(1 + t, -1, P) % P,
        (y1 * y2 + x1 * x2) * pow(1 - t, -1, P) % P,
    )


def mul(k, point):
    result = IDENTITY
    while k:
        if k & 1:
            result = add(result, point)
        point = add(point, point)
        k >>= 1
    return result


def recover_x(y, sign):
    """Return x for a y-coordinate, or None if y is not on the curve."""
    x2 = (y * y - 1) * pow(D * y * y + 1, -1, P) % P
    x = pow(x2, (P + 3) // 8, P)
    if (x * x - x2) % P:
        x = x * SQRT_M1 % P
    if (x * x - x2) % P:
        return None
    return (P - x) % P if x & 1 != sign else x


def encode(point):
    return (point[1] | (point[0] & 1) << 255).to_bytes(32, "little")


BASE = (recover_x(4 * pow(5, -1, P) % P, 0), 4 * pow(5, -1, P) % P)


def order_eight_point():
    y = 2
    while True:
        x = recover_x(y, 0)
        if x is not None:
            point = mul(L, (x, y))
            if mul(4, point) != IDENTITY:
                return point
        y += 1


def small_order_encodings():
    """Every 32-byte string that decodes to a point of small order.

    Includes non-canonical strings: y + p where it fits in 255 bits, and a
    sign bit of 1 where x is 0.
    """
    torsion = order_eight_point()
    found = {}
    for i in range(8):
        x, y = mul(i, torsion)
        order = next(n for n in (1, 2, 4, 8) if mul(n, (x, y)) == IDENTITY)
        signs = (0, 1) if x == 0 else (x & 1,)
        for value in (y, y + P):
            if value >= 2**255:
                continue
            for sign in signs:
                raw = (value | sign << 255).to_bytes(32, "little")
                canonical = value < P and sign == x & 1
                found[raw] = (order, canonical, (x, y))
    return found


def challenge(r, a, message):
    return int.from_bytes(hashlib.sha512(r + a + message).digest(), "little") % L


def scalar(label):
    return int.from_bytes(hashlib.sha512(label).digest(), "little") % L


def le32(value):
    return value.to_bytes(32, "little")
