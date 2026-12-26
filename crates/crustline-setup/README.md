# crustline-setup

Installs a [Crustline node](../crustline-node/README.md) as a service and looks after it. The [installation guide](../../docs/installation.md) shows how owners use it, and [packaging](../../packaging/README.md) how it is built.

> [!WARNING]
> **Proof of concept.** This program is not updated by itself. A newer installer replaces it.

## How it works

One program does everything, on Linux, on Windows and in a container:

1. **Trust.** The first root of the update repository is part of the program. The owner compares its RepoID with an independent source.
2. **Files.** [`crust-updater`](../crust-updater/README.md) finds, verifies and installs the newest release.
3. **Decisions.** The owner answers a few questions and gets the recovery phrase. An existing identity or settings file is never replaced.
4. **Service.** The program copies itself into the installation and registers it as the service. When the service starts, it runs the active version of the node.

5. **Updates.** The system calls `update --scheduled` after each start and about every half hour. It installs [important releases, and regular ones as the owner chose](../../docs/installation.md#updates).

Running the installer again completes or repairs an installation.

```text
/opt/crustline/
├── boot/      this program
├── releases/  one directory per version
├── state/     which version is active, and what is known about updates
├── trust/     the update repository
├── config/    crustd.toml
├── keys/      identities of the server and its Hub
└── data/      databases, and the log on Windows
```

The service has an account of its own, which can write only to `config`, `keys` and `data`. Nobody but this account and administrators can read them.

## Updates

The node cannot replace its own program, so that a flaw in the node does not become a permanent one. A separate job with administrator rights does it:

1. It finishes an update that was interrupted, if there is one.
2. It asks the sources, and picks the newest release that [may be installed now](../../docs/installation.md#updates).
3. It downloads and verifies the release while the node goes on.
4. It switches the version and [watches the new one](../crust-updater/README.md#trial). The version works if a sign-in with it can begin, and if its own Hub answers in case it did before.

`update` does the same on command. It returns as soon as the new version works, and leaves the rest of the trial to the job.

The job writes `state/updates.json`, which the node and its panel can read. [`crustline_node::updates`](../crustline-node/src/updates.rs) describes the file and the settings.

## Differences between systems

| | Linux | Windows | Container |
|---|---|---|---|
| Service | systemd | Service manager | None, Docker restarts it |
| Account | `crustline` | `NT SERVICE\Crustline` | Number 10001 |
| Running the node | Replaces this program | Beside this program, which stops it by closing its input | Replaces this program |
| Updates | A systemd timer | A scheduled task | A new image |
| Firewall | Shows the command | Opens the port | Docker |
