# 10. Reputation, trust lists and moderation (stage P8)

This section is not part of the MVP. It has been kept from the first revision in shortened form, because the record format must support it from the first version.

## 10.1 Principle

The protocol contains no "server rating" number. It carries signed statements and observed facts. Each client and each Hub computes a score itself, by an open formula, from sources it trusts, and shows the breakdown by factor.

The signature on a statement confirms who made it. It does not confirm that the statement is true.

## 10.2 Factors

| Factor | Source | What it confirms | Protection against forgery |
|---|---|---|---|
| Age of the identity | Hub statements "first seen at such a time" | The server has existed for a long time | Only Hubs from the trust set count. Age without activity carries little weight |
| Stability | Hub statements about the results of reachability checks | The server was available | Comparison of several Hubs |
| History of violations | Records by list publishers with evidence | Recorded incidents | [10.4](#104-protection-against-false-mass-complaints) |
| Owner verification | Domain binding: a DNS record or a file on a website with the ServerID | A connection with the domain | Shown as "domain confirmed", not as "safe" |
| Security audit | An auditor's statement with the hash of the report, the scope and the version | A particular version was checked by a particular auditor | Only an auditor from the trust set counts |
| Player reviews | Statements with an attester's confirmation of a unique account and of the fact of a sign-in | Players' experience | One confirmed account, one vote per server |
| Server's declaration | The server itself | What the server delivers to the client: executable code, sandboxed scripts, data only | A discrepancy with observations becomes grounds for a list entry |

## 10.3 Protection against inflated scores and Sybil attacks

- Statements by keys outside the trust set are not added up. A thousand fresh keys weigh nothing.
- The trust set consists of keys chosen by the user or suggested by the user's distribution. A distribution suggests several independent publishers or none.
- Each factor enters the score with a ceiling.
- Observed factors weigh more than opinions.

## 10.4 Protection against false mass complaints

- A complaint is a statement with an author and a reference to evidence by hash. Complaints without an author from the trust set are not counted.
- A complaint by itself excludes nothing. The list publisher makes the decision and signs it.
- The number of complaints from one confirmed account is limited.
- A server can publish a counter-statement. The client shows both sides.

## 10.5 Player count

The server reports the number of players, and it cannot be fully verified without tracking players. Partial measures: the mark "reported by the server", comparing the announcement with the response to a direct query, an aggregate from an attester on the number of unique accounts that received a statement for sign-in, and sorting not only by players online.

## 10.6 Independent lists

A list is a feed of records signed by its publisher: `list.entry { subject, verdict, reason, evidence, expires }`. One can subscribe to any number of lists. The reference client policy: warn on one blocking list, hide from the catalog on two independent ones, never prohibit a direct connection by the user's explicit action.

## 10.7 Why no single operator can block a server or player across the whole network

| What a Hub operator can do | Limit of the effect |
|---|---|
| Not store or not show a server | Only their own Hub |
| Not pass a record on to neighbors | The server itself publishes to several Hubs |
| Publish a block list | Only for its subscribers and only as one vote |
| As an attester, refuse a player | Only servers where this attester is the only way to sign in |

A player has no network-level identifier, so there is nothing to block them by across the whole network. The other side of this: the network cannot exclude a server known to be malicious. It can only warn everyone who listens to the lists.

---

Previous: [9. Update system](09-updates.md) · [Plan index](README.md) · Next: [11. Protocol specification and data model](11-protocols-and-data.md)
