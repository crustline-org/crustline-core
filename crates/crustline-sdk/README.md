# Crustline library

Connects games and game servers to Crustline, through a C interface. Start with the guide [Connect your game](../../docs/sdk.md). The header [`crustline.h`](include/crustline.h) describes every function.

It is small on purpose: it talks to `crustd` or to the player's client on the same machine and leaves the network, the keys and all cryptography to them. That is why it depends on no other part of Crustline.

| Module | Contents |
|---|---|
| `node` | For game servers: the connection to `crustd`, with its background threads |
| `client` | For the game of a player: the connection to `crustline launch` |
| `http` | HTTP requests to this machine |
| `ffi` | The C interface. The only module with `unsafe` code |

## Rules

- Functions are only added, never removed or changed. `CRUST_ABI_VERSION` grows with each addition.
- Only `crust_*` symbols are exported.
- No failure ends the process: panics are caught at the C interface.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), as you prefer.
