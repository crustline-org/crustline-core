#!/usr/bin/env python3
"""Partial replication: Hubs that store only some games.

It adds scopes to log_sync_model.py. The base is the wording of section 4.8 that the plan adopted
("adopted" there), and the question is whether the four rules on scope in the same section keep the
properties of section 4.9. README.md describes the properties, the rules R5 to R8 and the results.

Run:  python3 scope_model.py [--histories N] [--seed S] [--only NAME ...]
"""
import random
from dataclasses import asdict, dataclass, replace

from log_sync_model import (ADOPTED, ANNOUNCE, DELTA, ID_KEY, KEYS, LIFE, PROFILE, Hub, History,
                            Record, Rules, World, digest_sync, main, run_history, sync)

X, Y = 'X', 'Y'
GAMES = (X, Y)
SCOPES = (frozenset(GAMES), frozenset({X}), frozenset({Y}))


@dataclass(frozen=True)
class ScopeRules(Rules):
    # How the plan reads. A tombstone has an empty body, so it has no game (CRUST-1). By the letter
    # of 4.8 a record without a game is in the common scope, which every Hub stores.
    tombstones_common: bool = True
    # Proposed changes.
    scope_in_key: bool = False              # R5: the game is part of the replacement key
    # R6: 'plan'  - an identity is offered only while the sender has a record of it in scope
    #     'known' - identities are always offered, the receiver takes those it has records of
    #     'all'   - identities are replicated in full
    identity: str = 'plan'
    reset_on_scope_change: bool = False     # R7: a new scope drops cursors and sessions
    # R8 is restore_dropped in Rules.


PLAN_SCOPES = ScopeRules(**asdict(ADOPTED))
PROPOSED_SCOPES = replace(PLAN_SCOPES, scope_in_key=True, identity='all',
                          reset_on_scope_change=True, restore_dropped=True)


def without(name, base=PROPOSED_SCOPES, value=False):
    return replace(base, **{name: value})


class ScopedWorld(World):
    def hub(self, name, offset=0):
        return ScopedHub(self, name, offset)

    def version(self, kind, name, game, gen, key, ts, h, life=None, deleted=False):
        """A record as the author signs it. The game is in the key or, as planned, in the body."""
        in_key = self.rules.scope_in_key
        K = (kind, name, game) if in_key else (kind, name)
        r = self.record(K, gen, key, ts, h, life, deleted)
        return r._replace(game=game if in_key or not deleted else None)


class ScopedHub(Hub):
    scope = frozenset(GAMES)

    def __init__(self, *args):
        self.games = {}                     # hash -> game, the column records.game of 11.7
        super().__init__(*args)

    def set_scope(self, scope):
        self.scope = frozenset(scope)
        if self.rules.reset_on_scope_change:
            self.cursors, self.deferred = {}, {}
        self.gc()

    def gc(self):
        super().gc()
        self.store = {K: r for K, r in self.store.items() if self.admits(r)}
        self.evidence = {K: e for K, e in self.evidence.items() if all(map(self.admits, e))}

    def in_scope(self, game, scope):
        if game is None:
            return self.rules.tombstones_common or scope == frozenset(GAMES)
        return game in scope

    def admits(self, r):
        self.games[r.h] = r.game
        return self.in_scope(r.game, self.scope)

    def offers(self, hd, rx):
        if hd.K != ID_KEY:
            return self.in_scope(self.games[hd.h], rx.scope)
        return self.rules.identity != 'plan' or any(r.game in rx.scope for r in self.store.values())

    def wants(self, hd):
        if hd.K == ID_KEY and self.rules.identity == 'known' and not (self.dels or self.store):
            return False
        return super().wants(hd)

    def ask_identity(self, tx):
        """'known': a record of an unknown subject makes the Hub ask for the identity at once."""
        if self.rules.identity != 'known' or not isinstance(tx, Hub):
            return False
        return 'ok' in [self.accept_delegation(d) for d in list(tx.dels.values())]


class ScopedHistory(History):
    """The owner also moves servers between games, and operators change what their Hubs store."""

    def __init__(self, seed, rules):
        super().__init__(seed, rules)
        self.extra = random.Random(f'scope {seed}')
        for h in self.hubs:
            h.scope = self.extra.choice(SCOPES)
        self.game = {K: self.extra.choice(GAMES) for K in KEYS}

    def make_world(self, rules):
        world = ScopedWorld(rules, t=100)
        plain = world.record

        def record(K, gen, key, ts, h, life=None, deleted=False):
            """History signs records through this call and does not know about games."""
            r = plain(K, gen, key, ts, h, life, deleted)
            if rules.scope_in_key:
                return r._replace(game=K[2])
            return r._replace(game=None if deleted else self.game[K])
        world.record = record
        return world

    def publish_version(self, K, deleted=None):
        if self.extra.random() < 0.2:       # the server moves to the other game
            old = self.game[K]
            self.game[K] = X if old == Y else Y
            if self.w.rules.scope_in_key and (*K, old) in self.last:
                super().publish_version((*K, old), deleted=True)
        super().publish_version((*K, self.game[K]) if self.w.rules.scope_in_key else K, deleted)

    def forged_key(self):
        K = super().forged_key()
        return (*K, self.extra.choice(GAMES)) if self.w.rules.scope_in_key else K

    def policy_event(self):
        super().policy_event()
        if self.extra.random() < 0.05:
            hub = self.extra.choice(self.hubs)
            hub.set_scope(self.extra.choice(SCOPES))
            if self.w.rules.reset_on_scope_change:      # an open session would save an old cursor
                self.drop_sessions(hub)

    def components(self, game):
        """Groups of Hubs that store this game and are linked through such Hubs: G(K) of 4.9."""
        left = {i for i, h in enumerate(self.hubs) if game in h.scope}
        while left:
            group, queue = set(), [min(left)]
            while queue:
                i = queue.pop()
                if i in left:
                    left.remove(i)
                    group.add(i)
                    queue += [b if a == i else a for a, b in self.links if i in (a, b)]
            yield [self.hubs[i] for i in sorted(group)]

    def settle(self):
        self.heal()
        checks = [Component(self, game, hubs) for game in GAMES for hubs in self.components(game)]
        everyone = Component(self, None, self.hubs)
        self.rounds(sync)
        for c in checks:
            if c.same_identity:
                c.check_records('log only', (ANNOUNCE,))
        self.rounds(digest_sync)
        self.rounds(sync)
        for c in checks:
            c.check_records('after digests', (ANNOUNCE, PROFILE))
            c.check_trust()
            c.check_evidence()
        if self.w.rules.identity == 'all' and everyone.identity_settled():
            self.covered['I1'] += 1
            if len({h.identity_state() for h in self.hubs}) != 1:
                everyone.found.add('I1')
        return set().union(everyone.found, *(c.found for c in checks))


