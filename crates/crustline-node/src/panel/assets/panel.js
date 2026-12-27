// The page of the owner panel. Names, reasons and answers of Hubs come from
// other people, so they are only ever set as text, never as HTML.

import { FROM_NODE, NAMES, TEXTS } from '/languages.js';

const REFRESH_MS = 5000;
const SESSION = 'crustline-session';
const LANGUAGE = 'crustline-language';

// Languages

/** What the owner chose here before, otherwise the first known language of the browser. */
function chooseLanguage() {
  const wanted = [localStorage.getItem(LANGUAGE), ...navigator.languages];
  const known = wanted.map((code) => code?.toLowerCase().split('-')[0]);
  return known.find((code) => code in NAMES) ?? 'en';
}

const language = chooseLanguage();

const fill = (text, values) => text.replace(/\{(\d)\}/g, (_, index) => values[index]);

/** A text of the page in the language of the owner. `{0}` is the first value. */
const t = (text, ...values) => fill(TEXTS[language]?.[text] ?? text, values);

const patterns = Object.entries(FROM_NODE[language] ?? {}).map(([english, translation]) => {
  const literal = english.replace(/[.*+?^$()|[\]\\]/g, '\\$&');
  return [new RegExp(`^${literal.replace(/\{\d\}/g, '(.+?)')}$`), translation];
});

/** A text that the node wrote in English. One that is not known stays as it is. */
function fromNode(text) {
  for (const [pattern, translation] of patterns) {
    const found = pattern.exec(text);
    if (found) return fill(translation, found.slice(1).map(fromNode));
  }
  return text;
}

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
    throw new Error(t('The node does not answer. Is crustd running?'));
  }
  if (response.ok) return response.status === 204 ? null : response.json();
  const { error = t('the node answered {0}', response.status) } = await response.json().catch(() => ({}));
  if (response.status === 401) throw new SignedOut(error);
  throw Object.assign(new Error(error), { status: response.status });
}

// Formats

const dateTime = new Intl.DateTimeFormat(language === 'en' ? 'en-GB' : language, { dateStyle: 'medium', timeStyle: 'short' });
const number = new Intl.NumberFormat(language);

const time = (ms) =>
  h('time', { datetime: new Date(ms).toISOString() }, dateTime.format(ms));

const shortKey = (key) => `${key.slice(0, 8)}…${key.slice(-4)}`;

function duration(ms) {
  const minutes = Math.max(0, Math.round(ms / 60_000));
  if (minutes < 1) return t('less than a minute');
  if (minutes < 120) return t('{0} min', minutes);
  if (minutes < 2880) return t('{0} h', Math.floor(minutes / 60));
  return t('{0} days', Math.floor(minutes / 1440));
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
      toast(t('{0} copied', what));
    } catch {
      toast(t('The browser did not allow copying'));
    }
  };
  return h('button', { class: 'btn btn-ghost btn-small', type: 'button', onclick: copy }, t('Copy'));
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
    button(t('Previous'), page - 1, page > 0),
    button(t('Next'), page + 1, hasMore),
  );
}

// Overview

const HUB_STATES = {
  waiting: ['', t('Waiting')],
  listed: ['good', t('Listed')],
  unreachable: ['notice', t('No answer')],
  not_listed: ['problem', t('Not listed')],
};

