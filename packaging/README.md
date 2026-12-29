# Packaging

Makes what owners download. [Install a node](../docs/installation.md) shows how they use it.

| File | Purpose |
|---|---|
| [`build.py`](build.py) | Builds the installers and the container image |
| [`install.sh`](install.sh) | Template of the one-line installation for Linux |
| [`Dockerfile`](Dockerfile) | Image with one version of the node and nothing else |
| [`tests`](tests) | Installs, updates and removes a node on a real system |

The installer itself is [`crustline-setup`](../crates/crustline-setup/README.md).

## Distribution

An installer is made for one update repository and one network. A directory with two files describes them, and `build.py` puts both into the program:

- `1.root.json`, the first root of the repository, made with [`crust-release`](../release/README.md);
- `distribution.toml`:

```toml
name = "Example network"
test = true
network = "0011223344556677"
repo_id = "<RepoID>"
hubs = ["https://192.0.2.1:8443#<HubID>"]
sources = ["https://updates.example/"]

# Provisional identifiers, not confirmed by the projects.
[[games]]
id = "mp.open"
name = "GTA San Andreas (open.mp)"
port = 7777
query = true

[[games]]
id = "com.sa-mp"
name = "GTA San Andreas (SA-MP)"
port = 7777
query = true
```

Owners choose from these games. With `query = true`, the node asks the game server for its name and players over the SA-MP query protocol, and the installer does not ask the owner.

`test = true` makes every installation say that it is not for real servers. Leave it out only when the repository has real keys.

The distribution of the first public network is in [`distributions/crustline`](../distributions/crustline). The workflow [Distribution](../.github/workflows/distribution.yml) builds its installers and the node on every tag such as `v0.1.0`, and collects them in a draft release. It signs nothing.

## Build

```sh
python3 packaging/build.py --distribution my-network --out dist \
    --url https://updates.example/install/ --url https://mirror.example/install/
```

| System | Result |
|---|---|
| Linux | `crustline-setup-linux-x86_64` and an `install.sh` that accepts only this file. With `--image VERSION`, also the container image |
| Windows | `crustline-setup-windows-x86_64.exe` |

Copy the result to every address given with `--url`. The script tries them in this order.

To release the image, sign it like a program, as the platform `docker-x86_64`:

```sh
uv run crust-release add-release $dirs --channel stable --version 1.0.0 \
    --artifact linux-x86_64=crustd --artifact docker-x86_64=crustline-node-1.0.0-docker-x86_64.tar
```

## Tests

`prepare.py` makes a repository with new test keys, four releases and the installers. One of the releases is broken on purpose. `check.py` then goes through the life of a node: installation, crash, updates by hand and by itself, return from the broken release, an interrupted update, own Hub, removal, and recovery from the phrase.

```sh
uv run --project release python packaging/tests/prepare.py work --image
python3 packaging/tests/check_image.py work
sudo python3 packaging/tests/check.py work
sudo python3 packaging/tests/check_auto.py work SIXM_SERVER
```

`check_auto.py` installs without questions beside a real FasterMP server. `adapters/watch/watch.py fastermp --only-download DIRECTORY` gets one.

> [!CAUTION]
> `check.py` installs a service and an account. Run it only on a machine that can be thrown away. [CI](../.github/workflows/installation.yml) does this on Linux and Windows.
