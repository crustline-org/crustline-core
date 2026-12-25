# Differential testing

Compares two implementations of [CRUST-1](../../docs/spec/crust-1-records.md) and [CRUST-2](../../docs/spec/crust-2-identity.md) on pseudorandom input. Any difference is a bug in one of them or a gap in the specification.

Each implementation provides a program that reads one hexadecimal input per line from standard input and writes one verdict per line to standard output.

| Mode | Input | Verdict |
|---|---|---|
| `cbor` | A single encoding | `valid` or `invalid` under CRUST-1, section 2 |
| `records` | A `wire` record | `ok` or a result code |

In the mode `records`, the program starts without identities and keeps what it learns from line to line. The network is `crustdev` in ASCII, and the time is always 1 800 000 000 000.

An empty line is an empty input.

```sh
python3 tools/differential/generate.py records 100000 1 > inputs.txt
cargo run --release -p crustline-differential -- records < inputs.txt > reference.txt
other-implementation records < inputs.txt > other.txt
diff reference.txt other.txt
```

The last arguments of `generate.py` are the number of random inputs and the seed. The test vectors come first in the output, followed by the random inputs.
