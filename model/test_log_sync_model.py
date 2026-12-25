#!/usr/bin/env python3
"""Named scenarios for log_sync_model.py. Run: python3 -m unittest discover -s model"""
import random
import unittest

import sync_model
from log_sync_model import (ADOPTED, ANNOUNCE, DELTA, H_LOG, PENDING_MAX, PLAN,
                            PLAN_RECONCILED, PROFILE, PROPOSED, Params, World,
                            broken, pull, run_history, sync)

A1 = (ANNOUNCE, 'a')
P1 = (PROFILE, 'p')


class Scenario(unittest.TestCase):
    def world(self, rules, offsets=(0, 0), t=100):
        w = World(rules, t=t)
        hubs = [w.hub(name, offset=o) for name, o in zip('ABCD', offsets)]
        self.d = w.delegation(gen=t, key='k1', h=1)
        for h in hubs:
            self.assertEqual(h.accept_delegation(self.d), 'ok')
        self.w = w
        return hubs

    def rec(self, h, K=A1, ts=None, **kw):
        return self.w.record(K, 100, 'k1', self.w.t if ts is None else ts, h=h, **kw)


class LogAndHeaders(Scenario):
    def test_new_record_travels_through_the_log(self):
        a, b = self.world(PLAN)
        a.accept(self.rec(10))
        sync(b, a)
        self.assertEqual(b.store[A1].h, 10)

    def test_known_body_is_not_requested_again(self):
        a, b, c = self.world(PLAN, (0, 0, 0))
        a.accept(self.rec(10)); c.accept(self.rec(10))
        sync(b, a)
        before = b.bodies_received
        sync(b, c)
        self.assertEqual(b.bodies_received, before)

    def test_older_version_is_not_requested(self):
        a, b = self.world(PLAN)
        a.accept(self.rec(10, ts=100)); b.accept(self.rec(11, ts=101))
        sync(b, a)
        self.assertEqual((b.bodies_received, b.store[A1].h), (0, 11))

    def test_tombstone_travels_through_the_log(self):
        a, b = self.world(PLAN)
        a.accept(self.rec(10)); sync(b, a)
        a.accept(self.rec(11, ts=101, deleted=True)); sync(b, a)
        self.assertEqual(b.visible(), {})
        self.assertTrue(b.store[A1].deleted)

    def test_superseded_body_answers_no_and_newer_header_follows(self):
        a, b = self.world(PLAN)
        a.accept(self.rec(10))
        session = pull(b, a)
        next(session)                              # B holds the header of 10, not yet the body
        a.accept(self.rec(11, ts=101))
        for _ in session:
            pass
        sync(b, a)
        self.assertEqual(b.store[A1].h, 11)

    def test_interrupted_batch_does_not_move_the_cursor(self):
        for rules, expected in ((PLAN, True), (broken('cursor_after_batch'), False)):
            a, b = self.world(rules)
            sync(b, a)
            a.accept(self.rec(10))
            session = pull(b, a)
            next(session)
            session.close()
            sync(b, a)
            self.assertEqual(A1 in b.store, expected)

    def test_false_header_cannot_insert_a_foreign_body(self):
        a, b = self.world(PLAN)
        forged = self.w.record(A1, 100, 'wrong key', 100, h=66)
        self.assertEqual(b.accept(forged), 'bad')
        self.assertEqual(b.store, {})


class Time(Scenario):
    def test_clock_set_back_does_not_bring_an_expired_record_back(self):
        for rules, expected in ((PLAN, 'expired'), (broken('monotonic_time'), 'ok')):
            a, = self.world(rules, (0,))
            old = self.rec(10)
            self.w.t += 20
            a.visible()
            a.offset = -20
            self.assertEqual(a.accept(old), expected)


