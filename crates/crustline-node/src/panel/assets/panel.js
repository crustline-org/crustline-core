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
  throw Object.assign(new Error(error), { status: response.status });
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
  waiting: ['', 'Waiting'],
  listed: ['good', 'Listed'],
  unreachable: ['notice', 'No answer'],
  not_listed: ['problem', 'Not listed'],
};

function hubRow(hub, now) {
  const [level, text] = HUB_STATES[hub.state];
  const notes = {
    waiting: 'Has not answered for the first time yet.',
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
    h('p', { class: 'hint wrap-anywhere' }, hub.is_found ? 'Found by the node. ' : null, notes[hub.state]),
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
  if (overview.visibility === 'private') return ['', 'Private'];
  if (overview.visibility === 'protected' && !overview.relays.some((relay) => relay.state === 'open')) {
    return ['problem', 'No relay'];
  }
  if (overview.game_state === 'silent') return ['problem', 'Game does not answer'];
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
      stat('Hubs showing your server', overview.hubs.length ? ofTotal(listed, overview.hubs.length) : 'None'),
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
        overview.hubs.length
          ? h('ul', { class: 'rows' }, overview.hubs.map((hub) => hubRow(hub, overview.now)))
          : h('p', { class: 'muted' }, 'The node publishes to no Hub.'),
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

function playerRow({ player, nickname, first_seen, last_seen, ban }) {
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
    h('td', {}, nickname ?? h('span', { class: 'muted' }, 'None')),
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
  'aria-label': 'Find by nickname or start of the key',
  placeholder: 'Nickname or start of the key',
  oninput: (event) => {
    search = event.target.value.trim();
    clearTimeout(searchBox.timer);
    searchBox.timer = setTimeout(() => show(), 250);
  },
});

async function playersPage(page) {
  const list = await api(`players?${new URLSearchParams({ find: search, page })}`);
  const columns = ['Nickname', 'Player key', 'First sign-in', 'Last sign-in', 'Access', ''];
  const nobody = search
    ? empty('No player found', `No nickname contains ${search}, and no key begins with it.`)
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
        detail('Name', h('span', { class: 'wrap-anywhere' }, overview.name || 'Unknown until the game answers')),
        detail('Game', h('span', { class: 'mono wrap-anywhere' }, overview.game)),
        detail('Game address', address('game')),
        detail('Sign-in address', address('sign_in')),
        detail(
          'Visibility',
          {
            public: 'Public. Anyone can see the server and its address.',
            private: 'Private. No Hub is told about the server.',
            protected: 'Protected. Anyone can see the server, but only the address of its relays.',
          }[overview.visibility],
        ),
        overview.relays.map((relay) =>
          detail('Relay', h('span', { class: 'mono wrap-anywhere' }, relay.address), relayText(relay)),
        ),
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
        detail('Panel access', 'This machine only'),
      ),
    ),
  ];
}