function hubRow(hub, now) {
  const [level, text] = HUB_STATES[hub.state];
  const notes = {
    waiting: t('Has not answered for the first time yet.'),
    listed: t('Confirmed {0} ago.', duration(now - hub.last_success)),
    unreachable: `${t('Still shows your server for {0}.', duration(hub.listed_until - now))} ${hub.reason}`,
    not_listed: hub.reason
      ? `${t('Failing for {0}.', duration(now - hub.failing_since))} ${hub.reason}`
      : t('The server is withdrawn from this Hub.'),
  };
  return h(
    'li',
    { class: 'hub' },
    h('span', { class: 'mono wrap-anywhere' }, hub.address),
    pill(level, text),
    h('p', { class: 'hint wrap-anywhere' }, hub.is_found ? `${t('Found by the node.')} ` : null, notes[hub.state]),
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
    h('div', {}, h('strong', {}, t(check.title)), h('p', {}, fromNode(check.text))),
  );

function serverState(overview) {
  if (overview.visibility === 'private') return ['', t('Private')];
  if (overview.visibility === 'protected' && !overview.relays.some((relay) => relay.state === 'open')) {
    return ['problem', t('No relay')];
  }
  if (overview.game_state === 'silent') return ['problem', t('Game does not answer')];
  const states = overview.hubs.map((hub) => hub.state);
  if (states.includes('listed')) return ['good', t('Listed')];
  if (states.includes('unreachable')) return ['notice', t('Hubs do not answer')];
  if (states.includes('waiting')) return ['', t('Starting')];
  return ['problem', t('Not listed')];
}

/** What keeps players out is said first and loudly, with the way to the settings. */
function alertCard(check) {
  return h(
    'div',
    { class: 'card alert', role: 'alert' },
    h('div', {}, h('strong', {}, t(check.title)), h('p', {}, fromNode(check.text))),
    h('a', { class: 'btn btn-primary', href: '#/settings' }, t('Open settings')),
  );
}

/** How the server looks in the lists of players. */
function listingCard(overview) {
  const game = overview.addresses.find((address) => address.purpose === 'game');
  const visibility = { public: t('Public.'), protected: t('Protected.'), private: t('Private.') };
  return h(
    'section',
    { class: 'card block' },
    h('h2', {}, t('Your server in the list')),
    h(
      'dl',
      { class: 'rows details' },
      detail(t('Name'), h('span', { class: 'wrap-anywhere' }, overview.name || t('Unnamed server'))),
      detail(t('Game'), h('span', { class: 'mono wrap-anywhere' }, overview.game)),
      game && detail(t('Game address'), h('span', { class: 'mono wrap-anywhere' }, `${game.host}:${game.port}`)),
      detail(t('Visibility'), visibility[overview.visibility]),
    ),
    h('a', { class: 'btn btn-ghost btn-small', href: '#/settings' }, t('Change')),
  );
}

function overviewPage(overview) {
  const listed = overview.hubs.filter((hub) => hub.state === 'listed').length;
  const ofTotal = (value, total) => [
    value,
    h('span', { class: 'of' }, ` / ${number.format(total)}`),
  ];
  const online = overview.players == null ? t('Unknown') : number.format(overview.players);
  const stat = (name, ...value) => h('div', { class: 'card' }, h('dt', {}, name), h('dd', {}, value));
  const checks = sortedChecks(overview.checks);
  const [level, state] = serverState(overview);
  return [
    head(
      overview.name || t('Unnamed server'),
      t('The node has been running for {0}.', duration(overview.now - overview.started)),
      h('span', { class: `pill big ${level}`, role: 'status' }, state),
    ),
    checks[0]?.level === 'problem' ? alertCard(checks[0]) : null,
    h(
      'dl',
      { class: 'stats' },
      stat(
        t('Players online'),
        overview.players != null && overview.max_players
          ? ofTotal(online, overview.max_players)
          : online,
      ),
      stat(t('Hubs showing your server'), overview.hubs.length ? ofTotal(listed, overview.hubs.length) : t('None')),
      stat(t('Players who signed in'), number.format(overview.known_players)),
      stat(t('Active bans'), number.format(overview.active_bans)),
    ),
    h(
      'div',
      { class: 'columns' },
      h(
        'section',
        { class: 'card block' },
        h('h2', {}, t('Checks')),
        h('ul', { class: 'rows' }, checks.map(checkRow)),
        h(
          'button',
          { class: 'btn btn-ghost btn-small', type: 'button', onclick: () => show() },
          t('Check again'),
        ),
      ),
      listingCard(overview),
    ),
    h(
      'section',
      { class: 'card block stack' },
      h('h2', {}, t('Hubs')),
      overview.hubs.length
        ? h('ul', { class: 'rows' }, overview.hubs.map((hub) => hubRow(hub, overview.now)))
        : h('p', { class: 'muted' }, t('The node publishes to no Hub.')),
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
    toast(t('Ban of {0} lifted', shortKey(player)));
    await show();
  });
}

const liftButton = (player) =>
  h(
    'button',
    { class: 'btn btn-ghost btn-small', type: 'button', onclick: () => liftBan(player) },
    t('Lift ban'),
  );

const playerKey = (key) => h('span', { class: 'mono', title: key }, shortKey(key));

function playerRow({ player, nickname, first_seen, last_seen, ban }) {
  const ends = ban?.expires ? [t('Banned until '), time(ban.expires)] : [t('Banned')];
  const action = ban
    ? liftButton(player)
    : h(
        'button',
        { class: 'btn btn-ghost btn-small', type: 'button', onclick: () => banDialog(player) },
        t('Ban'),
      );
  return h(
    'tr',
    {},
    h('td', {}, nickname ?? h('span', { class: 'muted' }, t('None'))),
    h('td', {}, playerKey(player)),
    h('td', {}, time(first_seen)),
    h('td', {}, time(last_seen)),
    h('td', {}, ban ? h('span', { class: 'pill problem' }, ends) : pill('good', t('Allowed'))),
    h('td', {}, action),
  );
}

let search = '';

const searchBox = h('input', {
  type: 'search',
  class: 'search',
  'aria-label': t('Find by nickname or start of the key'),
  placeholder: t('Nickname or start of the key'),
  oninput: (event) => {
    search = event.target.value.trim();
    clearTimeout(searchBox.timer);
    searchBox.timer = setTimeout(() => show(), 250);
  },
});

async function playersPage(page) {
  const list = await api(`players?${new URLSearchParams({ find: search, page })}`);
  const columns = [t('Nickname'), t('Player key'), t('First sign-in'), t('Last sign-in'), t('Access'), ''];
  const nobody = search
    ? empty(t('No player found'), t('No nickname contains {0}, and no key begins with it.', search))
    : empty(t('Nobody has signed in yet'), t('Players appear here after their first sign-in.'));
  return [
    head(t('Players'), t('Everyone who has signed in to this server with Crustline.'), searchBox),
    list.items.length ? table(columns, list.items.map(playerRow)) : nobody,
    pages(page, list.has_more, (target) => show(target)),
  ];
}

function banRow(ban) {
  const state = ban.is_active
    ? pill('problem', t('Active'))
    : pill('', ban.lifted ? t('Lifted') : t('Ended'));
  const end = ban.lifted ?? ban.expires;
  return h(
    'tr',
    {},
    h('td', {}, playerKey(ban.player)),
    h('td', { class: 'reason' }, ban.reason || h('span', { class: 'muted' }, t('No reason given'))),
    h('td', {}, time(ban.created)),
    h('td', {}, end ? time(end) : t('Until lifted')),
    h('td', {}, state),
    h('td', {}, ban.is_active ? liftButton(ban.player) : null),
  );
}

async function bansPage(page) {
  const list = await api(`bans?${new URLSearchParams({ page })}`);
  const columns = [t('Player key'), t('Reason'), t('Banned'), t('Ends'), t('State'), ''];
  return [
    head(t('Bans'), t('Bans apply only to this server. Ended bans stay here as history.')),
    list.items.length
      ? table(columns, list.items.map(banRow))
      : empty(t('No bans'), t('To ban somebody, find them under Players.')),
    pages(page, list.has_more, (target) => show(target)),
  ];
}

// Node

function nodePage(overview) {
  const address = (purpose) => {
    const found = overview.addresses.find((candidate) => candidate.purpose === purpose);
    if (!found) return t('None');
    const host = found.host.includes(':') ? `[${found.host}]` : found.host;
    return h('span', { class: 'mono wrap-anywhere' }, `${host}:${found.port} ${found.transport}`);
  };
  return [
    head(t('Node'), t('How crustd on this machine is set up.')),
    h(
      'section',
      { class: 'card block' },
      h('h2', {}, t('Server')),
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
        detail(t('Name'), h('span', { class: 'wrap-anywhere' }, overview.name || t('Unknown until the game answers'))),
        detail(t('Game'), h('span', { class: 'mono wrap-anywhere' }, overview.game)),
        detail(t('Game address'), address('game')),
        detail(t('Sign-in address'), address('sign_in')),
        detail(
          t('Visibility'),
          {
            public: t('Public. Anyone can see the server and its address.'),
            private: t('Private. No Hub is told about the server.'),
            protected: t('Protected. Anyone can see the server, but only the address of its relays.'),
          }[overview.visibility],
        ),
        overview.relays.map((relay) =>
          detail(t('Relay'), h('span', { class: 'mono wrap-anywhere' }, relay.address), relayText(relay)),
        ),
      ),
    ),
    h(
      'section',
      { class: 'card block stack' },
      h('h2', {}, t('Program')),
      h(
        'dl',
        { class: 'rows details' },
        detail(t('Version'), overview.version),
        detail(t('Running since'), time(overview.started)),
        detail(t('Sign-in methods'), t('Crustline key')),
        detail(t('Panel access'), t('This machine only')),
      ),
    ),
  ];
}

