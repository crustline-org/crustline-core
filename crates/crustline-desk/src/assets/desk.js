// The page of the desk. Everything that servers say comes from strangers, so it
// is only ever set as text, never as HTML.

import { RUSSIAN } from '/russian.js';

const SESSION = 'crustline-desk';
const REFRESH_MS = 60_000;

const isRussian = navigator.language.toLowerCase().startsWith('ru');

/** A text in the language of the browser. `{0}` is the first value. */
const t = (text, ...values) =>
  ((isRussian && RUSSIAN[text]) || text).replace(/\{(\d)\}/g, (_, index) => values[index]);

const byId = (id) => document.getElementById(id);

function h(tag, attributes = {}, ...children) {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (name.startsWith('on')) element.addEventListener(name.slice(2), value);
    else if (value === true) element.setAttribute(name, '');
    else if (value !== false && value != null) element.setAttribute(name, value);
  }
  element.append(...children.flat(Infinity).filter((child) => child != null && child !== false));
  return element;
}

/** Text of a server. It cannot turn the text around it, and shows what is hidden. */
const foreign = (text) =>
  h('bdi', {}, text.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, (c) => `⟨U+${c.codePointAt(0).toString(16).toUpperCase().padStart(4, '0')}⟩`));

// Requests

const EXPLAINED = {
  outdated: 'This has changed in the meantime. Look at it again.',
  gone: 'No Hub lists this server now.',
  incomplete: 'The join screen could not be read. Ask the Hubs again.',
  'no-picture': 'No Hub has the picture, so you cannot see what you would approve. Ask again in a minute.',
  busy: 'The list is being published already.',
};

class SignedOut extends Error {}

async function request(path, body, method = body === undefined ? 'GET' : 'POST') {
  const headers = { authorization: `Bearer ${sessionStorage.getItem(SESSION)}` };
  if (body !== undefined) headers['content-type'] = 'application/json';
  let response;
  try {
    response = await fetch(`/api/${path}`, { method, headers, body: body && JSON.stringify(body) });
  } catch {
    throw new Error(t('The program does not answer. Is it still running?'));
  }
  if (response.ok) return response;
  const { code, detail } = await response.json().catch(() => ({}));
  if (response.status === 401) throw new SignedOut();
  throw Object.assign(new Error(EXPLAINED[code] ? t(EXPLAINED[code]) : (detail ?? t('The program answered {0}', response.status))), { code });
}

const api = async (path, body) => (await request(path, body)).json();

// Pictures

const pictures = new Map();

function picture(hash) {
  const place = h('div', { class: 'hint' }, hash ? t('Loading') : t('No picture'));
  if (!hash) return place;
  if (!pictures.has(hash)) {
    pictures.set(hash, request(`pictures/${hash}`).then((answer) => answer.blob()).then((blob) => URL.createObjectURL(blob)));
  }
  pictures.get(hash).then(
    (src) => {
      const image = h('img', { class: 'shot', alt: '', src });
      image.onerror = () => place.replaceChildren(t('This picture cannot be shown'));
      place.replaceChildren(image);
    },
    () => {
      pictures.delete(hash);
      place.replaceChildren(t('No Hub has this picture'));
    },
  );
  return place;
}

// Formats

const locale = isRussian ? 'ru' : 'en-GB';
const dateTime = new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle: 'short' });
const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
const shortKey = (key) => `${key.slice(0, 8)}…${key.slice(-4)}`;

let toastTimer;
function toast(text) {
  byId('toast').textContent = text;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (byId('toast').textContent = ''), 6000);
}

/** Resolves to whether the owner agreed. */
function confirm(title, body, yes) {
  const dialog = byId('confirm');
  byId('confirm-title').textContent = title;
  byId('confirm-body').replaceChildren(...[body].flat());
  byId('confirm-yes').textContent = yes;
  return new Promise((resolve) => {
    const end = (answer) => {
      dialog.onclose = null;
      dialog.close();
      resolve(answer);
    };
    byId('confirm-yes').onclick = () => end(true);
    byId('confirm-no').onclick = () => end(false);
    dialog.onclose = () => resolve(false);
    dialog.showModal();
  });
}

