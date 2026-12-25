# crust-updater

Finds, verifies and installs signed Crustline releases. Releases are made with [`crust-release`](../../release/README.md).

> [!WARNING]
> **Proof of concept.** There is no database migration yet. Every version has to work with the data of the next one.

## What it trusts

Only signatures. The operator chooses a repository once, by its RepoID, and every later decision follows from the keys that repository declares. A Hub or file server is never trusted: it can withhold a release or serve an old one, but it cannot change one.

| Situation | What the updater does |
|---|---|
| A channel lacks signatures | Refuses that channel, and keeps using the other |
| An urgent release is not in `stable-priority/` | Treats it as a regular release |
| A release has no verified description, or requires something this version does not know | Does not offer it, and says so |
| A source lacks a description | Marks the source as incomplete and asks the next one |
| A source serves older metadata | Marks the source as behind and uses a fresher one |
| All metadata has expired | Installs nothing. The installed version keeps working |
| Another Hub answers than the one named by its HubID | Does not use it |
| A file is changed, endless or stalls | Tries the next source |
| No source delivers the file | Reports that the release exists but could not be downloaded |
| The requested version is older than the installed one | Refuses |
| The requested version is below the highest minimum secure version seen so far | Refuses, even if that release is no longer offered |

## Use

```sh
crust-updater --root /opt/crustline init --trusted-root 1.root.json --repo-id REPO_ID
crust-updater --root /opt/crustline check --network 0011223344556677 --hub 'https://192.0.2.1:8443#HUBID'
crust-updater --root /opt/crustline install --network 0011223344556677 \
    --hub 'https://192.0.2.1:8443#HUBID' --source https://updates.example/
crust-updater --root /opt/crustline status
```

There are two kinds of sources, and both options can be repeated:

- `--hub` names a [Hub that carries the repository](../crust-mirror/README.md). It needs neither a domain nor a certificate from an authority, because it proves its HubID itself. Without `#HUBID`, whoever answers is accepted. Updates are verified all the same.
- `--source` names any file server with a directory that contains `metadata/` and `targets/`.

Hubs are asked first. Obtain the RepoID independently of the root file, because nothing else protects the first installation.

```text
/opt/crustline/
├── releases/1.0.0/crustd   one directory per version
├── state/active.0, active.1   the version to run, and the one before it
├── state/update.journal    an update that is not finished
├── state/unfit             versions that did not work here
├── state/min-secure-version
└── trust/                  the first root and the latest verified metadata
```

## Trial

The program above installs a version without looking further. A caller that also controls the service can use [`trial`](src/trial.rs):

```mermaid
stateDiagram-v2
    [*] --> Stopping: the release is unpacked
    Stopping --> Watching: switched and started
    Watching --> [*]: it has worked for 10 minutes
    Watching --> Returning: it has failed 3 times
    Returning --> [*]: the version before runs again
```

- A failure is a start that takes longer than 30 seconds, a node that stops answering, or an interruption of the trial.
- Every step is in the journal before it is taken. After a power failure, `resume` finishes or undoes the update.
- Two records of the active version take turns, so an interrupted write never damages the one in effect.
- A failed version is remembered and not offered again. The one before always stays on disk.
- The way back is also taken if the version before is below the minimum secure version, because a stopped node is worse.

The tests interrupt an update at every single step, and again during its repair. They cover interrupted programs, but not a disk that loses data it has confirmed.

Compared with [section 9 of the plan](../../docs/plan/09-updates.md), these parts are missing: data generations and the change journal, which the first migration of a database will need, staged rollout, direct transitions only from certain versions, and offline installation.

## The TUF library

The TUF client is [`sigstore-tuf`](https://crates.io/crates/sigstore-tuf), which is young. Only [`src/tuf.rs`](src/tuf.rs) uses it, so it can be replaced. Files are streamed to disk by this crate, because the library would hold them in memory.

Crustline adds two rules of its own: only P-256 and Ed25519 keys are accepted, and one key cannot appear twice in a role, not even under different identifiers.

## Tests

```sh
cargo test
```

- [`tests/fixtures`](tests/fixtures) holds small signed repositories, including ones the release tool refuses to make. [`generate.py`](tests/fixtures/generate.py) recreates them.
- [`release/tests/test_updater.py`](../../release/tests/test_updater.py) runs the release tool and this program together.
- [`tests/conformance.sh`](tests/conformance.sh) runs the [official TUF conformance tests](https://github.com/theupdateframework/tuf-conformance) through this crate's own interface. One case is expected to fail: a file described only by SHA-512, which Crustline does not use.
