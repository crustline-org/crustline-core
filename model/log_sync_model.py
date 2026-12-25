#!/usr/bin/env python3
"""Executable model of Hub-to-Hub synchronization: change log, headers and cursors.

It extends sync_model.py, which checks the acceptance rules under arbitrary delivery, with the
delivery mechanism of section 4.8 of the architecture plan (revision 2.2). It answers one
question: do the properties of section 4.9 still hold when server announcements are never
reconciled regularly, and only travel through the log?

This is a model of rules, not an implementation of Crustline. Section numbers refer to the plan.
README.md in this directory describes the properties, the rule switches and the results.

Run:  python3 log_sync_model.py [--histories N] [--seed S] [--only NAME ...]
"""
import argparse
import multiprocessing
import random
from collections import Counter
from dataclasses import dataclass, field, replace
from typing import NamedTuple

# One unit of model time is one minute. Terms that are days long in the plan are scaled down,
# with their order kept: DELTA < TTL[announce] < H_LOG < TTL[profile] < LIFE.
ANNOUNCE, PROFILE, IDENTITY = 'announce', 'profile', 'identity'
DELTA = 5
TTL = {ANNOUNCE: 15, PROFILE: 40}
LIFE = 60                                   # D_max, the longest life of a delegation
H_LOG = 30                                  # log horizon
PENDING_MAX = 2                             # refused headers kept per neighbour, if bounded
PAGE = 4                                    # headers in one sync/log response
ID_KEY = (IDENTITY,)
TRANSIENT = ('future', 'unknown_generation', 'policy')  # refusals that can turn into acceptance


@dataclass(frozen=True)
class Params:
    life: int = LIFE
    ttl: dict = field(default_factory=lambda: dict(TTL))
    delta: int = DELTA
    h_log: int = H_LOG


@dataclass(frozen=True)
class Rules:
    # Rules of revision 2.2. Switching one off must produce a violation.
    request_equal_version: bool = True      # 4.8 step 1: equal (gen, ts), unknown hash
    identity_by_generation: bool = True     # 4.8 step 1: identity headers ignore ts
    cursor_after_batch: bool = True         # 4.8 step 5
    evidence_in_heads: bool = True          # 4.8, evidence in heads and digests
    compaction_keeps_evidence: bool = True  # the reading of 4.8 that keeps both halves of a pair
    new_log_id_on_restart: bool = True      # 4.8 and 4.10
    head_before_reconcile: bool = True      # 4.8, cursor reset step 2
    tombstones_in_heads: bool = True        # 4.6 and 4.8
    monotonic_time: bool = True             # 4.7a
    # The conditional rule that K-6 decides on.
    reconcile_announcements: bool = False
    # Changes proposed as a result of this model.
    defer_early: bool = False               # R1: a header refused only for now is not forgotten
    reset_cursors_on_recovery: bool = False  # R2: a Hub that lost data drops its own cursors
    forward_evidence: bool = False          # R3: evidence travels even when a newer version exists
    stable_evidence: bool = False           # R4: the evidence pair does not depend on order
    # The wording adopted in the plan, where it differs from the proposal.
    hold_by_header: bool = False            # the cursor stays on a header beyond now + 2 * DELTA
    bounded_pending: bool = False           # at most PENDING_MAX refused headers per neighbour
    keep_evidence_longer: bool = False      # a pair is kept as long as hwm, not while it is valid
    # Details of the adopted wording. Switching one off must produce a violation.
    hold_after_reset: bool = True           # the same applies to heads and digests after a reset
    hold_when_full: bool = True             # a full list holds the cursor
    pending_first: bool = True              # the list is emptied before the log is read
    serve_valid_evidence_only: bool = True  # a kept pair is served only while both are valid
    defer_policy_refusals: bool = True      # a temporary refusal by local policy is remembered
    restore_dropped: bool = False           # a version that policy made a Hub drop can return
    # Not a rule: histories also contain temporary refusals by local policy (4.2, class 2).
    temporary_refusals: bool = False


PLAN = Rules()
PLAN_RECONCILED = Rules(reconcile_announcements=True)
PROPOSED = Rules(defer_early=True, reset_cursors_on_recovery=True, forward_evidence=True,
                 stable_evidence=True)
ADOPTED = replace(PROPOSED, hold_by_header=True, bounded_pending=True, keep_evidence_longer=True)
ADOPTED_REFUSING = replace(ADOPTED, temporary_refusals=True)


def broken(*names, base=PLAN):
    return replace(base, **{n: False for n in names})


class Violation(Exception):
    pass


class Record(NamedTuple):
    K: tuple
    gen: int
    key: object
    ts: int
    exp: int
    deleted: bool
    h: int
    game: object = None                     # used by scope_model.py only

    @property
    def ver(self):                          # 4.3: at equal (gen, ts) the smaller hash is newer
        return (self.gen, self.ts, -self.h)


class Delegation(NamedTuple):
    gen: int
    key: object                             # None is a revocation
    ts: int
    h: int
    K = ID_KEY


class Header(NamedTuple):
    K: tuple
    gen: int
    ts: int
    h: int
    evidence: bool