class CursorReset(Scenario):
    def test_cursor_older_than_the_horizon_falls_back_to_heads(self):
        a, b = self.world(PLAN)
        sync(b, a)
        self.w.t += 1
        a.accept(self.rec(9, K=(ANNOUNCE, 'b')))
        self.w.t += H_LOG + 2
        a.accept(self.rec(10)); a.compact()
        resets = b.resets
        sync(b, a)
        self.assertEqual((b.resets, b.store[A1].h), (resets + 1, 10))

    def test_reused_log_positions_need_a_new_log_id(self):
        for rules, expected in ((PLAN, True), (broken('new_log_id_on_restart'), False)):
            a, b = self.world(rules)
            a.flush()
            a.accept(self.rec(10)); sync(b, a)
            a.crash()                              # position of 10 is lost and handed out again
            a.accept(self.rec(11, K=(ANNOUNCE, 'b')))
            sync(b, a)
            self.assertEqual((ANNOUNCE, 'b') in b.store, expected)

    def test_change_during_reconciliation_is_not_lost(self):
        for rules, expected in ((PLAN, True), (broken('head_before_reconcile'), False)):
            a, b = self.world(rules)
            session = pull(b, a)                   # no cursor yet: a reset
            for stage in session:
                if stage == 'heads received':
                    a.accept(self.rec(10))
            sync(b, a)
            self.assertEqual(A1 in b.store, expected)

    def test_heads_carry_tombstones(self):
        for rules, expected in ((PLAN, False), (broken('tombstones_in_heads'), True)):
            a, b = self.world(rules)
            b.accept(self.rec(10))
            a.accept(self.rec(11, ts=101, deleted=True))
            sync(b, a)
            self.assertEqual(A1 in b.visible(), expected)


class Conflicts(Scenario):
    def test_both_equivocating_records_reach_every_hub(self):
        for first, second in ((10, 11), (11, 10)):
            for rules, expected in ((PLAN, True), (broken('request_equal_version'), False)):
                a, b = self.world(rules)
                a.accept(self.rec(10)); b.accept(self.rec(10))
                a.accept(self.rec(11))
                sync(b, a)
                self.assertEqual(A1 in b.evidence, expected)
                self.assertEqual(b.store[A1].h, 10)

    def test_two_delegations_of_one_generation_reach_every_hub(self):
        for rules, expected in ((PLAN, 'disputed'), (broken('identity_by_generation'), 'ok')):
            a, b = self.world(rules)
            sync(b, a)
            other = self.w.delegation(gen=100, key='k2', h=2, ts=99)
            self.assertEqual(a.accept_delegation(other), 'ok')
            sync(b, a)
            self.assertEqual(b.identity_state()[1], expected)

    def test_larger_generation_resolves_a_dispute(self):
        a, b = self.world(PLAN)
        a.accept_delegation(self.w.delegation(gen=100, key='k2', h=2))
        sync(b, a)
        self.w.t += 1
        a.accept_delegation(self.w.delegation(gen=101, key='k3', h=3))
        sync(b, a)
        self.assertEqual(b.identity_state(), (101, 'ok', frozenset({3})))

    def test_compaction_by_key_alone_loses_half_of_the_pair(self):
        for rules, expected in ((PLAN, True), (broken('compaction_keeps_evidence'), False)):
            a, b = self.world(rules)
            sync(b, a)
            a.accept(self.rec(10)); sync(b, a)
            a.accept(self.rec(11)); a.accept(self.rec(9, K=(ANNOUNCE, 'b')))
            # B has 10. A third Hub's cursor position must still see both halves.
            c = self.w.hub('C'); c.accept_delegation(self.d)
            c.cursors['A'] = (a.log_id, 1)
            a.compact()
            sync(c, a)
            self.assertEqual(A1 in c.evidence, expected)