function relayText(relay) {
  if (relay.state === 'open') return ` ${t('Open, {0} ms there and back.', relay.round_trip_ms)}`;
  if (relay.state === 'opening') return ` ${t('Connecting.')}`;
  return ` ${t('Not reached: {0}', relay.reason)}`;
}

// Settings

let fieldCount = 0;

function field(title, control, hint) {
  control.id = `field-${++fieldCount}`;
  return h(
    'div',
    {},
    h('label', { for: control.id }, title),
    control,
    hint && h('p', { class: 'hint' }, hint),
  );
}

function choice(name, value, title, text, current) {
  const input = h('input', { type: 'radio', name, value, required: true, checked: value === current });
  return h('label', { class: 'choice' }, input, h('span', {}, h('strong', {}, title), ` ${text}`));
}

/** The usual code pages of SA-MP servers, and the current one if it is another. */
function encodingChoice(current) {
  const encodings = {
    'windows-1252': t('Western European'),
    'windows-1251': t('Cyrillic'),
    'windows-1250': t('Central European'),
    'windows-1254': t('Turkish'),
  };
  if (!(current in encodings)) encodings[current] = current;
  const options = Object.entries(encodings).map(([value, title]) =>
    h('option', { value, selected: value === current }, title),
  );
  return h('select', { name: 'query_encoding' }, options);
}