def header(item, evidence=False):
    return Header(item.K, item.gen, item.ts, item.h, evidence)


class Entry(NamedTuple):
    pos: int
    at: int
    header: Header


class World:
    """True time, shared constants and a source of fresh log identifiers."""

    def __init__(self, rules, t=0, params=None):
        self.rules, self.t, self.p = rules, t, params or Params()
        self._log_ids = 0

    def hub(self, name, offset=0):
        return Hub(self, name, offset)

    def new_log_id(self):
        self._log_ids += 1
        return self._log_ids

    def delegation(self, gen, key, h, ts=None):
        return Delegation(gen, key, gen if ts is None else ts, h)

    def record(self, K, gen, key, ts, h, life=None, deleted=False):
        return Record(K, gen, key, ts, ts + (life or self.p.ttl[K[0]]), deleted, h)


class Hub:
    def __init__(self, world, name, offset=0):
        self.w, self.p, self.rules, self.name = world, world.p, world.rules, name
        self.offset = offset                # system clock minus true time
        self.t_max = 0
        self.refused = set()                # keys that local policy refuses for now
        self.bodies_received = self.resets = 0
        self.wipe(recovering=False)

    # --- storage. 11.7 splits it in two files with different durability ---------------------

    def wipe(self, recovering=True):
        """An empty database. t_max is stored apart from it (4.10)."""
        # File 1, flushed on every transaction.
        self.dels = {}                      # hash -> delegation; all of one generation, at most 2
        self.cursors = {}                   # neighbour -> (log_id, pos)
        self.deferred = {}                  # neighbour -> {hash: header}, stored with the cursor
        self.accepted_dels = set()          # checker state
        # File 2, flushed late. A crash returns it to the last flush.
        self.store, self.hwm, self.evidence = {}, {}, {}
        self.log, self.head, self.horizon = [], 0, 0
        self.best = {}                      # checker state
        self.flush()
        self.log_id = self.w.new_log_id()
        self.recovering = recovering

    def _catalog(self):
        return (dict(self.store), dict(self.hwm), dict(self.evidence), list(self.log),
                self.head, self.horizon, dict(self.best))

    def _load_catalog(self, c):
        self.store, self.hwm, self.evidence, self.log, self.best = (
            dict(c[0]), dict(c[1]), dict(c[2]), list(c[3]), dict(c[6]))
        self.head, self.horizon = c[4], c[5]

    def flush(self):
        self.flushed = self._catalog()

    def _recover(self):
        if self.rules.new_log_id_on_restart:
            self.log_id = self.w.new_log_id()
        if self.rules.reset_cursors_on_recovery:
            self.cursors, self.deferred = {}, {}
        self.recovering = True

    def crash(self):
        self._load_catalog(self.flushed)
        self._recover()

    def backup(self):
        return (dict(self.dels), dict(self.cursors),
                {n: dict(d) for n, d in self.deferred.items()}, set(self.accepted_dels),
                self._catalog())

    def restore(self, b):
        self.dels, self.cursors = dict(b[0]), dict(b[1])
        self.deferred, self.accepted_dels = {n: dict(d) for n, d in b[2].items()}, set(b[3])
        self._load_catalog(b[4])
        self.flush()
        self._recover()

    # --- time (4.7a) and expiry -------------------------------------------------------------

    def now(self):
        if not self.rules.monotonic_time:
            return self.w.t + self.offset
        self.t_max = max(self.t_max, self.w.t + self.offset)
        return self.t_max

    def gc(self):
        n = self.now()
        f = self.floor()
        if f is not None and f + self.p.life + self.p.delta < n:
            self.dels = {}
        self.hwm = {K: v for K, v in self.hwm.items()
                    if v[1] + self.p.ttl[K[0]] + self.p.delta >= n}
        self.store = {K: r for K, r in self.store.items() if self.validity(r) == 'ok'}
        if self.rules.keep_evidence_longer:
            self.evidence = {K: e for K, e in self.evidence.items()
                             if e[0].ts + self.p.ttl[K[0]] + self.p.delta >= n}
        else:
            self.evidence = {K: e for K, e in self.evidence.items() if self._valid_pair(e)}

    def _valid_pair(self, pair):
        return all(self.validity(r) == 'ok' for r in pair)

    def served_evidence(self):
        if self.rules.serve_valid_evidence_only:
            return {K: e for K, e in self.evidence.items() if self._valid_pair(e)}
        return self.evidence

    # --- class 1 validity and acceptance (4.2 - 4.5) ----------------------------------------

    def floor(self):
        return next(iter(self.dels.values())).gen if self.dels else None

    def identity_state(self):
        if not self.dels:
            return (None, 'none', frozenset())
        d = next(iter(self.dels.values()))
        status = 'disputed' if len(self.dels) > 1 else 'revoked' if d.key is None else 'ok'
        return (d.gen, status, frozenset(self.dels) if status == 'ok' else frozenset())

    def validity(self, r):
        n, f = self.now(), self.floor()
        if f is None or r.gen > f:
            return 'unknown_generation'
        if r.gen < f:
            return 'old_generation'
        if len(self.dels) > 1:
            return 'disputed'
        d = next(iter(self.dels.values()))
        if d.key is None or r.key != d.key or not r.gen <= r.ts <= r.gen + self.p.life:
            return 'bad'
        if not r.ts < r.exp <= r.ts + self.p.ttl[r.K[0]]:
            return 'bad'
        if r.exp <= n or n > f + self.p.life:
            return 'expired'
        return 'future' if r.ts > n + self.p.delta else 'ok'

    def accept_delegation(self, d):
        self.gc()
        n, f = self.now(), self.floor()
        if d.gen > n + self.p.delta:
            return 'future'
        if n > d.gen + self.p.life:
            return 'expired'
        if f is not None and d.gen < f:
            return 'stale'
        if d.h in self.dels:
            return 'duplicate'
        self.accepted_dels.add(d)
        if f != d.gen:
            self.dels = {d.h: d}
            self._append(header(d))
        else:
            kept = {**self.dels, d.h: d}
            if len(kept) > 2:               # one pair per slot
                if not self.rules.stable_evidence:
                    return 'extra'
                kept = {h: kept[h] for h in sorted(kept)[:2]}
            if kept != self.dels:
                self.dels = kept
                for x in kept.values():
                    self._append(header(x, evidence=True))
        self.gc()
        return 'ok'

    def accept(self, r):
        self.gc()
        code = self.validity(r)
        if code != 'ok':
            return code
        if r.K in self.refused:
            return 'policy'
        if not self.admits(r):
            return 'out_of_scope'
        top = self.hwm.get(r.K)
        if top is not None:
            if r.ver == top and (r.K in self.store or not self.rules.restore_dropped):
                return 'duplicate'
            if r.ver[:2] < top[:2]:
                return 'stale'
        current = self.store.get(r.K)
        conflict = top is not None and r.ver[:2] == top[:2] and r.ver != top
        if top is None or r.ver >= top:
            self.store[r.K], self.hwm[r.K] = r, r.ver
            if not conflict:
                self._append(header(r))
            self._check_accept(r)
        if conflict and current is not None:
            self._keep_evidence(current, r)
        elif conflict and self.store.get(r.K) is r:
            self._append(header(r))
        return 'ok'

    # Hooks for partial replication, see scope_model.py.
    def admits(self, r):
        return True

    def offers(self, hd, rx):
        return True

    def ask_identity(self, tx):
        return False

    def accept_pair(self, pair):
        """R3: two valid records with one (gen, ts) prove a conflict whatever the newest version is."""
        self.gc()
        codes = [self.validity(r) for r in pair]
        if pair[0].K in self.refused and 'ok' in codes:
            return 'policy'
        if not all(map(self.admits, pair)):
            return 'out_of_scope'
        if codes == ['ok', 'ok']:
            for r in pair:
                self.accept(r)
            if pair[0].ver[:2] < self.hwm[pair[0].K][:2]:
                self._keep_evidence(*pair)
            return 'ok'
        for r, code in zip(pair, codes):
            if code == 'ok':
                self.accept(r)
        return next((c for c in codes if c in TRANSIENT), codes[0])

    def _keep_evidence(self, a, b):
        old = self.evidence.get(a.K)
        pool = {a.h: a, b.h: b}
        if old:
            if old[0].ver[:2] > a.ver[:2]:
                return
            if old[0].ver[:2] == a.ver[:2]:
                if self.rules.stable_evidence:
                    pool.update({r.h: r for r in old})
                else:                       # "not more than one pair per key": the first stays
                    pool = {r.h: r for r in old}
        pair = tuple(pool[h] for h in sorted(pool)[:2])
        winner = self.store.get(a.K)
        if pair != old:
            self.evidence[a.K] = pair
            for r in reversed(pair):        # the smaller hash, which is the live one, goes last
                self._append(header(r, evidence=True))
        if winner is not None and winner.ver[:2] == a.ver[:2] and winner not in pair:
            self._append(header(winner))

    # --- checks made on every acceptance ----------------------------------------------------

    def _check_accept(self, r):
        if r.ver < self.best.get(r.K, r.ver):
            raise Violation('P1')
        self.best[r.K] = r.ver
        if r.gen < max(d.gen for d in self.accepted_dels):
            raise Violation('P2')

    def check_safety(self):
        """4.9 property 1, computed from what was accepted, not from the Hub's own state."""
        n = self.now()
        for r in self.live().values():
            top = max(d.gen for d in self.accepted_dels)
            keys = [d.key for d in self.accepted_dels if d.gen == top]
            if not (r.gen == top and keys == [r.key] and n <= top + self.p.life
                    and r.ts <= n + self.p.delta and r.exp > n):
                raise Violation('S1')

    def live(self):
        self.gc()
        return dict(self.store)

    def visible(self):
        return {K: r for K, r in self.live().items() if not r.deleted}

    # --- serving side of synchronization (4.8) ----------------------------------------------

    def _append(self, hd):
        self.head += 1
        self.log.append(Entry(self.head, self.now(), hd))

    def compact(self):
        self.gc()
        last, pairs = {}, {r.h for e in self.evidence.values() for r in e}
        if len(self.dels) > 1:
            pairs |= set(self.dels)
        for e in self.log:
            hd = e.header
            split = self.rules.compaction_keeps_evidence and hd.h in pairs
            last[(hd.K, hd.h if split else None)] = e
        kept = []
        for e in sorted(last.values()):
            if e.at < self.now() - self.p.h_log:
                self.horizon = max(self.horizon, e.pos)
            else:
                kept.append(e)
        self.log = kept

    def serve_log(self, cursor, rx=None):
        """(headers, position to continue from) or None, which stands for cursor_reset."""
        if cursor is None or cursor[0] != self.log_id or not self.horizon <= cursor[1] <= self.head:
            return None
        page = [e for e in self.log if e.pos > cursor[1] and self.offers(e.header, rx)]
        if len(page) > PAGE:
            return [e.header for e in page[:PAGE]], page[PAGE - 1].pos
        return [e.header for e in page], self.head

    def serve_head(self):
        return (self.log_id, self.head)

    def _record_headers(self, kind):
        self.gc()
        out = {}
        for K, r in self.store.items():
            if K[0] == kind and (self.rules.tombstones_in_heads or not r.deleted):
                out[r.h] = header(r)
        if self.rules.evidence_in_heads:
            for K, pair in self.served_evidence().items():
                if K[0] == kind:
                    out.update({r.h: header(r, evidence=True) for r in pair})
        return list(out.values())

    def serve_heads(self, rx=None):
        return [hd for hd in self._record_headers(ANNOUNCE) if self.offers(hd, rx)]

    def serve_digest(self, rx=None):
        """Digests only narrow down what is transferred, so the model compares full lists."""
        self.gc()
        dels = list(self.dels.values())
        if not self.rules.evidence_in_heads:
            dels = dels[:1]
        headers = [header(d, len(self.dels) > 1) for d in dels] + self._record_headers(PROFILE)
        return [hd for hd in headers if self.offers(hd, rx)]

    def serve_fetch(self, h):
        """A tuple of bodies. Empty is the answer 'no'. R3 answers with both halves of a pair."""
        self.gc()
        if h in self.dels:
            return (self.dels[h],)
        for pair in self.served_evidence().values():
            for r in pair:
                if r.h == h:
                    return pair if self.rules.forward_evidence else (r,)
        return tuple(r for r in self.store.values() if r.h == h)

    # --- receiving side ---------------------------------------------------------------------

    def wants(self, hd):
        """4.8 step 1: which headers are worth a request."""
        self.gc()
        if hd.K == ID_KEY:
            if hd.h in self.dels:
                return False
            f = self.floor()
            if f is None or hd.gen > f:
                return True
            if not self.rules.identity_by_generation:
                return hd.gen == f and hd.ts > max(d.ts for d in self.dels.values())
            if self.rules.stable_evidence and len(self.dels) == 2 and hd.h > max(self.dels):
                return False
            return hd.gen == f
        pair = self.evidence.get(hd.K, ())
        if any(r.h == hd.h for r in (*pair, *filter(None, [self.store.get(hd.K)]))):
            return False
        top = self.hwm.get(hd.K)
        if top is None or (hd.gen, hd.ts) > top[:2]:
            return True
        if self.rules.stable_evidence and pair and pair[0].ver[:2] == (hd.gen, hd.ts):
            return hd.h < max(r.h for r in pair)
        if (hd.gen, hd.ts) == top[:2]:
            return self.rules.request_equal_version or -hd.h > top[2]
        return (self.rules.forward_evidence and hd.evidence
                and (not pair or pair[0].ver[:2] < (hd.gen, hd.ts)))

    def take(self, hd, bodies):
        """Apply the bodies received for one header. The header itself is only a hint."""
        self.bodies_received += len(bodies)
        body = next((b for b in bodies if b.h == hd.h), None)
        if body is None:
            return 'no'
        if isinstance(body, Delegation):
            return self.accept_delegation(body)
        if len(bodies) == 2 and all(isinstance(b, Record) for b in bodies):
            a, b = bodies
            if a.K == b.K and a.ver[:2] == b.ver[:2] and a.h != b.h:
                return self.accept_pair(bodies)
        return self.accept(body)


