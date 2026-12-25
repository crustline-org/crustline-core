# Synchronization models

Small executable models of the rules that Hubs use to synchronize. They check the *rules* on random adversarial histories. They were written before the first Hub.

> [!NOTE]
> These are not an implementation of Crustline. They say nothing about real networks, encoding, storage or performance. A clean run is evidence that short histories contain no counterexample. It is not a proof.

| File | What it models |
|---|---|
| [`sync_model.py`](sync_model.py) | Acceptance rules: versions, delegations, expiry and clocks. Records are delivered in any order by an adversary. |
| [`log_sync_model.py`](log_sync_model.py) | The delivery mechanism on top of those rules: change log, headers, cursors, cursor resets, crashes and conflict evidence. |
| [`scope_model.py`](scope_model.py) | Partial replication on top of both: Hubs that store only some games. |
| [`test_log_sync_model.py`](test_log_sync_model.py) | One named scenario per rule and per finding, and a check that both models make the same decisions. |
| [`test_scope_model.py`](test_scope_model.py) | One named scenario per finding on partial replication. |

Section numbers below and in the code refer to the architecture plan, revision 2.2.

## The question

Server announcements live for 15 minutes and are republished every 5. The plan proposes that Hubs never reconcile them regularly: an announcement travels through the change log, and a full list of headers is fetched only after a cursor reset. Section 4.8 makes this conditional on check K-6. This model is the first half of that check.

**Answer.** Regular reconciliation can be dropped only if two rules are added, R1 and R2 below. With the rules exactly as written, records are lost. Two further problems, with conflict evidence, exist whether or not announcements are reconciled.

## Properties

| Code | Property | Source |
|---|---|---|
| **S1** | A Hub never holds a record that is invalid by its own clock | 4.9, safety |
| **P1** | A Hub's version of a key never gets older | 4.9, monotonicity |
| **P2** | A Hub never accepts a record signed under an older delegation than the newest it has accepted | 4.9a |
| **L1** | After `d` rounds of synchronization, where `d` is the diameter of the network, every Hub holds the newest version or a newer one | 4.9, liveness |
| **I1** | All Hubs reach the same identity state, including `disputed` | 3.8 |
| **E1** | If one Hub can prove that a key was `equivocated`, every Hub can | 4.4, 4.8 |
| **G1** | All Hubs keep the same conflict evidence, so their digests can match | 4.8 |

L1 is reported separately for tombstones. It is checked only where the plan promises it: the record stays valid on every Hub, all clocks are within the 5-minute tolerance, the working key is not stolen, and nothing new is published. E1 and G1 use the same conditions.

## Results

100,000 histories per variant, starting from seed 1. A history can violate several properties.

| Rules | L1 | L1, tombstone | E1 | G1 | I1 | S1, P1, P2 | Histories with a violation |
|---|---:|---:|---:|---:|---:|---:|---:|
| Plan with regular reconciliation | 0 | 0 | 2,280 | 6,312 | 0 | 0 | 6,426 |
| **Plan** | 1,862 | 719 | 2,614 | 6,524 | 0 | 0 | 8,431 |
| Plan + R1 | 10 | 4 | 2,192 | 6,257 | 0 | 0 | 6,374 |
| Plan + R2 | 1,829 | 713 | 2,593 | 6,549 | 0 | 0 | 8,420 |
| **Plan + R1 + R2** | 0 | 0 | 2,191 | 6,277 | 0 | 0 | 6,382 |
| **Proposed** (R1 to R4) | 0 | 0 | 0 | 0 | 0 | 0 | 0 |

To show that the checks can fail, one rule at a time is switched off in the "proposed" variant:

