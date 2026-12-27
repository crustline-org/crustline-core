# CRUST-5: Node endpoint, sign-in

| | |
|---|---|
| **Status** | Draft 1. Any part may change until the proof of concept is complete |
| **Covers** | The connection to a node, the proof of the node's identity, the sign-in of a player |
| **Does not cover yet** | Direct queries, ping, HTTP/3, bans |
| **Depends on** | [CRUST-1](crust-1-records.md) and [CRUST-2](crust-2-identity.md), including their notation |
| **Test vectors** | [`vectors/join.json`](vectors/README.md#joinjson) |

A player connects directly to the node of a game server. No certificate authority and no Hub takes part. The node proves with its working key that the certificate of this connection is its own. Then the player signs the same values with a key that only this server sees.

```mermaid
sequenceDiagram
    participant P as Player
    participant N as Node
    P->>N: TLS 1.3 handshake
    N-->>P: self-signed certificate
    P->>N: begin: client nonce
    N-->>P: server nonce, expiry, identity records, node's signature
    Note over P: Verify the records and the signature<br/>against the certificate of this connection
    P->>N: finish: server nonce, player key, player's signature
    N-->>P: accepted
```

## 1. Connection

- The node listens on TCP. The connection uses TLS 1.3 and HTTP/2, negotiated by ALPN as `h2`. A client MUST refuse older versions of TLS.
- The certificate MAY be self-signed. Names, dates and issuer in it have no meaning, and a client MUST NOT refuse a connection because of them.
- The client MUST still verify the TLS handshake itself, including the signature in `CertificateVerify`. It shows that the other end possesses the key of the certificate. Without it, anyone could present a copy of the node's certificate.
- The client MUST take the certificate from the connection on which it sends the requests, and MUST send `begin` and `finish` on that same connection. The proof does not cover any other connection.
- The client MUST NOT send early data (0-RTT).

The **channel** of a connection identifies the key of its certificate:

```text
channel = SHA-256(SubjectPublicKeyInfo)
```

The input is the complete DER encoding of the field `subjectPublicKeyInfo` ([RFC 5280, section 4.1](https://www.rfc-editor.org/rfc/rfc5280#section-4.1)), including its tag and length, exactly as it appears in the certificate. It is not decoded and encoded again, because that can change the bytes. If there are several certificates, the first one counts, which is the one of the node.

Each side takes the channel from its own end of the connection. It is never sent.

## 2. Requests

Both requests are `POST` with the content type `application/cbor`. Bodies follow the CBOR profile of CRUST-1, section 2. The host name in the request has no meaning.

```cddl
begin-request = [
  client_nonce  : bytes .size 32,
]

begin-answer = {
  0 => bytes .size 32,       ; server_nonce
  1 => uint,                 ; expires, Unix milliseconds
  2 => [* bytes],            ; identity: records of the node, each in the wire form of CRUST-1
  3 => bytes .size 64,       ; node_signature
  ? 4 => { * uint => any },  ; compat: which games fit the server
  * uint => any              ; unknown fields, keys 5 and above
}

finish-request = [
  server_nonce     : bytes .size 32,
  player           : bytes .size 32,    ; public key of the player
  player_signature : bytes .size 64,
  ? nickname       : text,              ; what the player wants to be called
]

finish-answer = {
  0 => bool,                 ; is_new: the player signs in here for the first time
  1 => [* bytes .size 32],   ; present: players in the test room
  2 => text,                 ; token: lets the player into the game
  3 => uint,                 ; token_expires, Unix milliseconds
  ? 4 => door,               ; the player may enter the game through the node
  * uint => any              ; unknown fields, keys 5 and above
}
```

| Request | Path |
|---|---|
| `begin` | `/crustline/v1/join/begin` |
| `finish` | `/crustline/v1/join/finish` |

A node may also answer `GET /crustline/v1/hubs` on the same connection with the Hubs that show it, as an array of at most 16 texts such as `https://192.0.2.1:8443#<HubID>`. A client treats them as claims: it uses a Hub only after the Hub has proven its HubID, and does not connect to local addresses without the permission of the user. If a node does not know the path, the sign-in is still valid.

A game with an encrypted connection of its own needs to know by what it recognizes the game server. After `begin`, a client may ask `GET /crustline/v1/game-certificate` on the same connection:

```cddl
game-certificate = {
  0 => bstr,                 ; the certificate in DER, at most 16 KiB
  1 => text,                 ; the name in it, 1 to 253 characters A-Z a-z 0-9 . - _ :
  * uint => any              ; unknown fields
}
```

No signature covers the answer. It is as good as the connection, so a client MUST use it only if it came over a connection for which the node has proven that it is its end ([section 4](#4-verifying-the-node)), and only for the server that it signed in to. A node whose game needs no certificate answers 404.

With `door`, the node passes packets of the player on to a game server that does not know Crustline:

```cddl
door = {
  0 => 1..65535,             ; UDP port, at the address of this connection
  1 => bytes .size 6,        ; session
  2 => bytes .size 32,       ; key
  * uint => any              ; unknown fields
}
```

Each packet of the game travels inside one UDP packet:

```text
kind (1) | session (6) | number (8, big-endian) | encrypted content | tag (16)
```

- `kind` is 1 for a packet of the game, 2 for a sign of life and 3 if the node has ended the session. A sign of life has no content. The node returns it, and the client SHOULD send one every 15 seconds.
- The content is encrypted with AES-256-GCM. The key is SHA-256 of a label and `key`. The label is `crustline/v0/door/player` for packets of the client and `crustline/v0/door/node` for those of the node, each followed by a zero byte. The nonce is four zero bytes and `number`. The first 15 bytes of the packet are the additional data.
- A sender MUST NOT use a number twice with the same key, not even after a restart. So a client uses a `door` for one run only, and the node keeps count of its starts in the upper 24 bits of `number`.
- A receiver MUST drop a packet whose number has come before or is too old to tell.
- The node answers to the address from which the latest valid packet has come, so a player may change the network.

- Nonces MUST come from a cryptographically secure random generator and MUST NOT be used twice.
- A request body is at most 1024 bytes long. A client MUST limit how much of an answer it reads. 64 KiB is enough for every answer of this draft.
- Unknown fields of an answer are ignored. No signature covers them, so a client MUST NOT base a security decision on them.
- `compat` is the same descriptor as in the announcement of the server. It only helps honest players to avoid a server where they cannot play.
- `present` belongs to the test room of the proof of concept and will disappear.
- `nickname` consists of 1 to 24 printable ASCII characters, without a space at either end. The node refuses others. It identifies nobody, and the player's signature does not cover it.
- `token` consists of 20 characters `A-Z2-7`, chosen at random. Section 6 says what it is worth. A client MUST give it only to the game that it starts for this server.

| Status | Meaning |
|---|---|
| 200 | The answer is in the body |
| 400 | The request is malformed |
| 403 | The sign-in is refused. The body is a short text for people |
| 429 | The sender asks too often. The `Retry-After` header says after how many seconds the client may try again |
| 503 | Too many sign-ins are open. The client may try again later |

## 3. Signed messages

Both sides sign the same values, called an **attempt**:

```cddl
attempt = {
  0 => bytes .size 8,        ; net: network identifier
  1 => bytes .size 32,       ; server: the ServerID
  2 => bytes .size 32,       ; client_nonce
  3 => bytes .size 32,       ; server_nonce
  4 => bytes .size 32,       ; channel
  5 => uint,                 ; expires
  6 => bytes .size 32 / null ; player: null in the message of the node
}
```

```text
node_signature   = Ed25519-Sign(working key, "crustline/v1/endpoint\0" || SHA-256(attempt with player = null))
player_signature = Ed25519-Sign(player key,  "crustline/v1/join\0"     || SHA-256(attempt with player = public key))
```

`attempt` stands for its encoding in the CBOR profile. It is never sent: each side builds it from what it knows itself. The client uses the ServerID and the network it wants to reach, its own nonce and its own channel. It takes only `server_nonce` and `expires` from the answer.

Signatures are verified under the strict rule of CRUST-1, section 4.

## 4. Verifying the node

The client knows the ServerID from an invitation, a saved server or a Hub. It may also know identity records of the server from the same sources. After `begin`, it proceeds in this order and MUST NOT send `finish` if any step fails.

**Step 1.** Start a verifier for the network without any identity. Process the records known before, in the order inception, then delegations. Ignore their result codes, since some may have expired.

**Step 2.** Process the records in `identity`, in the order given. The first result other than `ok` ends the sign-in with that code.

**Step 3.** Find the key of the slot `node` of the wanted ServerID. The first failure ends the sign-in:

| Check | Result code |
|---|---|
| A delegation for the slot is known | `bad_chain` |
| The slot is not disputed | `disputed` |
| `not_before × 1000 ≤ now + DELTA` | `future_ts` |
| `now ≤ not_after × 1000` | `expired` |
| The slot is not revoked, and the delegation contains the capability `endpoint` | `bad_chain` |
| The key uses algorithm `0x01` | `unsupported_version` |

**Step 4.** Verify `node_signature` with this key over the attempt.

Records known before matter in step 1. They let the client refuse a thief who still has a key that the owner has replaced: the delegation of the thief is `stale`.

> [!IMPORTANT]
> A failure in step 4 with valid records means that somebody may be relaying the connection. The client MUST NOT offer the player a way to continue.

## 5. The player's key

Each server sees a different key, so that servers cannot tell that two keys belong to one player.

```text
player_seed = HKDF(IKM = secret, salt = empty, info = "crustline/pid/v1" || ServerID, L = 32)
```

- `secret` is the account secret of the player: 32 bytes, shown as a phrase as in CRUST-2, section 1.
- The label is ASCII, with **no** zero byte at the end.
- `player_seed` is an Ed25519 private key in the sense of RFC 8032, section 5.1.5.

This section moves to CRUST-6 when that document is written.

## 6. What the node does

**On `begin`,** the node creates `server_nonce`, sets `expires` to its current time plus 30 seconds, signs and remembers the attempt.

**On `finish`,** the node:

1. finds the attempt by `server_nonce` and forgets it, whatever the result of the next steps is, so that an attempt counts only once;
2. refuses if there was none, or if its own time is not before `expires`;
3. verifies `player_signature` with `player` over the attempt it remembered.

Then the node issues a **token**, with which the player enters the game:

- It works once, only at this node, and for 5 minutes. A new token for the same player replaces the earlier one.
- If the node bans the player in the meantime, the token stops working.
- The node MAY keep tokens only in memory. Then all of them are void after a restart.
- Whoever has the token is taken for the player. The node cannot see the connection to the game.

What the node remembers for strangers has a limit. When it is reached, the node SHOULD forget the oldest attempt or token instead of refusing new ones. Otherwise strangers could keep everybody else out.

The client does not compare `expires` with its own clock, because the two clocks may differ.

## 7. Sign-in inside the connection of a game

A token says nothing about the connection on which it is shown. If the game has an encrypted connection of its own, the exchange of this document can take place inside it instead, between the player's program and the node, with the game and the game server in the middle:

1. The player's program creates `client_nonce`. The game sends it to the game server.
2. The game server passes it to the node, together with the binding of the connection. The node creates an attempt as in section 6 and returns `server_nonce`, `expires`, the identity records and its signature. The game server sends them to the game.
3. The player's program verifies them as in section 4, with the binding that the game has taken from its own end. It MUST NOT sign if a step fails.
4. The game sends `server_nonce`, `player` and the signature to the game server, which passes them to the node. The node proceeds as in section 6 and tells the game server who the player is. It issues no token.

The attempt has the same fields. The channel and the labels are different:

```text
channel          = SHA-256("crustline/v1/game-channel\0" || binding)
node_signature   = Ed25519-Sign(working key, "crustline/v1/game-endpoint\0" || SHA-256(attempt with player = null))
player_signature = Ed25519-Sign(player key,  "crustline/v1/game-join\0"     || SHA-256(attempt with player = public key))
```

- The **binding** is 16 to 1024 bytes that only the two ends of this one connection can compute. With TLS 1.3, it SHOULD be 32 bytes of exported keying material ([RFC 8446, section 7.5](https://www.rfc-editor.org/rfc/rfc8446#section-7.5)). It MUST NOT be sent to the other end.
- Because of the labels, a game server cannot use its node to pose as the node, nor use what a player signs for a game to sign in at the node.
- The player's program MUST sign only for the server that the player has chosen, and MUST NOT give the account secret or a player key to the game.

How the parts on one machine talk to each other is not part of the protocol. The [local API](../local-api.md) describes it for `crustd`.

## 8. What the sign-in protects against

| Attack | Why it fails |
|---|---|
| An intermediary uses its own certificate and forwards everything | The node signed another channel. Step 4 fails |
| An intermediary presents a copy of the node's certificate | It lacks the key. The TLS handshake fails |
| Another server answers at the address | Its records do not lead to the wanted ServerID. Step 3 fails |
| A server passes the player's signature on to another server | The ServerID and the channel differ |
| Somebody repeats a recorded `finish` | The attempt is used up, and a new one has another nonce |
| A thief uses a working key that has been replaced | Refused if the client knows the newer delegation. Otherwise it works until the old delegation expires |

It does not hide which server the player connects to, and it does not protect a player whose secret was stolen.

## 9. Open points

| Point | Choice in this draft |
|---|---|
| Reasons for a refusal | Free text. Codes are needed for bans and closed servers |
| Algorithm of the player's key | Ed25519 without an algorithm byte, unlike CRUST-1, section 5 |
| Several addresses | The client tries them in the order of `server.announce`. The details belong to the description of that record |
| Lifetime of an attempt, 30 seconds | Estimate |
| Lifetime of a token, 5 minutes | Estimate. The token is issued before the game starts, and a large game takes minutes to load |
