# 11. Protocol specification and data model

This section sets the basis of the normative specification. The complete documents are a result of P0.

## 11.1 Composition of the normative specification

| Document | Content |
|---|---|
| CRUST-1 Records | Encoding, envelope, signatures, labels, record types, limits |
| CRUST-2 Identity | Inception, delegations, slots, identity state, conflicts, profile B as reserved |
| CRUST-3 Sync | The rules of section [4](04-synchronization.md), the synchronization API: header log, requesting bodies by hash, header list, digests |
| CRUST-4 Hub API | Catalog, publishing, address exchange, rejection codes |
| CRUST-5 Node Endpoint | Direct query, sign-in, tokens, ping |
| CRUST-6 Player Identity | Basic profile, sign-in transcript, attester statements |
| CRUST-7 Compatibility | The descriptor and algorithm of section [7.3](07-adapters.md#73-compatibility-descriptor) |
| CRUST-8 Updates | TUF profile, release attributes, RepoID, mirror API |
| CRUST-9 Local API | Adapter interface |
| CRUST-10 Discovery | Channels, invitation format, DNS seeds |

Each document is accompanied by test vectors and a set of conformance tests. The specification does not refer to the reference code.

## 11.2 Record types

| Type | Author | `TTLmax` | Size limit | Content |
|---|---|---|---|---|
| `id.inception` | Root | No expiry | 512 B | Sections [3.4](03-records-and-identity.md#34-profile-a-cold-root-mvp) and [3.4a](03-records-and-identity.md#34a-serverid-recovery-what-exactly-is-needed). Deterministic |
| `id.delegation` | Root | 400 days from `gen` | 512 B | Slot, generation as time of issue, key, rights, validity period. Kept as `floor` under [4.5](04-synchronization.md#45-identity-records) |
| `id.rotate` | Next root | No expiry | 512 B | Reserved until the audit of profile B |
| `server.profile` | Server's working key | 30 days | 8 KiB | Name, description, tags, language, declarations, domain, and the join screen: a title, up to eight lines, two colours and the SHA-256 of a picture. The join screen counts only if `server.announce` says that there is one. The game is given only in `tag` and is not repeated in the body, so no mismatch is possible and there is no separate check |
| `server.announce` | Server's working key | 15 minutes | 2 KiB | Endpoints with their kind (direct, relay), state, players, compatibility descriptor, length of the queue, whether there is a join screen, up to eight languages, the mode of play in a word or two and a summary in one line, the SHA-256 of a picture that Hubs store, the leading server of the project, so that a list needs no second request, capabilities, integration level, extensions. The game is given only in `tag`: the compatibility descriptor in the record has no `game_id` field, and the client takes it from `tag` |
| `project.profile` | Working key of the server that leads the project | 30 days | 8 KiB | Name, summary, languages, mode of play and SHA-256 of a picture of a project, and the ServerIDs of up to 200 servers. A server belongs to it only if its own `server.announce` names the leading server. For record validity it is an unknown type with the limits of the last row, so older Hubs accept it. The game is given only in `tag` |
| `relay.announce` | Relay's working key | 24 hours | 2 KiB | Endpoints, terms of service, bandwidth limit, operator's contact. Used from P7; the format is part of the first version ([5.3](05-discovery-and-visibility.md#53-three-server-visibility-modes)) |
| `hub.announce` | Hub's working key | 24 hours | 2 KiB | Endpoints, capabilities, scope, mirrored RepoIDs, link to the policy |
| `attest.*` | Publisher | 1 year | 2 KiB | Subject, kind, value, hash of the evidence. An `AccountAttestation` statement ([6.9](06-players.md#69-attesters)) is not a network record: it is passed only from the attester to the player and from the player to the server |
| `list.head`, `list.entry` | List publisher | 1 year | 2 KiB | Description of the list. Subject, verdict, reason |
| `advisory` | Publisher | 1 year | 4 KiB | Affected versions, description |

A deletion record (tombstone) is not a separate type: it is a version of a record of any type with the `del` flag ([4.6](04-synchronization.md#46-expiry-deletion-and-tombstones)). Identity records are not deleted.

All limits are **[ASSUMPTIONS]** and will be refined in P0.

## 11.3 Hub API

| Method and path | Purpose |
|---|---|
| `GET /crustline/v1/info` | The Hub's record, capabilities, limits, policy description, state (`ok`, `recovering` or `clock_suspect`), Hub time, caller's address, hint about an urgent release ([9.5a](09-updates.md#95a-distributing-fresh-metadata-without-transferring-authority)) |
| `POST /crustline/v1/records` | Publishing a batch. For each record: accepted, already present, rejected with a code, awaiting a reachability check |
| `GET /crustline/v1/servers?game=&q=&cursor=&limit=` | Catalog. The order of results is an unsigned hint from the Hub |
| `GET /crustline/v1/id/{id}` | Identity records, state, conflict evidence |
| `GET /crustline/v1/records/{type}/{subject}` | A subject's records |
| `GET /crustline/v1/hubs` | Address exchange |
| `GET /crustline/v1/sync/log?since=&scope=&limit=` | Change log: headers `(pos, K, h, ver)` without record bodies. The cursor is the pair `log_id:pos` ([4.8](04-synchronization.md#48-synchronization-mechanisms)) |
| `POST /crustline/v1/sync/fetch` | Batch request for records by hash. For a hash whose record has already been displaced, the answer is "no" |
| `GET /crustline/v1/sync/heads?scope=&type=` | List of headers of current records of a type. Used after `cursor_reset` for short-lived records ([4.8](04-synchronization.md#48-synchronization-mechanisms)) |
| `POST /crustline/v1/sync/digest` | Digest comparison |
| `GET /crustline/v1/snapshot` | A static snapshot of the catalog for initial loading |
| `GET /crustline/v1/mirror/{repo_id}/...` | Update metadata and files, if the `mirror` capability is present |
| `POST /crustline/v1/mirror/{repo_id}/offer` | An offer of a set of metadata and files from any sender. Accepted only after full verification ([9.5a](09-updates.md#95a-distributing-fresh-metadata-without-transferring-authority)) |

**Transport and client behavior (revision 2.2).** All methods are available over HTTP/2 on TLS 1.3 and TCP. HTTP/3 on the same port is the second path. Clients and nodes:

- try the available paths and remember the working one for each Hub;
- fetch the catalog in small pages, continuing by cursor. **[ASSUMPTION]**: a page is no larger than 16 KiB; the value will be refined by check K-5a and field test K-5;
- switch to another path or another Hub not only when a connection fails but also when a response **has begun and stalled**. A break after a few kilobytes is not visible to an ordinary connectivity check.

Rejection codes: `bad_format`, `bad_signature`, `bad_chain`, `expired`, `future_ts`, `stale`, `too_large`, `rate_limited`, `unreachable`, `policy`, `disputed`, `unsupported_version`, `cursor_reset`, `clock_suspect`.

Catalog responses consist of signed records, so they can be cached and served statically without losing verifiability.

## 11.4 Node endpoint

| Method | Purpose |
|---|---|
| `GET /crustline/v1/node` | Direct query: identity records, current announcement, profile, list of the server's Hubs |
| `POST /crustline/v1/join/begin` | Client: one-time value, capabilities. Server: one-time value, endpoint proof, accepted identifier namespaces, compatibility descriptor, queue state |
| `POST /crustline/v1/join/finish` | Client: transcript signature, statements, invitation secret. Server: signed `ConnectInfo` or a rejection with a reason |
| `POST /crustline/v1/account/*` | Linking, unlinking, declaring a merge. Require a current sign-in session |
| UDP ping | Latency measurement. The response is no longer than the request |

## 11.5 Sign-in sequence

```text
 Client                    Hub (any m)              Server node            Game server         Attester
   |-- GET servers ----------->|                         |                      |                  |
   |<- signed records ---------|                         |                      |                  |
   |  merge by ServerID, verify signatures and identity  |                      |                  |
   |  compatibility check: compatible | incompatible | unknown                  |                  |
   |-- GET node ---------------------------------------->|                      |                  |
   |<- identity records, fresh announcement -------------|                      |                  |
   |-- join/begin (nonce) ------------------------------>|                      |                  |
   |<- nonce, endpoint proof, requirements --------------|                      |                  |
   |  [if a statement is needed and missing] ------------------------------------------------------>|
   |<---------------------------------------------------------------- AccountAttestation ----------|
   |-- join/finish (signature, statements) ------------->|                      |                  |
   |                           |    resolve identifiers to IPID, check bans     |                  |
   |<- ConnectInfo (endpoints, trust data, token) -------|                      |                  |
   |-- engine connects with a token (L1) or a channel-bound proof (L2) -------->|                  |
   |                           |                         |<-- token/verify -----|                  |
   |                           |                         |--- IPID, bans, roles>|                  |
```

A Hub takes part only in the first two steps. If the server's address is known, they are skipped.

## 11.6 One-time sign-in token (L1)

```text
Token { server_id, ipid_ref, pid_hash, nonce(128 bits), issued, expires = issued + 60 s, client_addr? }
signed with the node's working key under the label "crustline/v1/token\0"
```

- Spent at the first check in a single atomic operation. Spent values are kept until they expire and survive a restart of the node. If this store is lost, the node rejects all tokens issued before the restart.
- Valid only on the node that issued it.
- Binding to the client's address is optional and off by default: the address of the game connection may differ from the address of the connection to the node, especially through a relay and CGNAT.

> [!NOTE]
> **Simplified in the implementation.** Only the node that issued a token checks it, so the token is a random value of 100 bits that the node remembers, without content or signature. It is 20 characters long, because some engines can pass it only as a nickname. It lives for 5 minutes instead of 60 seconds, because it is issued before the game starts and large games load slowly. Tokens are kept in memory only, so a restart of the node voids all of them. See [CRUST-5, section 6](../spec/crust-5-sign-in.md#6-what-the-node-does).

**What an L1 token guarantees and what it does not.** **Clarification in revision 2.1.** The token is a bearer token. The `pid_hash` field tells the server to whom the token was issued, but at L1 the game engine cannot verify that the same person is presenting it.

| Property | Guaranteed |
|---|---|
| The token was issued by this node, has not been changed and has not expired | Yes |
| The token is accepted at most once | Yes |
| The token does not fit another server | Yes |
| The token is issued only after possession of the player's key has been proven at the node endpoint | Yes |
| The token was presented by the person it was issued to | **No.** Whoever obtains the token before the player signs in under the player's account |

Ways to intercept it: an unprotected game channel of the engine, malware on the player's machine, a malicious adapter or proxy. What reduces the risk without removing it: the 60-second lifetime, single use, delivery of the token to the client only over the protected connection to the node, optional binding to an address. If a token is stolen and used before the player, the real player is rejected with "token already used", and the node writes this event to the log.

Protection against use of a stolen token comes only from a proof of possession of the key inside a protected game session, that is, level L2. A server that needs this protection uses L2 or an engine with an encrypted game channel.

## 11.7 Hub data model

```text
identities(id PK, kind, inception, state: ok | disputed, slots_json, max_gen_json)
identity_evidence(id, kind, record_a, record_b)                   conflict evidence
records(type, subject, tag, gen, ts, expires, del, hash, game, bytes)  PK (type, subject, tag)
hwm(type, subject, tag, gen, ts, hash, keep_until)                highest versions seen (gen, ts, h)
equivocation(type, subject, tag, record_a, record_b)
changelog(pos PK, type, subject, tag, gen, ts, hash, ev, at)      compacted log; a row yields the header (pos, K, h, ver, ev)
pending_headers(hub_id, type, subject, tag, gen, ts, hash, until) postponed headers (4.8, step 6)
buckets(scope, type, bucket, digest)
peers(hub_id PK, endpoints, last_ok, last_fail, source, asn, cursor)
reach(subject, endpoint, last_probe, result)
probe_budget(prefix, window, count)                               limit on reachability checks
mirror_objects(repo_id, path, hash, size)                         if the mirror capability is present
policy_state(key, value)
```

Outside the database, in a separate small state file: `t_max` ([4.7a](04-synchronization.md#47a-protection-against-rollback-of-the-system-clock)) and the current `log_id` ([4.8](04-synchronization.md#48-synchronization-mechanisms)).

**Two Hub database files.** **Change in revision 2.2, for slice V2.** According to a measurement on a model of the announcement stream in `tech/03-storage-crypto.md`, 2.3, a design with one database and a transaction for every change would write on the order of a terabyte a day to disk with 100,000 servers. The speed is sufficient, but the disk wears out. This is a measurement of a model on a virtual disk, not a test of a Hub.

| File | Tables | Write mode |
|---|---|---|
| Important | `identities`, `identity_evidence`, `peers`, `policy_state`, `mirror_objects` | Flush to disk on every transaction |
| State file, not part of the database | `t_max`, `log_id` | A record with a number and a checksum, written alternately to two copies, flushed to disk. It is not part of a database backup and is not rolled back when the database is restored ([4.10](04-synchronization.md#410-recovery)). On recovery `log_id` is replaced with a new one |
| Catalog, recoverable from neighbors | `records`, `hwm`, `equivocation`, `changelog`, `pending_headers`, `buckets`, `reach`, `probe_budget` | Deferred flush, batched writes |

- Server announcements live for 15 minutes and are recovered from neighbors. They are held in memory and written in batches. **[ASSUMPTION]**: once every 10 seconds.
- A transaction across both files at once is not atomic. The write order: the important file first, then the catalog. Neighbor cursors (`peers.cursor`) are in the "Important" file and may be ahead of the catalog after a failure, so they are reset on entering `recovering` ([4.10](04-synchronization.md#410-recovery)). A discrepancy after a failure is resolved by the `recovering` state ([4.10](04-synchronization.md#410-recovery)) and a new `log_id` ([4.8](04-synchronization.md#48-synchronization-mechanisms)).
- Target for disk writes. **[ASSUMPTION]**: at most 100 GB a day with 10,000 servers. Verified on a physical disk at slice V2.
- The database of a game server node remains a single file flushed to disk on every transaction: losing a confirmed ban or a spent token is unacceptable.

A Hub stores nothing about players. Client addresses are used only for rate limiting and are kept no longer than the limiting window.

## 11.8 Data model of a game server node

```text
identity(inception, slot, gen, delegation, last_ts_json)
config(mode: public | private | protected, hubs, relays, port_mapping_allowed, accepted_namespaces)
accounts, links, bans, ban_shadows, audit                         section 6.5
tokens_spent(nonce PK, expires)
invites(id PK, secret_hash, uses_left, expires)
adapters(id, publisher, repo_id, version, api, token_hash, scopes)
update_policy, update_journal                                      section 9
```

## 11.9 Client data model

```text
account(secret_wrapped, protection_level)
servers_saved(server_id PK, petname, endpoints, first_seen, last_seen, identity_state_seen)
servers_joined(server_id PK, pid_pub, first_join)
credentials(attester, audience, holder, bytes, expires)
hubs(hub_id PK, endpoints, source, asn, first_seen, successes, failures)
trust(key PK, role: hub | list | auditor | attester | adapter_publisher | repo, source)
hwm(type, subject, tag, gen, ts, hash, keep_until)
adapters(id, publisher, repo_id, version, api)
```

---

Previous: [10. Reputation, trust lists and moderation (stage P8)](10-reputation.md) · [Plan index](README.md) · Next: [12. Usability](12-usability.md)
