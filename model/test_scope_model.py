#!/usr/bin/env python3
"""Named scenarios for scope_model.py. Run: python3 -m unittest discover -s model"""
import unittest

from log_sync_model import ANNOUNCE, PROFILE, digest_sync, sync
from scope_model import (PLAN_SCOPES, PROPOSED_SCOPES, ScopedWorld, X, Y, run_scoped, without)

ALL = frozenset({X, Y})


class Scenario(unittest.TestCase):
    def world(self, rules, *scopes):
        self.w = w = ScopedWorld(rules, t=100)
        hubs = [w.hub(n) for n in 'ABCD'[:len(scopes)]]
        for h, s in zip(hubs, scopes):
            h.scope = frozenset(s)
        self.d = w.delegation(gen=100, key='k1', h=1)
        return hubs

    def know(self, *hubs):
        for h in hubs:
            h.accept_delegation(self.d)

    def rec(self, h, game, ts=None, kind=ANNOUNCE, gen=100, key='k1', **kw):
        return self.w.version(kind, 'a', game, gen, key, self.w.t if ts is None else ts, h, **kw)

    def exchange(self, rx, tx):
        sync(rx, tx)
        for _ in digest_sync(rx, tx):
            pass
        sync(rx, tx)

    def games(self, hub):
        return {r.game for r in hub.visible().values()}

    def test_partial_hub_stores_only_its_games(self):
        for rules in (PLAN_SCOPES, PROPOSED_SCOPES):
            a, b = self.world(rules, ALL, {X}); self.know(a, b)
            a.accept(self.rec(10, X)); a.accept(self.rec(11, Y, kind=PROFILE))
            self.exchange(b, a)
            self.assertEqual(self.games(b), {X})
            self.assertEqual(b.accept(self.rec(12, Y, kind=PROFILE)), 'out_of_scope')

    def test_deletion_reaches_a_partial_hub(self):
        for rules, expected in ((PLAN_SCOPES, set()), (PROPOSED_SCOPES, set()),
                                (without('tombstones_common', PLAN_SCOPES), {X})):
            a, b = self.world(rules, ALL, {X}); self.know(a, b)
            a.accept(self.rec(10, X)); sync(b, a)
            a.accept(self.rec(11, X, ts=101, deleted=True)); self.exchange(b, a)
            self.assertEqual(self.games(b), expected)

    def test_server_that_changes_its_game_leaves_the_old_list(self):
        for rules, expected in ((PLAN_SCOPES, {X}), (PROPOSED_SCOPES, set())):
            a, b = self.world(rules, ALL, {X}); self.know(a, b)
            a.accept(self.rec(10, X, kind=PROFILE)); self.exchange(b, a)
            if rules.scope_in_key:                 # the author deletes the record of the old game
                a.accept(self.rec(11, X, ts=101, kind=PROFILE, deleted=True))
            a.accept(self.rec(12, Y, ts=101, kind=PROFILE)); self.exchange(b, a)
            self.assertEqual(self.games(b), expected)

    def test_revocation_reaches_a_partial_hub(self):
        for rules, trusted in ((PLAN_SCOPES, True), (PROPOSED_SCOPES, False),
                               (without('identity', PROPOSED_SCOPES, 'known'), False)):
            a, b = self.world(rules, ALL, {X}); self.know(a, b)
            a.accept(self.rec(10, X, kind=PROFILE)); self.exchange(b, a)
            self.w.t += 1
            a.accept_delegation(self.w.delegation(gen=101, key=None, h=2))
            self.exchange(b, a)
            self.assertEqual(bool(b.live()), trusted)
            stolen = self.rec(11, X, ts=102)       # the thief goes on publishing
            self.assertEqual(b.accept(stolen) == 'ok', trusted)

    def test_identity_arrives_with_the_first_record_in_scope(self):
        for rules, expected in ((PLAN_SCOPES, False), (PROPOSED_SCOPES, True),
                                (without('identity', PROPOSED_SCOPES, 'known'), True)):
            a, b = self.world(rules, ALL, {X}); self.know(a)
            a.accept(self.rec(10, Y)); sync(b, a)
            a.accept(self.rec(11, X, ts=101)); sync(b, a)
            self.assertEqual(self.games(b) == {X}, expected)

    def test_wider_scope_reads_what_the_cursor_already_passed(self):
        for rules, expected in ((PLAN_SCOPES, {X}), (PROPOSED_SCOPES, {X, Y}),
                                (without('reset_on_scope_change', PROPOSED_SCOPES), {X})):
            a, b = self.world(rules, ALL, {X}); self.know(a, b)
            a.accept(self.rec(10, X)); a.accept(self.rec(11, Y, kind=PROFILE))
            sync(b, a)
            b.set_scope(ALL)
            sync(b, a)
            self.assertEqual(self.games(b), expected)

    def test_scope_that_was_narrowed_can_be_widened_again(self):
        for rules, expected in ((PROPOSED_SCOPES, {Y}),
                                (without('restore_dropped', PROPOSED_SCOPES), set())):
            a, b = self.world(rules, ALL, ALL); self.know(a, b)
            a.accept(self.rec(10, Y)); sync(b, a)
            b.set_scope({X}); self.assertEqual(self.games(b), set())
            b.set_scope(ALL); sync(b, a)
            self.assertEqual(self.games(b), expected)


class Histories(unittest.TestCase):
    def test_reproducible(self):
        self.assertEqual([run_scoped(s, PLAN_SCOPES) for s in range(40)],
                         [run_scoped(s, PLAN_SCOPES) for s in range(40)])


if __name__ == '__main__':
    unittest.main()
