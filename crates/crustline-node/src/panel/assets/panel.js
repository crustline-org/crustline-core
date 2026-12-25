// The page of the owner panel. Names, reasons and answers of Hubs come from
// other people, so they are only ever set as text, never as HTML.

const REFRESH_MS = 5000;
const SESSION = 'crustline-session';

const byId = (id) => document.getElementById(id);
const content = byId('content');

/** Creates an element. Text is never read as HTML. */
function h(tag, attributes = {}, ...children) {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (name.startsWith('on')) element.addEventListener(name.slice(2), value);
    else if (value === true) element.setAttribute(name, '');
    else if (value !== false && value != null) element.setAttribute(name, value);
  }
  element.append(...children.flat(Infinity).filter((child) => child != null));
  return element;
}

// Requests

class SignedOut extends Error {}

async function api(path, { method = 'GET', body } = {}) {
  const headers = { authorization: `Bearer ${sessionStorage.getItem(SESSION)}` };
  if (body) headers['content-type'] = 'application/json';
  let response;
  try {
    response = await fetch(`/api/${path}`, {
      method,
      headers,
      body: body && JSON.stringify(body),
    });
  } catch {
    throw new Error('The node does not answer. Is crustd running?');
  }
  if (response.ok) return response.status === 204 ? null : response.json();
  const { error = `the node answered ${response.status}` } = await response.json().catch(() => ({}));
  if (response.status === 401) throw new SignedOut(error);
  throw new Error(error);
}

// Formats

const dateTime = new Intl.DateTimeFormat('en-GB', { dateStyle: 'medium', timeStyle: 'short' });
const number = new Intl.NumberFormat('en');

const time = (ms) =>
  h('time', { datetime: new Date(ms).toISOString() }, dateTime.format(ms));

const shortKey = (key) => `${key.slice(0, 8)}…${key.slice(-4)}`;

function duration(ms) {
  const minutes = Math.max(0, Math.round(ms / 60_000));
  if (minutes < 1) return 'less than a minute';
  if (minutes < 120) return `${minutes} min`;
  if (minutes < 2880) return `${Math.floor(minutes / 60)} h`;
  return `${Math.floor(minutes / 1440)} days`;
}

// Parts

const pill = (level, text) => h('span', { class: `pill ${level}` }, text);

const head = (title, text, ...actions) =>
  h('div', { class: 'page-head' }, h('div', {}, h('h1', {}, title), h('p', {}, text)), actions);

const detail = (name, ...value) => h('div', {}, h('dt', {}, name), h('dd', {}, value));

function copyButton(text, what) {
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      toast(`${what} copied`);
    } catch {
      toast('The browser did not allow copying');
    }
  };
  return h('button', { class: 'btn btn-ghost btn-small', type: 'button', onclick: copy }, 'Copy');
}

let toastTimer;
function toast(text) {
  byId('toast').textContent = text;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (byId('toast').textContent = ''), 4000);
}

/** Each cell also knows its column, because phones show rows as cards. */
function table(columns, rows) {
  for (const row of rows) {
    columns.forEach((name, index) => row.cells[index].setAttribute('data-column', name));
  }
  const header = columns.map((name) => h('th', { scope: 'col' }, name));
  return h(
    'div',
    { class: 'card table-card' },
    h('table', {}, h('thead', {}, h('tr', {}, header)), h('tbody', {}, rows)),
  );
}

const empty = (title, text) => h('div', { class: 'card empty' }, h('strong', {}, title), text);

function pages(page, hasMore, open) {
  if (page === 0 && !hasMore) return null;
  const button = (text, target, isPossible) =>
    h(
      'button',
      {
        class: 'btn btn-ghost btn-small',
        type: 'button',
        disabled: !isPossible,
        onclick: () => open(target),
      },
      text,
    );
  return h(
    'div',
    { class: 'pages' },
    button('Previous', page - 1, page > 0),
    button('Next', page + 1, hasMore),
  );
}

// Overview

const HUB_STATES = {
  waiting: ['', 'Contacting'],
  listed: ['good', 'Listed'],
  unreachable: ['notice', 'No answer'],
  not_listed: ['problem', 'Not listed'],
};