# --- one synchronization session -----------------------------------------------------------
# Sessions are generators. Every yield is a point where time passes, other Hubs act, or the
# connection breaks, so a session never sees a frozen neighbour.

def _process(rx, tx, headers):
    """Request and apply what the headers offer. Returns True if the cursor must stay."""
    ordered = sorted(headers, key=lambda hd: hd.K != ID_KEY)        # identity first
    ids = [hd for hd in ordered if hd.K == ID_KEY]
    hold = False
    for group in (ids, ordered[len(ids):]):
        waiting = rx.deferred.get(tx.name, {})
        for hd in group:
            if not rx.wants(hd):
                waiting.pop(hd.h, None)
        wanted = [hd for hd in group if rx.wants(hd)]
        if not wanted:
            continue
        answers = [(hd, tx.serve_fetch(hd.h)) for hd in wanted]
        yield 'bodies received'
        for hd, bodies in answers:
            code = rx.take(hd, bodies)
            if code == 'unknown_generation' and rx.ask_identity(tx):
                code = rx.take(hd, bodies)
            waiting = rx.deferred.setdefault(tx.name, {})
            waiting.pop(hd.h, None)
            if code not in TRANSIENT or not rx.rules.defer_early:
                continue
            if code == 'policy' and not rx.rules.defer_policy_refusals:
                continue
            if max(hd.gen, hd.ts) > rx.now() + 2 * rx.p.delta:
                hold |= rx.rules.hold_by_header
            elif rx.rules.bounded_pending and len(waiting) >= PENDING_MAX:
                hold |= rx.rules.hold_when_full
            else:
                waiting[hd.h] = hd
    return hold


