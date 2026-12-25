# 14. Scaling and performance

## 14.1 Load model

All values are **[ASSUMPTIONS]** and calculations.

| Parameter | Value | Calculation |
|---|---|---|
| Servers in the network | up to 100,000 | Design target |
| Announcement period | 5 minutes | — |
| Announcement flow at a Hub with a full copy | about 333 records per second, up to 5.4 Mbit/s | 100,000 / 300 s, at the 2 KiB limit |
| Size of the live catalog | up to 200 MiB of announcements and up to 800 MiB of profiles | From the size limits |
| `hwm` table | On the order of the number of keys alive during the last `TTLmax` | For announcements this is the number of servers |

The performance bottleneck is clients reading the catalog, not writing. In terms of disk wear, the bottleneck is writing announcements, so in revision 2.2 it is batched ([11.7](11-protocols-and-data.md#117-hub-data-model)).

## 14.2 Strategy

1. One process and an embedded database. Enough for tens of thousands of servers.
2. Read caching: catalog responses and snapshots consist of signed records.
3. Partial replication by game ([4.8](04-synchronization.md#48-synchronization-mechanisms)).
4. Static snapshots for the initial load of Hubs and clients.
5. Range-based set reconciliation instead of buckets, if measurements show the need (task R-4).
6. Several processes of one Hub behind a load balancer. No protocol changes are required.

Simulations are used to check scale. They do not replace integration tests with real components ([16.1](16-testing.md#161-levels-and-their-roles)).

## 14.3 Performance targets

The targets are **[ASSUMPTIONS]** until measured. Only the marked rows are part of the MVP gate. The full set at the target scale becomes a criterion of gate P7.

| Operation | Target | In the MVP gates |
|---|---|---|
| First server list with three Hubs, a page of 200 records | up to 2 s on a 10 Mbit/s link | Yes |
| A new server appearing in the catalog of the Hub it was published to | up to 10 s including the reachability check | Yes |
| Propagation to a Hub without direct publication | up to two change log synchronization periods | Yes |
| A switched-off server disappearing from the "online" list | up to 15 minutes | Yes |
| Sign-in from `join/begin` to `ConnectInfo` without attestation | up to 300 ms plus the network | Yes |
| Node overhead in Game Server mode | Within the table in [12.4](12-usability.md#124-minimum-resource-requirements) | Yes |
| Catalog of 100,000 servers | All targets above are met | No, P7 |

---

Previous: [13. Threat Model](13-threat-model.md) · [Plan index](README.md) · Next: [15. MVP, roadmap, dependencies and gates](15-roadmap.md)