class Findings(Scenario):
    """Each case fails under the plan as written without regular reconciliation."""

    def test_f1_record_that_is_early_for_the_receiver_is_lost(self):
        for rules, expected in ((PLAN, 0), (PROPOSED, 12)):
            a, b = self.world(rules, (0, -2))      # both clocks and the author are within DELTA
            shown = 0
            sync(b, a)
            for i in range(12):                    # one announcement every 5 minutes
                a.accept(self.rec(10 + i, ts=self.w.t + DELTA))
                for _ in range(5):
                    self.w.t += 1
                    sync(b, a)
                shown += A1 in b.visible()
            self.assertEqual(shown, expected)

    def test_f1_lost_tombstone_leaves_the_server_listed(self):
        for rules, expected in ((PLAN, True), (PLAN_RECONCILED, False), (PROPOSED, False)):
            a, b = self.world(rules, (0, -2))
            r = self.rec(10); a.accept(r); b.accept(r)
            sync(b, a)
            a.accept(self.rec(11, ts=self.w.t + DELTA, deleted=True))
            for _ in range(4):
                self.w.t += 1
                sync(b, a)
            self.assertEqual(A1 in b.visible(), expected)

    def test_f1_clock_behind_by_more_than_delta_holds_the_cursor(self):
        for rules, expected in ((PLAN, False), (PROPOSED, True)):
            a, b = self.world(rules)
            sync(b, a)
            b.offset = -40
            self.w.t += 20                         # B stands still at 100
            a.accept(self.rec(10)); sync(b, a)
            b.offset = 0
            sync(b, a)
            self.assertEqual(A1 in b.store, expected)

    def test_f2_crash_keeps_cursors_but_loses_the_catalog(self):
        # B - A - C. B cannot supply the record that A read from C and lost.
        for rules, expected in ((PLAN, False), (PLAN_RECONCILED, True), (PROPOSED, True)):
            a, b, c = self.world(rules, (0, 0, 0))
            sync(a, c); sync(a, b); a.flush()
            c.accept(self.rec(10)); sync(a, c)
            self.assertIn(A1, a.store)
            a.crash()
            sync(a, b); sync(a, c)
            self.assertFalse(a.recovering)
            self.assertEqual(A1 in a.store, expected)

    def test_f3_newer_version_hides_the_evidence(self):
        for rules, expected in ((PLAN, False), (PLAN_RECONCILED, False), (PROPOSED, True)):
            a, b = self.world(rules)
            a.accept(self.rec(10)); a.accept(self.rec(11))
            b.accept(self.rec(12, ts=101))
            sync(b, a)
            self.assertEqual(A1 in b.evidence, expected)
            self.assertEqual(b.store[A1].h, 12)

    def test_f4_three_records_of_one_version_give_different_pairs(self):
        for rules, expected in ((PLAN, False), (PROPOSED, True)):
            a, b = self.world(rules)
            for h in (10, 11, 12): a.accept(self.rec(h))
            for h in (12, 11, 10): b.accept(self.rec(h))
            for _ in range(2):
                sync(b, a); sync(a, b)
            self.assertEqual({r.h for r in a.evidence[A1]} == {r.h for r in b.evidence[A1]}, expected)