function hubRow(hub, now) {
  const [level, text] = HUB_STATES[hub.state];
  const notes = {
    waiting: 'First attempt in progress.',
    listed: `Confirmed ${duration(now - hub.last_success)} ago.`,
    unreachable: `Still shows your server for ${duration(hub.listed_until - now)}. ${hub.reason}`,
    not_listed: hub.reason
      ? `Failing for ${duration(now - hub.failing_since)}. ${hub.reason}`
      : 'The server is withdrawn from this Hub.',
  };
  return h(
    'li',
    { class: 'hub' },
    h('span', { class: 'mono wrap-anywhere' }, hub.address),
    pill(level, text),
    h('p', { class: 'hint wrap-anywhere' }, notes[hub.state]),
  );
}

/** What needs attention comes first. */
function sortedChecks(checks) {
  const order = ['problem', 'notice', 'good'];
  return checks.toSorted((a, b) => order.indexOf(a.level) - order.indexOf(b.level));
}

const checkRow = (check) =>
  h(
    'li',
    { class: `check ${check.level}` },
    h('div', {}, h('strong', {}, check.title), h('p', {}, check.text)),
  );

function serverState(overview) {
  const states = overview.hubs.map((hub) => hub.state);
  if (states.includes('listed')) return ['good', 'Listed'];
  if (states.includes('unreachable')) return ['notice', 'Hubs do not answer'];
  if (states.includes('waiting')) return ['', 'Starting'];
  return ['problem', 'Not listed'];
}

function overviewPage(overview) {
  const listed = overview.hubs.filter((hub) => hub.state === 'listed').length;
  const ofTotal = (value, total) => [
    value,
    h('span', { class: 'of' }, ` / ${number.format(total)}`),
  ];
  const online = overview.players == null ? 'Unknown' : number.format(overview.players);
  const stat = (name, ...value) => h('div', {}, h('dt', {}, name), h('dd', {}, value));
  return [
    head('Overview', `The node has been running for ${duration(overview.now - overview.started)}.`),
    h(
      'dl',
      { class: 'card stats' },
      stat(
        'Players online',
        overview.players != null && overview.max_players
          ? ofTotal(online, overview.max_players)
          : online,
      ),
      stat('Hubs showing your server', ofTotal(listed, overview.hubs.length)),
      stat('Players who signed in', number.format(overview.known_players)),
      stat('Active bans', number.format(overview.active_bans)),
    ),
    h(
      'div',
      { class: 'columns' },
      h(
        'section',
        { class: 'card block' },
        h('h2', {}, 'Hubs'),
        h('ul', { class: 'rows' }, overview.hubs.map((hub) => hubRow(hub, overview.now))),
      ),
      h(
        'section',
        { class: 'card block' },
        h('h2', {}, 'Checks'),
        h('ul', { class: 'rows' }, sortedChecks(overview.checks).map(checkRow)),
      ),
    ),
  ];
}

// Players and bans

function banDialog(player) {
  const dialog = byId('ban-dialog');
  byId('ban-form').reset();
  byId('ban-error').textContent = '';
  byId('ban-player').textContent = player;
  dialog.dataset.player = player;
  dialog.showModal();
}

async function liftBan(player) {
  await attempt(async () => {
    await api(`bans/${player}`, { method: 'DELETE' });
    toast(`Ban of ${shortKey(player)} lifted`);
    await show();
  });
}

const liftButton = (player) =>
  h(
    'button',
    { class: 'btn btn-ghost btn-small', type: 'button', onclick: () => liftBan(player) },
    'Lift ban',
  );

const playerKey = (key) => h('span', { class: 'mono', title: key }, shortKey(key));

