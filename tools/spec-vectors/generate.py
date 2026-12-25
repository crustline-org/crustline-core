"""Generates the test vectors in docs/spec/vectors.

The expected results are written by hand from the specification. They are not
taken from any Crustline implementation. Ed25519 results are also compared
with libsodium, which applies the same strict rule.

Usage: python3 generate.py [output directory]
"""

import hashlib
import hmac
import json
import sys
from pathlib import Path

from mnemonic import Mnemonic
from nacl.exceptions import BadSignatureError
from nacl.signing import SigningKey, VerifyKey

import edwards as ed

NET = b"crustdev"
RECORD_LABEL = b"crustline/v1/record\0"
ID_LABEL = b"crustline/v1/id\0"
DELTA = 300_000
DAY = 86_400_000
D_MAX = 400 * 86_400
NOW = 1_800_000_000_000  # verifier clock, ms
GEN = NOW // 1000 - 3600  # an hour before NOW, s
MAX_MS = 2**53 - 1
MAX_S = MAX_MS // 1000


# --- CBOR -------------------------------------------------------------------


class Raw(bytes):
    """Already encoded CBOR, inserted unchanged. Used to build invalid input."""


def head(major, n):
    if n < 24:
        return bytes([major << 5 | n])
    for info, size in ((24, 1), (25, 2), (26, 4), (27, 8)):
        if n < 1 << 8 * size:
            return bytes([major << 5 | info]) + n.to_bytes(size, "big")
    raise ValueError(n)


def cbor(value):
    if isinstance(value, Raw):
        return bytes(value)
    if value is None:
        return b"\xf6"
    if isinstance(value, bool):
        return b"\xf5" if value else b"\xf4"
    if isinstance(value, int):
        return head(0, value) if value >= 0 else head(1, -1 - value)
    if isinstance(value, bytes):
        return head(2, len(value)) + value
    if isinstance(value, str):
        raw = value.encode()
        return head(3, len(raw)) + raw
    if isinstance(value, list):
        return head(4, len(value)) + b"".join(map(cbor, value))
    if isinstance(value, dict):
        pairs = sorted((cbor(k), cbor(v)) for k, v in value.items())
        return head(5, len(pairs)) + b"".join(k + v for k, v in pairs)
    raise TypeError(type(value))


# --- Keys and records -------------------------------------------------------


def hkdf(ikm, info):
    prk = hmac.new(b"\0" * 32, ikm, hashlib.sha256).digest()
    return hmac.new(prk, info + b"\x01", hashlib.sha256).digest()


def public(key):
    return b"\x01" + bytes(key.verify_key)


def seal(key, payload, label=RECORD_LABEL):
    return key.sign(label + hashlib.sha256(payload).digest()).signature


def wrap(payload, sig):
    return cbor([payload, sig])


def payload_of(wire):
    """Cuts the payload out of a record made by `wrap`: 0x82, length, payload, signature."""
    start = 3 if wire[1] == 0x58 else 4
    return wire[start:-66]


class Identity:
    def __init__(self, entropy, idx=0, net=NET):
        info = idx.to_bytes(4, "big")
        self.entropy, self.idx, self.net = entropy, idx, net
        self.root = SigningKey(hkdf(entropy, b"crustline/root" + info))
        self.next = SigningKey(hkdf(entropy, b"crustline/root-next" + info))
        self.payload = cbor(self.inception_fields())
        self.id = hashlib.sha256(ID_LABEL + self.payload).digest()
        self.inception = wrap(self.payload, seal(self.root, self.payload))

    def inception_fields(self):
        commit = hashlib.sha256(public(self.next)).digest()
        return {
            0: 1, 1: self.net, 2: "id.inception", 3: bytes(32), 4: b"", 5: 0,
            6: 0, 7: False, 8: [0], 9: [],
            10: {0: public(self.root), 1: self.idx, 2: commit},
        }  # fmt: skip

    def custom_inception(self, change):
        fields = self.inception_fields()
        change(fields)
        payload = cbor(fields)
        return wrap(payload, seal(self.root, payload))

    def delegation(self, key, gen=GEN, slot="node", caps=("announce",), start=None,
                   end=None, ts=None, signer=None, change=None):  # fmt: skip
        start = gen if start is None else start
        end = gen + 90 * 86_400 if end is None else end
        fields = {
            0: 1, 1: self.net, 2: "id.delegation", 3: self.id, 4: slot.encode(),
            5: gen * 1000 if ts is None else ts, 6: end * 1000, 7: False, 8: [0], 9: [],
            10: {0: gen, 1: key, 2: list(caps), 3: start, 4: end},
        }  # fmt: skip
        if change:
            change(fields)
        payload = cbor(fields)
        return wrap(payload, seal(signer or self.root, payload))


def fields_of(subject, /, **override):
    fields = {
        "v": 1, "net": NET, "type": "server.announce", "subject": subject, "tag": b"",
        "ts": NOW - 1000, "expires": NOW - 1000 + 900_000, "del": False,
        "signer": [1, "node", GEN], "must": [], "body": {0: "example"},
    }  # fmt: skip
    extra = override.pop("extra", {})
    drop = override.pop("drop", None)
    fields.update(override)
    numbered = {i: fields[name] for i, name in enumerate(fields) if name != drop}
    return numbered | extra


def record(key, subject, /, **override):
    payload = cbor(fields_of(subject, **override))
    return wrap(payload, seal(key, payload))


# --- Vector files -----------------------------------------------------------


