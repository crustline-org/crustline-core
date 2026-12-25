# 8. Multi-Hub

- **One record in many Hubs.** A server's record does not contain the name of a Hub. The node sends it to every Hub in its list. The server does not register anywhere.
- **Deduplication.** The key in the client and in the Hub: ServerID.
- **Lookalikes.** A server with the same name but a different key is a different server. The client warns when a new server's name matches that of a saved one but the key differs.
- **One address for two identities.** Only the identity whose key answers at that address passes the reachability check.
- **Change of address.** A new announcement with a greater `ts`. The client tries the last known address, then asks Hubs by ServerID. The key is always verified.
- **Different ways to authorize.** The server announces the identifier namespaces it accepts and a policy: any of those listed, at least `k` of them, or none mandatory. Recommendation: do not make a single attester the only way to sign in.
- **Third-party catalogs.** The node has an interface for publishing modules. A module is written only for systems with a documented and permitted interface. Compatibility with closed systems is not assumed. A module receives the server's state but not its keys.
- **Connecting without a Hub.** Direct connection by address, saved server, invitation ([5.3](05-discovery-and-visibility.md#53-three-server-visibility-modes)). None of the three paths requires a Hub.

---

Previous: [7. Universal Multiplayer Adapter](07-adapters.md) · [Plan index](README.md) · Next: [9. Update system](09-updates.md)