// State

let state;
let isBusy = false;

async function run(action, done) {
  if (isBusy) return;
  isBusy = true;
  document.body.inert = true;
  try {
    state = await action();
    if (done) toast(done);
  } catch (error) {
    if (error instanceof SignedOut) return showSignedOut();
    toast(error.message);
    if (error.code === 'outdated') state = await api('overview').catch(() => state);
  } finally {
    isBusy = false;
    document.body.inert = false;
  }
  draw();
}

const decide = (row, action, done) =>
  run(() => api('decisions', { key: row.key, action, fingerprint: row.fingerprint }), done);

async function block(row) {
  const name = (row.now ?? row.approved)?.name ?? shortKey(row.key.id);
  const text = h('p', {}, t('It leaves the list, whatever it says later. Players see that after you publish the list. Its pictures stay on the Hubs until you block them there.'));
  if (await confirm(t('Block {0}?', name), text, t('Block'))) await decide(row, 'block', t('Blocked. Now publish the list.'));
}

/** What publishing would change for players. */
function changes() {
  const before = state.published?.servers ?? [];
  const has = (list, id) => list.some((server) => server.id === id);
  return {
    added: state.list.filter((server) => !has(before, server.id)),
    removed: before.filter((server) => !has(state.list, server.id)),
    isDifferent: !same(state.list.map(({ id }) => id), before.map(({ id }) => id)) || !state.published,
  };
}

/** Servers that players have, and about which nothing was decided here. A list
 *  signed by hand has some, and publishing would silently drop them. */
const undecided = () =>
  state.rows.filter((row) => !row.is_decided && state.published?.servers.some((server) => server.id === row.key.id));

const changeList = ({ added, removed }) =>
  h('ul', { class: 'changes' },
    added.map((server) => h('li', { class: 'plus' }, '+ ', foreign(server.name))),
    removed.map((server) => h('li', { class: 'minus' }, '− ', foreign(server.name))),
    !added.length && !removed.length && h('li', {}, t('Only the order changes')));

async function publish() {
  const body = [
    changeList(changes()),
    !state.list.length && h('p', { class: 'notice-line problem' }, t('The list is empty. Players will see no servers at all.')),
    h('p', { class: 'muted' }, t('Windows asks for the PIN of the key. After that the list goes to GitHub, and players get it within a few minutes.')),
  ].filter(Boolean);
  const { list, published } = state;
  if (await confirm(t('Publish the list?'), body, t('Sign and publish'))) {
    await run(() => api('publish', { list, published }), t('Published'));
  }
}

// Parts

const field = (name, value, isDifferent) =>
  h('div', { class: isDifferent ? 'is-different' : null }, h('dt', {}, name), h('dd', {}, value));

const text = (value) => (value ? foreign(value) : h('span', { class: 'muted' }, '—'));

function sideCard(title, content, other) {
  const differs = (read) => other != null && !same(read(content), read(other));
  const { screen, project } = content;
  const part = (name, get, show = text) => field(name, show(get(content)), differs(get));
  return h('div', { class: 'side-card' },
    h('h3', {}, title),
    h('dl', {},
      part(t('Name'), (c) => c.name),
      part(t('Summary'), (c) => c.summary),
      part(t('Mode'), (c) => c.mode),
      part(t('Languages'), (c) => c.languages, (codes) => text(codes.join(', '))),
      part(t('Picture'), (c) => c.picture, picture)),
    (screen || other?.screen) && [
      h('h4', {}, t('While a player waits to come in')),
      h('dl', {},
        part(t('Title'), (c) => c.screen?.title),
        part(t('Texts'), (c) => c.screen?.texts ?? [], (texts) => (texts.length ? h('ul', {}, texts.map((line) => h('li', {}, foreign(line)))) : text())),
        part(t('Background'), (c) => c.screen?.picture, picture)),
    ],
    (project || other?.project) && [
      h('h4', {}, t('Its project')),
      h('dl', {},
        part(t('Name'), (c) => c.project?.name),
        part(t('Summary'), (c) => c.project?.summary),
        part(t('Mode'), (c) => c.project?.mode),
        part(t('Picture'), (c) => c.project?.picture, picture)),
    ]);
}