def _may_advance(rx, tx_time, hold):
    """R1: beyond DELTA the receiver cannot tell what is early, so the cursor stays."""
    if not rx.rules.defer_early or rx.rules.hold_by_header:
        return not hold
    return not hold and tx_time - rx.now() <= rx.p.delta


def pull(rx, tx):
    """rx reads the change log of tx. Yields the stage reached."""
    if rx.rules.bounded_pending and rx.rules.pending_first:
        # Refused headers come first and even if the cursor is held. Otherwise a full list holds
        # the cursor, and the held cursor keeps the list from being emptied.
        yield from _process(rx, tx, list(rx.deferred.get(tx.name, {}).values()))
    cursor = rx.cursors.get(tx.name)
    waiting = list(rx.deferred.get(tx.name, {}).values())
    tx_time = tx.now()
    page = None if rx.recovering else tx.serve_log(cursor, rx)
    if page is None:
        rx.resets += 1
        rx.cursors.pop(tx.name, None)
        head = tx.serve_head()
        headers = tx.serve_digest(rx)
        yield 'digest received'
        hold = yield from _process(rx, tx, headers)
        headers, tx_time = tx.serve_heads(rx), max(tx_time, tx.now())
        yield 'heads received'
        hold |= yield from _process(rx, tx, headers)
        if not rx.rules.head_before_reconcile:
            head = tx.serve_head()
        if rx.rules.hold_after_reset and not _may_advance(rx, tx_time, hold):
            return
        cursor = rx.cursors[tx.name] = head
        if rx.recovering:
            rx.recovering = False
            if rx.rules.new_log_id_on_restart:
                rx.log_id = rx.w.new_log_id()
        tx_time = tx.now()
        page = tx.serve_log(cursor, rx)
    while page is not None:
        headers, pos = page
        if not rx.rules.cursor_after_batch:
            rx.cursors[tx.name] = (cursor[0], pos)
        yield 'headers received'
        hold = yield from _process(rx, tx, headers)
        if not _may_advance(rx, tx_time, hold):
            return
        done = pos == cursor[1] or len(headers) < PAGE
        cursor = rx.cursors[tx.name] = (cursor[0], pos)
        if done:
            break
        tx_time = tx.now()
        page = tx.serve_log(cursor, rx)
    yield from _process(rx, tx, waiting)


