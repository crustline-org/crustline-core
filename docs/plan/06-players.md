# 6. Player identity, identifier mapping and bans

## 6.1 Overview

A player's identity consists of two independent parts.

| Part | Where it lives | What it settles |
|---|---|---|
| **Player key** | On the player's devices | Proof that "I am the same one who came before", without any provider |
| **Internal account on the server** | In the server's database | What characters, rights and bans are attached to. Several identifiers from different namespaces are linked to one account |

The player's identifier is not passed between servers. A Hub takes no part in sign-in and knows nothing about the player.

## 6.2 Basic player key profile (MVP)

**[DECISION]** A simplified option made from the direct use of standard primitives.

- **Account secret** `A`: 256 bits. Encoded as a 24-word phrase that the user saves.
- **Key for server** S: `PID_S = Ed25519(HKDF-SHA-256(A, "crustline/pid/v1" || ServerID))`.
- Servers cannot match the PIDs of one player, because they do not know `A`.

**Storage on the device.** The secret is stored encrypted. The encryption key is protected by the best mechanism available:

| Level | Mechanism | When |
|---|---|---|
| A | The device's hardware key (TPM 2.0, Secure Enclave, StrongBox), unlocked by means of the OS | Hardware protection is available |
| B | The OS secret store (DPAPI, Keychain, Secret Service) | No hardware protection |
| C | A file encrypted with a key derived from a password through Argon2id | Neither is available, or a portable file has been chosen |

Devices without a TPM work at levels B and C without loss of function. Hardware modules usually do not sign Ed25519, so the hardware key protects the secret at rest and does not perform the signature. **[ASSUMPTION]**: actual support on the target platforms is checked in task R-5.

**Limitation.** While the secret is decrypted in memory, malware with the user's rights can read it. No level changes this.

## 6.3 Life cycle of a player key in the basic profile

