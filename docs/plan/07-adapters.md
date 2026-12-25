# 7. Universal Multiplayer Adapter

## 7.1 Integration levels and their guarantees

| | **L0, sidecar** | **L1, token** | **L2, native SDK** |
|---|---|---|---|
| What the owner does | Runs the node next to the server and chooses a polling module | Adds a plugin that checks the token through the local API | Embeds the library in the server and the client |
| Discovery, metadata, status | Yes | Yes | Yes |
| Server identity | Yes, for the node endpoint | Yes | Yes |
| Link between the game connection and the server's identity | **No.** The game channel is protected only by the engine's own means | Through the engine's trust data in the signed `ConnectInfo`, if the engine can verify the server | Yes, cryptographically |
| Player authentication | **No** | Yes, at the node endpoint. A bearer token is passed to the game | Yes, in the game session itself |
| Protection against replay of a sign-in | Not applicable | Yes | Yes |
| Protection against use of a stolen token or proof by another person | Not applicable | **No** ([11.6](11-protocols-and-data.md#116-one-time-sign-in-token-l1)). The risk is lower if the engine's game channel is encrypted | Yes, channel binding |
| Identity Mapping and bans | No. The server uses its own means | Yes | Yes |
| Compatibility check | By a descriptor filled in manually by the owner | By a descriptor from the adapter | By a descriptor from the SDK |
| Protected mode | Yes | Yes | Yes |
| NAT hole punching from the game socket | No | No | Yes |
| Adapter code in the game process | No | A small plugin | A library |
| What a malicious adapter can do | False status | False status, a false token check result for its own game | Everything the game process can |

The client shows the server's integration level. An L0 server cannot require attestation and does not receive an IPID: this is not concealed.

## 7.2 Coexistence with existing systems

The node does not intercept or replace anything. A server can be in the engine's own catalog, in third-party lists and in Crustline at the same time. The engine's own accounts are connected as the namespace `engine:<adapter>` ([6.5](06-players.md#65-identity-mapping-the-model)), so existing accounts and bans are kept.

## 7.3 Compatibility descriptor

**[DECISION]** A match on a single tag is no longer considered compatibility. The server publishes a structured descriptor, the client has its own, and all mandatory fields are compared.

```text
CompatDescriptor {
  game_id         : text, up to 64 bytes in UTF-8   game identifier in the publisher's namespace.
                                         Compared byte by byte, without case folding or normalization.
                                         In network records it is carried in the tag field (11.2), not in the body
  engine_id       : text                 identifier of the multiplayer engine
  mp_protocol     : { name: text, version: u32 | [min, max] }
  game_build      : [text]               acceptable game builds: exact identifiers or a range
  client_required : { component: text, min_version: semver, max_version?: semver }
  caps_required   : [text]               capabilities the client must support
  adapter         : { id: text, api: u32, min_version: semver, publisher: key }
}
```

**Algorithm.** The result has three values.

| Field | `compatible` if | `incompatible` if | `unknown` if |
|---|---|---|---|
| `game_id` | Equal | Not equal | One of the sides lacks the field |
| `engine_id` | Equal | Not equal | Missing |
| `mp_protocol` | Names are equal, the client's version is within the server's range | Names are not equal, or the version is out of range | Missing |
| `game_build` | The client's build is in the list | Not in the list | The client does not know its build, or the list is empty |
| `client_required` | The version of the client component is within the range | Out of range, or the component is not installed | Missing |
| `caps_required` | The client supports all of them | Does not support at least one | — |
| `adapter` | The client has an adapter with this `id` from this publisher installed, and the version and `api` match | An adapter with a different `api` version or from a different publisher | The adapter is not installed |

Outcome:

- `incompatible` if at least one field is incompatible. The reason is shown to the user.
- otherwise `unknown` if at least one field is unknown.
- otherwise `compatible`.

**Rules.**

1. **`unknown` is not `compatible`.** There is no automatic connection. The client shows the server separately, with a mark and a list of the unchecked fields. Connecting is possible only by an explicit action of the user.
2. An adapter's own comparison function can only make the result stricter: turn `compatible` into `incompatible` or `unknown`. It cannot relax the result.
3. The server's descriptor arrives in a signed announcement and is confirmed by a direct query to the server before connecting.
4. An L0 server without a completed descriptor always gives `unknown`.

## 7.4 No automatic loading of adapter code

**[DECISION]** Information from a Hub never leads to code being downloaded or run.

- A server's record contains only the adapter's identifier and its publisher's key. Records contain no download links, and if any appear in extensions, the client ignores them.
- An adapter is installed only by an explicit action of the user or by the launcher's distribution.
- An adapter is verified against its publisher's update metadata ([9.9](09-updates.md#99-separate-updating-of-components)). The publisher must be in the user's trust set.
- If the required adapter is not installed, the compatibility result is `unknown`, and the client reports which adapter is needed and who publishes it. The user decides.

## 7.5 Local adapter API on the server

Transport: three equal options with the same HTTP and JSON. **Change in revision 2.2, for slice V3:** in revision 2.1 loopback was a fallback, but the HTTP clients of many scripting environments and engines can use only ordinary TCP, and for them it would have been the only option (`tech/01-language-sdk.md`, 5.3; the assumption is checked at V5).

| Transport | Rules |
|---|---|
| Unix socket | Permissions only for the service user |
| Windows named pipe | The access list is set explicitly. The default permissions are too broad |
| Loopback | Off until the owner adds an adapter that needs it. Only `127.0.0.1` or `::1`. Always: a token, a check of the `Host` header, rejection of requests with an `Origin` header |

Format: HTTP and JSON. Protection is described in [13.3](13-threat-model.md#133-threats-added-in-the-second-revision), T-31.

| Method | Purpose | Token right |
|---|---|---|
| `PUT /local/v1/status` | State: players, capacity, phase, extensions | `status` |
| `PUT /local/v1/compat` | Compatibility descriptor | `status` |
| `POST /local/v1/token/verify` | Verify and spend a one-time token. Response: IPID, bans, confirmed namespaces, role hints | `auth` |
| `POST /local/v1/session/end` | The player has left | `auth` |
| `POST /local/v1/identity/confirm` | The adapter confirms an identifier from the namespace `engine:<adapter>` | `auth` |
| `POST /local/v1/merge/resolve` | The game's answer to a request to merge accounts | `auth` |
| `GET /local/v1/events` | A queue of events collected by the adapter: ban, revocation, address change, update ready | `events` |
| `GET /local/v1/info` | ServerID, mode, publication state, diagnostics | `status` |

Each adapter gets its own token with a list of rights. No method returns keys.

## 7.6 SDK

The `libcrustline` core has a C ABI. Bindings for other languages are built on top of it. **[DECISION]**: the language of the reference implementation is Rust. Reasoning: memory safety in code that parses untrusted input, and a C ABI that can be embedded in any engine. The specification does not depend on the language.

**Minimal SDK (MVP):** the server part for L1 and L2, the client part, and a C binding. The other bindings come at stage P5.

Server part:

```text
crust_node_attach(config)                        attach to a running crustd. In the MVP a node does not run inside the game process
crust_set_status(status)
crust_set_compat(descriptor)
crust_auth_begin(conn, client_hello)             -> challenge
crust_auth_finish(conn, proof, channel_binding)  -> PlayerContext { ipid, bans, namespaces, role_hints } | rejection
crust_token_verify(token, peer_addr)             for L1
crust_session_end(conn)
crust_poll_event()                               the game itself collects events from the queue
```

Client part:

```text
crust_client_open(profile_dir)                   address book. The player's key is with the launcher or the helper
crust_discover(query)                            -> a stream of verified and merged records
crust_resolve(server_id | invite_uri)            -> ServerView from Hubs and a direct query
crust_check_compat(server, local_descriptor)     -> compatible | incompatible(reasons) | unknown(fields)
crust_join_begin(server)                         -> the server's requirements
crust_join_finish(server, credentials)           -> ConnectInfo { endpoints, engine trust data, token, validity period }
crust_auth_proof(challenge, channel_binding)     for L2: passes the transcript to the helper and returns the signature
crust_identity_*                                 only for the launcher or the sign-in helper: phrase, transfer to a device, links on a server.
                                                 These calls are not available in the game process
```

**Differences in the implementation (slice V5).** The [guide for developers](../sdk.md) describes what exists.

| Plan | Implementation | Reason |
|---|---|---|
| `crust_set_compat`, `PUT compat` | A field `compat` of the status | The status is repeated all the time, so a restarted node learns both at once |
| `crust_discover`, `crust_resolve`, `crust_check_compat`, `crust_join_*` in the library | The client does this and then starts the game: `crustline launch` | Verifying records needs all of the client. The library stays small and has no code that needs updates when the protocol changes. A server browser inside the game can be added later |
| `conn` in `crust_auth_*` | The binding of the connection | The library knows nothing about the connections of the game |
| Unix socket and named pipe | Only loopback with a token | Every engine can use it. The other two can be added without a change of the interface |
| `identity/confirm`, `merge/resolve`, namespaces, role hints | Not included | They belong to identity mapping, which does not exist yet |
| An adapter's own comparison function ([7.3](#73-compatibility-descriptor), rule 2) | Not included, so nothing can relax the result | No adapter needs one yet |
| Adapters and the library with their own update repository (R3-10) | Not included | An embedded library is updated together with its game |
| The library is called `libcrustline` | `libcrustline_sdk` | On Windows, the client is `crustline.exe`, and both would claim the same names for debugging files |

**Rules of revision 2.2 (`tech/01-language-sdk.md`, 5.4 and 5.5).**

| Rule | Reason | Due |
|---|---|---|
| **The player's key does not enter the game process.** It is held by the launcher or a separate helper. For L2 the game passes the helper the sign-in transcript with the channel binding and receives a signature. The helper shows which server is requesting the sign-in and signs only sign-in transcripts | Otherwise every game with the SDK, and every mod inside it, would obtain the player's identity on all servers | V3 |
| **The game collects events** by calling `crust_poll_event()`. There are no callbacks from the library's threads | A call from a foreign thread is dangerous for engines with a main thread | V5 |
| **A node inside the game process is not part of the MVP** | Server keys must not be in the game process ([2.6](02-architecture.md#26-components-and-responsibilities)), and updating the node must not depend on updating the game ([9.9](09-updates.md#99-separate-updating-of-components)) | V5 |
| Opaque pointers, complex data as JSON bytes, functions are only ever added, the ABI version is available through a call | A new field does not break the ABI, and a game with an earlier library keeps working | V5 |
| No internal error of the library terminates the game process: it is caught at the boundary and returned as an error code | The library runs in someone else's process | V5 |
| The library exports only `crust_*` symbols, does not install signal handlers and does not configure global logging | No conflicts with the engine's libraries | V5 |

## 7.7 Permissions and capability negotiation

The universal layer tells the game the IPID, the confirmed identifier namespaces and role hints. The server decides what the player may do. The server stores roles by IPID.

Capabilities are strings with a version. Each side announces those it supports and those it requires. The intersection is used. If one side does not support a capability the other requires, no connection is established and a clear reason is given.

---

Previous: [6. Player identity, identifier mapping and bans](06-players.md) · [Plan index](README.md) · Next: [8. Multi-Hub](08-multi-hub.md)
