# Second client

Signs a player in to a Crustline node, written in TypeScript from [CRUST-5](../docs/spec/crust-5-sign-in.md). It exists to test the sign-in with a second language and a second TLS library, which is check K-4 of the [roadmap](../docs/plan/15-roadmap.md). It is a testing tool, not a library for applications.

> [!NOTE]
> This is not an independent implementation in the strict sense. Its author also wrote the draft of CRUST-5, and did so from the Rust code. The records are checked by the [independent verifier](../verifier-ts/README.md).

## What the check shows

The tests run a real node. They cover:

| Case | Result |
|---|---|
| A player signs in, comes back, and comes back after the node restarted with a new certificate | Recognized each time |
| The same player uses the Rust client and this one | The node sees the same key |
| An intermediary uses its own certificate and forwards the requests | Refused before the player signs anything |
| An intermediary presents a copy of the node's certificate without its key | Refused in the TLS handshake |
| Another server answers at the address | Refused with `bad_chain` |
| A server uses a working key that its owner has replaced | Refused with `stale`, if the player knows the new key |
| A sign-in is repeated | Refused by the node |

## Running

Node.js 22.18 or later runs the TypeScript sources directly. The tests also need `openssl` and the programs of the Rust workspace.

```sh
cargo build -p crustline-node -p crustline-client -p crustline-hub
npm ci --prefix ../verifier-ts
npm ci
npm run check
npm test
```

`CRUSTLINE_BIN` names the folder with the programs if it is not `target/debug`.

To sign in to a running node, with the recovery phrase of a player in `phrase.txt`:

```sh
node src/cli.ts --net 0011223344556677 --server <ServerID> --address 127.0.0.1:7443 < phrase.txt
```

It prints `new` or `known` and the key by which the server knows the player. It remembers nothing between two runs, so it cannot notice a replaced working key.

## Structure

| File | Specification |
|---|---|
| [`src/certificate.ts`](src/certificate.ts) | CRUST-5, section 1: the public key inside a certificate |
| [`src/connection.ts`](src/connection.ts) | CRUST-5, sections 1 and 2: TLS and HTTP/2 |
| [`src/attempt.ts`](src/attempt.ts) | CRUST-5, sections 3 and 5: signed messages and the player's key |
| [`src/sign-in.ts`](src/sign-in.ts) | CRUST-5, sections 4 and 6: the sign-in |
