# Appendix C. Glossary

| Term | Meaning |
|---|---|
| Record | An object signed by its author, in deterministic encoding. The unit of data in the network |
| ServerID | Node identifier: a hash of the content of the record that creates the identity, without its signature |
| Cold secret | A 24-word phrase from which the root key is derived. Kept outside the node |
| Working key | A key on the node that received its rights through a delegation record |
| Slot, generation | A named place for a working key and the number of its replacement |
| Profile A, profile B | Identity with a cold root without rotation, and with root rotation |
| `disputed` | The objective state of an identity with conflicting records of the same generation |
| Hub | A node that stores and serves other nodes' records. It is not a source of trust |
| Game Server, Full Node, Dedicated Hub | Node modes: own server only, own server and Hub functions, Hub functions only |
| `ts`, Δ, TTLmax, `hwm` | The author's time of the record, the allowed clock lead, the longest lifetime of a record of a given type, the highest known version for a record key |
| Tombstone | A version of a record marked as deleted |
| `floor` | The latest delegation of a slot known to a Hub, including a revocation or an expired one. Kept for a limited time as evidence |
| `log_id` | Generation identifier of the synchronization log |
| Effective time | The non-decreasing time of a node or Hub: the greater of the system clock and the stored maximum |
| Rule A1 | A new version of a record does not expire earlier than the previous one |
| Admission, presentation | A Hub's local rules: what to store and what to show |
| Address exchange | Exchange of signed Hub announcements between nodes |
| PID | A player's key for a particular server, derived from the account secret |
| IPID | A player's internal identifier on a server. It never leaves the server |
| Identity Mapping | Server tables linking an IPID to identifiers from different namespaces |
| Attester | An independent service that signs a statement that the holder of a key owns an account with an external provider |
| Adapter | A module that connects a game server or engine to a Crustline node |
| L0, L1, L2 | Integration levels: catalog only, catalog and sign-in with a one-time token, sign-in with channel binding |
| Compatibility descriptor | A set of fields by which a client determines whether it can connect |
| RepoID | Identifier of an update repository: a hash of the first version of the root metadata |
| Official release | A release accepted under the metadata of the official repository. Issued only by the original team |
| REGULAR, MANDATORY, CRITICAL | Release types of the official implementation ([9.6](09-updates.md#96-channels-thresholds-and-release-types)) |
| Offline installation | Emergency installation by the operator from a local set of files, without checking metadata freshness ([9.12a](09-updates.md#912a-standard-update-and-emergency-offline-installation)) |
| `boot` component | The launch program and emergency recovery tool |
| Identity backup package | An optional encrypted file with non-secret identity data and configuration ([3.4a](03-records-and-identity.md#34a-serverid-recovery-what-exactly-is-needed)) |
| `AccountAttestation` | An attester's long-term statement that an external account belongs to the holder of a key |
| PoC | The early vertical experiment before the MVP ([15.0](15-roadmap.md#150-early-proof-of-concept)) |
| Rebuilder | An independent party that reproduces a build and signs its hash |
| Relay | An independent node that forwards traffic to a server in Protected mode |
| Conformance | A set of tests that check an implementation over the network as a black box |
| Slice V1…V5 | A part of the MVP that is a working system with its own gate |

---

Previous: [Appendix B. Sources](appendix-b-sources.md) · [Plan index](README.md) · Next: [Appendix D. A separate line of work: migrating an existing Hub](appendix-d-migration.md)
