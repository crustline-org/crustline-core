# Glossary

## Network

| Term | Meaning |
|---|---|
| **Node** | A running copy of `crustd`, in any mode |
| **Hub** | A node that stores and serves other nodes' records. It is not a source of trust. |
| **Game Server** | Node mode that serves only its own game server |
| **Full Node** | Node mode that combines a game server with Hub functions |
| **Dedicated Hub** | Node mode with Hub functions only |
| **Mirror** | A service that distributes update files and metadata |
| **Relay** | A service that forwards traffic to a server in Protected mode, so that players see its address and not that of the server |
| **RelayID** | The fingerprint of the key of a relay |
| **Attester** | A service that confirms a player's ownership of an external account |

## Records and synchronization

| Term | Meaning |
|---|---|
| **Record** | A signed object, the unit of data in the network |
| **Tombstone** | A version of a record that marks it as deleted |
| **Admission** | A Hub's local rules about what it stores |
| **Presentation** | A Hub's local rules about what it shows and in what order |
| **Change log** | A Hub's ordered list of changes, read by other Hubs |
| **Digest** | A hash that summarizes a group of records, used to find differences |

## Identity

| Term | Meaning |
|---|---|
| **ServerID** | A server's permanent identifier, a hash of its inception record |
| **Inception** | The record that creates an identity |
| **Recovery phrase** | The 24 words from which the root key is derived. Kept off the node. |
| **Root key** | The key that authorizes working keys |
| **Working key** | The key a node uses every day, with limited rights and lifetime |
| **Delegation** | The record that gives a working key its rights |
| **Player key** | A key derived from the player's account secret, different for each server |
| **Account secret** | The player's own secret, stored on their device and backed up as a phrase |

## Integration

| Term | Meaning |
|---|---|
| **Adapter** | A module that connects a game server or engine to a node |
| **L0, L1, L2** | [Integration levels](architecture.md#engine-integration): listing only, sign-in by token, sign-in bound to the game connection |
| **Compatibility descriptor** | The fields a client uses to decide whether it can join a server |
| **Public, Private, Protected** | [Visibility modes](architecture.md#server-visibility) of a server |

## Updates and development

| Term | Meaning |
|---|---|
| **TUF** | The Update Framework, the model used to verify releases |
| **Threshold signature** | A requirement for valid signatures from at least a set number of separate keys |
| **Official release** | A release signed with the original team's keys |
| **Conformance tests** | Tests that check an implementation against the specification |
| **PoC** | Proof of concept, the early experiment that precedes the MVP |
| **V1 to V5** | Slices of the MVP, each a working system |
