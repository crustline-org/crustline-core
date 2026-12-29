# 12. Usability

## 12.1 Installation

| Method | Action | Platforms | Stage |
|---|---|---|---|
| One-command installer | Download, verification against the built-in root, RepoID comparison, wizard | Linux | MVP |
| Docker | An image with one node version, volumes for keys and data. The owner updates by changing the image ([9.9](09-updates.md#99-separate-updating-of-components)) | Any with Docker | MVP |
| Windows service and installer | A thin installer: it contains the root and the launch program, and checks the node version through the update metadata. An Authenticode signature adds trust but is not a condition of it ([9.5](09-updates.md#95-distribution)) | Windows | MVP |
| `.deb` and `.rpm` packages | An independent channel. The package manager updates, the node's updater is in `notify` mode | Linux | P5 |
| Node inside the game process | **Removed from the MVP in revision 2.2.** An embedded node would hold the server's keys in the game process and would be updated together with it, which contradicts [2.6](02-architecture.md#26-components-and-responsibilities) and [9.9](09-updates.md#99-separate-updating-of-components). In the MVP the library only connects to a running `crustd` | — | After the MVP, if a need appears |

The documentation always shows the safe variant as well: download, compare the RepoID through an independent channel, run. "Download and execute immediately" is never the only method ([13.3](13-threat-model.md#133-threats-added-in-the-second-revision), T-32).

## 12.2 First run

1. The wizard creates an identity and shows the phrase and the ServerID once. It asks for confirmation that the phrase has been written down. It offers to save the identity backup package ([3.4a](03-records-and-identity.md#34a-serverid-recovery-what-exactly-is-needed)). The "recover with the phrase" option is available at this same step and does not require a network.
2. It asks for the visibility mode: Public, Private, Protected (from stage P7). It explains that in Public mode the server's address becomes known to everyone and that this cannot be undone later.
3. It determines the external address. It asks whether to allow automatic port forwarding.
4. It connects an adapter: a choice from those installed. It fills in the compatibility descriptor.
5. In Public mode: Hubs check reachability and report the result in plain text.
6. It asks for the update policy. By default: stable channel, delay, never while players are present. It says that mandatory and critical updates are installed without asking ([9.7](09-updates.md#97-operator-policy)).
7. It produces an invitation and a QR code.

No accounts, email or websites are needed. The identity is created locally.

## 12.3 Local web panel

A page on loopback with a one-time code from the console. It shows the publication state, diagnostics, the mode, the Hub list, the accepted sign-in methods, accounts and bans, and the update policy and state. Remote access is off, unless the owner names a [panel on another machine](../remote-panel.md). The protection is described in [13.3](13-threat-model.md#133-threats-added-in-the-second-revision), T-22 and T-31.

## 12.4 Minimum resource requirements

All values are **[ASSUMPTIONS]**. They were recalculated relative to the first revision: storage of two versions and of a data snapshot for updates, the account database and the mirror were added.

| Mode | Memory | Processor | Disk | Network |
|---|---|---|---|---|
| Game Server | up to 64 MiB | less than 1% of a core when idle | up to 400 MiB: three versions, a data snapshot, the account database | less than 1 kbit/s on average |
| Full Node, up to 10,000 servers in the catalog | up to 512 MiB | 1 core | up to 6 GiB. With an update mirror, up to 3 GiB more | up to 5 Mbit/s |
| Dedicated Hub, up to 100,000 servers | up to 2 GiB | 2 cores | up to 20 GiB. With a mirror, up to 3 GiB more | Depends on the number of clients |
| Relay (P7) | up to 128 MiB | Proportional to traffic | Negligible | Equal to the bandwidth of the servers it serves |

---

Previous: [11. Protocol specification and data model](11-protocols-and-data.md) · [Plan index](README.md) · Next: [13. Threat Model](13-threat-model.md)