async function settingsPage() {
  let settings;
  try {
    settings = await api('settings');
  } catch (error) {
    if (error.status !== 404) throw error;
    const text = t('This node was started with command line options. Change them there.');
    return [
      head(t('Settings'), t('Only an installed node keeps its settings in a file.')),
      empty(t('Nothing to change here'), text),
    ];
  }
  const text = (name, attributes) =>
    h('input', { name, value: settings[name], autocomplete: 'off', ...attributes });
  const hubs = h('textarea', { name: 'hubs', rows: 5, wrap: 'off', class: 'mono', spellcheck: 'false' });
  hubs.value = settings.hubs.join('\n');
  const relays = h('textarea', { name: 'relays', rows: 2, wrap: 'off', class: 'mono', spellcheck: 'false' });
  relays.value = settings.relays.join('\n');
  const warning = h(
    'p',
    { class: 'warning', hidden: true },
    t('Once published, the address of your server stays known, even if you make it private again.'),
  );
  const knownAlready = h(
    'p',
    { class: 'warning', hidden: true },
    t(
      t('Your address has been public, so others may have saved it. To hide the server, get a new address from your hosting provider. Enter as game address where this machine reaches the game, such as 127.0.0.1:7777, and let the game listen only there.'),
    ),
  );
  const error = h('p', { class: 'field-error', role: 'alert' });
  const button = h('button', { class: 'btn btn-primary' }, t('Save and restart node'));
  const form = h(
    'form',
    {
      class: 'card settings',
      onchange: () => {
        const { value } = form.elements.visibility;
        warning.hidden = !(settings.visibility !== 'public' && value === 'public');
        knownAlready.hidden = !(settings.visibility === 'public' && value === 'protected');
      },
      onsubmit: (event) => {
        event.preventDefault();
        saveSettings(form, settings, { error, button });
      },
    },
    field(
      t('Server name'),
      text('name', { maxlength: 64 }),
      t('Leave it empty for the name that the game gives, if the node asks the game.'),
    ),
    h(
      'div',
      { class: 'pair' },
      field(t('Game'), text('game', { required: true, maxlength: 64 }), t('Such as org.example.game.')),
      field(
        t('Player slots'),
        text('max_players', { type: 'number', min: 0, max: 100000, required: true }),
        t('Used only if the node cannot ask the game.'),
      ),
      field(
        t('Query address'),
        text('query_address', { placeholder: '127.0.0.1:7777' }),
        t('For open.mp and SA-MP: where the node asks for the name and the players.'),
      ),
      field(
        t('Encoding of the name'),
        encodingChoice(settings.query_encoding),
        t('If letters look wrong, choose the one of your game server.'),
      ),
      field(
        t('Game address'),
        text('address', { required: true }),
        t('Public address and UDP port of the game. If the server is protected, where this machine reaches the game.'),
      ),
      field(
        t('Sign-in address'),
        text('sign_in_address'),
        t('Only if it is not on the host of the game address.'),
      ),
    ),
    h(
      'fieldset',
      {},
      h('legend', {}, t('Visibility')),
      choice(
        'visibility',
        'public',
        t('Public.'),
        t('Hubs show the server and its address to everybody.'),
        settings.visibility,
      ),
      choice(
        'visibility',
        'protected',
        t('Protected.'),
        t('Hubs show the server with the address of a relay. Players connect through it.'),
        settings.visibility,
      ),
      choice('visibility', 'private', t('Private.'), t('No Hub is told anything.'), settings.visibility),
      warning,
      knownAlready,
    ),
    field(t('Hubs'), hubs, t('One address per line, such as https://hub.example:8443#HUBID.')),
    field(
      t('Relays'),
      relays,
      t(
        t('Only for a protected server. One address per line, such as relay.example:7445#RELAYID. The relay shows its address when it starts. Whoever runs it knows the address of your server.'),
      ),
    ),
    error,
    button,
  );
  const about =
    t('The node restarts to apply them. Your game keeps running, but nobody can sign in for a moment.');
  return [head(t('Settings'), about), form];
}

