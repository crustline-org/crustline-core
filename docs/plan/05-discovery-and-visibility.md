# 5. Discovery, visibility modes and NAT

## 5.1 Discovery of nodes

**Hubs find each other** by exchanging addresses: `GET /crustline/v1/hubs` returns a random sample of known Hub records. A Hub's record is signed with the Hub's key. A neighbor is added only after a handshake that proves possession of the key (protection against address substitution, [13.3](13-threat-model.md#133-threats-added-in-the-second-revision), T-27).

**A server finds Hubs** from its configuration, from the list in the distribution and from address exchange. **[ASSUMPTION]**: by default a server publishes to `k = 5` Hubs.

**A client finds servers** by querying the catalogs of `m = 3` Hubs (**[ASSUMPTION]**), merging by ServerID and verifying every record. Before connecting, the client queries the server directly. That response takes precedence over the Hub's response.

**Diversity rule.** Clients and servers choose Hubs so that, when there is a choice, at most one comes from any one autonomous system and at most one from any one discovery channel. At least one Hub is taken from the long-lived entries of the address book.

## 5.2 Initial discovery

All steps are independent. The result of any step is only a list of candidates and is verified by a handshake.

| No. | Channel | Who controls it | Stage |
|---|---|---|---|
| 1 | Address book from earlier runs | The user | MVP |
| 2 | Invitation, saved server, QR code | Whoever provided the link | MVP |
| 3 | Any known game server: it serves the list of its Hubs | The server owner | MVP |
| 4 | The list in the distribution. Its Hubs belong to different operators, on different hosting providers and in different countries, including at least one hosted in Russia (`tech/00-recommendation.md`, section 3). Availability from Russian networks remains an assumption until K-5 | Whoever built the distribution | MVP |
| 5 | DNS seeds on domains of different owners. They hold a short list of addresses, not records. Verification is always by handshake | The domain owners | MVP |
| 6 | Manual entry of an address, import of a file with a list of Hubs | The community | MVP |
| 7 | Local network | Participants of the network | P7 |
| 8 | The public BitTorrent DHT under a well-known key of the network. Only as a pointer: a value in the DHT is limited to 1000 bytes and may be deleted by nodes after a few hours, so a complete `hub.announce` record does not fit there. A short list of addresses is put into the DHT, and verification is always by handshake (`tech/02-networking.md`, section 6) | Nobody in particular | P7, after research task R-3 |

DNS seeds are included in the MVP because they are cheap and are needed so that the full shutdown test ([16.3](16-testing.md#163-full-shutdown-test-of-the-official-infrastructure)) really does switch them off.

**Limits that cannot be removed.**

1. A client without a single address, link or list, and without working DNS and DHT, cannot find the network.
2. A client that knows no key in advance cannot tell the real network from a complete imitation if the adversary controls all of its channels. Any known key serves as an anchor: a ServerID from an acquaintance, a Hub's key, a list's key.
3. The list in the distribution becomes outdated.
4. DNS and the bootstrap nodes of the public DHT are themselves centralized and are used only as a hint.

## 5.3 Three server visibility modes

**[DECISION]** A server's real address is not published without the owner's explicit choice. The setup wizard asks for the mode. For an unattended installation, the default mode is Private.

| | **Public** | **Private** | **Protected** |
|---|---|---|---|
| Entry in the catalog | Yes | No | Yes |
| What the announcement contains | The real address and port | No announcement is published | Relay addresses, no real address |
| How players connect | Directly | By invitation or saved server, directly | Through a relay |
| Who knows the real address | Everyone | Those who have an invitation | Operators of the chosen relays, the hosting provider and networks on the path |
| Dependence on third parties | None | None | On the chosen relays |
| Latency | No addition | No addition | Plus the path through the relay |
| Operation behind NAT and CGNAT | Needs an open incoming port | Needs an open incoming port | Yes, the connection is outgoing |
| Stage | MVP | MVP | P7. The record format supports it from the first version |

The mode can be changed at any time.

**Formal rules of the modes.** The mode is a node configuration parameter, `visibility`. The node checks the rules before signing each record and before each outgoing connection. A violation stops the action and is reported to the owner.

| Rule | Public | Private | Protected |
|---|---|---|---|
| Which endpoints the node may put in a signed record | `direct` and `relay` | None: `server.announce` is not signed | Only `relay` |
| Publication of `server.profile` | Yes | No | Yes. The domain field is forbidden if the name resolves to the server's address |
| Publication of identity records | Yes | At the owner's choice | Yes |
| Response to a direct `node` query and to a status query | At the public address | At the address from the invitation, only to the bearer of a valid invitation if the owner has configured it so | Only through the relay tunnel. The node does not listen on the real address |
| The node's outgoing connections to Hubs | Direct | None | Only through a relay ([5.4](#54-protected-mode), item 4) |
| Hub capabilities on the same identity and the same machine | Allowed (Full Node) | Allowed without publication | **Forbidden** ([5.4](#54-protected-mode), item 6) |
| Automatic port forwarding and NAT hole punching | Only with the owner's permission | Only with the owner's permission | Forbidden: an open incoming port and a direct connection with a player contradict the mode |

**Protocol structures of the first version.** So that Protected mode can be implemented at P7 without changing the protocol and without breaking MVP nodes, the first version includes:

| Structure | Content |
|---|---|
| Endpoint in `server.announce` | `{ kind: direct or relay, transport: udp, tcp or quic, host, port, relay_id?, purpose: node or game, prio }`. An MVP client understands `kind = relay` as an ordinary address to connect to |
| Record type `relay.announce` | Relay identity, endpoints, terms of service, bandwidth limit. In the MVP it is stored and forwarded by Hubs as a record of a known type |
| Capability `relay` in `hub.announce` | Reserved |
| Field `via` in the endpoint proof | The node signs which relay the request came through. This lets the client verify that the relay really leads to this server |
| Client rule | A client never contacts an address that is not in a current announcement or invitation. An MVP client already chooses an endpoint by `prio` and switches to the next one on failure |

**Previously published address.** Changing the mode from Public to Private or Protected does not remove an address that has already spread: it remains in records, caches, and the logs of players and third parties. A tombstone stops further distribution through honest Hubs but does not erase what is known. When Protected mode is enabled, the node checks whether this identity has ever published a direct endpoint and, if so, shows the owner a warning: to really hide the server, its address must be changed with the hosting provider.

**Private mode.** The node does not publish an announcement or a profile to any Hub. The identity record can be published if the owner chooses: this makes it possible to verify the age of the identity without disclosing the address. An invitation contains the ServerID, addresses and an optional invitation secret:

```text
crustline://join/<ServerID>?e=<address:port>&e=<fallback>&h=<Hub hint>&n=<network>&i=<invitation secret>
```

The node checks the invitation secret at sign-in. An invitation can be single-use or have an expiry date.

## 5.4 Protected mode

The mode is optional. Its full implementation belongs to stage P7 ([0.4](00-revision-summary.md#04-where-the-audit-was-accepted-with-clarifications), item 1). The protocol structures are part of the first version ([5.3](#53-three-server-visibility-modes)).

**Goal and its limits.** The mode hides the game server's real address from players, from the public catalog and from other network participants who do not need the address for their work.

The mode **does not promise**:

- network anonymity. The operator of each chosen relay, the server's hosting provider and the operators of networks on the path know the real address;
- guaranteed protection from DDoS. An attack shifts to the relay. The server remains reachable only while at least one of its relays is reachable;
- protection from leaks created by the game itself or its environment.

**1. Structure.** The node itself establishes **outgoing** connections to one or more relays. There are no incoming connections to the server machine. The mode therefore works behind NAT and CGNAT without port forwarding.

```text
 player --UDP/TCP--> relay A (public port) ====tunnel====\
 player --UDP/TCP--> relay B (public port) ====tunnel=====> node --> game server (loopback only)
                                              the node's outgoing connections
```

| Element | Decision |
|---|---|
| Node–relay tunnel | An outgoing QUIC connection. Streams for TCP, datagrams for UDP. If outgoing UDP is blocked, the fallback is TLS over TCP with a loss of quality for game UDP |
| Address allocation | The relay allocates public ports to the server: separately for the node endpoint and for each game port, UDP or TCP as requested by the adapter. The game client connects to them as to an ordinary server. The mode therefore works at any integration level, including L0, and with engines on both TCP and UDP |
| Authentication | The node proves its ServerID to the relay with a signature of the working key. The relay proves its identity to the node. Clients do not authenticate to the relay |
| Player's address | The relay tells the node the player's address in a service header of the tunnel. The node passes it to the adapter through the local API. A game server without integration sees the tunnel's local address, and bans by address in the engine itself do not work in this mode: this is a stated limitation |
| Tunnel protocol | No protocol of our own is developed until the existing ones have been evaluated (task R-2) |

Candidates for R-2:

| Candidate | Consideration |
|---|---|
| The MASQUE extension "CONNECT-UDP Bind" (IETF, draft `draft-ietf-masque-connect-udp-listen`, version 16) | Describes listening for UDP through a proxy and conveys the source address. A separate mechanism is needed for TCP. According to `tech/02-networking.md`, section 8: the draft has been approved and is awaiting publication as an RFC; no ready implementations of the binding were found for the chosen language. Used as a model for the format |
| TURN (RFC 8656) | Not directly suitable: it requires permission for each peer's address in advance |
| A WireGuard-based tunnel with port forwarding | Mature cryptography, UDP and TCP. This is a configuration, not a protocol for allocating addresses |
| A thin layer of our own over QUIC with an address format modeled on the MASQUE draft, and a separate stream with a short header for TCP | The main candidate according to `tech/02-networking.md`, section 8. The final choice is left to task R-2. If ready implementations of the standard appear by the start of P7, they will be used |
| A ready-made general-purpose reverse proxy | A baseline for comparison in R-2 and a temporary option for the owner before P7 |

A tunnel reduces the available packet size. A game that sends large UDP packets may stop working through a relay: this is measured in R-2 before any promise that the mode works with any engine.

**2. Independence of relays.**

- A relay is a separate program with an open specification. Anyone can run one. There is no mandatory operator.
- The owner chooses the relay. The most realistic option is the owner's own relay on a separate inexpensive machine. Then no third party is needed, and a relay under attack can be replaced without disclosing the server.
- A Hub may offer the `relay` capability but is not required to.
- The network has no guaranteed relay. The protocol does not determine who bears the cost of the traffic.

**3. Several relays and automatic switching.**

| Event | Behavior |
|---|---|
| Normal operation | The node keeps tunnels to all configured relays, at least two as recommended. The announcement contains all their endpoints with priorities |
| Choice at the client | The client measures latency to the endpoints and chooses the best, then the next in the list on failure |
| Failure of one relay | The node detects a broken tunnel or no response to a check. It removes the endpoint from the announcement and publishes a new one through a remaining relay. Player connections through the failed relay are dropped. The client reconnects through another one. Whether the game session survives depends on the engine |
| Replenishment | If the owner has configured a list of spare relays, the node opens a tunnel to the next one and adds it to the announcement |
| Failure of all relays | The server is unavailable to new and current players. The node keeps trying to restore the tunnels |
| No fallback | **The node never switches to Public mode by itself and never publishes the real address when a relay fails.** Only the owner changes the mode |
| A relay deliberately drops traffic | For players this is indistinguishable from a failure. The node compares its own checks through each relay and suggests a replacement to the owner |

**4. Protection against address disclosure: a complete list of paths.**

| Leak path | Measure | Residue |
|---|---|---|
| Signed records | The node does not sign a record with an endpoint of kind `direct` ([5.3](#53-three-server-visibility-modes)). The check is made before signing | — |
| Publishing to Hubs | A Hub sees the address the request came from. The node therefore publishes records and performs the startup check only through the relay tunnel: the relay forwards the request to the Hub from its own address. The Hub sees the relay's address | The relay knows which Hubs the server publishes to |
| Determining the external address through a Hub ([5.5](#55-nat)) | Disabled in this mode | — |
| Reachability check | The Hub checks the relay's endpoint. The handshake passes through the tunnel and proves the server's key and the `via` field | — |
| Direct query and status query | The node listens only on the tunnel. The adapter serves the game engine's status queries through the same tunnel | — |
| DNS | The node refuses to publish a name that resolves to an address other than the addresses of its relays. The check is made at startup and periodically | Historical DNS records at third-party services. Names the node does not know about |
| Built-in mechanisms of the engine | The game's own master server, the engine's own presence signals. The adapter disables them if it can; otherwise the node shows a warning when the mode is enabled | Depends on the engine. Crustline does not control this |
| Additional services on the same machine | Web map, voice server, asset distribution, control panel. The mode wizard shows the list of the machine's listening ports and warns about each. For TCP services a port can be requested from the relay | Services the owner has left open |
| The node's outgoing requests | In this mode all of the node's outgoing connections go through a relay or are forbidden ([13.5](13-threat-model.md#135-common-protection-of-outgoing-connections)). Updates are downloaded through a relay or from local media | The relay sees the destinations |
| The game server's outgoing requests | The node does not control them. The mode wizard warns about this | Mail, webhooks, mod requests |
| Content of the game protocol | Some engines send the client the server's own address. The adapter must declare this | Depends on the engine |
| Certificate and key | The endpoint certificate is self-signed and contains no address | — |

**5. Isolation of direct access.** Hiding an address is useless if a port is open on it: it can be found by scanning.

- The game server and the node endpoint are bound to loopback or to the tunnel interface. Nothing belonging to Crustline or the game listens on external interfaces.
- The mode wizard produces firewall rules for the machine and checks them.
- **Self-check.** The node asks the relay to try to connect to its real address and ports from outside. The relay knows this address from the tunnel. If the connection succeeds, the mode is not enabled and the owner sees which port is open. The check is repeated periodically.
- Automatic port forwarding is forbidden in this mode ([5.3](#53-three-server-visibility-modes)).
- **NAT hole punching is forbidden in this mode by enforcement**, not by a default setting: it tells the player the server's real address. A node in Protected mode does not take part in negotiating a direct connection and does not contact the DHT directly (change in revision 2.2 for P7).

**6. Full Node on the same machine.** Combining Protected mode with Hub capabilities on the same identity and machine is forbidden: the node refuses to start with such a configuration.

Reasons. A Hub must be reachable at an address, and its address is part of `hub.announce` and of address exchange. A Hub itself establishes outgoing connections to its neighbors and performs reachability checks. Each of these actions discloses the machine's address, and a shared identity links that address to the protected server.

An owner who needs both runs the Hub on another machine with another identity. A Hub on the same machine with a different identity is technically possible, but anyone who has seen both can link it to the server by the matching address: the mode wizard warns about this and requires explicit confirmation.

**7. Protection against abuse of relays.**

| Threat | Measure |
|---|---|
| Relay as an open proxy | A relay forwards traffic only into tunnels established by servers. The client does not specify a destination address. It is not possible to reach an arbitrary address through a relay |
| Relay as an amplifier | The sender's address is verified before state is allocated. The response to the first packet is no longer than the request |
| Resource exhaustion | Quotas per server: bandwidth, number of connections, number of ports. A limit per client address. The limit is announced in `relay.announce` |
| Arbitrary servers occupy the relay | The relay operator's admission policy: open, by a list of ServerIDs, by invitation. Not standardized |
| Forwarding of requests to Hubs | Only to addresses from `hub.announce` records, with a quota. Through the common address check in [13.5](13-threat-model.md#135-common-protection-of-outgoing-connections) |
| A malicious server behind the relay | The relay operator disconnects the ServerID. Complaints go to the relay operator, whose contact is in `relay.announce` |
| The relay alters traffic | The node endpoint is protected by the server's key: alteration is detected. Game traffic is protected only as far as the engine protects it |

**8. Measuring latency and load.** The figures in this section are calculations, not measurements.

| What is measured | By whom | Where it is visible |
|---|---|---|
| Node–relay latency for each tunnel | The node, continuously | Owner's panel |
| Client–server latency through each relay | The client, before connecting | Endpoint choice, client interface |
| Bandwidth, losses, number of connections for each server | The relay | Relay operator's panel, counters for the node |
| Added latency compared with the direct path | P7 test bench: one server, the direct path and the path through a relay, at least three geographic relay locations | Gate P7 report |
| Relay CPU and memory load per unit of traffic | P7 test bench | Gate P7 report |

**Cost.** A relay carries all of the server's game traffic in both directions. Its bandwidth equals the server's bandwidth. **[ASSUMPTION]**: for a server with 100 players and a stream of 40 KiB/s per player, this is about 32 Mbit/s outgoing.

**9. What each participant knows.**

| Participant | Server's real address | Players' addresses | Content of game traffic |
|---|---|---|---|
| Player | No | Only their own | Their own |
| Hub and catalog readers | No | No | No |
| Operator of the chosen relay | **Yes** | Yes | Yes, if the engine does not encrypt |
| Server's hosting provider and networks on the path | **Yes** | No, they see the relay's address | No, the tunnel is encrypted |
| Server | — | Yes, from the tunnel header | Yes |

## 5.5 NAT

| Method | Condition | Stage |
|---|---|---|
| Determining the external address: a Hub reports the address the request came from | Always | MVP |
| Reachability diagnostics with clear text for the owner | Always | MVP |
| Automatic port forwarding (UPnP IGD, NAT-PMP, PCP) | **Only with the owner's explicit permission.** Forbidden in Protected mode | MVP |
| IPv6 | An address and an open incoming port | MVP |
| UDP hole punching through a coordinating node | Both sides send from the game socket. Requires L2 integration or a local proxy | P7 |
| Relay with an outgoing tunnel from the server | Section [5.4](#54-protected-mode). Works behind NAT and CGNAT | P7 |

**Automatic forwarding.** Off by default. The setup wizard asks for permission and explains the consequence: a port on the router will be open to incoming connections from the internet. In the configuration this is a separate explicit parameter. The node opens only its own ports, specifies a limited lease time and closes them when it stops.

**Limitation before P7.** A server behind symmetric NAT or CGNAT without IPv6 is unreachable for some players until relays are implemented. After P7 it is reachable through a relay, at the cost of latency and of someone else's or the owner's own bandwidth.

---

Previous: [4. Hub synchronization: a formal model](04-synchronization.md) · [Plan index](README.md) · Next: [6. Player identity, identifier mapping and bans](06-players.md)