def ed25519_vectors():
    cases = []

    def case(name, a, sig, message, valid):
        try:
            VerifyKey(a).verify(message, sig)
            libsodium = True
        except BadSignatureError:
            libsodium = False
        assert libsodium == valid, f"libsodium disagrees: {name}"
        cases.append({
            "name": name, "public_key": a.hex(), "message": message.hex(),
            "signature": sig.hex(), "valid": valid,
        })  # fmt: skip

    def sign(a, r_bytes, secret, nonce, want=lambda k: True):
        for i in range(10_000):
            message = b"m%d" % i
            k = ed.challenge(r_bytes, a, message)
            if want(k):
                return message, ed.le32((nonce + k * secret) % ed.L)
        raise AssertionError("no suitable message")

    secret, nonce = ed.scalar(b"crustline vector key"), ed.scalar(b"crustline vector nonce")
    point, r_point = ed.mul(secret, ed.BASE), ed.mul(nonce, ed.BASE)
    a, r = ed.encode(point), ed.encode(r_point)
    torsion = ed.order_eight_point()

    message, s = sign(a, r, secret, nonce)
    case("ordinary signature", a, r + s, message, True)
    case("other message", a, r + s, message + b"!", False)
    case("empty message, RFC 8032 test 1",
         bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"),
         bytes.fromhex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155"
                       "5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"),
         b"", True)  # fmt: skip
    s_int = int.from_bytes(s, "little")
    case("S + L", a, r + ed.le32(s_int + ed.L), message, False)
    case("S = L", a, r + ed.le32(ed.L), message, False)
    case("all bits of S set", a, r + b"\xff" * 32, message, False)

    mixed = ed.encode(ed.add(point, torsion))
    message, s = sign(mixed, r, secret, nonce, lambda k: k % 8 == 0)
    case("mixed-order key, equation holds without cofactor", mixed, r + s, message, True)
    message, s = sign(mixed, r, secret, nonce, lambda k: k % 8)
    case("mixed-order key, equation holds only with cofactor", mixed, r + s, message, False)
    mixed_r = ed.encode(ed.add(r_point, torsion))
    message, s = sign(a, mixed_r, secret, nonce)
    case("mixed-order R, equation holds only with cofactor", a, mixed_r + s, message, False)

    for raw, (order, canonical, _) in sorted(ed.small_order_encodings().items()):
        kind = f"order {order}, {'canonical' if canonical else 'non-canonical'}, {raw.hex()}"
        # [S]B - [k]A = R holds without the cofactor, because 8 divides k.
        message, s = sign(raw, r, 0, nonce, lambda k: k % 8 == 0)
        case(f"small-order key: {kind}", raw, r + s, message, False)
        message, s = sign(a, raw, secret, 0)
        case(f"small-order R: {kind}", a, raw + s, message, False)
        message, s = sign(raw, raw, 0, 0, lambda k: k % 8 == 0)
        case(f"small-order key and R, S = 0: {kind}", raw, raw + s, message, False)

    for y in range(2, 19):
        if ed.recover_x(y, 0) is None:
            continue
        raw = ed.le32(y + ed.P)
        case(f"non-canonical key of large order, y = p + {y}", raw, r + s, b"m", False)
        case(f"non-canonical R of large order, y = p + {y}", a, raw + s, b"m", False)
    off_curve = next(y for y in range(2, 99) if ed.recover_x(y, 0) is None)
    case("key is not on the curve", ed.le32(off_curve), r + s, b"m", False)
    case("R is not on the curve", a, ed.le32(off_curve) + s, b"m", False)
    return cases


def cbor_vectors():
    cases = []

    def case(name, encoded, valid):
        encoded = bytes.fromhex(encoded) if isinstance(encoded, str) else bytes(encoded)
        cases.append({"name": name, "cbor": encoded.hex(), "valid": valid})

    def nested(depth):
        return b"\x81" * (depth - 1) + b"\x00"

    for name, value in {
        "zero": 0, "23": 23, "24": 24, "255": 255, "256": 256, "65535": 65535,
        "65536": 65536, "2^32 - 1": 2**32 - 1, "2^32": 2**32, "2^53": 2**53,
        "2^53 + 1": 2**53 + 1, "2^64 - 1": 2**64 - 1, "-1": -1, "-24": -24, "-25": -25,
        "-2^53 - 1": -(2**53) - 1, "-2^64": -(2**64), "empty byte string": b"",
        "byte string of 24 bytes": bytes(24), "empty text": "",
        "text with a multi-byte character": "Привет", "text containing U+0000": "a\0b",
        "text that is not in normal form C": "e\u0301", "false": False, "true": True,
        "null": None, "empty array": [], "empty map": {}, "array": [1, b"\x02", "3", None],
        "map with integer keys across length boundaries": {0: 0, 23: 0, 24: 0, 255: 0, 256: 0},
        "map with text keys, shorter first": {"b": 1, "aa": 2, "": 3},
        "maps of different kinds inside each other": {0: {"a": {1: 2}}},
        "largest key": {2**64 - 1: 0},
    }.items():  # fmt: skip
        case(name, cbor(value), True)
    case("depth 8", nested(8), True)
    case("depth 9", nested(9), False)
    case("depth 9 in map values", b"\xa1\x00" * 8 + b"\x00", False)
    case("depth 9, innermost array empty", b"\x81" * 8 + b"\x80", False)
    case("1024 items", cbor([0] * 1023), True)
    case("1025 items", cbor([0] * 1024), False)
    case("1025 items in a map", cbor({i: 0 for i in range(512)}), False)
    case("1023 items in a map", cbor({i: 0 for i in range(511)}), True)
    case("1025 items spread over two arrays", cbor([[0] * 511, [0] * 511]), False)
    case("1024 items spread over two arrays", cbor([[0] * 511, [0] * 510]), True)

    for name, encoded in {
        "empty input": "", "23 in two bytes": "1817", "255 in three bytes": "1900ff",
        "65535 in five bytes": "1a0000ffff", "2^32 - 1 in nine bytes": "1b00000000ffffffff",
        "-1 in two bytes": "3800", "overlong byte string length": "580100",
        "overlong text length": "780161", "overlong array length": "980100",
        "overlong map length": "b8010000", "indefinite byte string": "5f4100ff",
        "indefinite text string": "7f6161ff", "indefinite array": "9f00ff",
        "indefinite map": "bf0000ff", "stray break": "ff", "break inside an array": "81ff",
        "duplicate integer key": "a200000001", "duplicate text key": "a2616100616101",
        "integer keys out of order": "a201000000", "text keys out of order": "a2616200616100",
        "longer text key first": "a262616100616200",
        "integer and text keys in one map": "a20000616100", "negative key": "a12000",
        "byte string key": "a1410000", "boolean key": "a1f400", "null key": "a1f600",
        "array key": "a18000", "half-precision float": "f90000", "single-precision float":
        "fa00000000", "double-precision float": "fb0000000000000000", "NaN": "f97e00",
        "undefined": "f7", "undefined inside a map": "a100f7", "simple value 0": "e0",
        "simple value 19": "f3", "simple value 32": "f820", "false in two bytes": "f814",
        "tag 0": "c06161", "tag 2, big number": "c24101", "tag 24, embedded CBOR": "d8184100",
        "tag 55799, self-described CBOR": "d9d9f700", "reserved additional information 28":
        "1c", "reserved additional information 31 for an integer": "1f",
        "truncated integer": "19ff", "truncated byte string": "4200",
        "truncated text string": "6261", "truncated array": "8200", "truncated map": "a100",
        "array length beyond the input": "9affffffff", "map length beyond the input":
        "bbffffffffffffffff", "byte string length beyond the input": "5bffffffffffffffff",
        "text that is not UTF-8": "61ff", "text with an overlong UTF-8 sequence": "62c080",
        "text with a surrogate": "63eda080", "text above U+10FFFF": "64f4908080",
        "trailing byte": "0000", "trailing break": "00ff",
        "invalid item deep inside": "a10081a100f7",
    }.items():  # fmt: skip
        case(name, encoded, False)
    return cases