class AdoptedRules(Scenario):
    """The wording that went into the plan after the findings (4.4 and 4.8 step 6)."""

    def test_findings_stay_fixed(self):
        a, b = self.world(ADOPTED, (0, -2))
        sync(b, a)
        a.accept(self.rec(10, ts=self.w.t + DELTA))
        self.w.t += 1
        sync(b, a)
        self.assertNotIn(A1, b.store)
        self.w.t += 1
        sync(b, a)
        self.assertIn(A1, b.store)

    def test_far_future_header_after_a_reset_keeps_the_hub_recovering(self):
        for rules, expected in ((ADOPTED, True), (broken('hold_after_reset', base=ADOPTED), False)):
            a, b = self.world(rules)
            b.wipe(); b.accept_delegation(self.d)
            b.offset = -40
            self.w.t += 20                         # B stands still at 100
            a.accept(self.rec(10)); sync(b, a)
            self.assertEqual(b.recovering, expected)
            b.offset = 0
            sync(b, a)
            self.assertEqual(A1 in b.store, expected)

    def test_full_pending_list_holds_the_cursor(self):
        keys = [(ANNOUNCE, str(i)) for i in range(PENDING_MAX + 1)]
        for rules, expected in ((ADOPTED, True), (broken('hold_when_full', base=ADOPTED), False)):
            a, b = self.world(rules, (0, -2))
            sync(b, a)
            for i, K in enumerate(keys):
                a.accept(self.rec(10 + i, K=K, ts=self.w.t + DELTA))
            sync(b, a)
            self.assertLessEqual(len(b.deferred['A']), PENDING_MAX)
            self.w.t += 2
            sync(b, a)
            self.assertEqual(all(K in b.store for K in keys), expected)

    def test_full_pending_list_is_emptied_while_the_cursor_is_held(self):
        for rules, expected in ((ADOPTED, True), (broken('pending_first', base=ADOPTED), False)):
            a, b = self.world(rules, (0, -2))
            sync(b, a)
            for i in range(PENDING_MAX):
                a.accept(self.rec(10 + i, K=(ANNOUNCE, str(i)), ts=self.w.t + DELTA))
            sync(b, a)
            self.w.t += 2                              # those two are acceptable now
            for i in range(PENDING_MAX + 1):           # and three newer ones are early again
                a.accept(self.rec(20 + i, K=(PROFILE, str(i)), ts=self.w.t + DELTA))
            sync(b, a)
            self.assertEqual((ANNOUNCE, '0') in b.store, expected)

    def test_expired_evidence_is_kept_but_not_served(self):
        for rules, served in ((ADOPTED, 0), (broken('serve_valid_evidence_only', base=ADOPTED), 2)):
            a, = self.world(rules, (0,))
            a.accept(self.rec(10, K=P1, life=20)); a.accept(self.rec(11, K=P1, life=20))
            self.w.t += 21
            digest = [hd for hd in a.serve_digest() if hd.K == P1]
            self.assertIn(P1, a.evidence)
            self.assertEqual((len(digest), len(a.serve_fetch(10))), (served, served))

    def test_record_refused_by_policy_for_now_is_requested_again(self):
        for rules, expected in ((ADOPTED, True), (broken('defer_policy_refusals', base=ADOPTED), False)):
            a, b = self.world(rules)
            sync(b, a)
            b.refused.add(A1)
            a.accept(self.rec(10, deleted=True)); sync(b, a)
            self.assertNotIn(A1, b.store)
            b.refused.clear()
            sync(b, a)
            self.assertEqual(A1 in b.store, expected)


class Agreement(unittest.TestCase):
    def test_same_decisions_as_the_original_model_under_arbitrary_delivery(self):
        params = Params(life=40, ttl={ANNOUNCE: 10}, delta=2)
        compared = 0
        for seed in range(3000):
            rnd = random.Random(seed)
            w = World(PLAN, t=1, params=params)
            new, old = w.hub('A'), sync_model.Hub('spec')
            dels, n = [], 0
            for _ in range(60):
                w.t += rnd.choice([0, 0, 1, 1, 2, 5, 15])
                old.clock = w.t
                n += 1
                if not dels or rnd.random() < 0.1:
                    dels.append((w.t if rnd.random() < 0.8 or not dels else dels[-1][0],
                                 rnd.choice([n, n, n, None]), n))
                if rnd.random() < 0.4:
                    g, k, h = rnd.choice(dels)
                    # the original keeps keys, not contents, so equal revocations are one item there
                    if k is None and any(x[1] is None and x[0] == g and x[2] != h for x in dels):
                        continue
                    new.accept_delegation(w.delegation(g, k, h)); old.recv_del((g, k))
                g, k, _ = rnd.choice(dels)
                ts = rnd.randint(max(g, w.t - 12), max(g, w.t) + 3)
                if ts > g + 40:                    # V3, which the original model omits
                    continue
                name, life, dele = rnd.choice('ab'), rnd.randint(1, 11), rnd.random() < 0.3
                new.accept(w.record((ANNOUNCE, name), g, k, ts, h=n, life=life, deleted=dele))
                # the original prefers the larger hash, the plan the smaller one
                old.recv(dict(K=name, gen=g, key=k, ts=ts, exp=ts + life, h=-n, **{'del': dele}))
                mine = {K[1]: (-r.h, r.deleted) for K, r in new.live().items()}
                self.assertEqual(mine, old.visible(), seed)
                compared += bool(mine)
        self.assertGreater(compared, 10000)

    def test_random_histories_are_reproducible(self):
        self.assertEqual([run_history(s, PLAN) for s in range(50)],
                         [run_history(s, PLAN) for s in range(50)])


if __name__ == '__main__':
    unittest.main()