async function saveSettings(form, { revision }, { error, button }) {
  const values = Object.fromEntries(new FormData(form));
  const body = {
    ...values,
    revision,
    max_players: Number(values.max_players),
    hubs: values.hubs.split('\n'),
    relays: values.relays.split('\n'),
  };
  error.textContent = '';
  button.disabled = true;
  try {
    const { started } = await api('overview');
    await api('settings', { method: 'PUT', body });
    toast(t('Saved. The node is restarting.'));
    await waitForRestart(started);
    toast(t('The node runs with the new settings'));
    if (route() === '#/settings') await show();
  } catch (problem) {
    if (problem instanceof SignedOut) askForCode();
    else error.textContent = problem.message;
  }
  button.disabled = false;
}

/** Until the node answers that it started later than before. */
async function waitForRestart(started) {
  for (let attempts = 0; attempts < 60; attempts++) {
    await new Promise((resolve) => setTimeout(resolve, 500));
    const overview = await api('overview').catch((error) => {
      if (error instanceof SignedOut) throw error;
      return null;
    });
    if (overview && overview.started !== started) return;
  }
  throw new Error(t('The settings are saved, but the node has not come back. Its log says why.'));
}

// Updates

const RELEASES = {
  regular: ['', t('Regular')],
  mandatory: ['notice', t('Mandatory')],
  critical: ['problem', t('Critical')],
};

