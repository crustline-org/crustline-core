# crust-mirror

Lets a Hub carry signed updates. Anyone may offer them, because the Hub checks every signature itself and never trusts the sender.

> [!WARNING]
> **Proof of concept.** There are no limits per sender yet, and the message formats will change.

## Carry a repository

The operator chooses a repository once, by its first root and its RepoID, just like an updater does:

```sh
crustline-hub --mirror 1.root.json=REPO_ID --mirror-data mirror \
    --peer 'https://hub-a.example:8443#HUBID'
```

The Hub then learns about releases in two ways:

- it asks the Hubs named with `--peer` for newer metadata and missing files;
- it accepts offers from anyone.

## Offer a repository

```sh
crust-offer --repo demo/repo --network 0011223344556677 \
    --hub 'https://hub-a.example:8443#HUBID' --hub 'https://hub-b.example:8443#HUBID'
```

`--repo` is a directory published by [`crust-release`](../../release/README.md), or any copy of one. No key and no account are needed.

## Update from a Hub

A mirrored repository has the layout of a static file server, so an [updater](../crust-updater/README.md) can use it as a source:

```sh
crust-updater --root /opt/crustline install \
    --source https://hub-b.example/crustline/v1/mirror/REPO_ID/
```

The updater does not know Hub identities yet, so it cannot use the self-signed certificate of a Hub. Until then, such a Hub needs a TLS server with an ordinary certificate in front of it and the option `--plain-http`.

## What it refuses

| Offer | Answer |
|---|---|
| A repository the operator has not declared | 404 |
| Metadata with too few signatures, changed or expired metadata, or an incomplete set | 422 |
| Metadata older than what is known | 409 |
| A file that the current metadata does not list | 404 |
| A file with another size or hash | 422 |
| An upload that is too slow, or too many at once | 408 or 503 |

A refused offer changes nothing. The Hub holds no keys, so it cannot make a release or extend an expiry date. It can only fail to pass something on, which an updater notices by asking other sources.

## Interface

All paths start with `/crustline/v1/mirror/{RepoID}`.

| Request | Purpose |
|---|---|
| `GET /metadata/{name}`, `GET /targets/{role}/{name}` | Verified files |
| `POST /offer` | A CBOR array of `[name, content]` pairs with all roots and the current metadata. The answer lists the files that are missing |
| `PUT /targets/{role}/{name}` | One missing file |

New metadata is published at once and its files follow. A release whose files have not arrived is not lost: an updater takes them from any other source.

## Limits

- An offer is at most 1 MiB, a release file at most 512 MiB, and 8 offers or uploads run at one time.
- Files are kept forever. Removing those that no metadata lists any more is not implemented.
- An offer cannot name an address to download from. Files are always sent with it, so nobody can make a Hub connect to an address of their choice.