function relayText(relay) {
  if (relay.state === 'open') return ` Open, ${relay.round_trip_ms} ms there and back.`;
  if (relay.state === 'opening') return ' Connecting.';
  return ` Not reached: ${relay.reason}`;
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
    'windows-1252': 'Western European',
    'windows-1251': 'Cyrillic',
    'windows-1250': 'Central European',
    'windows-1254': 'Turkish',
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
    const text = 'This node was started with command line options. Change them there.';
    return [
      head('Settings', 'Only an installed node keeps its settings in a file.'),
      empty('Nothing to change here', text),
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
    'Once published, the address of your server stays known, even if you make it private again.',
  );
  const knownAlready = h(
    'p',
    { class: 'warning', hidden: true },
    'Your address has been public, so others may have saved it. To hide the server, get a new ',
    'address from your hosting provider. Enter as game address where this machine reaches the ',
    'game, such as 127.0.0.1:7777, and let the game listen only there.',
  );
  const error = h('p', { class: 'field-error', role: 'alert' });
  const button = h('button', { class: 'btn btn-primary' }, 'Save and restart node');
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
      'Server name',
      text('name', { maxlength: 64 }),
      'Leave it empty for the name that the game gives, if the node asks the game.',
    ),
    h(
      'div',
      { class: 'pair' },
      field('Game', text('game', { required: true, maxlength: 64 }), 'Such as org.example.game.'),
      field(
        'Player slots',
        text('max_players', { type: 'number', min: 0, max: 100000, required: true }),
        'Used only if the node cannot ask the game.',
      ),
      field(
        'Query address',
        text('query_address', { placeholder: '127.0.0.1:7777' }),
        'For open.mp and SA-MP: where the node asks for the name and the players.',
      ),
      field(
        'Encoding of the name',
        encodingChoice(settings.query_encoding),
        'If letters look wrong, choose the one of your game server.',
      ),
      field(
        'Game address',
        text('address', { required: true }),
        'Public address and UDP port of the game. If the server is protected, where this machine reaches the game.',
      ),
      field(
        'Sign-in address',
        text('sign_in_address'),
        'Only if it is not on the host of the game address.',
      ),
    ),
    h(
      'fieldset',
      {},
      h('legend', {}, 'Visibility'),
      choice(
        'visibility',
        'public',
        'Public.',
        'Hubs show the server and its address to everybody.',
        settings.visibility,
      ),
      choice(
        'visibility',
        'protected',
        'Protected.',
        'Hubs show the server with the address of a relay. Players connect through it.',
        settings.visibility,
      ),
      choice('visibility', 'private', 'Private.', 'No Hub is told anything.', settings.visibility),
      warning,
      knownAlready,
    ),
    field('Hubs', hubs, 'One address per line, such as https://hub.example:8443#HUBID.'),
    field(
      'Relays',
      relays,
      'Only for a protected server. One address per line, such as relay.example:7445#RELAYID. The relay ' +
        'shows its address when it starts. Whoever runs it knows the address of your server.',
    ),
    error,
    button,
  );
  const about =
    'The node restarts to apply them. Your game keeps running, but nobody can sign in for a moment.';
  return [head('Settings', about), form];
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
    toast('Saved. The node is restarting.');
    await waitForRestart(started);
    toast('The node runs with the new settings');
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
  throw new Error('The settings are saved, but the node has not come back. Its log says why.');
}

// Updates

const RELEASES = {
  regular: ['', 'Regular'],
  mandatory: ['notice', 'Mandatory'],
  critical: ['problem', 'Critical'],
};

function waitText(wait) {
  const texts = {
    owner: () => 'It waits for you.',
    delay: () => ['It is installed by itself after ', time(Date.parse(wait.until)), '.'],
    window: () => `It is installed by itself during ${wait.hours}.`,
    players: () => 'It is installed when no more players are online than you allow.',
    stopped: () => 'It is installed soon. The node was stopped at the last look.',
  };
  return wait ? texts[wait.for]() : 'It is being installed.';
}

function newestVersion({ available, checked }) {
  if (!available) return checked ? 'None' : 'Unknown';
  return [
    h('p', {}, `${available.version} `, pill(...RELEASES[available.kind])),
    h('p', { class: 'hint' }, waitText(available.wait)),
  ];
}

function lastChange({ at, from, to, failure }) {
  const when = time(Date.parse(at));
  if (!failure) return [`${from} was replaced by ${to}, `, when];
  return [
    h('p', {}, `${to} did not work, so ${from} came back, `, when),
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
      'The installer does not manage the versions of this node. In a container, replace the image.';
    return [
      head('Updates', `This node runs version ${overview.version}.`),
      empty('This node does not update itself', text),
    ];
  }
  const command = 'crustline-setup update';
  const isWaiting = updates.available && updates.available.wait;
  return [
    head('Updates', 'New versions of the node. Your game keeps running while one is installed.'),
    h(
      'section',
      { class: 'card block updates' },
      h('ul', { class: 'rows' }, overview.checks.filter((check) => check.title === 'Updates').map(checkRow)),
      h(
        'dl',
        { class: 'rows details' },
        detail('Installed version', updates.installed),
        detail('Newer version', newestVersion(updates)),
        detail('Last look', updates.checked ? time(Date.parse(updates.checked)) : 'None yet'),
        updates.last && detail('Last change', lastChange(updates.last)),
        isWaiting &&
          detail(
            'Install it now',
            h('p', { class: 'hint' }, 'Run this on the machine of your server:'),
            h(
              'div',
              { class: 'with-button' },
              h('code', { class: 'mono' }, command),
              copyButton(command, 'Command'),
            ),
          ),
      ),
    ),
    policyForm(updates),
  ];
}