def identity_vectors():
    words = Mnemonic("english")
    valid = []
    entropies = [
        bytes(32), b"\xff" * 32, bytes(range(32)),
        hashlib.sha256(b"crustline vector phrase").digest(),
    ]  # fmt: skip
    for entropy, idx, net in [
        (entropies[0], 0, NET), (entropies[1], 0, NET), (entropies[2], 0, NET),
        (entropies[3], 0, NET), (entropies[3], 1, NET), (entropies[3], 256, NET),
        (entropies[3], 2**32 - 1, NET), (entropies[3], 0, b"\0\1\2\3\4\5\6\7"),
    ]:  # fmt: skip
        who = Identity(entropy, idx, net)
        valid.append({
            "phrase": words.to_mnemonic(entropy), "idx": idx, "net": net.hex(),
            "entropy": entropy.hex(), "root_seed": bytes(who.root).hex(),
            "root_pub": public(who.root).hex(), "next_root_seed": bytes(who.next).hex(),
            "next_root_pub": public(who.next).hex(), "inception_payload": who.payload.hex(),
            "server_id": who.id.hex(), "inception_wire": who.inception.hex(),
        })  # fmt: skip
    good = valid[3]["phrase"]
    split = good.split()
    accepted = [
        {"name": "upper case", "phrase": good.upper()},
        {"name": "extra whitespace", "phrase": "  " + " \t\r\n ".join(split) + "\n"},
        {"name": "form feeds between words", "phrase": "\f".join(split)},
    ]
    for entry in accepted:
        entry["entropy"] = entropies[3].hex()
    swapped = [split[1], split[0], *split[2:]]
    assert not words.check(" ".join(swapped))
    rejected = [
        {"name": "empty", "phrase": ""},
        {"name": "23 words", "phrase": " ".join(split[:23])},
        {"name": "25 words", "phrase": good + " abandon"},
        {"name": "valid BIP-39 phrase of 12 words", "phrase": words.to_mnemonic(bytes(16))},
        {"name": "two words swapped, wrong checksum", "phrase": " ".join(swapped)},
        {"name": "24 times the first word, wrong checksum", "phrase": " ".join(["abandon"] * 24)},
        {"name": "word not in the list", "phrase": " ".join([*split[:23], "crustline"])},
        {"name": "word shortened to four letters", "phrase": " ".join(["aban"] + ["abandon"] * 22 + ["art"])},
        {"name": "separated by vertical tabs", "phrase": "\v".join(split)},
        {"name": "separated by no-break spaces", "phrase": "\u00a0".join(split)},
        {"name": "separated by commas", "phrase": ",".join(split)},
    ]  # fmt: skip
    return {"valid": valid, "accepted_input": accepted, "rejected_input": rejected}