def digest_sync(rx, tx):
    """Regular reconciliation of long-lived records."""
    headers = tx.serve_digest(rx)
    yield 'digest received'
    yield from _process(rx, tx, headers)


def heads_sync(rx, tx):
    """Regular reconciliation of announcements, the mechanism whose removal is being tested."""
    headers = tx.serve_heads(rx)
    yield 'heads received'
    yield from _process(rx, tx, headers)


def sync(rx, tx):
    """One undisturbed exchange. Regular reconciliation is included where the rules have it."""
    for _ in pull(rx, tx):
        pass
    if rx.rules.reconcile_announcements:
        for _ in heads_sync(rx, tx):
            pass


class Liar:
    """A neighbour that answers with false headers, old records and random positions."""
    name = 'liar'

    def __init__(self, world, rnd, items):
        self.w, self.rnd, self.items = world, rnd, items

    def now(self):
        return self.w.t + self.rnd.randint(-10, 10)

    def _headers(self, rx=None):
        out = []
        for x in self.rnd.sample(self.items, min(len(self.items), 3)):
            hd = header(x, self.rnd.random() < 0.5)
            if self.rnd.random() < 0.5:
                hd = hd._replace(gen=hd.gen + self.rnd.randint(-9, 9),
                                 ts=hd.ts + self.rnd.randint(-9, 9))
            out.append(hd)
        return out

    def serve_log(self, cursor, rx=None):
        if cursor is None or self.rnd.random() < 0.2:
            return None
        return self._headers(), self.rnd.randint(0, 99)

    def serve_head(self):
        return (self.rnd.randint(0, 9), self.rnd.randint(0, 99))

    serve_digest = serve_heads = _headers

    def serve_fetch(self, h):
        if self.rnd.random() < 0.3 or not self.items:
            return ()
        if self.rnd.random() < 0.3:
            return tuple(self.rnd.choices(self.items, k=self.rnd.randint(1, 2)))
        return tuple(x for x in self.items if x.h == h)