function waitText(wait) {
  const texts = {
    owner: () => t('It waits for you.'),
    delay: () => [t('It is installed by itself after '), time(Date.parse(wait.until)), '.'],
    window: () => t('It is installed by itself during {0}.', wait.hours),
    players: () => t('It is installed when no more players are online than you allow.'),
    stopped: () => t('It is installed soon. The node was stopped at the last look.'),
  };
  return wait ? texts[wait.for]() : t('It is being installed.');
}

function newestVersion({ available, checked }) {
  if (!available) return checked ? t('None') : t('Unknown');
  const { latest } = available;
  return [
    h('p', {}, `${available.version} `, pill(...RELEASES[available.kind])),
    h('p', { class: 'hint' }, waitText(available.wait)),
    latest &&
      h('p', { class: 'hint' }, t('It is important, so it is installed in any case after '), time(Date.parse(latest)), '.'),
  ];
}

function lastChange({ at, from, to, failure }) {
  const when = time(Date.parse(at));
  if (!failure) return [t('{0} was replaced by {1}, ', from, to), when];
  return [
    h('p', {}, t('{0} did not work, so {1} came back, ', to, from), when),
    h('p', { class: 'hint wrap-anywhere' }, failure),
  ];
}

async function updatesPage(_, overview) {
  let updates;
  try {
    updates = await api('updates');
  } catch (error) {
    if (error.status !== 404) throw error;
    const text =
      t('The installer does not manage the versions of this node. In a container, replace the image.');
    return [
      head(t('Updates'), t('This node runs version {0}.', overview.version)),
      empty(t('This node does not update itself'), text),
    ];
  }
  const command = 'crustline-setup update';
  const isWaiting = updates.available && updates.available.wait;
  return [
    head(t('Updates'), t('New versions of the node. Your game keeps running while one is installed.')),
    h(
      'section',
      { class: 'card block updates' },
      h('ul', { class: 'rows' }, overview.checks.filter((check) => check.title === 'Updates').map(checkRow)),
      h(
        'dl',
        { class: 'rows details' },
        detail(t('Installed version'), updates.installed),
        detail(t('Newer version'), newestVersion(updates)),
        detail(t('Last look'), updates.checked ? time(Date.parse(updates.checked)) : t('None yet')),
        updates.last && detail(t('Last change'), lastChange(updates.last)),
        isWaiting &&
          detail(
            t('Install it now'),
            h('p', { class: 'hint' }, t('Run this on the machine of your server:')),
            h(
              'div',
              { class: 'with-button' },
              h('code', { class: 'mono' }, command),
              copyButton(command, t('Command')),
            ),
          ),
      ),
    ),
    policyForm(updates),
  ];
}