| No. | Event | Action | Limitation |
|---|---|---|---|
| P1 | Creation | `A` is generated and the phrase is shown | — |
| P2 | Several devices | Entering the phrase on the second device, or transferring the secret over a channel with a key exchange authenticated by a short code (PAKE) | All devices give the same PID. A single device cannot be revoked |
| P3 | Loss of a device, the phrase exists | Entering the phrase on a new device | None |
| P4 | Compromise of the secret | A new secret `A'` is created. On each server the new `PID'_S` is linked to the internal account and the old one is unlinked ([6.6](#66-identity-mapping-operations)) | The thief can do the same. The outcome on each server is determined by the linking rules and the delay ([6.6](#66-identity-mapping-operations)) |
| P5 | Loss of all devices and the phrase | Sign-in with another linked identifier, if there is one, and linking of a new PID. Otherwise, a request to the server administrator | Without a second identifier and without an administrator, the account on the server is inaccessible |
| P6 | Restoring from an old backup | The secret does not change in the basic profile, so an old copy gives the same PIDs | A copy of a secret replaced under P4 gives unlinked PIDs and is useless |
| P7 | Replacing the secret without a compromise | Same as P4 | — |

The basic profile is deliberately simple. Its main drawback: theft of the secret amounts to theft of the key on all servers until the owner relinks the accounts. This drawback is mitigated by linking a second identifier ([6.6](#66-identity-mapping-operations)) and removed by the advanced profile.

## 6.4 Advanced profile (P6, only after the audit)

Goal: that the holder of a secret stolen from a device cannot take over the account, that the holder of the cold secret can recover it, and that this does not break unlinkability between servers.

Revision 1 proposed a specific scheme with key blinding. **[DECISION]**: the second revision does not adopt it as a decision. It becomes one of the candidates in task R-1.

| Candidate | Idea | Question for analysis |
|---|---|---|
| Ed25519 key blinding | For each server an unlinkable public recovery key is derived, whose private part is available only from the cold secret | Maturity of the specification (IRTF CFRG draft, use in Tor onion services), availability of proven implementations |
| Device keys with a certificate from the per-server key | Each device gets its own key, which can be revoked | How to issue a certificate for a new server without having the cold secret on the device |
| A KERI-style event log for each player–server pair | Prior commitment to the next key | Storage volume on the server, convenience |
| Identifier linking only | Recovery always goes through a second identifier on the server | Dependence on attesters |

Until there is a positive conclusion, the basic profile applies. Moving from the basic profile to the advanced one does not change internal accounts on servers: the new key is linked as one more identifier.

## 6.5 Identity Mapping: the model

**[DECISION]** Each game server keeps its own internal accounts. The mapping module is part of the node and can be replaced by the server's own implementation through the same interface.

**Internal Player ID (IPID).** A random identifier created by the server. It is not derived from any external identifier, never changes and never leaves the server. Characters, inventory, rights and bans are attached to it.

**Identifier namespaces.** An identifier is a pair `(namespace, value)`. Values from different namespaces are never compared with each other.

| Namespace | Value | How possession is confirmed |
|---|---|---|
| `pid` | The player's public key for this server | Signature of the sign-in transcript |
| `attester:<AttesterID>:<provider>` | A pseudonym issued by the attester for this server | A long-term statement by the attester that the account belongs to the key holder, and a one-time proof of possession of that key in the current session ([6.9](#69-attesters)) |
| `engine:<adapter identifier>` | An identifier from the engine's own account system | The adapter confirms it to the node after the engine's own check |
| `local` | Name and password on the server itself | Password check by the server |

The attester's identifier is part of the namespace name. Two different attesters checking the same third-party service give different namespaces, so one cannot pass itself off as the other. `AttesterID` is an identity under section [3](03-records-and-identity.md), not a key: the namespace does not change when the attester's keys are legitimately replaced ([6.9](#69-attesters)).

**An invitation secret is not an identifier.** **Correction in revision 2.1.** In revision 2 the invitation was one of the identifier namespaces. That is an error: the invitation secret is known to the person who issued the invitation and may be known to several people, so it does not prove who has come. An invitation is now only a condition of admission:

- it is checked at sign-in together with the player's identifier, not instead of it;
- it is not written to `links`, cannot be used to sign in to an existing account, and cannot be linked or merged;
- the log records which invitation the account was first admitted with. This lets the owner revoke an invitation and see the accounts admitted with it, but does not identify them with each other.

**Tables.**

```text
accounts(ipid PK, created, state: active | merged_into(ipid) | erased, admitted_by_invite?)
links(namespace, value_hash, ipid, state: active | removed, added, removed_at, proof_kind)
      PK (namespace, value_hash)          one value is linked to at most one account
bans(ban_id PK, ipid, scope, reason, issued_by, issued_at, expires, evidence_hash, state)
ban_shadows(namespace, value_hash, ban_id) identifiers held for the duration of a ban
audit(seq PK, at, actor, action, ipid, detail) append-only log
ops(op_id PK, kind, state: prepared | committed | game_pending | done, payload)  unfinished compound operations
```

**What the game receives.** At sign-in the node gives the game the IPID, the state of bans, the list of namespaces confirmed in this session, and role hints. The game attaches its data to the IPID and does not depend on which identifier the player signed in with.

## 6.6 Identity Mapping: operations

Every operation is written to the log. Each requires a **one-time proof of possession of the key in the current session**: a signature of the transcript with the server's one-time value ([6.8](#68-protection-against-replay-and-relaying-at-sign-in)). An identifier from the `attester` namespace additionally requires a valid long-term statement issued to the same key ([6.9](#69-attesters)). A statement without a session proof is not accepted.

**Atomicity.** Each operation in this section is performed as a single transaction of the node's database: the changes to `accounts`, `links`, `bans` and `ban_shadows` and the entry in `audit` are either all applied or none is. There is no state in which a link has been transferred but a ban has not. Verified by killing the process at every step (test R4-10).

**First sign-in.** The identifier is not found in `links`. A new IPID and a link are created. The server can forbid this by policy, for example by requiring an invitation or an attestation.

**Linking another identifier.**

1. The player has signed in, that is, has already proven possession of an identifier linked to IPID `X`.
2. In the same session the player proves possession of a new identifier `N`.
3. If `N` is not linked anywhere, the link `N → X` is created.
4. If `N` is linked to another account `Y`, no link is created. A merge is offered.
5. If `N` is in `ban_shadows`, the link is created and the corresponding ban is extended to account `X`.

**Protection against linking someone else's account.**

| Threat | Protection |
|---|---|
| Linking an identifier one does not own | A fresh proof of possession bound to this session and this server is needed |
| Replaying someone else's attester statement | The statement contains the holder's key (PID) and the server's identifier. It is accepted only together with that key's signature over the transcript of the current session. An intercepted statement without the holder's key is useless |
| Phishing: the victim is persuaded to confirm a sign-in with the provider for the attacker's session | The attester's page shows the server's name and a short code that must match the code in the player's client. A residual risk remains |
| Taking over an account by linking one's own identifier after stealing the key | A new link does not give the right to remove old ones during the delay. **[ASSUMPTION]**: 7 days. The owner is shown a notification at the next sign-in with any earlier identifier |

**Merging accounts.** Needed when a player has created two accounts with different identifiers.

1. In one session the player proves possession of at least one active identifier of each of the accounts `X` and `Y`.
2. The server checks its policy. A merge is forbidden if it would lift a current ban.
3. **Bans are merged.** The resulting account inherits all current bans and the full ban history of both.
4. The game merges the game data through an adapter call. The node does not know what a character is. If the game does not support merging, the operation is rejected.
5. `Y` gets the state `merged_into(X)`. All links of `Y` pass to `X`. The IPID of `Y` continues to resolve to `X`.
6. For the player, a merge is irreversible. Only an administrator can separate the accounts, using the log.

**Order of a merge.** Part of the operation is in the node's database and part is in the game. A single transaction cannot cover both, so the order is chosen so that bans remain in force under any failure.

| Step | Action | State of the operation | After a failure at this step |
|---|---|---|---|
| 1 | The node creates an operation record and asks the game through the adapter whether the merge is possible | `prepared` | The operation is canceled. Nothing has changed |
| 2 | One node transaction: merging of bans and history, transfer of links, `merged_into`, log entry | `committed`, then `game_pending` | The transaction has either been performed completely or not at all |
| 3 | The node calls the adapter to merge the game data, passing the operation identifier. The call is idempotent | `game_pending` | After a restart the node repeats the call until it is confirmed |
| 4 | The game has confirmed | `done` | — |

From step 2, both IPIDs resolve to one account and all bans are in force. If the game never confirms step 3, the administrator sees an unfinished operation. Bans are not lost in any outcome.

**Unlinking.**

- Requires a sign-in in the current session with an identifier that has been linked for longer than the delay.
- The last active identifier cannot be unlinked.
- The link gets the state `removed`, but the row is not deleted while at least one ban of the account is in force or until the retention period has passed. **[ASSUMPTION]**: 180 days.
- **Protection against evading a ban by unlinking.** When a ban is issued, all active and recently unlinked identifiers of the account are written to `ban_shadows`. Unlinking an identifier does not remove it from there. Signing in with such an identifier leads to the same banned account.

**Deletion of data at the player's request.** The account gets the state `erased`. The game deletes the game data. Links are deleted, except for entries in `ban_shadows` for the duration of bans: only a hash of the value with the server's salt is stored there. **[ASSUMPTION]**: whether such storage is permissible under personal data law is to be checked by a lawyer.

**Recovery of access.**

| What the player still has | Path |
|---|---|
| Any active identifier | Sign in with it and link a new key |
| Only the phrase | Enter the phrase, same PID |
| Nothing | A request to the server administrator. The administrator links a new identifier manually, and the action is written to the log |

A server that cares about recoverability recommends or requires linking a second identifier. This is the server's policy.

## 6.7 Bans

**[DECISION]** A ban is issued against an IPID and stored on the server.

- A ban does not depend on Hubs. Sign-in goes directly to the server, and a Hub knows neither the player nor the ban.
- A ban does not depend on the sign-in method. Whatever identifier the player signs in with, it resolves to the same IPID.
- Ban scopes: sign-in, chat, individual rights. The game defines the meaning of scopes other than sign-in.
- The history is kept: who, when, for what, for how long, on what basis.

**Check at sign-in.**

```text
1. Collect all identifiers confirmed in this session.
2. Find accounts by active links and by ban_shadows.
3. If more than one account is found: sign-in is rejected or a merge is offered, according to the server's policy.
4. If the account found, or ban_shadows, has a current sign-in ban: reject with the reason and duration.
5. Otherwise sign-in is allowed and the IPID is passed to the game.
```

**What a ban cannot do.** Detecting a new account of the same person is not guaranteed.

| Violator's action | Is it detected |
|---|---|
| Unlinked an identifier and signed in with it again | Yes, through `ban_shadows` |
| Signed in with another of their identifiers linked to the same account | Yes |
| Created a new key and linked nothing | **No.** To the server this is a new player |
| Created a new key and a new third-party account | **No** |
| The same address | Only as circumstantial evidence. Addresses are shared by many people and easily changed. An automatic ban by address gives false positives |

What a server can do to raise the cost of evasion:

- Require attestation of a third-party account. A new third-party account costs time.
- Require the attester to confirm the age of the third-party account, if the attester can do so.
- Restrict the rights of new accounts for a time.
- Admit by invitation only.

None of these measures is a guarantee. A device fingerprint reported by the client is not part of the core: it can be bypassed, creates privacy risks and requires trust in client code. A check of the computer's TPM 2.0 chip does not depend on what the client reports and is part of the core since the decision recorded in [Device check and bans by device](../device-check.md).

**Sharing bans between servers** by player key is not possible: a player's identifiers on different servers differ by construction. Servers of one owner can use a common account database. Servers that check the device exchange ban records through a Hub, as described in [Device check and bans by device](../device-check.md).

## 6.8 Protection against replay and relaying at sign-in

The player signs a transcript: label, version, ServerID, the server's one-time value, the client's one-time value, PID, channel binding, validity period. The ServerID in the transcript prevents server A from using the signature to sign in to server B.

| Integration | Binding | What it protects against |
|---|---|---|
| L2 | Key exporter of the secured game connection (RFC 5705, RFC 8446) | Replay and relaying to any other connection |
| L1 | Sign-in goes through the node endpoint, bound to its certificate. A one-time bearer token is passed to the game | Replay of a sign-in and reuse of a token. **Does not protect** against use of a stolen token by another person ([11.6](11-protocols-and-data.md#116-one-time-sign-in-token-l1)) |
| L0 | No player authentication | Nothing. This is stated in the guarantees of the level ([7.1](07-adapters.md#71-integration-levels-and-their-guarantees)) |

**Open question for L2: engines without key export.** **Added in revision 2.2, to be resolved before V3 begins.** The L2 binding uses key export from the secured **game** connection. According to `tech/02-networking.md`, 3.2, no public interface for this was found in at least one widespread runtime. More broadly, an engine may not encrypt the game channel at all, or may give no access to it. The Crustline library cannot fix this, because the connection belongs to the engine.

| What is done | When |
|---|---|
| A check on one chosen engine: is key export from the game connection available | Before V3 begins |
| If it is not: a cryptographic analysis of a second kind of binding, for example to the server certificate of the game channel. Under the rule in [3.1](03-records-and-identity.md#31-cryptographic-primitives), a new kind of binding is not introduced without analysis and an audit | Before L2 is enabled for such an engine |
| Until there is a result | L2 is not promised "for any engine". In the documentation and in the client, level L2 is claimed only for engines where the binding has been confirmed. The rest work at L1 with its stated limitation ([11.6](11-protocols-and-data.md#116-one-time-sign-in-token-l1)) |

The question does not affect levels L0 and L1, the PoC, or slices V1 and V2. The reference test game uses a game channel where export is available, so gate V3 can be met. Which real engine is connected first is open question Q-11.

## 6.9 Attesters

**Correction in revision 2.1.** In revision 2 the attester's statement contained the session's one-time value. The same message was both a confirmation that the external account belonged to the player and a proof for the session. As a result, every sign-in required the attester and the external provider to be available. These are now two different objects.

| | Long-term confirmation of ownership | One-time proof of possession of the key |
|---|---|---|
| What it states | "The holder of the key `holder` confirmed ownership of the external account at the moment `issued`" | "Whoever is on this connection now possesses the key `holder`" |
| Who creates it | The attester | The player's client |
| What it is | `AccountAttestation`, signed by the attester | A signature of the sign-in transcript with the key `holder` ([6.8](#68-protection-against-replay-and-relaying-at-sign-in)) |
| Validity period | Long. **[ASSUMPTION]**: up to 90 days; the attester sets the limit, and the server may require a lower age | One session |
| Is the attester needed at the moment of sign-in | No | No |
| What it gives on its own | Nothing: it is not accepted without a signature by the key `holder` | Sign-in through the `pid` namespace. Not sufficient for the `attester` namespace without a statement or an already existing link |

```text
AccountAttestation { attester = AttesterID, provider, subject, holder = PID_S, audience = ServerID, issued, expires }
subject = HMAC-SHA-256(attester's pseudonym secret, third-party account identifier || audience)
signed with the attester's working key, slot and generation are given
```

- The server receives a stable pseudonym, but not the third-party identifier and not the pseudonym for other servers.
- The server itself lists the `AttesterID`s it trusts and can accept several.
- Anyone can run an attester. The reference implementation contains an attester for any OpenID Connect provider.
- A third-party system without a documented way to confirm account ownership is not supported.

**When a statement is needed.** In only three cases: when linking an identifier of the `attester` namespace; when recovering access through an external account with a new player key, in which case the statement is issued to the new `holder`; and on reconfirmation, if the server's policy requires it. An ordinary sign-in by a player whose key is already linked requires no statement.

**Operation when the attester or the external provider is unavailable.**

| Situation | What works | What does not |
|---|---|---|
| Sign-in by a player whose key is linked to an account | Works fully. The attester is not contacted | — |
| Sign-in to a server with the policy "confirmation no older than N days", the statement is still valid | Works | — |
| The same, the statement has expired | Works during a grace period, if the server has set one. **[ASSUMPTION]**: a server policy parameter, 14 days by default | After the grace period, sign-in through this namespace is rejected. Sign-in through other linked namespaces works |
| First linking of an external account | — | Impossible until service is restored, or through another attester accepted by the server |
| Recovery of access through an external account | — | Impossible until service is restored. The phrase and other linked identifiers remain |
| The attester has shut down for good | Existing links and sign-in with the key | New links and recovery through it. The server adds another attester. Another attester's pseudonyms are different, so the player links a new identifier after signing in with the existing key |

A server that requires fresh confirmation at every sign-in chooses to depend on the provider. The reference configuration does not do this.

**Attester identity.** An attester uses the same identity model as nodes (section [3](03-records-and-identity.md)): `AttesterID` is computed from the inception, and working keys are issued through delegations.

| Event | What happens to links on servers |
|---|---|
| Planned replacement of the attester's working key | Nothing. The namespace `attester:<AttesterID>:…` does not change. Servers verify new statements against the new delegation |
| Compromise of the working key | A new delegation. Statements signed under the previous generation are not accepted for new links. Existing links are kept. From the log, the server sees the links created in the compromise window and can require that they be confirmed again |
| Loss or compromise of the attester's cold secret | The `AttesterID` is lost (profile A). Links remain in servers' databases, but new statements under this identifier are impossible |
| Loss of the pseudonym secret | Pseudonyms change, and new statements will not match existing links. The pseudonym secret is kept separately from the signing keys and is part of the attester's backup |
| Leak of the pseudonym secret | Whoever knows the third-party identifier can compute the pseudonym. A statement cannot be forged without the signing key |

**Limitation.** An attester knows the link between a third-party account and a player and sees which servers it issues statements for. An attester can issue a statement for someone else's third-party account to servers that trust it. This is a property of any delegated verification. A server reduces the risk by choosing its attesters and by not making a single attester the only way to sign in.

## 6.10 Who owns what

| Data | Owner | Where it is stored | Does it reach the network |
|---|---|---|---|
| Account secret, phrase | Player | With the player | Never |
| Saved servers, local names, address book | Player | With the player | Never |
| Attester statements received | Player | With the player | Presented only to the chosen server |
| IPID, links, bans, log | Server | On the server | Never |
| Characters, inventory, rights | Server | In the game's database, keyed by IPID | Never |
| Server keys, configuration, update policy | Server owner | On the server and with the owner | Never |
| Identity records of servers and Hubs | Owner | Everywhere | Yes |
| Server announcement and profile | Server owner | Everywhere | Yes, except in Private mode |
| Statements about servers, lists | Publishers | Everywhere | Yes |
| Update metadata and files | Signers | Everywhere | Yes |

Player identifiers, their addresses, play history and connections between players never reach the network.

---

Previous: [5. Discovery, visibility modes and NAT](05-discovery-and-visibility.md) · [Plan index](README.md) · Next: [7. Universal Multiplayer Adapter](07-adapters.md)