function playerRow({ player, first_seen, last_seen, ban }) {
  const ends = ban?.expires ? ['Banned until ', time(ban.expires)] : ['Banned'];
  const action = ban
    ? liftButton(player)
    : h(
        'button',
        { class: 'btn btn-ghost btn-small', type: 'button', onclick: () => banDialog(player) },
        'Ban',
      );
  return h(
    'tr',
    {},
    h('td', {}, playerKey(player)),
    h('td', {}, time(first_seen)),
    h('td', {}, time(last_seen)),
    h('td', {}, ban ? h('span', { class: 'pill problem' }, ends) : pill('good', 'Allowed')),
    h('td', {}, action),
  );
}

let search = '';

const searchBox = h('input', {
  type: 'search',
  class: 'search',
  'aria-label': 'Find by the start of the key',
  placeholder: 'Find by the start of the key',
  oninput: (event) => {
    search = event.target.value.trim();
    clearTimeout(searchBox.timer);
    searchBox.timer = setTimeout(() => show(), 250);
  },
});

async function playersPage(page) {
  const list = await api(`players?${new URLSearchParams({ key: search, page })}`);
  const columns = ['Player key', 'First sign-in', 'Last sign-in', 'Access', ''];
  const nobody = search
    ? empty('No player found', `No key begins with ${search}.`)
    : empty('Nobody has signed in yet', 'Players appear here after their first sign-in.');
  return [
    head('Players', 'Everyone who has signed in to this server with Crustline.', searchBox),
    list.items.length ? table(columns, list.items.map(playerRow)) : nobody,
    pages(page, list.has_more, (target) => show(target)),
  ];
}

function banRow(ban) {
  const state = ban.is_active
    ? pill('problem', 'Active')
    : pill('', ban.lifted ? 'Lifted' : 'Ended');
  const end = ban.lifted ?? ban.expires;
  return h(
    'tr',
    {},
    h('td', {}, playerKey(ban.player)),
    h('td', { class: 'reason' }, ban.reason || h('span', { class: 'muted' }, 'No reason given')),
    h('td', {}, time(ban.created)),
    h('td', {}, end ? time(end) : 'Until lifted'),
    h('td', {}, state),
    h('td', {}, ban.is_active ? liftButton(ban.player) : null),
  );
}

async function bansPage(page) {
  const list = await api(`bans?${new URLSearchParams({ page })}`);
  const columns = ['Player key', 'Reason', 'Banned', 'Ends', 'State', ''];
  return [
    head('Bans', 'Bans apply only to this server. Ended bans stay here as history.'),
    list.items.length
      ? table(columns, list.items.map(banRow))
      : empty('No bans', 'To ban somebody, find them under Players.'),
    pages(page, list.has_more, (target) => show(target)),
  ];
}

// Node

function nodePage(overview) {
  const address = (purpose) => {
    const found = overview.addresses.find((candidate) => candidate.purpose === purpose);
    if (!found) return 'None';
    const host = found.host.includes(':') ? `[${found.host}]` : found.host;
    return h('span', { class: 'mono wrap-anywhere' }, `${host}:${found.port} ${found.transport}`);
  };
  return [
    head('Node', 'How crustd on this machine is set up.'),
    h(
      'section',
      { class: 'card block' },
      h('h2', {}, 'Server'),
      h(
        'dl',
        { class: 'rows details' },
        detail(
          'ServerID',
          h(
            'div',
            { class: 'with-button' },
            h('span', { class: 'mono wrap-anywhere' }, overview.server_id),
            copyButton(overview.server_id, 'ServerID'),
          ),
        ),
        detail('Name', h('span', { class: 'wrap-anywhere' }, overview.name)),
        detail('Game', h('span', { class: 'mono wrap-anywhere' }, overview.game)),
        detail('Game address', address('game')),
        detail('Sign-in address', address('sign_in')),
        detail('Visibility', 'Public. Anyone can see the server and its address.'),
      ),
    ),
    h(
      'section',
      { class: 'card block stack' },
      h('h2', {}, 'Program'),
      h(
        'dl',
        { class: 'rows details' },
        detail('Version', overview.version),
        detail('Running since', time(overview.started)),
        detail('Sign-in methods', 'Crustline key'),
        detail('Updates', 'Installed only when you start crust-updater yourself.'),
        detail('Panel access', 'This machine only'),
      ),
    ),
  ];
}

