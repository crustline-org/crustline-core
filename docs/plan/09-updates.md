# 9. Update system

The update system is one of the three top priorities, along with identity and security. It is designed in P0, the project's very first binary is released with a threshold signature, and the full implementation is part of the MVP (slice V4).

## 9.1 Properties that must always hold

| No. | Property |
|---|---|
| U-A | A node installs only what has been signed by a threshold of keys of the root of trust chosen by the operator |
| U-B | The source of files and metadata does not affect the result of verification |
| U-C | No single developer can issue a release that a node will accept |
| U-D | Only the operator decides on REGULAR releases. The official implementation installs MANDATORY and CRITICAL ones without asking ([0.9](00-revision-summary.md#09-decision-on-important-updates)). It asks the sources itself: there is no channel from the developer to a node |
| U-E | Unavailable or expired updates do not stop or degrade the installed components |
| U-F | A failure at any step of the installation, including a power failure, leaves the node working on either the previous or the new version |
| U-G | A game server with active players is not restarted without a policy explicitly permitted by the owner |
| U-H | The protocol has no message that stops someone else's node |
| U-I | Only the original development team can issue an official release: only its keys are in the roles of the official repository |
| U-J | A release type, including mandatory, does not bypass the checks of signatures, compatibility and data integrity, and does not override properties U-E, U-G and U-H |

## 9.1a Five separate areas of control

**[DECISION of revision 2.1]** Control is divided into five areas. Transferring one of them does not transfer another.

| Area | What it is | Who controls it | What control over it does not imply |
|---|---|---|---|
| Open protocol | Normative specification, test vectors, conformance tests | At first the authors, later a group with community participation ([19.1](19-governance.md#191-principles)) | No rights to the update keys or the official implementation |
| Official implementation | Source code and builds released under the name of the official Crustline implementation | The original development team | The right to define the protocol alone |
| Signing keys of official releases | The keys of all roles of the official repository ([9.2](#92-trust-model-tuf)) | Only members of the original team. The membership changes only by decision of the root threshold | — |
| Distribution of signed updates | Storing and serving files and metadata | Any Hub with the `mirror` capability and any mirror, without permission | Rights to sign, change or revoke releases |
| Independent implementations | Protocol implementations by other authors | Their authors. Each has its own repository, its own RepoID, its own keys, channels and rules | Rights to issue official releases. Obligations to follow the types and deadlines of official releases |

**Exclusive right.** An official release is a release accepted under the metadata of the official repository, that is, the repository with the official RepoID. The keys of its roles belong only to members of the original team. Technically the right is enforced by signature: without the team's threshold of keys, no node of the official implementation will accept a release (U-A, U-I).

**Limits of this right.** It applies to the official repository and to the name of the official implementation. It does not prohibit, and technically cannot prohibit, other people from building the code and releasing it under another RepoID: the node operator chooses the root of trust ([9.7](#97-operator-policy)). Such a release is not official, and nodes with the official RepoID will not accept it.

**Consequence for centralization.** Development of the official implementation depends on one team. This is a deliberate decision of the audit, and it is recorded in [18.2](18-open-questions.md#182-residual-points-of-centralization). It does not affect the operation of nodes already installed (U-E) and does not give the team a channel for stopping other people's servers (U-H). The team can bring MANDATORY and CRITICAL releases to them (U-D).

## 9.2 Trust model: TUF

**[DECISION]** The metadata follows the specification of The Update Framework. It describes how to verify updates obtained through untrusted sources and protects against known attacks on update systems.

**Clarification of a term.** "Threshold signature" here means the TUF requirement: a role's metadata is valid if at least `k` of the role's `n` independent keys have signed it with ordinary signatures. Threshold cryptography that splits a single key is not used: it would be a construction of our own without need.

| Role | Keys | Threshold | Signs | Metadata validity |
|---|---|---|---|---|
| root | Separate hardware keys of team members, for root only, stored separately | 3 of 5 | The key set and thresholds of all roles | 12 months |
| targets | Hardware keys of team members | 3 of 5 | Delegations to channels and components | 6 months |
| `targets/stable`, `targets/lts` | Keys of team members | 2 of 5 | Hashes, sizes and attributes of releases of type REGULAR | 6 months |
| `targets/stable-priority`, `targets/lts-priority` | Keys of team members | 3 of 5 | Releases of types MANDATORY and CRITICAL, the value `min_supported_version` | 6 months |
| `targets/beta` | Keys of team members | 1 of 5 | Beta builds | 3 months |
| `targets/nightly` | The build system's key, restricted to the path `nightly/` | 1 | Nightly builds | 7 days |
| snapshot | A team key for frequent signing | 1 of 2 | A consistent set of metadata versions | 90 days, a new one with every release |
| timestamp | A team key for frequent signing | 1 of 2 | Freshness | 7 days, renewed automatically once a day |

The thresholds and validity periods are **[ASSUMPTIONS]** and will be refined in P0. Minimum requirement of gate P0: the root and stable thresholds are at least two, each key is with a separate team member, and members have no shared access to each other's keys.

**Keys are not tied to infrastructure.** No key, including the timestamp and snapshot keys, exists only on official servers. Each of these two roles has two keys held by two team members, and fresh metadata can be signed from any computer. This is a condition of scenario A in [9.14](#914-issuing-new-releases-without-the-official-infrastructure).

**Each role has its own path.** **[DECISION of revision 2.2, approved]** According to `tech/04-updates.md`, 3.1, existing TUF clients return information about a file but not the name of the role that listed it. The rule of revision 2.1, "the type counts only when it comes from a `*-priority` role", cannot be checked with an ordinary library call. Each role is therefore assigned its own directory, and the release type is determined from the file's path:

| Role | Path |
|---|---|
| `stable` | `stable/*` |
| `stable-priority` | `stable-priority/*` |
| `lts`, `lts-priority`, `beta`, `nightly` | One directory each, named after the role |

All delegations are terminating. A role cannot list a file in another role's directory. A file in the `stable/` directory with the attribute CRITICAL or MANDATORY is treated as REGULAR.

**Signature algorithms for metadata.** **[DECISION of revision 2.2, approved]** Ed25519 and ECDSA P-256 are allowed in update metadata. Reason: signers' hardware keys and existing signing tools support P-256 most reliably (`tech/04-updates.md`, 4.1). This permission does not extend to network records: only Ed25519 is used there ([3.1](03-records-and-identity.md#31-cryptographic-primitives)).

**Validity periods of timestamp and snapshot.** **Change in revision 2.2, for slice V4.** In revision 2.1 the timestamp lived for one day. That meant signing manually every day, and one missed day would stop standard updates for everyone. Now the timestamp lives for 7 days and is signed automatically once a day on the computer of one of the two key holders, with the other as a backup. The snapshot lives for 90 days. The cost: whoever controls all of a node's sources can hide a new release for up to 7 days instead of one. The risk is reduced by polling several independent sources and by the hint about an urgent release ([9.5a](#95a-distributing-fresh-metadata-without-transferring-authority)). The keys are still with people, not only on servers.

**What else is part of the CRUST-8 specification.** A limit on the number of root changes in one update. A Hub with the `mirror` capability stores the whole root chain. A response with an old metadata version means "the source is behind", not "the source is malicious". A threshold lower than one and a repeated key within a role are format errors. Timestamp and snapshot are kept under 8 KiB, so that freshness can be checked where large responses do not get through. For the metadata of the targets roles the same limit is a goal: only the path, size and hash of each file remain in them, and the release attributes have been moved to a separate signed file ([9.8](#98-compatibility-check-before-installation)). **[ASSUMPTION]**: with 10 retained releases for three platforms, a role's metadata fits within the limit. This is checked on real metadata at slice V4 ([16.8](16-testing.md#168-technology-choice-checks-by-stage)). If it does not fit, the metadata keeps the current release and the releases needed as intermediate ones under `from_versions`, and no new role is introduced for this.

**Repository identifier.** `RepoID = SHA-256(first version of the root metadata)`. It is self-certifying. Mirrors announce which RepoIDs they serve. The operator specifies the RepoID and the current root in the configuration.

## 9.3 Protection against attacks on updates

| Attack | Mechanism |
|---|---|
| File substitution | The hash and size in the signed targets metadata |
| Rollback (downgrade) | Metadata version numbers are monotonic. The client rejects a version lower than the stored one. In addition, `min_secure_version` in the release attributes |
| Freeze | A timestamp validity of 7 days with daily renewal, and polling of several sources. Expired metadata is not used for standard installation |
| Replay of old metadata | The same: monotonic versions and expiry |
| Mixing metadata from different moments | The snapshot role fixes a consistent set |
| Endless data | The size of every file is known from the metadata. The download is aborted when it is exceeded |
| Compromise of one key | The threshold |
| Compromise of an online key | Online keys sign only freshness and consistency. They do not determine the content of a release. Root replaces them |
| Fast-forwarding of metadata versions | Recovery under the TUF specification: when a role's keys are changed through root, the client resets the stored versions of that role |
| Malicious mirror | Can only withhold a file or serve an old one. It cannot substitute one |

## 9.4 Obtaining the root of trust safely for the first time

The first root cannot be verified cryptographically: there is nothing to verify it with. This is trust on first use, and the task is to make it checkable through several independent channels.

| Measure | Description |
|---|---|
| The root is built into the installer and the binary | The installer does not download the root separately |
| The RepoID is published in independent places | The specification, the code repository, the pages of independent Hub operators, signatures of team members with their personal keys |
| The installer shows the RepoID and asks for confirmation | In unattended mode the RepoID is passed as a parameter: `--repo-id <value>`. A mismatch stops the installation |
| Installation from source code | A reproducible build makes it possible to obtain the same file independently |
| Package repositories of distributions | An independent channel with its own signature |
| Hubs and lists the operator already trusts can confirm the RepoID with a signed statement | The statement is for reference and is shown to the operator |

**A limit that cannot be removed.** A user who obtained the installer from a compromised source and did not compare the RepoID through any independent channel installs whatever they were given.

## 9.5 Distribution

A release file is addressed by the hash from the signed metadata, so the source does not matter.

| Source | Note |
|---|---|
| A Hub with the `mirror` capability | Serves metadata and files for the announced RepoIDs. Hubs synchronize metadata and files with each other by the same pull mechanism |
| Independent HTTPS mirrors | Any static hosting |
| A local directory or medium | The verification is the same |
| The developers' original server | One of the sources, not privileged |

The updater polls several sources and takes the freshest valid metadata. The list of sources comes from the configuration, from the metadata and from Hub announcements.

**Diversity of sources.** **Change in revision 2.2, for slice V4.** Some players and server owners are in Russia. According to the information gathered in `tech/02-networking.md`, 3.3, and `tech/04-updates.md`, 8.1, in some networks a connection opens and then stalls after a few kilobytes, and the availability of large hosting providers changes without warning. A release file is many times larger than this limit, so "the node can see the source" does not mean "the node will be able to update". The information comes from other people's publications and has not been verified by this project: field test K-5 will confirm it ([15.0](15-roadmap.md#150-early-proof-of-concept)).

| Rule | Why |
|---|---|
| Initial list of sources: at least one hosted in Russia and at least two outside it, with different companies and autonomous systems | The failure of one company or one direction does not cut off updates |
| No code host, image registry or delivery network is the only source of anything | The availability of each changes without warning |
| Downloading in chunks, each of them verified. If a source stalls, the chunk is requested from another | A break after the response has begun is not visible to an ordinary connectivity check |
| The node distinguishes "there is no new release" from "there is a release but it could not be downloaded" and shows this to the owner | The owner understands that another source is needed |
| An expired HTTPS certificate of a static mirror lowers its priority and is logged, but does not rule out the source. For a Hub, its own key is verified | Trust comes from the signature on the metadata, not from HTTPS |
| Transferring the set as a file: a local directory and offline installation ([9.12a](#912a-standard-update-and-emergency-offline-installation)) | The last resort when the network does not help |

A mirror in any country signs nothing, so it does not need to be trusted: it cannot substitute a release, it can only fall behind or disappear.

**Windows code signing.** Authenticode adds trust for the operating system and the user, but the node trusts only the update metadata. Otherwise a certificate authority could stop a release, and scenario A ([9.14](#914-issuing-new-releases-without-the-official-infrastructure)) would depend on it. According to the measurement in `tech/04-updates.md`, 6.2, the signature can be detached and attached to each signer's own build, giving the same file: the reproducibility of the build is preserved. The metadata includes the hash of the signed file.

**Retention at mirrors.** **[ASSUMPTION]**: the last 10 stable releases, all releases of the current LTS line and the last 3 nightly builds are kept. The description file of each release is kept together with it ([9.8](#98-compatibility-check-before-installation)).

**Independent integrity verification.** Every node checks the hash and size itself. In addition:

- Builds must be reproducible. Each signer builds independently and signs the hash.
- Independent rebuilders publish the statement "rebuilt it, the hash matches" as ordinary signed records.
- The operator can require at least `k` such statements from keys in their trust set before automatic installation.

**Resuming an interrupted download.** The TUF client library is responsible only for metadata. The node downloads the file itself: to disk, with range requests, with a size limit from the metadata. For large files the metadata contains hashes of chunks, so that a damaged chunk from one source can be requested from another without losing the rest. The final hash is always checked. An unfinished download is kept between runs.

## 9.5a Distributing fresh metadata without transferring authority

TUF metadata is self-contained: its validity is determined by the signatures of the roles, not by who delivered it. Distribution is built on this.

**What a Hub with the `mirror` capability does.**

1. For each announced RepoID it stores a trusted root and works as an ordinary TUF client.
2. It periodically asks its neighbors and configured sources for the version number of the timestamp. On seeing a higher one, it performs the full TUF client update procedure from that source: the root chain, timestamp, snapshot, targets, all thresholds, monotonicity of versions.
3. Only after successful verification does it save the new metadata and begin to serve it. It then downloads the files, checking the size and hash.
4. It accepts an **offer** of metadata from any sender: a `mirror/offer` request with a set of metadata and an address or the body of the files. An offer is processed in exactly the same way as data from a neighbor. The sender's authentication is neither needed nor used.

**What a Hub cannot do.** A Hub holds none of the repository's keys. It cannot create or change a release, extend the validity of metadata, change a release's type or declare a version revoked. It can only fail to pass on something new. This is detected when the timestamp expires and when another source serves a newer version: the updater polls several sources and takes the freshest valid metadata.

**Limits on acceptance.** The size of metadata is limited by the specification. The size of files is known from the signed metadata before downloading. Offers are rate-limited per sender. A download address goes through the common check of outgoing connections ([13.5](13-threat-model.md#135-common-protection-of-outgoing-connections)). A Hub does not download files for RepoIDs it has not announced.

**Urgency hint.** A Hub that has received valid metadata with a release of type CRITICAL tells the nodes that contact it, through a field in the `info` response. The hint is not a command: in response, a node only starts its own check of metadata across all sources earlier than usual.

## 9.6 Channels, thresholds and release types

**Channels and signature thresholds.** The values are **[ASSUMPTIONS]** for a team with five keys and will be refined in P0.

| Channel | Purpose | Who signs | Threshold | Types MANDATORY and CRITICAL | Default |
|---|---|---|---|---|---|
| Nightly | Checking recent changes | The build system's key, restricted to the path `nightly/` | 1 | Not in effect. Every release is treated as REGULAR | Only by explicit choice |
| Beta | Release candidates | Team members | 1 of 5 | Not in effect | Only by explicit choice |
| Stable | Normal operation | Team members | 2 of 5 for REGULAR, 3 of 5 for MANDATORY and CRITICAL | In effect | The default channel |
| LTS | Only security fixes and fixes of critical errors for an announced line | Team members | 2 of 5 for REGULAR, 3 of 5 for MANDATORY and CRITICAL | In effect within the line | At the operator's choice |

Notes:

- The build system cannot release anything but Nightly. Its key is not part of the other roles.
- Each signer builds a Stable or LTS release independently and signs the matching hash ([9.5](#95-distribution)).
- The higher threshold for MANDATORY and CRITICAL is justified by the fact that these types bypass the operator's decision, the delay and the staged rollout. A stronger power requires more signatures. The cost: two people cannot issue an urgent release.
- A node takes the release type and the value `min_supported_version` into account only if the release file is in the directory of a `*-priority` role ([9.2](#92-trust-model-tuf)). The same attribute on a file in another directory is ignored, and the release is treated as REGULAR.
- A Beta release cannot be "promoted" to Stable by changing a label: Stable requires signatures of the Stable role over the same hash.
- The operator chooses the channel. The MVP implements the channel mechanism and verifies it on a test LTS line ([0.4](00-revision-summary.md#04-where-the-audit-was-accepted-with-clarifications), item 2).

**Release types.**

| Type | Purpose | How it differs from REGULAR |
|---|---|---|
| REGULAR | An ordinary update | — |
| MANDATORY | A mandatory update of the official implementation. For example, end of support for an old version of the protocol or a data format | Installed without the owner's consent, within 7 days ([9.7](#97-operator-policy)). Cannot be skipped: later releases are accepted only after it. Carries `min_supported_version` and the date `enforce_after` |
| CRITICAL | A priority security fix | Installed without the owner's consent, within 24 hours ([9.7](#97-operator-policy)). The `delay_days` delay and the staged rollout percentage do not apply. Nodes learn about it earlier ([9.5a](#95a-distributing-fresh-metadata-without-transferring-authority)) |

**What exactly "mandatory" means.** A node of the official implementation for which a MANDATORY release has come out:

1. Installs it within 7 days without asking the owner, but only after all the checks in [9.8](#98-compatibility-check-before-installation), only by the safe procedure in [9.10](#910-atomic-installation-and-recovery-after-a-failure)–[9.11](#911-migration-of-local-databases-rollback-and-preservation-of-new-records) (U-J). The game server is not restarted (U-G).
2. If installation is impossible (sources are unavailable, the download failed, the compatibility check did not pass, the migration did not pass, the installation ended in a rollback), **continues to work on the previous version without any restriction of functions**. The operator receives a permanent warning with the reason.
3. After the date `enforce_after`, a version lower than `min_supported_version` is considered unsupported by the official implementation: no fixes are released for it, and the official client may show the player the mark "the server is running an unsupported version" by comparing the version from the server's profile with its own verified metadata. Connecting is not prohibited.

A node that has not installed a mandatory release is not stopped, is not excluded from catalogs by the protocol and receives no commands. Anything else would contradict the requirement of the same audit that an inability to download or an installation error must not become a remote shutdown mechanism (U-E, U-H). The reasoning for deviating from a possible stricter reading is given in [17.2](17-rationale.md#172-where-this-revision-differs-from-a-literal-reading-of-the-audit).

A natural consequence that is not a command: if a mandatory release changes the major version of the protocol, a node that stays on the old version will eventually stop understanding nodes that have moved ahead, under the general N and N−1 rule ([2.7](02-architecture.md#27-protocol-versioning)).

**Independent implementations.** The release types, `min_supported_version` and deadlines of the official repository apply only to the official implementation. An independent implementation updates from its own repository under its own rules. Compatibility between implementations is determined by the protocol version, not by build versions.

## 9.7 Operator policy

The policy is stored locally. The owner decides on regular releases, and on the best moment for important ones.

```text
[update]
repo_id          = "..."                # root of trust
channel          = "stable"             # stable | lts | beta | nightly
mode             = "auto-delayed"       # manual | auto-delayed. For REGULAR releases
delay_days       = 3                    # delay after release
window           = "02:00-05:00"        # maintenance window, local time
with_players     = "never"              # never | below:<N> | allowed
restart_game     = false                # whether the updater may restart the game server
rebuilders_min   = 0                    # how many independent build confirmations to require
sources          = ["hub", "mirror:https://...", "file:/media/..."]
```

**[DECISION after revision 2.2]** The policy covers REGULAR releases. The owner cannot refuse a MANDATORY or CRITICAL release ([0.9](00-revision-summary.md#09-decision-on-important-updates)). The setup wizard says so before the installation. The owner's window and the `with_players` condition put such a release off, but no longer than this:

| Type | Installed | At the latest after the node first saw it |
|---|---|---|
| CRITICAL | As soon as the condition on players is met | 24 hours |
| MANDATORY | In the maintenance window, when the condition on players is met | 7 days |

The two periods are **[ASSUMPTIONS]**. After them, the release is installed even while players are present or their number is unknown. The `restart_game` prohibition, the checks in [9.8](#98-compatibility-check-before-installation) and the procedure in [9.10](#910-atomic-installation-and-recovery-after-a-failure)–[9.11](#911-migration-of-local-databases-rollback-and-preservation-of-new-records) always apply.

Not covered: a node that its owner has stopped, until it runs again; a node in Docker, where the image is replaced; and a node in Protected mode, as long as updates do not come through relays, because it would show its address to the Hubs. The owner can also go back to the previous version with a command.

| Mode | Behavior for REGULAR releases |
|---|---|
| `manual` | The node reports that an update is available. Installation only by the operator's command |
| `auto-delayed` | Installation `delay_days` after release, in the window, if the `with_players` condition is met |

**Active players.** The value `with_players = never` applies by default. The node determines the number of players from the adapter's status. If the status is unknown, players are assumed to be present. The updater never restarts the game server process if `restart_game = false`. Updating the node itself in sidecar mode does not restart the game but interrupts new sign-ins for a few seconds, and is therefore subject to the same condition.

**Staged rollout.** A release attribute contains a percentage. The node computes `SHA-256(node identifier || version) mod 100` and installs only if the result is lower than the percentage. Nobody has a list of nodes.

## 9.8 Compatibility check before installation

**Where the release attributes are kept.** **Change of revision 2.2 after the cross-check, for slice V4.** Revision 2.1 placed the attributes below directly in the targets metadata. This contradicted the metadata size limit in [9.2](#92-trust-model-tuf): ten releases for three platforms together with their attributes do not fit within it (an estimate from the analysis of updates, not rechecked in this document). Now each release has one **release description file**, common to all platforms. It is in the directory of the same role as the release files and is listed in that role's metadata as an ordinary file: path, size, hash. It has no separate signature: its authenticity follows from the role's signatures over its hash, with the same threshold.

Why this does not weaken the protection:

| Rule | What happens to it after the move |
|---|---|
| Monotonic metadata versions ([9.3](#93-protection-against-attacks-on-updates)) | Not affected. Changing an attribute changes the hash of the description file, which means it requires a new metadata version with the full signature threshold |
| Release type and `min_supported_version` only from a `*-priority` role ([9.2](#92-trust-model-tuf), [9.6](#96-channels-thresholds-and-release-types)) | Not affected. The type is determined by the directory, the description file is in the same directory, and a role cannot list a file in someone else's |
| `min_secure_version` | Before choosing a release, the updater obtains and verifies the description file of the newest release in each directory it follows, and stores the highest value seen, as before |
| Compatibility before installation | The checks below are performed on the description file. A source cannot substitute it: the hash is signed |

Mandatory rules, without which the move would weaken the protection:

1. A release whose description file has not been obtained or has failed the hash and size check is not installed and takes no part in any decision. It is not treated as a release "without restrictions".
2. A source that serves the metadata but not the description file is considered behind or faulty, and the updater moves on to another source ([9.5](#95-distribution)). This is the same case as concealment of the release file itself.
3. Mirrors keep the description file together with the release. A set for offline installation ([9.12a](#912a-standard-update-and-emergency-offline-installation)) is not accepted without it.
4. The size of the description file is limited. **[ASSUMPTION]**: 4 KiB.

Content of the release description file:

```text
requires {
  platform        : os, arch, minimum version of the system library
  from_versions   : range of versions from which a direct transition is allowed
  db_schema       : { reads: [min, max], writes: N }
  config_schema   : { reads: [min, max] }
  protocol        : supported major versions of the protocol
  adapter_api     : range of adapter API versions
  min_secure_version : version
  rollout_percent : 0..100
}
release {
  type                  : REGULAR | MANDATORY | CRITICAL
  min_supported_version : version. Taken into account only for files in the directory of a *-priority role
  enforce_after         : date after which versions below min_supported_version are not supported
  install_conditions    : { needs_restart_game: bool, needs_boot_update: bool, downtime_estimate: seconds }
  notes_hash            : hash of the release notes text
}
```

Before installing, the updater checks locally:

1. The platform is suitable.
2. The current version is in `from_versions`. Otherwise an intermediate release is needed, and the updater finds it.
3. The current database and configuration schema is in the readable range.
4. All installed adapters support the new `adapter_api`. Otherwise the installation is postponed and the operator receives a list of incompatible adapters.
5. A trial migration on a copy of the database and configuration succeeds.
6. There is enough free space for two versions and a copy of the database.

If any check fails, the installation does not begin. This applies to releases of all types: MANDATORY and CRITICAL go through the same six checks and the same installation procedure (U-J). All `requires` and `release` attributes are part of the signed targets metadata.

## 9.9 Separate updating of components

| Component | Who updates it | Notes |
|---|---|---|
| **Node and Hub (`crustd`)** | Its own updater under the operator's policy | Atomic installation and rollback ([9.10](#910-atomic-installation-and-recovery-after-a-failure)). A Hub without a game server has no condition on players but has a maintenance window |
| **SDK embedded in a game** | Not updated while running and does not update itself. Updated together with the game by its developer | The repository metadata lists SDK versions and `min_secure_version`. The node and the client show a warning if the embedded SDK is below that version. Code is never loaded at run time |
| **Adapters** | The updater of the node or launcher under the same policy | Each adapter publisher has its own repository with its own RepoID. An adapter is bound to its publisher's RepoID at the moment of installation. `adapter_api` compatibility is checked before the node is updated |
| **Client components** (the Client SDK in a launcher, a separate client helper) | The launcher's updater or their own, with the user's consent | Not updated while a game is running. A backup of the key store is made before it is migrated |

**Docker.** **Change in revision 2.2, for slice V4.** An image contains one version of the node. There is no automatic installation inside a container in the MVP.

- A node in a container checks the update metadata and tells the owner about a release. The owner changes the image. The policies `auto` and `window` work as `notify` in a container, and the setup wizard says so directly.
- The image hash is part of the signed release attributes. The image is also distributed as a file through Hubs and mirrors, so as not to depend on a single image registry. A command on the host verifies the file against the metadata and loads it.
- The launch program performs data migration, the trial period and data rollback when the new image starts, under [9.10](#910-atomic-installation-and-recovery-after-a-failure) and [9.11](#911-migration-of-local-databases-rollback-and-preservation-of-new-records). To roll back the program, the owner returns to the previous image.
- The container is not given access to Docker control.
- The data volume must be on a local disk ([17.1](17-rationale.md#171-chosen-technologies)).

**`.deb` and `.rpm` packages (P5).** The package manager updates the files. The node's own updater switches to `notify` mode, so that two parties are not responsible for the same files.

Updates of the game, game assets and mods are not part of the system.

## 9.10 Atomic installation and recovery after a failure

**Layout.**

```text
<root>/releases/<version>/         immutable version directories
<root>/state/active.0, active.1    two state records: number, version, data generation, checksum
<root>/state/update.journal        installation journal
<root>/data/<generation>/          database and configuration. The copy for migration is created as a new generation
<root>/state/changes.journal       change journal of the trial period (9.11)
<root>/boot/                       launch program and emergency recovery tool (9.11a)
<root>/keys/                       keys. The updater does not change them
```

The process is started through a small launch program. It reads `state/active` and the journal and starts the right version. The launch program holds an exclusive lock on the data directory: at most one process works with the data at a time. An ordinary update does not replace the launch program itself ([9.11a](#911a-updating-the-updater-the-launch-program-and-emergency-recovery)).

**Atomicity.** **Change in revision 2.2, for slice V4.** Revision 2.1 relied on the atomic replacement of a single file and assumed that Windows has a call with the same property. According to `tech/04-updates.md`, 7.1, the Windows documentation does not promise this. The switch therefore does not depend on replacing a file.

The state is stored in two permanent records, `active.0` and `active.1`. Each contains a sequence number, a version, a data generation and a checksum. A new state is written to whichever of the two records is not current, and is flushed to disk. If both are intact, that is the record with the lower number. If one is damaged, the write goes to the damaged one: the only intact record is never overwritten. If both are damaged, the node does not start and does not choose a state itself: `crust-recover` is required ([9.11a](#911a-updating-the-updater-the-launch-program-and-emergency-recovery)). At startup, the intact record with the highest number is used. An interrupted write damages only the copy that was not yet in effect. A record contains both the version and the data generation, so a state of "new version on old data" does not exist. From here on, `state/active` means the current one of the two records. **[ASSUMPTION]**: behavior on the target file systems is checked by fault injection.

**State journal.** Each transition is first written to the journal and flushed to disk, then performed.

```text
IDLE -> DOWNLOADING -> VERIFIED -> STAGED -> QUIESCING -> STOPPED -> MIGRATING -> SWITCHED -> PROBATION -> COMMITTED
                                                 |           |           |            |           |
                                                 v           v           v            v           v
                                              ROLLED_BACK <--+-----------+------------+-----------+
```

**Switchover sequence.** **Correction in revision 2.1.** In revision 2 the copy of the data was made while the node was running, and records written between the creation of the copy and the switchover were lost. Now nothing can be written between the snapshot and the switchover.

| Step | State | What happens | Can data be written |
|---|---|---|---|
| 1 | `STAGED` | The new version has been unpacked and verified. A trial migration on a temporary copy has passed ([9.8](#98-compatibility-check-before-installation), check 5). The temporary copy has been deleted | Yes, the node is running |
| 2 | `QUIESCING` | The node stops accepting new sign-ins and administrator commands, answering "update in progress, try again later". It completes transactions already begun. It flushes the database to disk and writes a consistency mark | Only completion of what has begun |
| 3 | `STOPPED` | The node process has ended. The launch program holds the lock on the data directory | **No** |
| 4 | `MIGRATING` | A new data generation `data/<g+1>` is created as a copy of `data/<g>` by means of the database itself (`VACUUM INTO`), not by copying the file. This is followed by an integrity check of the copy and an explicit flush to disk. The migration is performed on `data/<g+1>`. Generation `data/<g>` is not changed and serves as the snapshot | **No** |
| 5 | `SWITCHED` | A single write of the state `(new version, g+1)` to the inactive one of the two records | **No** |
| 6 | `PROBATION` | The new version is running on `data/<g+1>`. The change journal is on ([9.11](#911-migration-of-local-databases-rollback-and-preservation-of-new-records)) | Yes |
| 7 | `COMMITTED` | The trial period has been passed. The change journal is closed. `data/<g>` is kept until the next update | Yes |

The snapshot is consistent because no process is writing to the data at the moment of copying. The version and the data are switched by a single write. The cost of the decision: the node is unavailable during steps 3–5. **[ASSUMPTION]**: seconds for a game server's database. By default an update is performed without players (U-G), so the downtime does not affect game sessions. The downtime estimate is part of the signed release attributes (`downtime_estimate`) and is shown to the operator.

Alternative considered: migration while the node is running, logging the changes and transferring them to the new schema. Rejected as unjustified complexity: it is needed only for updates without downtime, and the requirements do not include that.

**Recovery after an interruption at any step.**

| State at startup after a failure | Action of the launch program |
|---|---|
| `DOWNLOADING` | Start the previous version. The download resumes later |
| `VERIFIED`, `STAGED` | Start the previous version. The installation is repeated according to the policy |
| `QUIESCING`, `STOPPED` | The data has not changed. Start the previous version on `data/<g>`. The installation is repeated according to the policy |
| `MIGRATING` | `state/active` still points to the previous pair. The unfinished `data/<g+1>` is deleted. Start the previous version on `data/<g>` |
| `SWITCHED` | The new version has not been confirmed yet. The new version is started in `PROBATION` mode |
| `PROBATION` | The attempt counter is increased. If the threshold is exceeded, a rollback is performed ([9.11](#911-migration-of-local-databases-rollback-and-preservation-of-new-records)) |
| `COMMITTED`, `ROLLED_BACK`, `IDLE` | Normal start |
| The journal cannot be read, or no version starts | Emergency recovery ([9.11a](#911a-updating-the-updater-the-launch-program-and-emergency-recovery)) |

**Trial period.** After the switchover, the new version must start, open the database, respond at the endpoint, pass a local test sign-in and, if update sources are available, obtain and verify the current metadata. The last check concerns updating the updater itself: a version that is unable to update further is not confirmed. **[ASSUMPTION]**: three start attempts and 10 minutes. On failure, a rollback is performed, the version is marked as unfit for this node and is not installed automatically again.

**Rollback and protection against old versions.** Automatic rollback returns only to the immediately preceding installed version. If that version is below `min_secure_version`, the node still rolls back, because a stopped node is worse, and shows the operator a warning. Installing an arbitrary old version is possible only manually with an explicit flag.

## 9.11 Migration of local databases, rollback and preservation of new records

**[DECISION]** The rule "expand, then contract".

1. Release `N` makes only additive changes to the schema, with which release `N−1` continues to work.
2. Removing and renaming the old parts is done in release `N+1`, when a rollback to `N−1` is no longer possible.
3. Consequence: a rollback from `N` to `N−1` does not require returning to old data.

**Rollback that preserves new records.** Records created by the new version during the trial period (sign-ins, account links, bans) must not be lost. There are two paths.

| Path | When | Action | What happens to new records |
|---|---|---|---|
| Main | Always first | `state/active = (previous version, g+1)`. The previous version starts on the **new** data generation. Under rule 1 it can work with it | Preserved, because the data has not changed |
| Fallback | The previous version could not open `data/<g+1>`. This is a violation of rule 1 and an error in the release | `state/active = (previous version, g)`. Then the change journal is replayed on `data/<g>` | Preserved from the journal |

**Change journal of the trial period.** From the transition to `PROBATION` until `COMMITTED`, the node additionally writes every change to critical tables to the file `state/changes.journal`: `accounts`, `links`, `bans`, `ban_shadows`, `audit` ([6.5](06-players.md#65-identity-mapping-the-model)) and the node's own highest `ts` values. The journal format is defined by the specification and does not depend on the schema version: one logical operation per entry, with an operation identifier. An entry is flushed to disk before the operation is confirmed. Replay is idempotent. Non-critical data (catalog cache, statistics) is not in the journal and is restored from the network after the fallback path.

The journal is small: it is kept only during the trial period and only for infrequent operations.

**Check in CI.** Both paths are run automatically for every release: install `N−1`, write data, update to `N`, write links and bans, then (a) the main rollback and a check of all data, (b) artificially broken compatibility, the fallback rollback, replay of the journal and a check of all data. A release that has not passed the check is not signed.

**Keys.** Key files are not migrated in place. A change to the key storage format is made by adding a new file and keeping the old one until the next release.

**Configuration.** Has a schema number and is part of the data generation. The new version is written in the new generation, and the old one stays in the previous generation.

## 9.11a Updating the updater, the launch program, and emergency recovery

**Updating the updater itself.** The updater is part of the version directory. The transition from `N` to `N+1` is performed by the updater of version `N` (download, verification, preparation) and the launch program (switchover). The new updater starts working together with version `N+1` and goes through the same trial period, including the check that it can obtain and verify metadata. A rollback also brings back the previous updater. There is no separate procedure and no separate risk.

**Updating the launch program.** The launch program and the emergency recovery tool form a separate component, `boot`, with its own version and its own entry in the metadata.

| Rule | Reason |
|---|---|
| The `boot` component is updated rarely and never in one operation with an update of the node. A release that needs a new `boot` declares this with the attribute `needs_boot_update`, and `boot` is first updated separately | Only one of the two parts changes at a time, and the other is proven |
| The new launch program must read a state journal in the previous format. The journal format changes only by addition | An interrupted update of the node must complete with any launch program |
| Before replacement, the new launch program runs a self-check on the node's current state without changing data | An error is detected before the replacement |
| The replacement is performed with the node stopped (the same steps `QUIESCING` and `STOPPED`). The previous file is saved as `boot.prev`. The new one is put in place by atomic file replacement | At any moment there is an intact launch program on the disk |
| The operating system service is configured to run `boot.prev` if a start fails | A failed replacement is corrected without the operator |
| Updating `boot` is subject to the same signature checks and the same operator policy | There is no separate path of trust |

**[ASSUMPTION]**: replacing the service's executable file and starting a backup program on failure are achievable on all target operating systems. According to `tech/04-updates.md`, 7.1 and 7.2, the documentation does not confirm this for Windows: file replacement is not declared atomic, and the service's failure action is triggered only when the service ends without a normal stop status. On Windows, therefore, the launch program must end specifically as a failure when an error occurs, and this is checked separately. Verified by fault injection on each platform (test R3-11). On a platform where this is not confirmed, the `boot` component is updated only manually, by the installer.

**Emergency recovery.** A separate procedure for cases the automation could not handle: the launch program cannot start any version, the state journal is damaged, the database does not open. The operator performs it with the command `crust-recover` from the `boot` component or from installation media.

1. The `keys/` directory is never changed. A copy of `state/` is made before any action.
2. Each `releases/<version>` directory is checked by hashes against the locally stored signed metadata. Damaged versions are marked.
3. Each data generation is checked for integrity.
4. The tool offers "version and data generation" pairs that are compatible by `db_schema`, starting with the newest intact one. The operator confirms the choice.
5. If there is a change journal, it is replayed.
6. If there is no intact version, an offline installation from a set of files is performed ([9.12a](#912a-standard-update-and-emergency-offline-installation)).
7. If there is no intact data generation, the node starts with an empty database. The identity is taken from `keys/` or recovered from the phrase ([3.4a](03-records-and-identity.md#34a-serverid-recovery-what-exactly-is-needed)). Accounts and bans are restored only from the owner's backup. The tool says so directly.
8. A report of what was done is produced.

Emergency recovery does not contact the network and does not depend on the availability of update sources.

## 9.12 Expired metadata and long unavailability

| Situation | Behavior |
|---|---|
| All sources are unavailable | The node works. The check is repeated at increasing intervals. The operator is shown how long updates have been unavailable |
| The timestamp or snapshot has expired | The node works. Automatic installation is impossible. The operator is shown the state "freshness not confirmed" |
| Targets or root have expired | The same |
| The operator wants to install a known release with expired metadata | Impossible by standard update. Only emergency offline installation ([9.12a](#912a-standard-update-and-emergency-offline-installation)) |
| Installing a new node from an archive after the metadata has expired | Emergency offline installation ([9.12a](#912a-standard-update-and-emergency-offline-installation)) |

Property U-E: in none of these situations does the node stop, disable functions or change the behavior of the network.

## 9.12a Standard update and emergency offline installation

These are two different procedures. They are not mixed, and no policy parameter turns one into the other.

| | Standard TUF update | Emergency offline installation |
|---|---|---|
| Who starts it | The updater according to the policy, or the operator with the update command | Only the operator, locally, with a separate command `crustd install-offline <set of files>`, with system administrator rights |
| Source | Hubs, mirrors, a local directory | Only a local set of files |
| Expired metadata | Always rejected. There are no exceptions and no flags | Expiry of timestamp, snapshot and targets is not taken into account. The operator receives a warning that a newer release may exist |
| Root chain | Verified | Verified from the locally trusted root to the root from the set |
| Targets signature thresholds, hashes, sizes | Verified | Verified in full |
| Protection against rollback | Monotonic metadata versions and `min_secure_version` | A version no lower than the installed one. A version below `min_secure_version` requires a separate explicit confirmation |
| The checks in [9.8](#98-compatibility-check-before-installation) and the procedure in [9.10](#910-atomic-installation-and-recovery-after-a-failure)–[9.11](#911-migration-of-local-databases-rollback-and-preservation-of-new-records) | Performed | Performed |
| Automatic start | Yes, according to the policy | Impossible. The updater does not call this procedure |
| Entry in the node's audit log | Yes | Yes, with the mark "offline, freshness not confirmed" |

Emergency offline installation exists so that the network can still be installed even after metadata is no longer issued (scenario B in [9.14](#914-issuing-new-releases-without-the-official-infrastructure)). It does not weaken the standard update: a malicious source cannot make a node accept expired metadata, because that takes a person with local administrator access.

## 9.13 Compromise and loss of keys

| Situation | Action | Result |
|---|---|---|
| One team member has lost a key | The others issue a new version of root without that key and with a new one | Clients follow the root chain automatically |
| One key is compromised | The same, urgently | One key is not enough. A forged release is rejected |
| An online key is compromised | Root assigns new timestamp and snapshot keys | The attacker could only delay updates |
| The build system's key is compromised | Revocation of the nightly delegation | Only nodes on nightly are affected |
| At least a threshold of keys is compromised | There is no automatic recovery. A new root; each operator switches manually | **Cannot be removed.** The probability is reduced by the threshold, hardware keys and distribution of the keys |
| So many keys are lost that the threshold cannot be reached | The same | Nodes work on the installed version |

## 9.14 Issuing new releases without the official infrastructure

Two scenarios with different answers.

**Scenario A. The official infrastructure is off, the team and its keys are available.**

The website, CDN, update servers, build system and code hosting are off. The team members and their keys are in place. The team must issue a new official release. This is possible because no authority is tied to infrastructure.

| Step | What is done | What has been prepared for it in advance |
|---|---|---|
| 1 | Each signer builds the release on their own computer from their own copy of the source code and obtains the same hash | Reproducible build. Copies of the repository with team members |
| 2 | The signers sign the targets metadata of the required role with their keys. The signatures are collected by any means of transferring files | The release tool `crust-release` works without the network and without the official build system |
| 3 | Two team members sign the snapshot and timestamp | The keys of these roles are with people, not only on servers ([9.2](#92-trust-model-tuf)) |
| 4 | The tool assembles a set: metadata and files | — |
| 5 | The set is passed to any independent Hub with the `mirror` capability by a `mirror/offer` request, or to any static mirror by copying files | [9.5a](#95a-distributing-fresh-metadata-without-transferring-authority). The Hub operator's permission and authentication are not needed |
| 6 | The Hub verifies the set as a TUF client and begins to serve it. Other Hubs receive it from their neighbors | [9.5a](#95a-distributing-fresh-metadata-without-transferring-authority) |
| 7 | Nodes install the release by standard update | A fresh timestamp has been signed, so automatic installation works |

While the scenario lasts, the team signs the timestamp at the required intervals in the same way. The signer sets the validity of metadata, so for the duration of the outage it can be extended by an ordinary release of metadata.

Verified by test U-11. Limitation: if no Hub or mirror is available to the team through any channel, there is nobody to pass the release to. This is the same unavoidable case as having no network.

**Scenario B. The original team has ceased its activity completely.**

| What | Answer |
|---|---|
| Installed components | Work with no time limit and without loss of functions (U-E) |
| Previously issued releases | Distributed by Hubs and mirrors with no time limit. The targets signatures remain verifiable |
| Freshness of metadata | The timestamp expires within 7 days of the last signature. Standard automatic installation stops |
| Installing a previously issued release on a new node | Emergency offline installation ([9.12a](#912a-standard-update-and-emergency-offline-installation)) |
| A new official release | **Impossible** without a threshold of the team's keys. This is a consequence of properties U-C and U-I: if someone else could issue a release, so could an attacker |
| Extension of freshness by someone else | Impossible. Hubs and mirrors have no keys ([9.5a](#95a-distributing-fresh-metadata-without-transferring-authority)) |

Verified by test U-12.

**What remains possible in scenario B.** An independent continuation, which is not an official release:

1. Another group creates its own repository with a new root and a new RepoID.
2. It publishes the RepoID and explains the origin of the code.
3. Hub operators, list publishers and other participants can sign a statement that they consider this RepoID a continuation. The statements are distributed as ordinary records.
4. Each operator sees how many keys from their trust set have supported the new RepoID and **personally and manually** changes `repo_id` in the policy.

There is no automatic transition, and there must not be one. Several competing continuations are possible. A node that has not changed its `repo_id` rejects such releases.

**What the team does in advance.** The keys are distributed among team members without shared access. The root threshold makes it possible to replace any member who has left, as long as the threshold can be reached. The procedure for replacing a team member and transferring their key is described in the key ceremony document (P0). The source code, the specification and the materials for a reproducible build are mirrored by network participants.

## 9.15 Mandatory update scenarios

Each scenario is checked on a test bench with real processes and is part of the gate of slice V4.

| No. | Scenario | Expected result | Success condition | Limitation |
|---|---|---|---|---|
| U-1 | The official update server is off | Nodes get metadata and files from Hubs and independent mirrors | The update is installed without a single request to the official server | At least one source that managed to obtain the release is needed |
| U-2 | An update is obtained from an independent Hub | Signature and hash checks pass, the installation is performed | The result matches bit for bit the one obtained from another source | — |
| U-3 | A malicious Hub serves a modified build | Hash mismatch. The file is rejected, the source is marked, the download is repeated from another | The modified file is never executed. The update completes through an honest source | If all sources are malicious, the update is not installed and the node works on the previous version |
| U-4 | One signing key is compromised | A release with one signature is rejected. After a new version of root, the key is excluded | The forged release is not installed on any node. The next genuine release is installed | The number of compromised keys is below the threshold |
| U-5 | An update has made the process crash | The attempt counter is exhausted, a rollback is performed, the version is marked unfit | The node works on the previous version. Data written before and during the attempts is available | Errors that appear after the trial period are not caught automatically |
| U-6 | Power failure during installation | After power is restored, the launch program reads the journal and chooses the version according to the table in [9.10](#910-atomic-installation-and-recovery-after-a-failure) | Verified by fault injection at every journal transition. The node starts in all cases. There is no data loss | Depends on flushing to disk working correctly in the OS and on the medium |
| U-7 | Different Hub versions work in the network at the same time | Hubs of versions N and N−1 synchronize. A staged rollout updates part of the nodes | The main integration test passes on a mixed network | Version N−2 is not supported |
| U-8 | All sources are unavailable for a long time | Nodes work without change | All other tests pass with the sources unavailable. A year is simulated by speeding up the clock | No updates arrive |
| U-9 | Update metadata has expired | The standard update, automatic and manual, rejects expired metadata. The node works. Emergency offline installation of a known release is possible ([9.12a](#912a-standard-update-and-emergency-offline-installation)) | The node does not stop. The standard update command is rejected with any flags. Offline installation is performed with full signature verification and an audit entry | Freshness is not confirmed |
| U-10 | Independent continuation after the team has ceased its activity | A new repository with a new root is accepted by the operator manually | A node switched to the new RepoID accepts the new group's release. A node that has not been switched rejects it | Each operator switches manually. There may be no single continuation. Such a release is not official |
| U-11 | **Scenario A.** The official infrastructure is off, the team and keys are available | The team builds and signs a new release on its own computers and passes the set to an independent Hub by a `mirror/offer` request. The release spreads across Hubs and is installed by standard automatic update | There is not a single request to official addresses during the whole test. A release of type REGULAR and a release of type CRITICAL are installed on nodes in the `auto-delayed` mode. A Hub that received a set with a missing signature rejects it | At least one Hub or mirror available to the team is needed |
| U-12 | **Scenario B.** The team has ceased its activity completely | Nodes work. A previously issued release is served by Hubs. After the timestamp expires, the standard update stops. A new node is set up by offline installation | A year is simulated by speeding up the clock: all network functions work. An attempt to issue a release with fewer keys than the threshold is rejected by all nodes. A Hub's attempt to serve a modified or extended timestamp is rejected. Offline installation of the last release on a new node succeeds | There are no new official releases |

---

Previous: [8. Multi-Hub](08-multi-hub.md) · [Plan index](README.md) · Next: [10. Reputation, trust lists and moderation (stage P8)](10-reputation.md)
