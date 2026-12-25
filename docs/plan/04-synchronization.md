# 4. Hub synchronization: a formal model

## 4.1 Notation

- `r` — a record. `K(r) = (type, subject, tag)` — its replacement key. `h(r) = SHA-256(payload)` — a hash of its content without the signature ([3.2](03-records-and-identity.md#32-record-envelope)).
- `now_H` — the effective time of Hub `H`. This is not the reading of the system clock but a non-decreasing value defined in [4.7a](#47a-protection-against-rollback-of-the-system-clock). `Δ = 300 s` — the tolerance for clock differences. **[ASSUMPTION]** about the value.
- `D_max` — the limit on a delegation's validity period ([3.3](03-records-and-identity.md#33-node-key-model)).
- `TTLmax(type)` — the limit on the lifetime of a type, set by the specification ([11.2](11-protocols-and-data.md#112-record-types)).
- `I_H(s)` — the identity state of subject `s` known to Hub `H`.
- `Store_H` — the set of records stored by Hub `H`. At most one record per key, apart from conflict evidence.
- `ver(r) = (gen, ts, h)` — the version of a record: delegation generation of the signing key, author's time, hash. Versions are compared under the rule in [4.3](#43-replacement-rule): first `gen`, then `ts`, and when both are equal the record with the **lower** hash is newer.
- `hwm_H(K)` — the highest version seen for a key.
- `floor_H(s, slot)` — the delegation of a slot with the highest `gen` known to the Hub, including a revocation.

## 4.2 Three classes of rules

The contradiction in revision 1 between independent policies and convergence is resolved by dividing the rules into three classes with different status.

**Class 1. Objective validity.** Mandatory and identical for all compatible implementations. Record `r` is valid for Hub `H` at the moment `now_H` if all of these conditions hold:

| No. | Condition |
|---|---|
| V1 | The format is correct under the narrow CBOR profile ([3.1](03-records-and-identity.md#31-cryptographic-primitives)), including the re-encoding check. All sizes are within the limits of the specification |
| V2 | The signature is valid under the strict rule in [3.1](03-records-and-identity.md#31-cryptographic-primitives). Other Ed25519 verification rules are not allowed |
| V3 | The generation in `signer` equals the generation of the slot's `floor_H`, the key matches the key of that delegation, the delegation is not a revocation and grants the required right. `ts` lies within the delegation's validity period |
| V4 | `r.ts ≤ now_H + Δ` |
| V5 | `r.expires > now_H` |
| V6 | `r.expires − r.ts ≤ TTLmax(type)` and `r.expires > r.ts` |
| V7 | `r.net` equals the Hub's network identifier |
| V8 | The subject's identity is not in the `disputed` state for the slot of the signing key |
| V9 | The validity period of the signing key's delegation has not expired: `now_H ≤ not_after`. A record does not outlive its delegation, whatever its `expires` field says |

Two Hubs with the same identity state and clocks within `Δ` give the same class 1 result, except for records on the boundary of expiry.

**Class 2. Local admission.** Determines what a Hub stores. Depends on resources and policy: quotas, rate limits, the result of the reachability check, the games served, the operator's refusal to store particular records. It is not standardized, but the Hub must publish it as a policy description.

**Class 3. Local presentation.** Determines what a Hub shows in the catalog and in what order: block lists, ranking, quarantine of new identities. It does not affect synchronization responses.

**Requirement for Hubs.** Presentation rules do not apply to synchronization. A Hub that does not show a server in its catalog under class 3 rules still serves the server's records to its neighbors. If the operator does not want to distribute a record at all, that is a class 2 rule, and the record is not stored.

## 4.3 Replacement rule

For records with the same key `K`:

```text
r1 newer than r2  <=>  r1.gen > r2.gen
                       or (r1.gen = r2.gen and r1.ts > r2.ts)
                       or (r1.gen = r2.gen and r1.ts = r2.ts and h(r1) < h(r2))
```

The rule for accepting record `r` at Hub `H`:

```text
accept_H(r):
  if not valid(r) under class 1                        -> reject with a code
  if not admitted_H(r) under class 2                   -> reject with "policy"
  if hwm_H(K) exists and not (r newer than hwm_H(K))   -> see 4.4
  otherwise: Store_H[K] := r;  hwm_H(K) := ver(r);  entry in the change log
```

The order in which records arrive does not affect the result: the function that selects the maximum under the "newer" relation is commutative, associative and idempotent.

**Change in revision 2.1.** The delegation generation has become the most significant part of the version. A record signed under a new delegation is newer than any record of an earlier generation, regardless of `ts`. The reset of `hwm` on key replacement that existed in revision 2 is therefore no longer needed, and a record of an earlier generation cannot return under any order of delivery.

## 4.4 Duplicates and sequence conflicts

| Case | Condition | Action |
|---|---|---|
| Duplicate | `h(r) = hwm.h` **and the record is stored** | Nothing. Not written to the log. Response "already present" |
| Repeated acceptance | `h(r) = hwm.h`, but the record is not in `Store_H`: it was deleted under local policy or left the scope | The record is stored again and entered in the log. Otherwise a Hub that has returned a game to its scope could not obtain the current records |
| Stale | `ver(r)` is lower than `hwm` by generation or by `ts` | Rejected with `stale`. Not stored |
| Sequence conflict | The generation and `ts` are equal, `h(r) ≠ hwm.h` | The record with the lower hash is the current one. The subject receives the objective mark `equivocated`. One pair per key is kept as evidence under the rule below. Both records of the pair are entered in the log ([4.8](#48-synchronization-mechanisms)) |

A sequence conflict in ordinary records is not a question of trust: both versions were signed by the same current key. The deterministic choice by hash is needed only for convergence. The `equivocated` mark is passed on during synchronization together with the evidence, and presentation rules may take it into account.

**Which pair is kept as evidence.** The rule must give the same result at all Hubs with any delivery order, otherwise the digests will never converge:

1. Of all conflicts of a key, the newest is taken: the one with the highest pair `(gen, ts)`.
2. Of the records in this conflict, the two with the lowest hashes are kept. The third and any further signatures for the same time are not kept.
3. The pair is kept until `ts + TTLmax(type) + Δ`, that is, as long as the key's `hwm` ([4.6](#46-expiry-deletion-and-tombstones)), and is **not deleted when a newer version of the key appears**. Otherwise a new version would hide the fact of double signing. The `equivocated` mark is removed together with the pair.
4. The pair is **served** to neighbors (in the log, in `sync/heads`, in the digests and through `sync/fetch`) only while both of its records are valid under class 1. It is kept longer than it is served. Reason: a neighbor will not accept a pair whose records have already expired, and if the pair stayed in the digests, they would differ until the end of the retention period.
5. **Accepting a pair below `hwm`.** The general acceptance rule in [4.3](#43-replacement-rule) would reject such a pair as `stale`. An exception applies to a pair with the evidence flag: both records are checked under class 1, they are checked to have equal `(gen, ts)` and different hashes, and the pair is then stored under items 1–3. `Store_H` and `hwm` do not change.

The same rule of the two lowest hashes applies to the pair of evidence for a delegation dispute ([3.8](03-records-and-identity.md#38-identity-conflicts)). Its retention period is set in [4.5](#45-identity-records).

Conflicts in identity records are handled under section [3.8](03-records-and-identity.md#38-identity-conflicts), without choosing a winner.

## 4.5 Identity records

Identity records form a set that only grows. The state is computed from the set deterministically ([3.3](03-records-and-identity.md#33-node-key-model)). Set union is commutative, so the order of arrival does not matter.

**Accepting a delegation.** Delegation `x` of a slot is accepted if the root's signature is valid, `x.gen ≤ now_H + Δ`, `now_H ≤ x.gen + D_max`, and `x.gen` is not lower than the generation of the slot's `floor_H`. A delegation with a lower generation is always rejected. A delegation with the same generation and different content results in the `disputed` state ([3.8](03-records-and-identity.md#38-identity-conflicts)).

**Recomputation when an identity changes.** When a Hub accepts a delegation of a higher generation:

1. It becomes the slot's `floor_H`. The previous delegation is deleted.
2. All of the subject's records signed for this slot under a lower generation are deleted from `Store_H`. This includes renewal with the same key: the generation is part of the record's signature, so a node reissues its records after every new delegation.
3. `hwm_H(K)` is not reset. It is compared by version, in which the generation is more significant than `ts`.

**Keeping evidence of earlier generations.** So that a revoked or replaced delegation cannot be brought back, a Hub keeps the `floor_H` of every slot, **including a revocation and including an expired delegation**, until the moment `floor.gen + D_max + Δ`.

Reasoning. Any delegation with generation `g < floor.gen` has `not_after ≤ g + D_max < floor.gen + D_max`. While `floor_H` is kept, such a delegation is rejected by generation. Once `floor_H` has been deleted, the delegation has already expired and is rejected by its validity period. There is no moment at which a replaced delegation can be accepted again. The retention period is limited, so the volume does not grow without bound.

**Expired identity records.** The rules are unambiguous:

| Object | After expiry |
|---|---|
| Delegation after `not_after` | The key is not in effect (V9). Records signed with it are invalid and are deleted. The delegation itself is kept as `floor_H` until `gen + D_max + Δ` and is served during synchronization as evidence, but not in the catalog |
| Revocation of a slot | Kept and served during synchronization on the same terms until `gen + D_max + Δ` |
| Inception | Does not expire. Kept as long as the subject has at least one `floor_H` |
| Identity without current delegations | All its records are invalid. The owner of the root brings it back with a delegation of a higher generation. The ServerID is preserved |
| Conflict evidence | Kept for as long as the slot's `floor_H` |

**Storage.** For each slot, one delegation (`floor_H`) and at most one pair of conflict evidence are stored. The number of slots per identity is limited by the specification. **[ASSUMPTION]**: at most 16.

**Limit of the guarantee.** A Hub that has never seen the new delegation, or that has lost its database, may accept the previous one until it expires. This is resolved by the first comparison with any honest neighbor, and identity records are requested before the subject's other records ([4.9](#49-convergence-and-acceptable-divergence)). A Hub whose neighbors are all controlled by an attacker is not protected from this. The window is limited by the validity period of the previous delegation.

## 4.6 Expiry, deletion and tombstones

**Expiry.** A record stops being served in the catalog and during synchronization at the moment `expires`. It is physically deleted at the next cleanup.

**Deletion by the author.** The author publishes a record with the same key `K`, the `del` flag and an empty body. This is an ordinary version of the record and is subject to the same rules. Additional requirement: `expires = ts + TTLmax(type)`. A Hub does not show it in the catalog but stores it and serves it during synchronization.

A Hub does not create a tombstone on the author's behalf. If a Hub stops storing a record under its own policy, it simply stops storing it.

**Author rule A1.** A new version of a record does not expire earlier than the version it replaces: the `expires` of the new version is not lower than the `expires` of the previous version of the same generation. To shorten the lifetime, the author publishes a deletion. The reference node follows the rule automatically. Reason: otherwise a Hub that missed a short-lived new version would show an older one that has not yet expired, while a Hub that saw the new one would show nothing. Breaking the rule does not allow anyone to introduce an invalid record. It only causes catalogs to diverge on the violator's own records for no longer than `TTLmax`.

**Keeping the highest versions seen.** `hwm_H(K)` is kept until the moment `hwm.ts + TTLmax(type) + Δ`, even if the record itself has already expired or been deleted.

**Claim that reappearance is impossible.** Suppose a Hub has accepted version `r2` of key `K`, ordinary or a tombstone. Then no older version `r1` of the same key will ever be accepted by that Hub.

Reasoning for versions of the same generation, `r1.ts < r2.ts`. While `hwm_H(K)` is kept, `r1` is rejected as stale under [4.4](#44-duplicates-and-sequence-conflicts). `hwm_H(K)` is deleted no earlier than the moment `r2.ts + TTLmax + Δ`. By condition V6, `r1.expires ≤ r1.ts + TTLmax < r2.ts + TTLmax`. So by the time `hwm` is deleted, record `r1` has already expired and is rejected under condition V5. Condition V6 is objective, so the author cannot get around this by stating a longer lifetime.

Reasoning for versions of different generations, `r1.gen < r2.gen`. The Hub accepted `r2`, so it knows the delegation of generation `r2.gen`. While that delegation or a newer one is kept as `floor_H`, `r1` is rejected under condition V3. After `floor_H` is deleted, the delegation of generation `r1.gen` has expired, and `r1` is rejected under condition V9. This also protects against the return of stale records when a working key is replaced.

Both arguments use `now_H`, which does not decrease ([4.7a](#47a-protection-against-rollback-of-the-system-clock)). The check on adversarial histories is described in [4.9a](#49a-checking-the-properties-on-adversarial-histories).

## 4.7 Protection against inflated timestamps

| Who | What they can do | What limits it |
|---|---|---|
| An outsider without a key | Nothing | Condition V2 |
| The holder of a stolen working key | Publish a record with `ts = now + Δ` | Condition V4 limits the lead to five minutes. After a new delegation, the thief's records are invalid and the owner's records are newer by generation ([4.3](#43-replacement-rule)) |
| An author with a wrong clock | Publish records from the future | Hubs reject them with the code `future_ts` and report their own time. The node shows the owner the discrepancy |
| A malicious Hub | Report an inflated `hwm` to a neighbor | `hwm` is not transmitted. The neighbor receives records and applies its own acceptance rule to each |

The `ts` values of different authors are not compared with each other, so clock differences between authors affect nothing.

## 4.7a Protection against rollback of the system clock

All rules in section 4 use time. If a Hub's clock were set back, an expired record would look current again, and a deleted `hwm` would allow an old version to be accepted.

**[DECISION]**

1. A Hub stores `t_max` on disk: the highest system clock reading it has seen. The value is saved at least once a minute and on shutdown.
2. Effective time: `now_H = max(system clock, t_max)`. It does not decrease. All class 1 conditions, the retention periods of `hwm` and `floor_H`, and cleanup use only `now_H`.
3. If the system clock is behind `t_max` by more than `Δ`, the Hub enters the `clock_suspect` state: it reports this in `info`, continues to work on `now_H`, signs nothing on its own behalf and waits for the operator.
4. The Hub compares `now_H` with the median time of at least three neighbors, obtained during synchronization. A difference greater than `Δ` also results in `clock_suspect`. The neighbors' time is used only for detection, not for setting the clock.
5. If `t_max` is too high by mistake (the clock was set forward and then corrected), the operator resets it with an explicit command. After the reset the Hub enters the `recovering` state ([4.10](#410-recovery)), because the time-based guarantees no longer hold for it.

A game server node applies the same items 1–3 to its own records: the `ts` of a new record is at least the `ts` of the previous one plus one, and the node does not sign records while the clock is behind `t_max` by more than `Δ`, until the owner confirms the time.

## 4.8 Synchronization mechanisms

Synchronization is always a request by the receiver. Every record received goes through the full acceptance rule in [4.3](#43-replacement-rule), so a neighbor cannot introduce into a Hub anything the Hub would not have accepted from the author.

**Change log.** Every Hub keeps a log `(pos, K, h)` with a local increasing position. The log has a **generation identifier** `log_id`: 128 random bits. A new `log_id` is created when the database is created, whenever the database is restored from a copy, when the log is reset, on leaving the `recovering` state, and after an unclean Hub shutdown. The receiver's cursor is the pair `(log_id, pos)`. The request `sync/log?since=log_id:pos` returns the changes after the cursor.

**The log returns headers.** **[DECISION of revision 2.2, approved]** The `sync/log` response contains headers `(pos, K, h, ver, ev)` without record bodies. The `ev` flag marks a record kept as evidence of a conflict. The receiver:

1. Skips a header in only two cases: the hash `h` is already known to it (as a current record or as stored evidence), or the header's pair `(gen, ts)` is **strictly lower** than the pair from `hwm(K)`. The body of such a record is not requested. This eliminates repeated transfer of one record from several neighbors.
   - A header with the same pair `(gen, ts)` and an unknown hash is always requested, even if its hash is higher. Otherwise the second signature would not reach the receiver, and the `equivocated` mark ([4.4](#44-duplicates-and-sequence-conflicts)) would not spread.
   - A header with the `ev` flag and an unknown hash is always requested, **including when its version is lower than `hwm(K)`**. The `sync/fetch` response to such a hash contains both records of the pair. Otherwise a newer version of the key would hide the `equivocated` mark from those who have not seen the pair.
   - For identity records (`id.*`) the comparison by `ts` is not applied: any unknown hash whose generation is not lower than the slot's `floor_H` is requested. Two delegations of one generation with different content may have different `ts`, and every Hub needs both so that the `disputed` state ([3.8](03-records-and-identity.md#38-identity-conflicts), condition V8) becomes the same everywhere.
2. Requests the missing bodies in a batch by hash (`sync/fetch`). Identity records are requested first.
3. Applies the full acceptance rule in [4.3](#43-replacement-rule) to each body, and the exception in [4.4](#44-duplicates-and-sequence-conflicts), item 5, to a pair of evidence. A header is a hint: a false header leads only to an extra or a missed request.
4. If the neighbor answers "no" (the record has already been displaced by a newer one), the receiver does nothing: the header of the new version will come later in the log.
5. Moves the cursor only after the whole batch has been processed. A failure in the middle leads to a repeated request, which is harmless.
6. **Postponed headers.** A record may be rejected for a reason that will pass by itself: `future_ts` (the neighbor's clock is slightly ahead) or a signature by the key of a delegation the receiver does not know yet. Such a header is not lost: it is stored next to the cursor and requested again until the record is accepted, displaced or finally rejected. Headers with `ts` not higher than `now_H + 2Δ` are postponed. If a batch contains a header with a higher `ts`, the neighbor's clock is ahead by more than `Δ`, and the cursor for this neighbor does not move: the batch is requested again after the usual delay. The number of postponed headers per neighbor is limited. When the list overflows, the cursor does not move: a header for which there was no room is not silently dropped. The same rule applies to the comparison after `cursor_reset`: if the `sync/heads` response or a digest comparison contains a header with `ts` higher than `now_H + 2Δ`, the new cursor is not saved, the `recovering` state ([4.10](#410-recovery)) is not cleared, and the comparison is repeated later. A temporary refusal under local policy (a quota, a reachability check that has not finished yet) postpones a header in the same way, with the same limit. **Postponed headers are requested before the log is read, including while the cursor is held.** Otherwise a full list would hold the cursor, and the held cursor would keep the list from emptying. The argument "the next announcement will replace the missed one" does not work here: the next announcement of the same server through the same neighbor is ahead of the clock in the same way.

**Evidence in the log.** Both records of a pair that results in `equivocated` or `disputed` are entered in the log as separate headers and are included in the `sync/heads` response and in the digests. A record kept as evidence is served through `sync/fetch` in the same way as a current one, and a request for either hash of the pair returns both records. Revision 2.1 did not specify this, because the log returned bodies. The correction was made after the cross-check of revision 2.2: the first wording of step 1 ("not newer than `hwm`") hid the second record of the pair.

A Hub reveals a log position to its neighbors only after the position has been committed to disk.

**Reset cursor.** A Hub answers `cursor_reset` and reports the current `log_id` and the current position of the log head in three cases: the `log_id` in the request does not match the current one; the position in the request is beyond the log head; the position is older than the cleanup horizon (`cursor_too_old`, a special case). The receiver acts the same way in all three cases:

1. Discards the cursor for this neighbor.
2. Remembers the log head from the response: `(log_id, head)`.
3. Performs a comparison: digests for long-lived records, a list of headers for short-lived ones (table below).
4. Continues reading the log from the remembered head. The head was taken before the comparison, so changes made during the comparison are not lost. Receiving a record again is harmless ([4.4](#44-duplicates-and-sequence-conflicts), duplicate).

Without `log_id`, after a neighbor was restored from a copy the receiver would continue reading from a position that means a different place in the new log, and would silently miss changes.

**Unclean shutdown.** **Change in revision 2.2, for slice V2.** A Hub's catalog is stored with deferred flushing to disk ([11.7](11-protocols-and-data.md#117-hub-data-model)). After a power failure, the last log positions may disappear and then be assigned to other records. A neighbor with an earlier cursor would silently miss changes. A Hub that finds at startup that its previous shutdown was not clean therefore creates a new `log_id`. Source: `tech/03-storage-crypto.md`, 2.4.

**Log cleanup.** The log is compacted: for each key, the last entry remains and, separately, the headers of both records of a stored evidence pair. Compaction does not delete half of a pair. Entries older than the horizon `H_log` are deleted. **[ASSUMPTION]**: 24 hours. A request with a cursor older than the horizon is handled as a reset cursor.

**What is compared by buckets and what is not.**

| Records | After `cursor_reset` | Regularly |
|---|---|---|
| Long-lived: identity, profiles, Hub announcements, statements, lists | Digest comparison | Digest comparison. On a mismatch, "key, hash" pairs are transferred first, then the missing records |
| Short-lived: server announcements with a 15-minute lifetime | One-time list of headers (`sync/heads`) | No regular comparison. Delivery is ensured by the log and the postponed headers (step 6), not by the server's next publication. **Final after check K-6**, only together with step 6 and the rule on cursors in [4.10](#410-recovery) |

Reason for the second row: live announcements change constantly, their buckets differ almost always, and the comparison turns into a constant transfer (`tech/02-networking.md`, 5.1). The tombstone of an announcement is passed on through the log, like any version.

**Status of the second row.** Revision 2.2 first approved it conditionally. The condition was that K-6 shows convergence after a break and compliance with the properties in [4.9](#49-convergence-and-acceptable-divergence), and that the extended model finds no violations. Both conditions are met, the results are below, and the row is final. The Hub has no parameter for regular comparison of announcements. The measurement can be repeated with the measurement tool in the repository of the reference implementation: the tool causes the comparison from outside by removing the cursor from the log request once every 10 minutes, after which the neighbor answers with a reset and the Hub compares all headers. What was known in advance: properties P1 and P2 ([4.9a](#49a-checking-the-properties-on-adversarial-histories)) do not depend on the delivery mechanism; only liveness, that is, the time a record takes to arrive, depends on it. The model in [4.9a](#49a-checking-the-properties-on-adversarial-histories) contains no log and no cursors.

**The first half of K-6: the extended model.** It was done separately, in the repository of the reference implementation (directory `model/`, described in its README). The result is given from the report of the model's authors and was not rechecked while preparing this document:

| Variant of the rules | Histories out of 100,000 in which the liveness of [4.9](#49-convergence-and-acceptable-divergence) is violated |
|---|---|
| The text of [4.8](#48-synchronization-mechanisms) before this change, without regular comparison of announcements | 1,862 lose a record, 719 lose a tombstone |
| With postponed headers (step 6) and a reset of the Hub's own cursors on entering `recovering` ([4.10](#410-recovery)), without regular comparison | 0 |
| With regular comparison of announcements | 0 |

Conclusion: regular comparison of announcements can be dropped **only together with** step 6 and the rule on cursors in [4.10](#410-recovery). Both rules have been added to the plan as mandatory. Regardless of the comparison, the model showed two more errors in the text: a newer version hid the `equivocated` mark, and the choice of the stored evidence pair was not deterministic. They have been corrected in [4.4](#44-duplicates-and-sequence-conflicts) and in step 1.

**The second half of K-6: a measurement on real Hubs.** The result is given from the report of those who carried it out (the description of the measurement tool in the repository of the reference implementation) and was not rechecked in this document. Two chains of three Hubs, the same 76,180 records from 10,000 servers in real time, a delay of 100 ms per link, a 10-minute break between the second and the third Hub, then a crash of the third.

| Measure | Log only | Log and regular comparison |
|---|---|---|
| Traffic per link per minute | 727 kB | 943 kB |
| Delay to a neighbor, median and longest | 27.8 s and 56.8 s | 28.5 s and 75.4 s |
| Delay across two links, median and longest | 58.2 s and 97.4 s | 57.9 s and 113.1 s |
| Everything missed was received after the break | in 72.0 s | in 73.8 s |
| Everything missed was received after the crash | in 60.9 s | in 61.1 s |

In both chains the Hubs arrived at the same records, no current record was lost, the revocations and new delegations made during the break arrived, every Hub has the evidence of all 100 contradictions, and no Hub went back to an older version.

Limitations of the measurement: one run, one machine, three Hubs, synchronized clocks. The comparison listed all headers instead of digests, so its cost is an upper estimate. Digests for long-lived records are not implemented in the Hub and were not measured: comparing those records remains mandatory under the first row of the table and is checked in slice V2. The main run was done before storage scopes were introduced; a short run with scopes also converged.

A temporary refusal under policy loses a record in the same way as `future_ts`. The server's next publication cannot be relied on here: a tombstone may have no next publication. Step 6 has therefore been extended to such refusals.

**Check of the accepted wording.** After the rules were added, the model's authors compared the text of this section and of section [4.4](#44-duplicates-and-sequence-conflicts) with the model and found six inaccuracies, all of which have been corrected. The result is from the authors' report (the section on the accepted wording in the model's README), with 100,000 histories per variant, and was not rechecked in this document:

| Variant | Histories with violations |
|---|---|
| The plan's wording in full | 0 |
| Without applying step 6 in the comparison after `cursor_reset` | 142 |
| Without holding the cursor when the postponed list overflows | 26 |
| Without requesting postponed headers before reading the log | 8 |
| Serving evidence pairs whose records are no longer valid | 6,065 |
| Temporary refusals under policy without step 6 | 2,400 |
| Temporary refusals under policy with step 6 | 0 |

Partial replication was modeled later; the result is below in this section. The digest buckets themselves, several slots and profile B have not been modeled: they remain a condition of gate P0.

**Digest comparison.** For each pair (scope, type) of long-lived records, the records are distributed into 256 buckets by the first byte of `SHA-256(K)`. The digest of a bucket is the SHA-256 of the sorted list of pairs `(K, h)`. The receiver compares digests and requests the buckets that differ. A digest is an optimization: a false digest from a neighbor leads only to an extra or a missed download, never to accepting something invalid.

**Periods.** **[ASSUMPTION]**: the log every 60 seconds; digest comparison of long-lived records every 10 minutes and after any `cursor_reset`.

**Full and partial replication.** A Hub announces its scope in its record: `all` or a list of games. Scope is a class 2 rule.

- A record's scope is determined by its key: for `server.profile` and `server.announce` the game identifier is in `tag`. A deletion record has the same key and therefore the same scope.
- When the game changes, the node publishes a deletion under the previous key and a new record under the new one. Otherwise a Hub with the previous game's scope would not learn that the server has left it, and the profile would stay in the catalog until its lifetime ends.
- **Identity records are replicated in full, regardless of scope.** Every Hub stores and serves the inception, the current delegation and the revocations of all subjects it has learned about.
- Records without a game (Hub announcements, statements, lists) form the common scope.
- Digests are kept separately for each game, so a Hub with a partial scope compares itself with a full-scope Hub on the games they share. Identity records are compared as a separate group of buckets, common to all.
- When its own scope changes, a Hub resets its own cursors for all neighbors and breaks off open synchronization sessions. Otherwise records that were previously outside the scope would not be requested.

**Correction after modeling partial replication.** Revision 2.1 replicated identity only for subjects that have a record in the scope. The model showed an error: a Hub that has accepted a key revocation deletes the subject's records ([4.5](#45-identity-records)), the subject drops out of the scope, and the revocation is no longer offered to neighbors. A neighbor continues to consider the stolen key valid. The result is from the report of the model's authors (the section on partial replication in the model's README), with 100,000 histories each, and was not rechecked in this document:

| Variant | Histories with violations |
|---|---|
| The scope rules as worded before this change | 5,724, of which 4,998 because a revocation did not spread |
| With four changes: the game in the key, identity in full, a cursor reset when the scope changes, a more precise definition of a duplicate ([4.4](#44-duplicates-and-sequence-conflicts)) | 0 |

An "identity on request" variant was considered and rejected: it also gave no violations in the model, but comparing identity by buckets does not suit it, so a separate mechanism would be needed. The price of the decision taken: a Hub dedicated to certain games stores the identity records of all servers in the network. **[ASSUMPTION]**: this is on the order of a kilobyte per server. A Hub still has no records about players.

## 4.9 Convergence and acceptable divergence

**Definition.** Hubs `A` and `B` are **consistent on key** `K` at the moment `t` if both store the same version of `K` or neither stores any.

**Conditions of convergence (eventual consistency).** Let `G(K)` be the graph whose vertices are the Hubs that admit key `K` under class 2, and whose edges connect Hubs between which synchronization succeeds at least once per period `T`. Suppose record `r` with key `K` has been accepted by at least one Hub of a connected component `C` of the graph `G(K)`, the identity state of the subject is the same at all Hubs of the component, and the author follows rule A1 ([4.6](#46-expiry-deletion-and-tombstones)). Then:

1. **Safety.** No Hub in the component ever stores a version of `K` that is invalid under class 1 by its own clock.
2. **Monotonicity.** The version of `K` at each Hub in the component never becomes older.
3. **Liveness.** If no new versions of `K` appear and `r` remains valid for at least `d · T`, where `d` is the diameter of the component, then all Hubs in the component store a version no older than `r`.

The condition on identity state is met by the same mechanism: identity records are synchronized before the subject's other records.

Liveness for short-lived records (announcements with a 15-minute lifetime) is provided primarily by the server itself publishing the record to several Hubs. For such records, synchronization between Hubs is a supplement, and a record may expire before reaching a distant Hub. This is acceptable: the safety requirement holds, and the Hub will show the server as unknown.

## 4.9a Checking the properties on adversarial histories

**[FACT]** The rules in [3.3](03-records-and-identity.md#33-node-key-model) and [4.2](#42-three-classes-of-rules)–[4.7a](#47a-protection-against-rollback-of-the-system-clock) have been written as a small executable model (`model/sync_model.py` next to this document, about 200 lines of Python). It is a model of the document's rules, not an implementation of Crustline. It does not check code, network, encoding or performance.

The model builds random histories for one subject and three Hubs. A history involves the owner (delegations with a new key, with the same key, revocations, mistaken double delegations of one generation, publications and deletions) and an adversary (theft of the current working key, forging records with any stolen key and an arbitrary `ts`, delivery of any old or new record to any Hub in any order, setting a Hub's clock back, destroying a Hub's database). Three properties are checked:

| Property | Statement |
|---|---|
| P1 | A Hub that has accepted a version of a key never later accepts an older one |
| P2 | A Hub never accepts a record signed under a generation lower than the highest it has accepted |
| P3 | Hubs that have received the same set of records in different orders arrive at the same visible state and the same identity state. Checked for subjects whose current key has not been stolen |

Result of running `python3 -I sync_model.py 100000 1` while preparing this revision:

| Variant of the rules | Histories | Violations |
|---|---|---|
| Rules of revision 2.1 | 100,000 | 0 |
| Without [4.7a](#47a-protection-against-rollback-of-the-system-clock): the system clock is used | 100,000 | P1: 34, P2: 6, P3: 36 |
| Without keeping a revocation as `floor_H` | 100,000 | P2: 941, identity divergence: 2,314 |
| Without author rule A1 | 100,000 | P3: 27 |

The last three rows show that the check is sensitive: disabling each of the rules is detected.

**What this proves and what it does not.** The absence of violations in 100,000 random histories is not a proof. It is evidence that the rules contain no errors reachable through the model's short histories. The model produced one substantive result: without rule A1, property P3 is violated, and the rule was added to [4.6](#46-expiry-deletion-and-tombstones) for exactly this reason. The first run also showed that Hubs differ in how they store delegations that have already expired within the `Δ` window. This does not affect the validity of records, and P3 compares only those that have not expired.

Limitations of the model: one subject, one slot, three Hubs, no profile B, no partial replication, and no log with cursors. The log with cursors and partial replication were later modeled separately ([4.8](#48-synchronization-mechanisms)). The formal verification in P0 (gate P0) must extend the model to these cases and repeat it independently of the document's authors.

**When different catalogs are normal.** None of these cases is an error:

| Cause | Example |
|---|---|
| Different admission | A Hub with strict quotas does not store what another one stores |
| Different scope | A themed Hub stores a single game |
| Different result of the reachability check | A server is reachable from one network and unreachable from another |
| Different presentation | One Hub is subscribed to a block list and another is not |
| Boundary of expiry | Clocks differ within `Δ` |
| Synchronization not yet complete | Within `d · T` |
| Network partition | Until the connection is restored |

**When divergence is an error.** Two Hubs with the same admission and the same scope, connected by synchronization for longer than `d · T`, store different versions of one key, or one of them stores an invalid record.

## 4.10 Recovery

| Situation | Rule |
|---|---|
| Damaged database | The Hub starts with an empty store and its own keys, which are kept separately from the database. A new `log_id` is created. It enters the `recovering` state |
| Outdated backup | On loading, all expired records are deleted. All signatures are verified again. A new `log_id` is created. The Hub enters the `recovering` state. `t_max` is kept separately from the database and is not rolled back with it |
| Long network partition | After the connection is restored, cursors are outdated, the neighbor answers `cursor_reset`, and a comparison is performed under [4.8](#48-synchronization-mechanisms): digests for long-lived records and a list of headers for short-lived ones. There is no separate mode |
| Unclean Hub shutdown (power failure, crash) | A new `log_id` is created and the Hub enters the `recovering` state. Reason: the catalog file is written with deferred flushing ([11.7](11-protocols-and-data.md#117-hub-data-model)), and the last changes to `hwm`, `floor_H` and the log may not have reached the disk. Neighbors receive `cursor_reset` and compare again |
| Change of the Hub's own scope | The Hub's own cursors for all neighbors are reset and open synchronization sessions are broken off ([4.8](#48-synchronization-mechanisms)). The `recovering` state is not required |
| `recovering` state | The Hub reports it in the `info` response. The catalog is served with this mark. **On entering the state, the Hub resets its own cursors for all neighbors.** Reason: the cursors are stored in a file that is flushed to disk immediately, while the catalog is written with a delay ([11.7](11-protocols-and-data.md#117-hub-data-model)), so after a failure a cursor may be ahead of the catalog, and the missed records would never be requested. The state is cleared after the first full comparison with at least one neighbor: digest comparison for long-lived records and receipt of the header list for short-lived ones. **[ASSUMPTION]**: two are recommended |

Why recovery is safe without the stored `hwm` and `floor_H`. After losing them, a Hub may temporarily accept from a lagging neighbor a stale version that has not yet expired, or a previous delegation that has not yet expired. In the `recovering` state, identity records are requested from neighbors before the subject's other records are accepted. The stale version will be replaced at the first comparison with any neighbor that has a newer version or a tombstone. Neighbors keep a tombstone until every older version has expired ([4.6](#46-expiry-deletion-and-tombstones)). The window in which a stale record is shown is therefore limited to the `recovering` state.

## 4.11 Network partitions

During a partition, each part of the network works. Live announcements of servers from the other part expire after 15 minutes, and such servers are shown as unknown. Profiles and identity records remain. After the connection is restored, convergence is provided by comparison under the rules in [4.8](#48-synchronization-mechanisms). A substantive conflict is possible only in identity records and is handled under section [3.8](03-records-and-identity.md#38-identity-conflicts).

---

Previous: [3. Records and node identity](03-records-and-identity.md) · [Plan index](README.md) · Next: [5. Discovery, visibility modes and NAT](05-discovery-and-visibility.md)