// Navigation

const PAGES = {
  '#/': { title: 'Overview', render: (_, overview) => overviewPage(overview), isLive: true },
  '#/players': { title: 'Players', render: playersPage },
  '#/bans': { title: 'Bans', render: bansPage },
  '#/node': { title: 'Node', render: (_, overview) => nodePage(overview) },
};

const route = () => (location.hash in PAGES ? location.hash : '#/');

let latest = 0;

/** Draws the current page. An answer that comes after a newer one is dropped. */
async function show(page = 0) {
  const turn = ++latest;
  await attempt(async () => {
    const overview = await api('overview');
    const parts = await PAGES[route()].render(page, overview);
    if (turn !== latest) return;
    drawFrame(overview);
    // Typing continues while the results change.
    const isSearching = document.activeElement === searchBox;
    content.replaceChildren(...parts.filter(Boolean));
    if (isSearching) searchBox.focus();
  });
}

function drawFrame(overview) {
  const [level, text] = serverState(overview);
  byId('server-name').textContent = overview.name;
  byId('server-state').textContent = text;
  byId('server-state').className = `pill ${level}`;
  document.title = `${PAGES[route()].title} · ${overview.name}`;
  for (const link of document.querySelectorAll('.side a')) {
    if (link.hash === route()) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  byId('sign-in').hidden = true;
  byId('panel').hidden = false;
}

async function attempt(action) {
  try {
    await action();
  } catch (error) {
    if (error instanceof SignedOut) return askForCode();
    byId('server-state').textContent = 'No connection';
    byId('server-state').className = 'pill problem';
    toast(error.message);
  }
}

function askForCode(error = '') {
  sessionStorage.removeItem(SESSION);
  byId('panel').hidden = true;
  byId('ban-dialog').close();
  byId('sign-in').hidden = false;
  byId('code-error').textContent = error;
  byId('code').focus();
}

async function redeem(code) {
  try {
    const { session } = await api('session', { method: 'POST', body: { code } });
    sessionStorage.setItem(SESSION, session);
  } catch (error) {
    const isWrong = error instanceof SignedOut;
    askForCode(isWrong ? 'This code is wrong, used or too old.' : error.message);
    return;
  }
  byId('code').value = '';
  await show();
}

byId('code-form').addEventListener('submit', (event) => {
  event.preventDefault();
  redeem(byId('code').value);
});

byId('ban-cancel').addEventListener('click', () => byId('ban-dialog').close());

byId('ban-form').addEventListener('submit', async (event) => {
  event.preventDefault();
  const dialog = byId('ban-dialog');
  const { player } = dialog.dataset;
  const days = byId('ban-days').value;
  try {
    const body = { player, reason: byId('ban-reason').value, days: days ? Number(days) : null };
    await api('bans', { method: 'POST', body });
  } catch (error) {
    if (error instanceof SignedOut) askForCode();
    else byId('ban-error').textContent = error.message;
    return;
  }
  dialog.close();
  toast(`${shortKey(player)} is banned`);
  await show();
});

byId('sign-out').addEventListener('click', async () => {
  await api('session', { method: 'DELETE' }).catch(() => {});
  askForCode();
});

byId('skip').addEventListener('click', (event) => {
  event.preventDefault();
  content.focus();
});

function start() {
  const code = /^#code=(\w+)$/.exec(location.hash)?.[1];
  if (code) {
    // The code does not stay in the address bar or the history.
    history.replaceState(null, '', '#/');
    redeem(code);
  } else if (sessionStorage.getItem(SESSION)) {
    show();
  } else {
    askForCode();
  }
}

window.addEventListener('hashchange', () => {
  if (location.hash.startsWith('#code=')) start();
  else if (!byId('panel').hidden) show();
});

setInterval(() => {
  // Drawing again would undo a selection that the owner is about to copy.
  const isSelecting = !getSelection().isCollapsed;
  const isBusy =
    document.hidden || byId('panel').hidden || !PAGES[route()].isLive || isSelecting;
  if (!isBusy) show();
}, REFRESH_MS);

start();