class Component:
    """What one group of Hubs has to agree on, fixed when the network heals."""

    def __init__(self, history, game, hubs):
        self.history, self.game, self.hubs, self.found = history, game, hubs, set()
        self.owner_only = history.cur not in history.stolen
        stores = [h.live() for h in hubs]
        newest = [max((s[K] for s in stores if K in s), key=lambda r: r.ver)
                  for K in sorted({K for s in stores for K in s})]
        self.newest = [r for r in newest if self._not_early(r.ts)]
        pairs = [max((h.evidence[K] for h in hubs if K in h.evidence), key=lambda e: e[0].ver[:2])
                 for K in sorted({K for h in hubs for K in h.evidence})]
        self.pairs = [e for e in pairs if all(r.game == game for r in e)]
        self.settled = all(self._not_early(e[0].ts) for e in self.pairs)
        self.same_identity = len({h.identity_state() for h in hubs}) == 1
        # Identity also arrives through Hubs outside the group, so all of them count here.
        self.early_identity = not all(self._not_early(d.gen) for h in history.hubs
                                      for d in h.dels.values())

    def _not_early(self, ts):
        return all(ts <= h.now() + DELTA for h in self.hubs)

    def identity_settled(self):
        """No delegation was early at the start, and none is about to expire."""
        return not self.early_identity and all(h2.now() <= h.floor() + LIFE for h in self.hubs
                                               if h.dels for h2 in self.hubs)

    def valid(self, r):
        """Valid where the identity is known. Not knowing it is a failure, not an excuse."""
        codes = {h.validity(r) for h in self.hubs}
        allowed = {'ok', 'unknown_generation'} if self.identity_settled() else {'ok'}
        return 'ok' in codes and codes <= allowed

    def check_records(self, stage, kinds):
        if not self.owner_only:
            return
        for r in self.newest:
            if r.K[0] not in kinds or not self.valid(r):
                continue
            if len(r.K) == 3 and r.game != self.game:       # another key, not another version
                continue
            older = [h for h in self.hubs for old in [h.visible().get(r.K)]
                     if old and old.ver < r.ver and old.game == self.game]
            if r.deleted:
                self.history.covered[f'L1-tombstone {stage}'] += 1
                if older:
                    self.found.add('L1-tombstone')
            elif r.game != self.game:       # the server has left this game
                self.history.covered[f'M1 {stage}'] += 1
                if older:
                    self.found.add('M1')
            else:
                self.history.covered[f'L1 {stage}'] += 1
                for h in self.hubs:
                    top = h.hwm.get(r.K, (0,))
                    if top < r.ver or top == r.ver and r.K not in h.live():
                        self.found.add('L1')

    def check_trust(self):
        """K1: no Hub lists a record whose key another Hub of the group knows to be replaced."""
        if not self.identity_settled():
            return
        for h in self.hubs:
            for r in h.live().values():
                if r.game == self.game:
                    self.history.covered['K1'] += 1
                    if any(h2.validity(r) in ('old_generation', 'disputed', 'bad')
                           for h2 in self.hubs):
                        self.found.add('K1')

    def check_evidence(self):
        if not self.owner_only or not self.settled:
            return
        for e in self.pairs:
            if all(map(self.valid, e)):
                self.history.covered['E1'] += 1
                if any(e[0].K not in h.evidence for h in self.hubs):
                    self.found.add('E1')
        sets = {frozenset(r.h for e in h.evidence.values() for r in e
                          if r.game == self.game and self.valid(r)) for h in self.hubs}
        if len(sets) != 1:
            self.found.add('G1')


def run_scoped(seed, rules):
    return run_history(seed, rules, ScopedHistory)


VARIANTS = {
    'plan': PLAN_SCOPES,
    'plan, tombstones without scope dropped': without('tombstones_common', PLAN_SCOPES),
    'proposed': PROPOSED_SCOPES,
    'proposed, identity on demand': without('identity', value='known'),
    'proposed - R5': without('scope_in_key'),
    'proposed - R6': without('identity', value='plan'),
    'proposed - R7': without('reset_on_scope_change'),
    'proposed - R8': without('restore_dropped'),
}


if __name__ == '__main__':
    main(VARIANTS, ScopedHistory, coverage=('plan', 'proposed'))
