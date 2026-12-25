# crustline-setup

Installs a [Crustline node](../crustline-node/README.md) as a service and looks after it. The [installation guide](../../docs/installation.md) shows how owners use it, and [packaging](../../packaging/README.md) how it is built.

> [!WARNING]
> **Proof of concept.** There are no automatic updates and no way back to the previous version.

## How it works

One program does everything, on Linux, on Windows and in a container:

1. **Trust.** The first root of the update repository is part of the program. The owner compares its RepoID with an independent source.
2. **Files.** [`crust-updater`](../crust-updater/README.md) finds, verifies and installs the newest release.
3. **Decisions.** The owner answers a few questions and gets the recovery phrase. An existing identity or settings file is never replaced.
4. **Service.** The program copies itself into the installation and registers it as the service. When the service starts, it runs the active version of the node.

Running the installer again completes or repairs an installation.

```text
/opt/crustline/
├── boot/      this program
├── releases/  one directory per version
├── state/     which version is active
├── trust/     the update repository
├── config/    crustd.toml
├── keys/      identities of the server and its Hub
└── data/      databases, and the log on Windows
```

The service has an account of its own, which can write only to `config`, `keys` and `data`. Nobody but this account and administrators can read them.

## Differences between systems

| | Linux | Windows | Container |
|---|---|---|---|
| Service | systemd | Service manager | None, Docker restarts it |
| Account | `crustline` | `NT SERVICE\Crustline` | Number 10001 |
| Running the node | Replaces this program | Beside this program, which stops it by closing its input | Replaces this program |
| Updates | `update` | `update` | A new image |
| Firewall | Shows the command | Opens the port | Docker |