def record_vectors():
    """Sequences of records given to a verifier that starts with no knowledge."""
    a = Identity(hashlib.sha256(b"identity a").digest())
    b = Identity(hashlib.sha256(b"identity b").digest())
    node, node2 = (SigningKey(hashlib.sha256(x).digest()) for x in (b"node key", b"node key 2"))
    known = [(a.inception, "ok"), (a.delegation(public(node)), "ok")]
    scenarios = []

    def scenario(name, steps, now=NOW):
        out = []
        for step in steps:
            wire, result, *at = step
            entry = {"wire": wire.hex(), "result": result}
            if at:
                entry["now"] = at[0]
            out.append(entry)
        scenarios.append({"name": name, "net": NET.hex(), "now": now, "steps": out})

    def one(name, result, key=node, **override):
        scenario(name, [*known, (record(key, a.id, **override), result)])

    def delegated(name, result, *args, before=(), now=NOW, **kwargs):
        scenario(name, [(a.inception, "ok"), *before, (a.delegation(*args, **kwargs), result)], now)

    # Ordinary records
    one("announcement", "ok")
    one("the same record again", "ok")
    scenarios[-1]["steps"].append(scenarios[-1]["steps"][-1])
    one("record with a tag", "ok", tag=b"\0\xff")
    one("record of an unknown type", "ok", type="example.new-type.2", body={"any": [1, None]})
    one("record with an unknown field", "ok", extra={11: "new", 2**64 - 1: {"a": -(2**64)}})
    one("record with an unknown required capability", "ok", must=["example.future/1"])
    one("deletion", "ok", body={}, **{"del": True})
    one("deletion of an unknown type with a short lifetime", "ok", type="example.thing",
        body={}, **{"del": True})  # fmt: skip

    # Wire form
    good = record(node, a.id)
    payload = cbor(fields_of(a.id))
    sig = seal(node, payload)
    for name, wire in {
        "empty input": b"",
        "not an array": cbor(payload),
        "array of one": cbor([payload]),
        "array of three": cbor([payload, sig, 0]),
        "signature of 63 bytes": cbor([payload, sig[:63]]),
        "signature of 65 bytes": cbor([payload, sig + b"\0"]),
        "payload not wrapped in a byte string": cbor([Raw(payload), sig]),
        "payload as text": cbor(["payload", sig]),
        "trailing byte after the wire array": good + b"\0",
        "indefinite wire array": b"\x9f" + good[1:] + b"\xff",
        "overlong length of the payload": b"\x82\x5a" + len(payload).to_bytes(4, "big") + payload + cbor(sig),
        "wrapped in a tag": b"\xd9\xd9\xf7" + good,
        "empty payload": cbor([b"", sig]),
        "payload is an array": wrap(cbor([1]), seal(node, cbor([1]))),
        "payload is an empty map": wrap(cbor({}), seal(node, cbor({}))),
        "payload with text keys": wrap(cbor({"v": 1}), seal(node, cbor({"v": 1}))),
    }.items():  # fmt: skip
        scenario(f"wire: {name}", [*known, (wire, "bad_format")])

    def signed(raw):
        return wrap(raw, seal(node, raw))

    base = fields_of(a.id)
    pairs = [(cbor(k), cbor(v)) for k, v in base.items()]
    joined = [k + v for k, v in pairs]
    for name, raw in {
        "duplicate field": b"\xac" + b"".join(joined[:6]) + joined[5] + b"".join(joined[6:]),
        "fields out of order": b"\xab" + joined[1] + joined[0] + b"".join(joined[2:]),
        "trailing byte": payload + b"\0",
        "overlong time": b"\xab" + b"".join(joined[:7]) + joined[7] + joined[8] + joined[9]
        + b"\x0a" + b"\xa1\x00\x18\x05",
        "float in the body": cbor(base | {10: {0: Raw(b"\xf9\x3c\x00")}}),
        "undefined in an unknown field": cbor(base | {11: Raw(b"\xf7")}),
        "body nested to depth 9": cbor(base | {10: {0: [[[[[[0]]]]]]}}),
    }.items():  # fmt: skip
        scenario(f"payload: {name}", [*known, (signed(raw), "bad_format")])
    scenario("payload: body nested to depth 8",
             [*known, (signed(cbor(base | {10: {0: [[[[[0]]]]]}})), "ok")])  # fmt: skip

    # Envelope fields
    names = ["v", "net", "type", "subject", "tag", "ts", "expires", "del", "signer", "must", "body"]
    for name in names:
        one(f"field missing: {name}", "bad_format", drop=name)
    one("version 0", "unsupported_version", v=0)
    one("version 2", "unsupported_version", v=2)
    scenario("version 2 with unfamiliar fields", [(signed(cbor({0: 2, 1: "x"})), "unsupported_version")])
    one("version is text", "bad_format", v="1")
    one("version is negative", "bad_format", v=-1)
    one("network of 7 bytes", "bad_format", net=NET[:7])
    one("another network", "wrong_network", net=b"otherone")
    for value in ["", "Server.announce", "server..announce", ".server", "server.", "1server",
                  "server_announce", "server announce", "server.announce\n", "s" * 65]:  # fmt: skip
        one(f"type {json.dumps(value)}", "bad_format", type=value)
    one("type of 64 bytes", "ok", type="s" * 64)
    one("type segments may start with a digit or a hyphen after the first", "ok", type="a.1.-")
    one("subject of 31 bytes", "bad_format", subject=a.id[:31])
    one("tag of 64 bytes", "ok", tag=bytes(64))
    one("tag of 65 bytes", "bad_format", tag=bytes(65))
    one("time is negative", "bad_format", ts=-1)
    one("ts above 2^53 - 1", "bad_format", ts=2**53, expires=2**53 + 1)
    one("expires above 2^53 - 1", "bad_format", expires=2**53)
    one("del is an integer", "bad_format", **{"del": 0})
    for name, signer in {
        "root key": [0], "unknown kind": [2], "empty": [], "root with extra item": [0, 0],
        "no generation": [1, "node"], "extra item": [1, "node", GEN, 0],
        "generation too large": [1, "node", MAX_S + 1], "slot as bytes": [1, b"node", GEN],
        "empty slot": [1, "", GEN], "slot of 33 bytes": [1, "n" * 33, GEN],
        "slot in upper case": [1, "Node", GEN], "slot with a dot": [1, "no.de", GEN],
        "not an array": 0,
    }.items():  # fmt: skip
        one(f"signer: {name}", "bad_format", signer=signer)
    one("must is null", "bad_format", must=None)
    one("must has an empty entry", "bad_format", must=[""])
    one("must has an entry of 65 bytes", "bad_format", must=["x" * 65])
    one("must repeats an entry", "bad_format", must=["a", "b", "a"])
    one("must has 16 entries, unsorted", "ok", must=[f"c{i}" for i in range(16, 0, -1)])
    one("must has 17 entries", "bad_format", must=[f"c{i}" for i in range(17)])
    one("body is an array", "bad_format", body=[])
    one("body is null", "bad_format", body=None)

    # Type rules
    def sized(kind, total, ttl=900_000):
        for pad in range(total):
            fields = {"type": kind, "expires": NOW - 1000 + ttl, "body": {0: bytes(total - pad)}}
            wire = record(node, a.id, **fields)
            if len(wire) == total:
                return wire
        raise AssertionError("size not reachable")

    for kind, limit in [("server.announce", 2048), ("server.profile", 8192), ("hub.announce", 2048),
                        ("relay.announce", 2048), ("attest.example", 2048), ("list.head", 2048),
                        ("list.entry", 2048), ("advisory", 4096), ("example.thing", 8192)]:  # fmt: skip
        scenario(f"{kind} of {limit} bytes", [*known, (sized(kind, limit), "ok")])
        scenario(f"{kind} of {limit + 1} bytes", [*known, (sized(kind, limit + 1), "too_large")])
    scenario("8193 bytes that are not CBOR", [(b"\xff" * 8193, "too_large")])
    scenario("8192 bytes that are not CBOR", [(b"\xff" * 8192, "bad_format")])
    for kind, ttl in [("server.announce", 900_000), ("server.profile", 30 * DAY), ("hub.announce", DAY),
                      ("relay.announce", DAY), ("attest.example", 365 * DAY), ("list.head", 365 * DAY),
                      ("list.entry", 365 * DAY), ("advisory", 365 * DAY), ("list.other", 365 * DAY)]:  # fmt: skip
        ts = NOW - 1000
        one(f"{kind} with the longest lifetime", "ok", type=kind, expires=ts + ttl)
        one(f"{kind} 1 ms over the longest lifetime", "bad_format", type=kind, expires=ts + ttl + 1)
    one("expires equals ts", "bad_format", expires=NOW - 1000)
    one("expires before ts", "bad_format", expires=NOW - 1001)
    one("deletion with a body", "bad_format", **{"del": True})
    one("deletion with a shorter lifetime", "bad_format", body={}, expires=NOW + 1000,
        **{"del": True})  # fmt: skip
    one("reserved type id.rotate", "unsupported_version", type="id.rotate")
    one("reserved type id.rotate signed by the root key", "unsupported_version", key=a.root,
        type="id.rotate", signer=[0])  # fmt: skip
    one("reserved type id.rotate with a required capability", "unsupported_version",
        type="id.rotate", must=["x"])  # fmt: skip
    one("type id", "ok", type="id")
    for kind, ttl in [("attest.example", 365 * DAY), ("server.profile", 30 * DAY)]:
        longest = {"type": kind, "body": {}, "del": True, "expires": NOW - 1000 + ttl}
        one(f"deletion of {kind}", "ok", **longest)
        one(f"deletion of {kind} with a shorter lifetime", "bad_format",
            **longest | {"expires": NOW - 1001 + ttl})  # fmt: skip

    # Chain and signature
    scenario("unknown subject", [(good, "bad_chain")])
    scenario("inception known, no delegation", [(a.inception, "ok"), (good, "bad_chain")])
    one("slot without a delegation", "bad_chain", signer=[1, "admin-1", GEN])
    one("generation above the current one", "bad_chain", signer=[1, "node", GEN + 1])
    one("generation below the current one", "bad_chain", signer=[1, "node", GEN - 1])
    one("signed by another key", "bad_signature", key=node2)
    one("signed by the root key in the name of the slot", "bad_signature", key=a.root)
    scenario("signature without the label", [*known, (wrap(payload, node.sign(
        hashlib.sha256(payload).digest()).signature), "bad_signature")])  # fmt: skip
    scenario("signature over the payload instead of its hash", [*known, (wrap(payload, node.sign(
        RECORD_LABEL + payload).signature), "bad_signature")])  # fmt: skip
    scenario("signature with the label of the ServerID",
             [*known, (wrap(payload, seal(node, payload, ID_LABEL)), "bad_signature")])  # fmt: skip
    s_plus_l = sig[:32] + ed.le32(int.from_bytes(sig[32:], "little") + ed.L)
    scenario("signature with S + L", [*known, (wrap(payload, s_plus_l), "bad_signature")])
    altered = cbor(fields_of(a.id, body={0: "Example"}))
    scenario("body changed after signing", [*known, (wrap(altered, sig), "bad_signature")])
    scenario("record of one identity under the subject of another", [
        *known, (b.inception, "ok"), (b.delegation(public(node2)), "ok"),
        (record(node, b.id), "bad_signature"), (record(node2, b.id), "ok"),
    ])  # fmt: skip
    identity_key = b"\x01" + ed.encode(ed.IDENTITY)
    forged = wrap(payload, ed.encode(ed.BASE) + ed.le32(1))
    scenario("delegated key of small order", [
        (a.inception, "ok"), (a.delegation(identity_key), "ok"), (forged, "bad_signature")])  # fmt: skip
    scenario("delegated key of an unknown algorithm", [
        (a.inception, "ok"), (a.delegation(b"\x02" + bytes(48)), "ok"),
        (good, "unsupported_version")])  # fmt: skip
    scenario("delegation without the announce capability", [
        (a.inception, "ok"), (a.delegation(public(node), caps=["endpoint", "token"]), "ok"),
        (good, "bad_chain")])  # fmt: skip
    scenario("unknown capability beside announce", [
        (a.inception, "ok"), (a.delegation(public(node), caps=["zzz", "announce"]), "ok"),
        (good, "ok")])  # fmt: skip

    # Clock
    late = NOW + DELTA
    one("ts at the permitted clock difference", "ok", ts=late, expires=late + 1000)
    one("ts 1 ms beyond the permitted clock difference", "future_ts", ts=late + 1, expires=late + 1000)
    scenario("the last valid millisecond", [*known, (good, "ok", NOW - 1000 + 899_999)])
    scenario("expires equals now", [*known, (good, "expired", NOW - 1000 + 900_000)])
    window = a.delegation(public(node), start=GEN + 10, end=GEN + 20)
    start, end = (GEN + 10) * 1000, (GEN + 20) * 1000

    def at(ts, now, result):
        return (record(node, a.id, ts=ts, expires=ts + 900_000), result, now)

    scenario("delegation window", [
        (a.inception, "ok", start), (window, "ok", start), at(start - 1, start, "bad_chain"),
        at(start, start, "ok"), at(end, end, "ok"), at(end + 1, end, "bad_chain"),
        at(end, end + 1, "expired"),
    ])  # fmt: skip

    # Inception
    scenario("inception", [(a.inception, "ok"), (a.inception, "ok")])
    nonce = ed.scalar(b"another nonce")
    digest = hashlib.sha512(bytes(a.root)).digest()
    secret = int.from_bytes(digest[:32], "little") & (2**254 - 8) | 2**254
    r = ed.encode(ed.mul(nonce, ed.BASE))
    message = RECORD_LABEL + hashlib.sha256(a.payload).digest()
    k = ed.challenge(r, bytes(a.root.verify_key), message)
    second = r + ed.le32((nonce + k * secret) % ed.L)
    a.root.verify_key.verify(message, second)
    scenario("two valid signatures of one inception", [
        (a.inception, "ok"), (wrap(a.payload, second), "ok"), *known[1:], (good, "ok")])  # fmt: skip
    scenario("inception signed by another key",
             [(wrap(a.payload, seal(b.root, a.payload)), "bad_signature")])  # fmt: skip
    foreign = Identity(a.entropy, net=b"otherone")
    scenario("inception for another network", [(foreign.inception, "wrong_network")])

    def bad_inception(name, change, result="bad_format"):
        scenario(f"inception: {name}", [(a.custom_inception(change), result)])

    bad_inception("subject is not zero", lambda f: f.update({3: a.id}))
    bad_inception("has a tag", lambda f: f.update({4: b"x"}))
    bad_inception("has a time", lambda f: f.update({5: 1}))
    bad_inception("expires", lambda f: f.update({6: 1}))
    bad_inception("del is true", lambda f: f.update({7: True}))
    bad_inception("signer is a slot", lambda f: f.update({8: [1, "node", GEN]}))
    bad_inception("must is not empty", lambda f: f.update({9: ["x"]}))
    bad_inception("unknown envelope field", lambda f: f.update({11: 0}))
    bad_inception("unknown body field", lambda f: f[10].update({3: 0}))
    bad_inception("no next_commit", lambda f: f[10].pop(2))
    bad_inception("idx is 2^32", lambda f: f[10].update({1: 2**32}))
    bad_inception("next_commit of 33 bytes", lambda f: f[10].update({2: bytes(33)}))
    bad_inception("root_pub of 32 bytes", lambda f: f[10].update({0: bytes(32)}))
    bad_inception("root_pub of an unknown algorithm",
                  lambda f: f[10].update({0: b"\x02" + bytes(32)}), "unsupported_version")  # fmt: skip

    # Delegation
    key = public(node)
    scenario("delegation before the inception", [(a.delegation(key), "bad_chain")])
    delegated("delegation signed by another root", "bad_signature", key, signer=b.root)
    delegated("delegation signed by the working key", "bad_signature", key, signer=node)
    delegated("slot of 32 bytes", "ok", key, slot="s" * 32)
    delegated("slot of 33 bytes", "bad_format", key, slot="s" * 33)
    delegated("empty slot", "bad_format", key, slot="")
    delegated("slot in upper case", "bad_format", key, slot="Node")
    delegated("longest validity", "ok", key, end=GEN + D_MAX)
    delegated("1 s over the longest validity", "bad_format", key, end=GEN + D_MAX + 1)
    delegated("not_before equals not_after", "ok", key, start=GEN, end=GEN)
    delegated("not_before after not_after", "bad_format", key, start=GEN + 1, end=GEN)
    delegated("largest generation", "future_ts", key, gen=MAX_S - 1, end=MAX_S, ts=NOW)
    delegated("generation above the bound", "bad_format", key, gen=MAX_S + 1, start=0, end=GEN, ts=NOW)
    delegated("expires does not match not_after", "bad_format", key,
              change=lambda f: f.update({6: f[6] + 1}))  # fmt: skip
    delegated("del is true", "bad_format", key, change=lambda f: f.update({7: True}))
    delegated("must is not empty", "bad_format", key, change=lambda f: f.update({9: ["x"]}))
    delegated("signer is a slot", "bad_format", key, change=lambda f: f.update({8: [1, "node", GEN]}))
    delegated("unknown body field", "ok", key, change=lambda f: f[10].update({5: "new"}))
    delegated("unknown envelope field", "ok", key, change=lambda f: f.update({11: "new"}))
    delegated("body with text keys", "bad_format", key, change=lambda f: f.update({10: {"gen": GEN}}))
    delegated("no caps", "bad_format", key, change=lambda f: f[10].pop(2))
    delegated("Ed25519 key of 31 bytes", "bad_format", key[:32])
    delegated("key of one byte", "bad_format", b"\x02")
    delegated("key of 128 bytes, unknown algorithm", "ok", b"\x02" + bytes(127))
    delegated("key of 129 bytes, unknown algorithm", "bad_format", b"\x02" + bytes(128))
    delegated("duplicate capability", "bad_format", key, caps=["announce", "announce"])
    delegated("32 capabilities", "ok", key, caps=[f"c{i}" for i in range(32)])
    delegated("33 capabilities", "bad_format", key, caps=[f"c{i}" for i in range(33)])
    delegated("delegation over 512 bytes", "too_large", key, caps=["c" * 60 + str(i) for i in range(8)])
    delegated("revocation with capabilities", "bad_format", None)
    delegated("empty list of capabilities with a key", "ok", key, caps=[])
    soon = (NOW + DELTA) // 1000
    delegated("generation at the permitted clock difference", "ok", key, gen=soon)
    delegated("generation 1 s beyond the permitted clock difference", "future_ts", key, gen=soon + 1, ts=NOW)
    delegated("ts beyond the permitted clock difference", "future_ts", key, ts=NOW + DELTA + 1)
    limit = (GEN + D_MAX) * 1000
    delegated("last moment a delegation is accepted", "ok", key, now=limit)
    delegated("1 ms after the last moment", "expired", key, now=limit + 1)

    # Identity state
    old, new = a.delegation(public(node)), a.delegation(public(node2), gen=GEN + 5)
    signed_new = record(node2, a.id, signer=[1, "node", GEN + 5])
    scenario("working key replaced", [
        (a.inception, "ok"), (old, "ok"), (good, "ok"), (new, "ok"), (good, "bad_chain"),
        (signed_new, "ok"), (old, "stale"), (new, "ok")])  # fmt: skip
    renewed = a.delegation(public(node), gen=GEN + 5)
    scenario("delegation renewed with the same key", [
        (a.inception, "ok"), (old, "ok"), (renewed, "ok"), (good, "bad_chain"),
        (record(node, a.id, signer=[1, "node", GEN + 5]), "ok")])  # fmt: skip
    revoked = a.delegation(None, gen=GEN + 5, caps=[])
    scenario("slot revoked", [
        (a.inception, "ok"), (old, "ok"), (revoked, "ok"), (good, "bad_chain"),
        (record(node, a.id, signer=[1, "node", GEN + 5]), "bad_chain"), (old, "stale")])  # fmt: skip
    rival = a.delegation(public(node2))
    by_rival = record(node2, a.id)
    for name, pair in {"": (old, rival), ", other order": (rival, old)}.items():
        scenario(f"two delegations of one generation{name}", [
            (a.inception, "ok"), (pair[0], "ok"), (pair[1], "disputed"), (pair[0], "ok"),
            (pair[1], "ok"), (good, "disputed"), (by_rival, "disputed"), (new, "ok"),
            (signed_new, "ok"), (pair[1], "stale")])  # fmt: skip
    scenario("one generation, same key, different capabilities", [
        (a.inception, "ok"), (old, "ok"),
        (a.delegation(public(node), caps=["announce", "token"]), "disputed"),
        (good, "disputed")])  # fmt: skip
    # With three delegations of one generation, only the two lowest hashes are kept.
    low, middle, high = sorted(
        (a.delegation(public(node), caps=["announce", f"c{i}"]) for i in range(3)),
        key=lambda wire: hashlib.sha256(payload_of(wire)).digest(),
    )
    scenario("third delegation of a generation with the highest hash", [
        (a.inception, "ok"), (low, "ok"), (middle, "disputed"), (high, "disputed"),
        (high, "disputed"), (low, "ok"), (middle, "ok"), (new, "ok"), (signed_new, "ok")])  # fmt: skip
    scenario("third delegation of a generation with the lowest hash", [
        (a.inception, "ok"), (middle, "ok"), (high, "disputed"), (low, "disputed"), (low, "ok"),
        (middle, "ok"), (high, "disputed"), (good, "disputed")])  # fmt: skip
    admin = a.delegation(public(node2), slot="admin-1")
    scenario("a dispute affects only its own slot", [
        (a.inception, "ok"), (old, "ok"), (admin, "ok"), (rival, "disputed"), (good, "disputed"),
        (record(node2, a.id, signer=[1, "admin-1", GEN]), "ok")])  # fmt: skip
    short = a.delegation(public(node), end=GEN + 10)
    scenario("an expired delegation still blocks an older one", [
        (a.inception, "ok"), (a.delegation(public(node2), gen=GEN + 1, end=GEN + 10), "ok"),
        (old, "stale")])  # fmt: skip
    scenario("delegation accepted after not_after", [
        (a.inception, "ok"), (short, "ok"), (record(node, a.id, type="server.profile",
         ts=GEN * 1000 + 5000, expires=NOW + DAY), "expired")])  # fmt: skip

    # Which failure is reported when several apply
    one("order: bad field and wrong network", "bad_format", net=b"otherone", body=None)
    one("order: wrong network and wrong key", "wrong_network", net=b"otherone", key=node2)
    one("order: wrong key and future time", "bad_signature", key=node2, ts=late + 1, expires=late + 2)
    one("order: unknown slot and wrong key", "bad_chain", key=node2, signer=[1, "x", GEN])
    one("order: type size and lifetime", "too_large", body={0: bytes(3000)}, expires=NOW - 2000)
    return scenarios