const STATUS = {
  new: ['notice', 'New'],
  changed: ['notice', 'Changed'],
  approved: ['good', 'Approved'],
  rejected: ['problem', 'Rejected'],
  blocked: ['problem', 'Blocked'],
};

/** Another server in the list that players could mistake this one for. */
function twin(row) {
  const plain = (name) => name.normalize('NFKC').toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
  const name = row.now && plain(row.now.name);
  return name && state.rows.find((other) => other.key.id !== row.key.id && other.approved && plain(other.approved.name) === name);
}

function serverCard(row, index, rows) {
  const { status, now, approved } = row;
  const [level, label] = STATUS[status];
  const button = (kind, label, onclick, disabled = false) =>
    h('button', { class: `btn btn-small ${kind}`, type: 'button', onclick, disabled }, label);
  const double = status !== 'approved' && status !== 'blocked' && twin(row);
  const sides =
    status === 'changed'
      ? [sideCard(t('Approved'), approved, now), sideCard(t('Now, players see this already'), now, approved)]
      : [sideCard(now ? t('Now') : t('Approved'), now ?? approved ?? { name: '', languages: [] })];
  return h('article', { class: 'card server' },
    h('div', { class: 'server-head' }, h('h2', {}, foreign((now ?? approved)?.name || shortKey(row.key.id))), h('span', { class: `pill ${level}` }, t(label))),
    h('p', { class: 'facts' },
      now
        ? t('{0} · says it has {1} of {2} players · on {3} of {4} Hubs', row.key.game, row.players, row.max_players, row.hubs, state.hubs)
        : t('{0} · on no Hub now', row.key.game)),
    h('p', { class: 'facts mono id' }, row.key.id),
    row.has_hidden_characters && h('p', { class: 'notice-line problem' }, t('Its texts contain invisible characters. They are shown as ⟨U+…⟩.')),
    double && h('p', { class: 'notice-line problem' }, t('An approved server has the same name: {0}', shortKey(double.key.id))),
    !row.is_complete && h('p', { class: 'notice-line' }, t('The join screen could not be read. Ask the Hubs again.')),
    h('div', { class: 'sides' }, sides),
    h('div', { class: 'actions' },
      now && status !== 'approved' && status !== 'blocked' && button('btn-primary', t('Approve'), () => decide(row, 'approve', t('Approved')), !row.is_complete),
      now && !['rejected', 'blocked'].includes(status) && button('btn-ghost', status === 'new' ? t('Reject') : t('Take off the list'), () => decide(row, 'reject', t('Rejected'))),
      status === 'blocked' ? button('btn-ghost', t('Lift the block'), () => decide(row, 'unblock')) : button('btn-danger', t('Block'), () => block(row)),
      approved && status !== 'blocked' && rows.length > 1 && [
        button('btn-ghost', t('Higher'), () => decide(row, 'up'), index === 0),
        button('btn-ghost', t('Lower'), () => decide(row, 'down'), index === rows.length - 1),
      ]));
}

// Views

const withStatus = (...statuses) => () => state.rows.filter((row) => statuses.includes(row.status));

const TABS = [
  { path: '', title: 'To check', rows: withStatus('new', 'changed'), empty: 'Nothing to check. New and changed servers appear here.' },
  { path: 'list', title: 'In the list', rows: () => state.rows.filter((row) => row.approved && row.status !== 'blocked'), empty: 'No server is approved yet.' },
  { path: 'refused', title: 'Refused', rows: withStatus('rejected', 'blocked'), empty: 'No server was rejected or blocked.' },
  { path: 'journal', title: 'Journal' },
];

