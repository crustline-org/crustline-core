# Checks with the newest multiplayers

The authors of FasterMP, AmericasM, VI:MP and ReVIvedMP release often, and a new server can break our adapter. So [a workflow](../../.github/workflows/multiplayers.yml) tries every adapter each night with the newest server. If one fails, it opens an issue here, and closes it once the check passes again.

| Name | What it tries | On |
|---|---|---|
| `fastermp` | [The check of the adapter](../fastermp/tests/check.py) with the newest build | Linux |
| `americasm` | [The same](../americasm/tests/check.py) with the newest finished release | Linux |
| `vi-mp` | [The same](../vi-mp/tests/check.py) with the newest finished release | Windows |
| `vi-mp-beta` | The same with the newest beta | Windows |
| `revivedmp` | [Whether the node understands the server](../revivedmp/tests/check.py), and the door. Its releases have no simulated players, so nobody plays there | Linux |

- **Only signed files run**, with the keys that the launcher has too. ReVIvedMP signs nothing, so its server runs as it is.
- **The programs of others get no secrets.** They run in a job that may only read this public repository.
- **Only releases are read**, never the source of a multiplayer.
- **No real game is started.** What our module does inside the game has to be tried by hand. Sawgrass is not here, because its files need an account.

To try one by hand:

```sh
cargo build -p crustline-node -p crustline-hub -p crustline-client
uv run --no-project --with cryptography --with blake3 adapters/watch/watch.py fastermp target/debug
```