| Proposed | L1 | L1, tombstone | E1 | G1 | I1 | S1, P1, P2 | Histories with a violation |
|---|---:|---:|---:|---:|---:|---:|---:|
| without R1 | 1,869 | 696 | 536 | 515 | 0 | 0 | 2,446 |
| without R2 | 15 | 5 | 8 | 7 | 0 | 0 | 25 |
| without R3 | 0 | 0 | 2,214 | 2,301 | 0 | 0 | 2,410 |
| without R4 | 0 | 0 | 0 | 4,360 | 0 | 0 | 4,360 |
| without `request_equal_version` | 0 | 0 | 1,583 | 1,789 | 0 | 0 | 1,906 |
| without `identity_by_generation` | 0 | 0 | 0 | 6,005 | 5,126 | 0 | 7,058 |
| without `cursor_after_batch` | 1,832 | 747 | 531 | 493 | 0 | 0 | 2,718 |
| without `evidence_in_heads` | 0 | 0 | 1,103 | 3,887 | 3,024 | 0 | 4,715 |
| without `compaction_keeps_evidence` | 1 | 1 | 42 | 35 | 0 | 0 | 47 |
| without `new_log_id_on_restart` | 71 | 24 | 23 | 22 | 0 | 0 | 100 |
| without `head_before_reconcile` | 128 | 54 | 51 | 37 | 0 | 0 | 205 |
| without `tombstones_in_heads` | 0 | 2,617 | 0 | 0 | 0 | 0 | 2,617 |
| without `monotonic_time` | 109 | 38 | 231 | 231 | 0 | 42 | 394 |

Every switched-off rule is detected. P2 is never violated here; `sync_model.py` shows that its check can fail.

"Plan" is revision 2.2 without regular reconciliation of announcements. "Proposed" is the same with R1 to R4.

How often the checks had something to check, in the "proposed" run: E1 after digests: 11172, E1 log only: 5450, G1: 23607, I1: 94792, L1 after digests: 52668, L1 log only: 25217.

## Findings

### R1. A record that is early for the receiver is lost

A record may be up to 5 minutes ahead of a Hub's clock (V4). Suppose the author's clock is 5 minutes fast, Hub A is exact and Hub B is 2 minutes slow. All of them are within tolerance of true time. A accepts the record. B reads its header a minute later, refuses it as `future_ts`, and moves the cursor past it. Nothing brings the record back.

The argument that a missed announcement is replaced by the next one does not help, because the next one is early by the same amount. In the test, B never shows the server in an hour of announcements. A lost tombstone leaves a deleted server listed until its last announcement expires.

A record signed under a delegation that the Hub does not know yet is lost in the same way.

**Proposed rule.**

1. A header refused as `future_ts`, or for an unknown newer delegation, is stored with the cursor and requested again at the next poll. This continues until it is accepted, refused for good, or the neighbour answers "no". Headers more than `2Δ` ahead are not stored. Between Hubs within `Δ` of each other an honest record never is, so the list cannot be filled with records from the distant future.
2. If the neighbour's clock is ahead by more than `Δ`, the cursor for that neighbour does not move.

### R2. A crashed Hub skips what it lost

Section 11.7 stores neighbour cursors in the file that is flushed at once, and records in the file that is flushed late. After a power loss, the cursors are ahead of the records. The Hub leaves `recovering` after reconciling with one neighbour, and goes on reading the others from the saved cursors. If the lost record is available only from another neighbour, it is not requested again.

**Proposed rule.** A Hub that enters `recovering` discards its own cursors, not only its `log_id`.

### R3. A newer version hides conflict evidence

A header older than the known version is skipped, and an older body is refused as `stale`. A Hub that already has a newer version of the key therefore never learns about an earlier double signature. Servers republish every 5 minutes, so this is common. Regular reconciliation does not help, because it applies the same skipping rule.

**Proposed rule.** Headers of conflict evidence carry a flag. A Hub without evidence for that key, or with evidence for an older version, requests them even if it has a newer version. `sync/fetch` answers with both records of the pair, and the pair is accepted as evidence without changing the current version.

Evidence still passes full validation, so for announcements it can spread only until the records expire. If the mark matters for longer, it needs a different design.

### R4. Three records of one version give different pairs

A Hub keeps at most one pair of evidence per key. If three records share a version, the pair kept depends on the order of arrival. The mark is the same everywhere, but the hashes are not, so digests of long-lived records never match and Hubs keep comparing the same buckets.

**Proposed rule.** Keep the pair for the newest conflicting version, and in it the two records with the smallest hashes. Do the same for delegations.

### Ambiguities in the plan

These were in the text before the findings were applied.