/** When updates are installed. Nothing is preselected that the owner has not chosen. */
function policyForm({ revision, choice: chosen, sees_players: seesPlayers }) {
  const urgent = (name) =>
    h(
      'select',
      { name, required: true },
      h('option', { value: '' }, 'Choose'),
      Object.entries({
        auto: 'Install it at once',
        window: 'Install it in the hours below',
        notify: 'Only tell me',
      }).map(([value, text]) => h('option', { value, selected: value === chosen?.[name] }, text)),
    );
  const [from, to] = (chosen?.window ?? '02:00-05:00').split('-');
  const [rule, limit] = (chosen?.with_players ?? 'never').split(':');
  const players = h(
    'select',
    { name: 'players' },
    Object.entries({
      never: 'Only while nobody plays',
      below: 'While fewer play than',
      allowed: 'However many play',
    }).map(([value, text]) => h('option', { value, selected: value === rule }, text)),
  );
  const delay = field(
    'Days before a regular version',
    h('input', {
      name: 'delay_days',
      type: 'number',
      min: 0,
      max: 365,
      required: true,
      value: chosen?.delay_days ?? 3,
    }),
    'Others notice mistakes in it first.',
  );
  const below = field(
    'Number of players',
    h('input', { name: 'limit', type: 'number', min: 1, required: true, value: limit ?? 5 }),
  );
  const automatic = h(
    'fieldset',
    {},
    h(
      'div',
      { class: 'pair' },
      field('Critical version', urgent('critical'), 'It closes a security hole.'),
      field('Mandatory version', urgent('mandatory'), 'It is needed to stay compatible with others.'),
      field('From', h('input', { name: 'from', type: 'time', required: true, value: from })),
      field(
        'Until',
        h('input', { name: 'to', type: 'time', required: true, value: to }),
        'Time of the server. The same time twice means the whole day.',
      ),
      delay,
      field(
        'With players online',
        players,
        seesPlayers
          ? 'Only new sign-ins stop, for some seconds.'
          : 'The node cannot see players of your game. Only the last choice lets it update itself.',
      ),
      below,
    ),
  );
  const error = h('p', { class: 'field-error', role: 'alert' });
  const button = h('button', { class: 'btn btn-primary' }, 'Save');
  const modes = [
    ['auto-delayed', 'By themselves.', 'Regular versions after some days, urgent ones as you choose.'],
    ['auto-security', 'Only urgent ones by themselves.', 'You install regular versions.'],
    ['manual', 'Only by me.', 'The panel tells you about new versions.'],
    ['off', 'Do not look for updates.', 'You are not told about security holes that are closed.'],
  ];
  const form = h(
    'form',
    { class: 'card settings stack' },
    h(
      'fieldset',
      {},
      h('legend', {}, 'When to install new versions'),
      modes.map(([value, title, text]) => choice('mode', value, title, text, chosen?.mode)),
    ),
    automatic,
    error,
    button,
  );
  /** Hidden fields are disabled, so that the browser does not ask for them. */
  const showIf = (part, isNeeded) => {
    part.hidden = !isNeeded;
    for (const input of part.querySelectorAll('input, select')) input.disabled = !isNeeded;
  };
  const arrange = () => {
    const mode = form.elements.mode.value;
    showIf(automatic, mode.startsWith('auto'));
    if (automatic.hidden) return;
    showIf(delay, mode === 'auto-delayed');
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
      // Without a choice, nothing urgent is installed without the owner.
      mandatory: elements.mandatory.value || 'notify',
      critical: elements.critical.value || 'notify',
    };
    error.textContent = '';
    button.disabled = true;
    try {
      await api('updates', { method: 'PUT', body: { revision, choice: body } });
      toast('Saved. It applies from the next look, within half an hour.');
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
  '#/': { title: 'Overview', render: (_, overview) => overviewPage(overview), isLive: true },
  '#/players': { title: 'Players', render: playersPage },
  '#/bans': { title: 'Bans', render: bansPage },
  '#/settings': { title: 'Settings', render: settingsPage },
  '#/updates': { title: 'Updates', render: updatesPage },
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
  const name = overview.name || 'Unnamed server';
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
