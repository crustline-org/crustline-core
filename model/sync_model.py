#!/usr/bin/env python3
"""Executable model of the Crustline rev 2.1 record-acceptance rules (sections 3.3, 4.2-4.6).

This is NOT an implementation of Crustline. It is a small model used to check the
document's rules on random adversarial histories:

  P1  no reappearance: once a hub accepted a version of key K, it never shows an older one
  P2  no restoring of superseded delegations: a hub never accepts a record signed under a
      delegation generation lower than the highest generation it has accepted
  P3  convergence: hubs that receive the same set of records, in any order, at the same
      time, end in the same visible state. Checked for subjects whose current working key
      is not stolen and whose owner follows author rule A1 (a new version never expires
      earlier than the version it replaces; a deletion lives for TTLmax)

Variant 'no_author_rule' drops A1 to show why it is needed.

Variants switch one rule off to show that the checker detects the resulting violation.
Run:  python3 -I sync_model.py [histories] [seed]
"""
import random, sys

LIFE, TTL, D = 40, 10, 2          # delegation max life, record TTLmax, clock tolerance


class Hub:
    def __init__(self, variant):
        self.v = variant
        self.clock = 0             # raw wall clock, may be set back by the adversary
        self.tmax = 0              # persisted highest time seen
        self.wipe()

    def wipe(self):
        self.dels = {}             # gen -> set(keys) for the single slot (None = revocation)
        self.store = {}            # K -> record
        self.hwm = {}              # K -> (gen, ts, h)
        self.seen_gen = -1         # checker state, reset on wipe
        self.best = {}

    def now(self):
        if self.v == 'raw_clock':
            return self.clock
        self.tmax = max(self.tmax, self.clock)
        return self.tmax

    def floor(self):
        return max(self.dels) if self.dels else None

    def gc(self):
        n = self.now()
        f = self.floor()
        if f is not None and f + LIFE + D < n:
            self.dels.clear()
        for K in [K for K, (g, ts, h) in self.hwm.items() if ts + TTL + D < n]:
            del self.hwm[K]
        for K in [K for K, r in self.store.items() if not self.valid(r)]:
            del self.store[K]

    def signer_ok(self, gen, key):
        f = self.floor()
        if f is None or gen != f:
            return False
        ks = self.dels[f]
        if len(ks) != 1:           # disputed
            return False
        k = next(iter(ks))
        return k is not None and k == key and self.now() <= f + LIFE

    def valid(self, r):
        n = self.now()
        return (self.signer_ok(r['gen'], r['key']) and r['ts'] <= n + D and r['exp'] > n
                and r['ts'] < r['exp'] <= r['ts'] + TTL)

    def recv_del(self, d):
        n = self.now()
        gen, key = d
        if gen > n + D or n > gen + LIFE:
            return
        f = self.floor()
        if f is not None and gen < f:
            return
        self.seen_gen = max(self.seen_gen, gen)
        self.dels.setdefault(gen, set()).add(key)
        for g in [g for g in self.dels if g < gen]:
            del self.dels[g]
        if self.v == 'forget_revocation' and key is None:
            self.dels.clear()          # broken on purpose: the revocation is not kept as a floor
        self.gc()

    def recv(self, r):
        self.gc()
        if not self.valid(r):
            return
        K, ver = r['K'], (r['gen'], r['ts'], r['h'])
        if K in self.hwm and not ver > self.hwm[K]:
            return
        self.store[K] = r
        self.hwm[K] = ver
        # checker
        assert r['gen'] >= self.seen_gen, 'P2'
        assert ver >= self.best.get(K, ver), 'P1'
        self.best[K] = ver

    def note_del(self):
        pass

    def visible(self):
        self.gc()
        return {K: (r['h'], r['del']) for K, r in self.store.items()}


def run(seed, variant):
    rnd = random.Random(seed)
    hubs = [Hub(variant) for _ in range(3)]
    t, nid = 1, [0]
    dels, recs, stolen = [], [], set()
    cur = None                     # owner's current (gen, key)
    last_ts, last_exp = {}, {}

    def new_id():
        nid[0] += 1
        return nid[0]

    def mk(K, gen, key, ts, life, dele):
        r = dict(K=K, gen=gen, key=key, ts=ts, exp=ts + life, **{'del': dele}, h=new_id())
        recs.append(r)
        return r

    for _ in range(rnd.randint(20, 70)):
        t += rnd.choice([0, 0, 1, 1, 2, 5, 15, 50])
        for h in hubs:
            h.clock = t if rnd.random() > 0.08 else max(0, t - rnd.randint(1, 80))
        a = rnd.random()
        if a < 0.12:               # owner issues a delegation (new key, same key, or revocation)
            key = rnd.choice([new_id(), new_id(), cur[1] if cur and cur[1] else new_id(), None])
            if not cur or t > cur[0]:
                cur = (t, key)
                dels.append(cur)
            elif rnd.random() < 0.3:   # owner mistake: two delegations of one generation
                dels.append((cur[0], new_id()))
        elif a < 0.45 and cur and cur[1]:   # owner publishes or deletes
            K = rnd.choice('abc')
            ts = max(t, last_ts.get(K, 0) + 1)
            last_ts[K] = ts
            dele = rnd.random() < 0.3
            life = TTL if dele else rnd.randint(1, TTL)
            if variant != 'no_author_rule':
                life = min(TTL, max(life, last_exp.get((cur[0], K), 0) - ts))
            last_exp[(cur[0], K)] = ts + life
            mk(K, cur[0], cur[1], ts, life, dele)
        elif a < 0.52 and cur and cur[1]:   # working key is stolen
            stolen.add(cur)
        elif a < 0.70 and stolen:           # adversary forges with any stolen key, any ts
            g, k = rnd.choice(sorted(stolen))
            mk(rnd.choice('abc'), g, k, rnd.randint(max(0, t - 60), t + D + 1),
               rnd.randint(1, TTL + 1), rnd.random() < 0.3)
        elif a < 0.74:                      # a hub loses its database
            rnd.choice(hubs).wipe()
        # adversarial delivery: any old or new item to any hub, any order
        for _ in range(rnd.randint(0, 6)):
            h = rnd.choice(hubs)
            if dels and rnd.random() < 0.4:
                h.recv_del(rnd.choice(dels)); h.note_del()
            elif recs:
                h.recv(rnd.choice(recs))
    # P3: everything to everyone, different orders, same time
    t += rnd.choice([0, 1, 3])
    for h in hubs:
        h.clock = t; h.tmax = t        # operators corrected the clocks
        items = [('d', d) for d in dels] + [('r', r) for r in recs]
        for _ in range(2):             # identity first is not assumed: two passes of a random order
            rnd.shuffle(items)
            for kind, x in items:
                (h.recv_del(x), h.note_del()) if kind == 'd' else h.recv(x)
    vis = [h.visible() for h in hubs]
    if cur not in stolen:
        assert vis[0] == vis[1] == vis[2], 'P3'
    live = lambda h: tuple(sorted((g, tuple(sorted(map(str, k)))) for g, k in h.dels.items() if t <= g + LIFE))
    assert len({live(h) for h in hubs}) == 1, 'P3-identity'


if __name__ == '__main__':
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 20000
    seed0 = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    for variant in ('spec', 'raw_clock', 'forget_revocation', 'no_author_rule'):
        fails = {}
        for s in range(seed0, seed0 + n):
            try:
                run(s, variant)
            except AssertionError as e:
                fails[str(e)] = fails.get(str(e), 0) + 1
        print(f'{variant:20s} histories={n} violations={fails or 0}')