| Where | Problem | What the model does |
|---|---|---|
| 4.8, compaction | "The last entry for each key remains" removes one half of an evidence pair, which must stay in the log | Keeps the last entry per key, and both halves of a kept pair |
| 3.8 and 4.5 | Two delegations of one generation conflict if the *keys* differ (3.8) or if the *content* differs (4.5) | Compares content |
| 4.1 and 4.3 | Versions are compared lexicographically (4.1), but at equal times the *smaller* hash is newer (4.3) | Follows 4.3 |
| 4.4 | No retention period is given for `equivocated` evidence | Keeps a pair while both records are valid |

## The adopted wording

The plan adopted R1 to R4 with some differences, and extended R1 to temporary refusals by local policy. The model checks that wording separately, again on 100,000 histories per variant:

| Rules | L1 | L1, tombstone | E1 | G1 | G2 | I1, S1, P1, P2 | Histories with a violation |
|---|---:|---:|---:|---:|---:|---:|---:|
| **Adopted** | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| **Adopted**, with temporary refusals | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| without `hold_after_reset` | 100 | 39 | 25 | 23 | 0 | 0 | 142 |
| without `hold_when_full` | 19 | 4 | 4 | 4 | 0 | 0 | 26 |
| without `pending_first` | 6 | 1 | 1 | 0 | 0 | 0 | 8 |
| without `serve_valid_evidence_only` | 0 | 0 | 0 | 0 | 6,065 | 0 | 6,065 |
| with temporary refusals, without `defer_policy_refusals` | 1,650 | 654 | 492 | 393 | 0 | 0 | 2,400 |

G2 means that some Hubs keep serving conflict evidence that every Hub would now refuse, so digests cannot match.

| Rule | Meaning |
|---|---|
| Cursor held by the header | The cursor stays if a header is more than `2Δ` ahead, instead of comparing clocks with the neighbour |
| `hold_after_reset` | The same applies to `sync/heads` and digests after a cursor reset: the new cursor is not saved, and the Hub stays in `recovering` |
| `hold_when_full` | The list of refused headers is bounded (2 per neighbour in the model). When it is full, the cursor stays |
| `pending_first` | Refused headers are requested before the log is read, even if the cursor is held. Otherwise a full list holds the cursor, and the held cursor keeps the list full |
| `serve_valid_evidence_only` | An evidence pair is kept until `ts + TTLmax + Δ`, but served only while both records are valid |
| `defer_policy_refusals` | A record refused for now by a quota or a pending reachability check is remembered like an early one |

The model found `pending_first` while checking the bounded list, and the plan has since adopted it. Requesting them after the log instead also gave no violations in 100,000 histories, as long as it happens while the cursor is held too.

## Partial replication

A Hub may store only some games (4.8). `scope_model.py` gives each Hub a scope, lets the owner move a server between two games, and lets operators change the scope of a running Hub. It starts from the adopted wording above.

**Answer.** The rules on scope in section 4.8 are not enough. The serious case is R6: a Hub with a partial scope can miss a revocation and go on trusting a stolen key. With R5 to R8 no violation was found.

| Code | Property |
|---|---|
| **K1** | No Hub lists a record whose key another Hub for the same game knows to be replaced or revoked |
| **M1** | A server that has moved to another game is no longer listed under the old one |

The other codes are as above, applied to each linked group of Hubs that store the same game. 100,000 histories per variant:

| Rules | K1 | M1 | L1 | L1, tombstone | E1 | G1 | I1, S1, P1, P2 | Histories with a violation |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **Plan** | 4,998 | 607 | 115 | 79 | 39 | 60 | 0 | 5,724 |
| Plan, deletions filtered by the game in the body | 5,233 | 717 | 133 | 872 | 42 | 83 | 0 | 6,852 |
| **Proposed** (R5 to R8) | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| Proposed, R6 with identity on demand | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| without R5 | 0 | 599 | 7 | 0 | 0 | 27 | 0 | 610 |
| without R6 | 6,239 | 0 | 16 | 0 | 1 | 1 | 0 | 6,252 |
| without R7 | 0 | 0 | 87 | 1 | 31 | 32 | 0 | 109 |
| without R8 | 0 | 0 | 24 | 0 | 5 | 5 | 0 | 26 |

Checks made in the "proposed" run: E1: 10046, I1: 94783, K1: 152058, L1 after digests: 35995, L1 log only: 19988, L1-tombstone after digests: 18949, L1-tombstone log only: 10808. M1 has nothing to check there, because R5 turns a move into a deletion and a new record.