/** When updates are installed. Nothing is preselected that the owner has not chosen. */
function policyForm({ revision, choice: chosen, sees_players: seesPlayers }) {
  const [from, to] = (chosen?.window ?? '02:00-05:00').split('-');
  const [rule, limit] = (chosen?.with_players ?? 'never').split(':');
  const players = h(
    'select',
    { name: 'players' },
    Object.entries({
      never: t('Only while nobody plays'),
      below: t('While fewer play than'),
      allowed: t('However many play'),
    }).map(([value, text]) => h('option', { value, selected: value === rule }, text)),
  );
  const delay = field(
    t('Days before a regular version'),
    h('input', {
      name: 'delay_days',
      type: 'number',
      min: 0,
      max: 365,
      required: true,
      value: chosen?.delay_days ?? 3,
    }),
    t('Others notice mistakes in it first.'),
  );
  const below = field(
    t('Number of players'),
    h('input', { name: 'limit', type: 'number', min: 1, required: true, value: limit ?? 5 }),
  );
  const moment = h(
    'fieldset',
    {},
    h('legend', {}, t('The best moment for an update')),
    h(
      'div',
      { class: 'pair' },
      field(t('From'), h('input', { name: 'from', type: 'time', required: true, value: from })),
      field(
        t('Until'),
        h('input', { name: 'to', type: 'time', required: true, value: to }),
        t('Time of the server. The same time twice means the whole day.'),
      ),
      delay,
      field(
        t('With players online'),
        players,
        seesPlayers
          ? t('Only new sign-ins stop, for some seconds.')
          : t('The node cannot see players of your game. Only the last choice lets it install regular versions.'),
      ),
      below,
    ),
  );
  const error = h('p', { class: 'field-error', role: 'alert' });
  const button = h('button', { class: 'btn btn-primary' }, t('Save'));
  const modes = [
    ['auto-delayed', t('By themselves.'), t('After some days, at the best moment.')],
    ['manual', t('Only by me.'), t('The panel tells you about new versions.')],
  ];
  const form = h(
    'form',
    { class: 'card settings stack' },
    h(
      'fieldset',
      {},
      h('legend', {}, t('When to install regular versions')),
      modes.map(([value, title, text]) => choice('mode', value, title, text, chosen?.mode)),
    ),
    h(
      'p',
      { class: 'hint' },
      t(
        t('Important versions are always installed by themselves. One that closes a security hole waits for the players, but at most a day. One that keeps servers compatible waits for the hours and the players, but at most a week.'),
      ),
    ),
    moment,
    error,
    button,
  );
  /** Hidden fields are disabled, so that the browser does not ask for them. */
  const showIf = (part, isNeeded) => {
    part.hidden = !isNeeded;
    for (const input of part.querySelectorAll('input, select')) input.disabled = !isNeeded;
  };
  const arrange = () => {
    showIf(delay, form.elements.mode.value === 'auto-delayed');
    showIf(below, players.value === 'below');
  };
  form.addEventListener('change', arrange);
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    const { elements } = form;
    const body = {
      mode: elements.mode.value,
      delay_days: Number(elements.delay_days.value),
      window: `${elements.from.value}-${elements.to.value}`,
      with_players: players.value === 'below' ? `below:${elements.limit.value}` : players.value,
    };
    error.textContent = '';
    button.disabled = true;
    try {
      await api('updates', { method: 'PUT', body: { revision, choice: body } });
      toast(t('Saved. It applies from the next look, within half an hour.'));
      await show();
    } catch (problem) {
      if (problem instanceof SignedOut) askForCode();
      else error.textContent = problem.message;
    }
    button.disabled = false;
  });
  arrange();
  return form;
}

// Navigation

const PAGES = {
  '#/': { title: t('Overview'), render: (_, overview) => overviewPage(overview), isLive: true },
  '#/players': { title: t('Players'), render: playersPage },
  '#/bans': { title: t('Bans'), render: bansPage },
  '#/settings': { title: t('Settings'), render: settingsPage },
  '#/updates': { title: t('Updates'), render: updatesPage },
  '#/node': { title: t('Node'), render: (_, overview) => nodePage(overview) },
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
  const name = overview.name || t('Unnamed server');
  byId('server-name').textContent = name;
  byId('server-state').textContent = text;
  byId('server-state').className = `pill ${level}`;
  document.title = `${PAGES[route()].title} · ${name}`;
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
    byId('server-state').textContent = t('No connection');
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
    askForCode(isWrong ? t('This code is wrong, used or too old.') : error.message);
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
  toast(t('{0} is banned', shortKey(player)));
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

/** The texts that are part of the page itself, and the choice of the language. */
function translatePage() {
  document.documentElement.lang = language;
  for (const element of document.querySelectorAll('[data-t]')) {
    element.textContent = t(element.textContent.trim().replace(/\s+/g, ' '));
  }
  for (const element of document.querySelectorAll('[data-t-label]')) {
    element.setAttribute('aria-label', t(element.getAttribute('aria-label')));
  }
  for (const select of document.querySelectorAll('select.language')) {
    const options = Object.entries(NAMES).map(([code, name]) =>
      h('option', { value: code, lang: code, selected: code === language }, name),
    );
    select.replaceChildren(...options);
    select.addEventListener('change', () => {
      localStorage.setItem(LANGUAGE, select.value);
      // Every text is made again, and the session stays.
      location.reload();
    });
  }
}

function start() {
  translatePage();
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
