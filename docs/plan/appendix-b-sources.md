# Appendix B. Sources

| Source | What it was used for |
|---|---|
| RFC 8949, Concise Binary Object Representation | Deterministic encoding of records |
| RFC 8032, Edwards-Curve Digital Signature Algorithm | Signatures |
| RFC 5869, HKDF. RFC 9106, Argon2 | Key derivation |
| RFC 9000, QUIC. RFC 8446, TLS 1.3. RFC 5705 and RFC 9266, keying material export and channel binding | Transport and binding sign-in to the channel |
| The Update Framework, specification: https://theupdateframework.io/specification and description of the threat model: https://theupdateframework.io/security/ | Section [9](09-updates.md) |
| The KERI specification: https://trustoverip.github.io/kswg-keri-specification and https://trustoverip.org/wp-content/uploads/KERI-V1.1-2026-01-21.pdf | Profile B, key pre-commitment |
| IETF MASQUE draft on listening for UDP through a proxy: https://datatracker.ietf.org/doc/draft-ietf-masque-connect-udp-listen/ | Candidate for the relay tunnel |
| pkarr: https://github.com/pubky/pkarr | An example of publishing signed records in a public DHT, task R-3 |
| iroh 1.0: https://iroh.computer/blog/v1 | An example of using a relay and direct connections over QUIC, task R-2 |
| The libp2p report for 2025: https://docs.libp2p.io/reports/annual-reports/2025/ | The state of NAT hole punching in existing networks, section [5.5](05-discovery-and-visibility.md#55-nat) |
| WebAuthn Level 3: https://fidoalliance.org/webauthn-level-3-is-now-a-w3c-recommendation/ | A possible attester type and level A key storage |
| OpenID Connect Core 1.0 | Reference attester |
| Repositories of an existing project, read only | [Appendix D](appendix-d-migration.md) |

Sources for the changes of revision 2.2 (library versions, measurements, publications on network reachability, Windows and TUF documentation) are listed in the files `tech/01-language-sdk.md`, `tech/02-networking.md`, `tech/03-storage-crypto.md` and `tech/04-updates.md`. RFC 8610 (CDDL) is additionally used to describe the record schemas.

The RFC numbers are given from the author's memory and must be verified when the specification is prepared at P0.

---

Previous: [Appendix A. What is confirmed and what was not checked](appendix-a-verification.md) · [Plan index](README.md) · Next: [Appendix C. Glossary](appendix-c-glossary.md)