### R5. A server that changes its game stays in the old list

The game is a field of the record body, and the replacement key does not contain it. When a server moves from game X to game Y, the new version belongs to scope Y. A Hub that stores only X is never offered it and keeps the old version: 15 minutes for an announcement, up to 30 days for a profile.

Deletions have a related problem. A deletion record has an empty body (CRUST-1), so it has no game. By the letter of 4.8 it then belongs to the common scope, and every Hub receives the deletions of every game. An implementation that filters by the game in the body loses them instead.

**Proposed rule.** The game is part of the replacement key: `tag` holds the game identifier for `server.profile` and `server.announce`. A deletion then has the same scope as the record it deletes. When a server moves, its node publishes a deletion under the old key and a record under the new one.

### R6. A revocation does not reach a partial Hub

Identity records are replicated "for all subjects that have at least one record in the scope". When a Hub accepts a new delegation or a revocation, it removes the records signed under the old one (4.5). At that moment the subject has no records left there, so the Hub stops offering its identity, including the revocation itself. A neighbour that still holds the old records is never told. A thief with the old key can keep publishing to it.

The same rule delays new servers. If the delegation entered the log before the first record in scope, the cursor has already passed it, and the record waits for the next digest comparison.

**Proposed rule.** Identity records are replicated in full, whatever the scope. They are at most 512 bytes each and change rarely. An alternative also had no violations: identity headers are always offered, and a Hub takes those of subjects it already holds, and asks the neighbour for the identity when a record of an unknown subject arrives. It stores less, but a partial Hub then cannot compare identity digests by bucket, because its set differs from the neighbour's.

### R7. A wider scope starts from the old cursor

When an operator adds a game, the cursors have already passed the records of that game. Deletions and profiles are not published again soon.

**Proposed rule.** A Hub that changes its scope discards its own cursors, as in R2, and ends open sync sessions, which would otherwise save a cursor for the old scope.

### R8. A record dropped by policy cannot come back

A Hub that narrows its scope drops records but keeps their highest versions seen. If the scope is widened again, the same record is refused as a duplicate, although it is no longer stored.

**Proposed rule.** A record is a duplicate only if it is stored. If its version equals the highest seen and the record is missing, it is stored again. This applies to anything a Hub drops by local policy.

## How a history works

Each history has 2 to 4 Hubs in a line, star, ring or triangle, one server identity, two announcement keys and one profile key.

- **The owner** publishes, deletes, changes or revokes delegations, and sometimes signs two or three versions by mistake.
- **The adversary** steals working keys, forges records, replays anything ever signed, and in some histories runs a neighbour that sends false headers.
- **Hubs** crash and lose unflushed data, lose the whole database, are restored from backups, and have their clocks set back.
- **The network** partitions, and any session can break or be interleaved with other events between its steps.

Then the network heals and nothing new is published. Hubs run `d` rounds of log reading, `d` rounds of digests for long-lived records, and `d` more rounds of log reading. Where a variant reconciles announcements, it does so in every log round. L1 is checked after the first and the last stage. The first check applies only if all Hubs already agree on the identity.

One unit of model time is a minute. Long periods are scaled down with their order kept: delegations live for 60 minutes instead of 400 days, and the log horizon is 30 minutes instead of 24 hours.

### Not covered

- Digest buckets themselves. The model compares full lists, so it cannot show buckets that never match.
- Several servers at once: identities of different servers do not affect each other in these rules.
- Clocks set forward by mistake, several delegation slots, and root key rotation (profile B).
- Traffic and delay. The second half of K-6 [measures them](../tools/sync-cost/README.md) with 10,000 servers and real Hubs.

## Running

The models use only the Python standard library. They were run with Python 3.13.

```bash
python3 -m unittest discover -s model              # scenarios, about a second
python3 model/log_sync_model.py                    # every variant, 20,000 histories each, several minutes on 4 cores
python3 model/log_sync_model.py --histories 100000 # the tables above, about 25 minutes
python3 model/log_sync_model.py --only plan proposed
python3 model/scope_model.py --histories 100000    # partial replication, several minutes
python3 -I model/sync_model.py 100000 1            # the original acceptance model
```