# --- random adversarial histories ----------------------------------------------------------

TOPOLOGIES = (                              # hubs, links, diameter
    (2, ((0, 1),), 1),
    (3, ((0, 1), (1, 2)), 2),
    (3, ((0, 1), (1, 2), (0, 2)), 1),
    (4, ((0, 1), (1, 2), (2, 3)), 3),
    (4, ((0, 1), (0, 2), (0, 3)), 2),
    (4, ((0, 1), (1, 2), (2, 3), (3, 0)), 2),
)
KEYS = ((ANNOUNCE, 'a'), (ANNOUNCE, 'b'), (PROFILE, 'p'))


class History:
    def __init__(self, seed, rules):
        self.rnd = rnd = random.Random(seed)
        self.w = self.make_world(rules)
        n, self.links, self.diameter = rnd.choice(TOPOLOGIES)
        # Every clock is within DELTA of every other one. The author may be early by up to DELTA.
        self.hubs = [self.w.hub(f'H{i}', offset=rnd.randint(-2, 2)) for i in range(n)]
        self.normal = [h.offset for h in self.hubs]
        self.author = rnd.randint(-2, 5)
        self.up = set(self.links)
        self.items, self.used = [], set()
        self.liar = Liar(self.w, rnd, self.items) if rnd.random() < 0.3 else None
        self.sessions = []                  # (receiver, sender, generator)
        self.backups = {}
        self.cur, self.stolen = None, set()
        self.last = {}                      # key -> last record of the owner
        self.covered = Counter()
        # A separate source, so that a seed gives the same history with and without refusals.
        self.policy = random.Random(f'policy {seed}') if rules.temporary_refusals else None

    def make_world(self, rules):
        return World(rules, t=100)

    # The hash is random, so neither side of a conflict is systematically the winner.
    def new_hash(self):
        while True:
            h = self.rnd.randrange(1 << 30)
            if h not in self.used:
                self.used.add(h)
                return h

    def deliver(self, hub, item):
        if isinstance(item, Delegation):
            hub.accept_delegation(item)
        else:
            hub.accept(item)

    def publish(self, *items):
        self.items.extend(items)
        for hub in self.rnd.sample(self.hubs, self.rnd.randint(1, len(self.hubs))):
            if self.cur and self.rnd.random() < 0.7:
                hub.accept_delegation(self.cur)
            chosen = [x for x in items if len(items) == 1 or self.rnd.random() < 0.7]
            self.rnd.shuffle(chosen)
            for x in chosen:
                self.deliver(hub, x)

    # --- events ---

    def owner_delegates(self):
        rnd, t = self.rnd, self.w.t + self.author
        if self.cur and rnd.random() < 0.3:                     # mistake: the same generation
            twins = [self.w.delegation(self.cur.gen, self.new_hash(), self.new_hash(),
                                       ts=self.cur.gen + rnd.randint(-3, 3))
                     for _ in range(rnd.choice([1, 1, 2]))]
            return self.publish(*twins)
        gen = max(t, self.cur.gen + 1) if self.cur else t
        key = None if rnd.random() < 0.1 else self.cur.key if self.cur and rnd.random() < 0.3 \
            else self.new_hash()
        self.cur, self.last = self.w.delegation(gen, key, self.new_hash()), {}
        self.publish(self.cur)

    def owner_publishes(self):
        if not self.cur or self.cur.key is None:
            return
        self.publish_version(self.rnd.choice(KEYS))

    def publish_version(self, K, deleted=None):
        rnd = self.rnd
        prev = self.last.get(K)
        ts = max(self.w.t + self.author, self.cur.gen, prev.ts + 1 if prev else 0)
        ttl = TTL[K[0]]
        deleted = rnd.random() < 0.25 if deleted is None else deleted
        life = ttl if deleted or rnd.random() < 0.6 else rnd.randint(ttl // 3, ttl)
        life = min(ttl, max(life, prev.exp - ts if prev else 0))            # author rule A1
        copies = rnd.choice([2, 2, 3]) if rnd.random() < 0.2 else 1         # signed twice
        records = [self.w.record(K, self.cur.gen, self.cur.key, ts, self.new_hash(), life, deleted)
                   for _ in range(copies)]
        self.last[K] = records[0]
        self.publish(*records)

    def adversary(self):
        rnd = self.rnd
        if self.cur and self.cur.key is not None and rnd.random() < 0.15:
            self.stolen.add(self.cur)
        if self.stolen and rnd.random() < 0.6:
            d = rnd.choice(sorted(self.stolen))
            K = self.forged_key()
            self.items.append(self.w.record(K, d.gen, d.key, self.w.t + rnd.randint(-40, 8),
                                            self.new_hash(), rnd.randint(1, TTL[K[0]] + 1),
                                            rnd.random() < 0.3))
            self.deliver(rnd.choice(self.hubs), self.items[-1])
        elif self.items:                                        # replay of anything ever signed
            self.deliver(rnd.choice(self.hubs), rnd.choice(self.items))

    def forged_key(self):
        return self.rnd.choice(KEYS)

    def drop_sessions(self, hub):
        self.sessions = [s for s in self.sessions if hub not in s[:2]]

    def hub_event(self):
        rnd = self.rnd
        i = rnd.randrange(len(self.hubs))
        hub, a = self.hubs[i], rnd.random()
        if a < 0.45:
            hub.flush()
            hub.compact()
        elif a < 0.60:
            hub.crash()
            self.drop_sessions(hub)
        elif a < 0.65:
            hub.wipe()
            self.drop_sessions(hub)
        elif a < 0.75:
            self.backups[i] = hub.backup()
        elif a < 0.80 and i in self.backups:
            hub.restore(self.backups[i])
            self.drop_sessions(hub)
        elif a < 0.90:                                          # clock set back, then repaired
            hub.offset = self.normal[i] if hub.offset != self.normal[i] \
                else self.normal[i] - rnd.randint(1, 60)
        else:                                                   # partition starts or heals
            self.up ^= {rnd.choice(self.links)}

    def start_session(self):
        rnd = self.rnd
        if self.liar and rnd.random() < 0.15:
            rx, tx = rnd.choice(self.hubs), self.liar
        elif self.up:
            i, j = rnd.sample(rnd.choice(sorted(self.up)), 2)
            rx, tx = self.hubs[i], self.hubs[j]
        else:
            return
        if any(s[:2] == (rx, tx) for s in self.sessions):
            return
        a = rnd.random()
        kind = digest_sync if a < 0.1 else pull
        if self.w.rules.reconcile_announcements and a > 0.9:
            kind = heads_sync
        self.sessions.append((rx, tx, kind(rx, tx)))

    def step_sessions(self):
        for s in list(self.sessions):
            for _ in range(self.rnd.choice([0, 1, 1, 9])):
                if s in self.sessions and next(s[2], None) is None:
                    self.sessions.remove(s)
            if s in self.sessions and self.rnd.random() < 0.05:  # connection breaks
                self.sessions.remove(s)

    def policy_event(self):
        if self.policy and self.policy.random() < 0.15:         # a refusal starts or ends
            self.policy.choice(self.hubs).refused ^= {self.policy.choice(KEYS)}

    # --- run ---

    def run(self):
        rnd = self.rnd
        for _ in range(rnd.randint(15, 60)):
            self.w.t += rnd.choice([0, 0, 1, 1, 1, 2, 5]) if rnd.random() < 0.97 else 35
            a = rnd.random()
            if not self.cur or a < 0.08:
                self.owner_delegates()
            elif a < 0.40:
                self.owner_publishes()
            elif a < 0.50:
                self.adversary()
            elif a < 0.65:
                self.hub_event()
            self.policy_event()
            for _ in range(rnd.randint(0, 3)):
                self.start_session()
            self.step_sessions()
            for h in self.hubs:
                h.check_safety()
        return self.settle()

    def rounds(self, kind):
        """diameter rounds. In each one every link synchronizes once, in both directions."""
        for _ in range(self.diameter):
            self.w.t += self.rnd.choice([0, 0, 1])
            pairs = [(self.hubs[i], self.hubs[j]) for a, b in self.links for i, j in ((a, b), (b, a))]
            self.rnd.shuffle(pairs)
            for rx, tx in pairs:
                if self.liar and self.rnd.random() < 0.3:
                    sync(rx, self.liar)
                if kind is sync:
                    sync(rx, tx)
                else:
                    for _ in kind(rx, tx):
                        pass
            for h in self.hubs:
                h.check_safety()

    def heal(self):
        self.sessions.clear()
        for h, offset in zip(self.hubs, self.normal):
            h.offset = offset
            h.refused.clear()
        if self.liar:                       # it still lies, but a withheld item would be news
            self.liar.items = sorted({x for h in self.hubs for x in (
                *h.dels.values(), *h.store.values(), *(r for e in h.evidence.values() for r in e))},
                key=lambda x: x.h)

    def settle(self):
        """The network heals and nothing new is published. 4.9 promises convergence in d rounds."""
        self.heal()
        hubs, found = self.hubs, set()

        def everywhere(r):
            return all(h.validity(r) == 'ok' for h in hubs)

        def not_early(r):
            return all(r.ts <= h.now() + DELTA for h in hubs)

        stores = [h.live() for h in hubs]
        newest = [max((s[K] for s in stores if K in s), key=lambda r: r.ver)
                  for K in KEYS if any(K in s for s in stores)]
        pairs = [max((h.evidence[K] for h in hubs if K in h.evidence), key=lambda e: e[0].ver[:2])
                 for K in KEYS if any(K in h.evidence for h in hubs)]
        newest = [r for r in newest if not_early(r)]
        settled = all(not_early(e[0]) for e in pairs)
        pairs = [e for e in pairs if not_early(e[0])]
        same_identity = len({h.identity_state() for h in hubs}) == 1
        early_identity = any(d.gen > h2.now() + DELTA
                             for h in hubs for d in h.dels.values() for h2 in hubs)

        def check(stage, kinds):
            for r in newest:
                if r.K[0] in kinds and everywhere(r):
                    self.covered[f'L1 {stage}'] += 1
                    if any(h.hwm.get(r.K, (0,)) < r.ver for h in hubs):
                        found.add('L1-tombstone' if r.deleted else 'L1')
            for e in pairs:
                if e[0].K[0] in kinds and all(map(everywhere, e)):
                    self.covered[f'E1 {stage}'] += 1
                    if any(e[0].K not in h.evidence for h in hubs):
                        found.add('E1')

        self.rounds(sync)                   # the log alone, under the precondition of 4.9
        if self.cur not in self.stolen and same_identity:
            check('log only', (ANNOUNCE,))
        self.rounds(digest_sync)            # long-lived records keep their digests
        # Expired delegations are kept for DELTA longer, and Hubs drop them at different moments.
        alive = not early_identity and all(h2.now() <= h.floor() + LIFE for h in hubs if h.dels
                                           for h2 in hubs)
        self.covered['I1'] += alive
        if alive and len({h.identity_state() for h in hubs}) != 1:
            found.add('I1')
        self.rounds(sync)                   # announcements that waited for an identity record
        if self.cur not in self.stolen:
            check('after digests', (ANNOUNCE, PROFILE))
            sets = [frozenset(r.h for e in h.evidence.values() for r in e if everywhere(r))
                    | frozenset(h.dels if alive and len(h.dels) > 1 else ()) for h in hubs]
            self.covered['G1'] += settled and any(sets)
            # Evidence that every Hub would refuse, served by some Hubs only, never reconciles.
            served = [{hd.h for hd in h.serve_digest() if hd.evidence and hd.K != ID_KEY}
                      for h in hubs]
            kept = {r.h: r for h in hubs for e in h.evidence.values() for r in e}
            if any(all(h.validity(kept[x]) != 'ok' for h in hubs)
                   for x in set().union(*served) - set.intersection(*served)):
                found.add('G2')
            if settled and len(set(sets)) != 1:
                found.add('G1')
        return found


def run_history(seed, rules, kind=History):
    """(sorted violations, coverage) of one random history."""
    history = kind(seed, rules)
    try:
        found = history.run()
    except Violation as e:
        found = {str(e)}
    return sorted(found), dict(history.covered)


# --- command line --------------------------------------------------------------------------

VARIANTS = {
    'plan, reconciled': PLAN_RECONCILED,
    'plan': PLAN,
    'plan + R1': replace(PLAN, defer_early=True),
    'plan + R2': replace(PLAN, reset_cursors_on_recovery=True),
    'plan + R1 + R2': replace(PLAN, defer_early=True, reset_cursors_on_recovery=True),
    'proposed': PROPOSED,
    **{f'proposed - {label}': broken(name, base=PROPOSED) for label, name in (
        ('R1', 'defer_early'), ('R2', 'reset_cursors_on_recovery'),
        ('R3', 'forward_evidence'), ('R4', 'stable_evidence'))},
    **{f'proposed - {name}': broken(name, base=PROPOSED) for name in (
        'request_equal_version', 'identity_by_generation', 'cursor_after_batch',
        'evidence_in_heads', 'compaction_keeps_evidence', 'new_log_id_on_restart',
        'head_before_reconcile', 'tombstones_in_heads', 'monotonic_time')},
    'adopted': ADOPTED,
    'adopted, refusals': ADOPTED_REFUSING,
    **{f'adopted - {name}': broken(name, base=ADOPTED) for name in (
        'hold_after_reset', 'hold_when_full', 'pending_first', 'serve_valid_evidence_only')},
    'adopted, refusals - defer_policy_refusals': broken('defer_policy_refusals',
                                                        base=ADOPTED_REFUSING),
}


def _chunk(job):
    kind, rules, first, count = job
    found, covered = Counter(), Counter()
    for seed in range(first, first + count):
        violations, cover = run_history(seed, rules, kind)
        found.update(violations)
        found['any'] += bool(violations)
        covered.update(cover)
    return found, covered


def main(variants=VARIANTS, kind=History, coverage=('plan', 'proposed', 'adopted',
                                                    'adopted, refusals')):
    ap = argparse.ArgumentParser(description='Check synchronization rules on random histories.')
    ap.add_argument('--histories', type=int, default=20000)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--only', nargs='*', choices=variants, metavar='NAME',
                    help='variants to run: ' + '; '.join(variants))
    args = ap.parse_args()
    step = 250
    with multiprocessing.Pool() as pool:
        for name in args.only or variants:
            jobs = [(kind, variants[name], s, min(step, args.seed + args.histories - s))
                    for s in range(args.seed, args.seed + args.histories, step)]
            found, covered = Counter(), Counter()
            for f, c in pool.imap_unordered(_chunk, jobs):
                found.update(f)
                covered.update(c)
            failed = found.pop('any', 0)
            detail = ', '.join(f'{k}: {v}' for k, v in sorted(found.items())) or 'none'
            print(f'{name:42s} histories={args.histories} failed={failed} violations: {detail}',
                  flush=True)
            if name in coverage:
                print('  checks made: ' + ', '.join(f'{k}: {v}' for k, v in sorted(covered.items())))


if __name__ == '__main__':
    main()