def join_vectors():
    """CRUST-5: player keys, signed attempts, and the choice of the node's key."""
    server, other = Identity(bytes(range(32))), Identity(b"\xff" * 32)
    secrets = [bytes(32), hashlib.sha256(b"crustline vector player").digest()]
    node = SigningKey(hashlib.sha256(b"crustline vector node").digest())

    def player_key(secret, server_id):
        return SigningKey(hkdf(secret, b"crustline/pid/v1" + server_id))

    player_keys = [
        {
            "secret": secret.hex(), "server_id": server_id.hex(),
            "seed": bytes(key).hex(), "public_key": bytes(key.verify_key).hex(),
        }
        for secret in secrets for server_id in (server.id, other.id)
        for key in [player_key(secret, server_id)]
    ]  # fmt: skip

    attempts = []
    for net, who, secret, expires in [
        (NET, server, secrets[0], 0), (NET, server, secrets[1], NOW + 30_000),
        (b"\0\1\2\3\4\5\6\7", other, secrets[1], 2**64 - 1),
    ]:  # fmt: skip
        nonces = [hashlib.sha256(b"%s nonce %d" % (side, expires)).digest() for side in (b"client", b"server")]
        channel = hashlib.sha256(b"certificate key %d" % expires).digest()
        player = player_key(secret, who.id)
        public_key = bytes(player.verify_key)
        fields = {0: net, 1: who.id, 2: nonces[0], 3: nonces[1], 4: channel, 5: expires}
        by_node, by_player = cbor(fields | {6: None}), cbor(fields | {6: public_key})
        attempts.append({
            "net": net.hex(), "server_id": who.id.hex(), "client_nonce": nonces[0].hex(),
            "server_nonce": nonces[1].hex(), "channel": channel.hex(), "expires": str(expires),
            "node_seed": bytes(node).hex(), "node_key": bytes(node.verify_key).hex(),
            "node_attempt": by_node.hex(),
            "node_signature": seal(node, by_node, b"crustline/v1/endpoint\0").hex(),
            "player_seed": bytes(player).hex(), "player": public_key.hex(),
            "player_attempt": by_player.hex(),
            "player_signature": seal(player, by_player, b"crustline/v1/join\0").hex(),
        })  # fmt: skip

    game_attempts = []
    for expires, size in [(0, 16), (NOW + 30_000, 32), (2**64 - 1, 1024)]:
        nonces = [hashlib.sha256(b"%s game nonce %d" % (side, size)).digest() for side in (b"client", b"server")]
        binding = bytes(i * 7 % 256 for i in range(size))
        channel = hashlib.sha256(b"crustline/v1/game-channel\0" + binding).digest()
        player = player_key(secrets[1], server.id)
        public_key = bytes(player.verify_key)
        fields = {0: NET, 1: server.id, 2: nonces[0], 3: nonces[1], 4: channel, 5: expires}
        by_node, by_player = cbor(fields | {6: None}), cbor(fields | {6: public_key})
        game_attempts.append({
            "net": NET.hex(), "server_id": server.id.hex(), "client_nonce": nonces[0].hex(),
            "server_nonce": nonces[1].hex(), "binding": binding.hex(), "channel": channel.hex(),
            "expires": str(expires), "node_seed": bytes(node).hex(),
            "node_signature": seal(node, by_node, b"crustline/v1/game-endpoint\0").hex(),
            "player_seed": bytes(player).hex(),
            "player_signature": seal(player, by_player, b"crustline/v1/game-join\0").hex(),
        })  # fmt: skip

    replacement = SigningKey(hashlib.sha256(b"crustline vector new node").digest())
    caps = ("announce", "endpoint")

    def delegation(key, who=server, caps=caps, **options):
        return who.delegation(key and public(key), caps=caps if key else (), **options)

    old, new = delegation(node), delegation(replacement, gen=GEN + 60)
    rival = delegation(replacement)
    unknown = server.delegation(b"\x02" + bytes(32), caps=caps)
    soon = NOW // 1000 + DELTA // 1000
    cases = []

    def case(name, result, shown, known=(), key=node):
        cases.append({
            "name": name, "net": NET.hex(), "server_id": server.id.hex(), "now": NOW,
            "known": [wire.hex() for wire in known], "shown": [wire.hex() for wire in shown],
            "result": result, "key": bytes(key.verify_key).hex() if result == "ok" else None,
        })  # fmt: skip

    def delegated(name, result, *args, **options):
        case(name, result, [server.inception, delegation(*args, **options)])

    mine = [server.inception, old]
    case("inception and delegation", "ok", mine)
    case("nothing", "bad_chain", [])
    case("inception alone", "bad_chain", [server.inception])
    case("delegation without its inception", "bad_chain", [old])
    case("delegation without its inception, which is known", "ok", [old], known=[server.inception])
    case("nothing shown, everything known", "ok", [], known=mine)
    case("another server", "bad_chain", [other.inception, delegation(node, other)])
    case("another server besides the wanted one", "ok", [*mine, other.inception])
    case("a newer key is shown", "ok", [server.inception, new], known=mine, key=replacement)
    case("a newer key is known", "stale", mine, known=[server.inception, new])
    case("a rival delegation is known", "disputed", mine, known=[server.inception, rival])
    case("a dispute is known, one side is shown", "disputed", mine, known=[*mine, rival])
    case("a newer delegation ends a known dispute", "ok", [server.inception, new], known=[*mine, rival], key=replacement)
    case("a known record is useless", "ok", mine, known=[b"\0", old])
    case("a shown record is useless", "bad_format", [*mine, b"\0"])
    case("a revoked slot is known", "stale", mine, known=[server.inception, delegation(None, gen=GEN + 60)])
    case("unknown algorithm", "unsupported_version", [server.inception, unknown])
    delegated("another slot", "bad_chain", node, slot="backup")
    delegated("revoked slot", "bad_chain", None)
    delegated("only the capability endpoint", "ok", node, caps=("endpoint",))
    delegated("without the capability endpoint", "bad_chain", node, caps=("announce",))
    delegated("last moment of the delegation", "ok", node, end=NOW // 1000)
    delegated("one second after its end", "expired", node, end=NOW // 1000 - 1)
    delegated("begins within the permitted clock difference", "ok", node, start=soon)
    delegated("begins one second later than permitted", "future_ts", node, start=soon + 1)
    delegated("revoked and at its end", "expired", None, end=NOW // 1000 - 1)
    delegated("signed by a stranger", "bad_signature", node, signer=other.root)
    return {"player_keys": player_keys, "attempts": attempts, "game_attempts": game_attempts, "node_keys": cases}


def write(folder, name, content):
    text = json.dumps(content, indent=2, ensure_ascii=False) + "\n"
    (folder / name).write_text(text, encoding="utf-8")
    print(f"{name}: {len(text)} bytes")


def main():
    default = Path(__file__).resolve().parents[2] / "docs/spec/vectors"
    folder = Path(sys.argv[1]) if len(sys.argv) > 1 else default
    write(folder, "ed25519.json", ed25519_vectors())
    write(folder, "cbor.json", cbor_vectors())
    write(folder, "identity.json", identity_vectors())
    write(folder, "records.json", record_vectors())
    write(folder, "join.json", join_vectors())


if __name__ == "__main__":
    main()