const DEEDS = { approve: 'Approved', reject: 'Rejected', block: 'Blocked', unblock: 'Block lifted', up: 'Moved up', down: 'Moved down', publish: 'List published' };

const journal = () =>
  state.journal.length
    ? h('div', { class: 'card table-card' }, h('table', {}, h('tbody', {}, state.journal.map((note) =>
        h('tr', {},
          h('td', {}, h('time', { datetime: new Date(note.at).toISOString() }, dateTime.format(note.at))),
          h('td', {}, t(DEEDS[note.action] ?? note.action)),
          h('td', {}, note.key && [foreign(note.content?.name ?? ''), ' ', h('span', { class: 'mono muted', title: note.key.id }, shortKey(note.key.id))]))))))
    : h('p', { class: 'empty' }, t('Your decisions appear here.'));

function draw() {
  if (!state) return;
  const path = location.hash.replace(/^#\//, '');
  const tab = TABS.find((tab) => tab.path === path) ?? TABS[0];
  byId('tabs').replaceChildren(...TABS.map((other) => {
    const count = other === TABS[0] ? other.rows().length : 0;
    return h('a', { href: `#/${other.path}`, 'aria-current': other === tab && 'page' }, t(other.title), count > 0 && h('span', { class: 'count' }, count));
  }));
  byId('seen-at').textContent = state.seen_at ? t('Hubs asked {0}', dateTime.format(state.seen_at)) : t('Asking the Hubs');
  byId('notices').replaceChildren(
    ...[
      state.problem && h('p', { class: 'notice-line problem' }, t('The Hubs did not answer: {0}', state.problem)),
      !state.can_publish && h('p', { class: 'notice-line' }, t('Without --launcher the desk only collects decisions and publishes nothing.')),
      withStatus('changed')().length > 0 && h('p', { class: 'notice-line' }, t('Launchers do not compare texts and pictures yet, so players see a change before you approve it. To hide it, take the server off the list.')),
    ].filter(Boolean),
  );
  const change = changes();
  byId('publish').hidden = !state.can_publish || !change.isDifferent;
  const waiting = undecided();
  byId('publish').replaceChildren(
    waiting.length
      ? h('div', {}, h('strong', {}, t('Decide first about the servers that players already have')),
          h('ul', { class: 'changes' }, waiting.map((row) => h('li', {}, foreign(row.now.name)))))
      : h('div', {}, h('strong', {}, t('Players do not have your latest list')), changeList(change)),
    h('button', { class: 'btn btn-primary', type: 'button', onclick: publish, disabled: waiting.length > 0 }, t('Sign and publish')));
  const rows = tab.rows?.();
  byId('view').replaceChildren(
    h('div', { class: 'page-head' }, h('h1', {}, t(tab.title))),
    ...(rows ? (rows.length ? rows.map(serverCard) : [h('p', { class: 'empty' }, t(tab.empty))]) : [journal()]));
}

function showSignedOut() {
  byId('desk').hidden = true;
  byId('signed-out').hidden = false;
}

const refresh = () => run(() => api('refresh', {}));

async function start() {
  document.documentElement.lang = isRussian ? 'ru' : 'en';
  for (const element of document.querySelectorAll('[data-t]')) element.textContent = t(element.textContent);
  const code = new URLSearchParams(location.hash.slice(1)).get('code');
  if (code) {
    history.replaceState(null, '', '#/');
    const answer = await fetch('/api/session', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ code }),
    });
    if (answer.ok) sessionStorage.setItem(SESSION, (await answer.json()).session);
  }
  byId('desk').hidden = false;
  byId('refresh').onclick = refresh;
  addEventListener('hashchange', draw);
  await refresh();
  // Not while the owner decides something.
  setInterval(() => {
    if (!byId('confirm').open && !document.hidden && byId('signed-out').hidden) refresh();
  }, REFRESH_MS);
}

start();
