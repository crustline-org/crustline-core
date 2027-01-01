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
  'lost-picture': 'An approved picture is no longer on this computer. Approve its server again.',
  'bad-text': 'Each text has to be one line with at most 45 characters, and the mode at most 24.',
  'bad-picture': 'This picture cannot be used. Take another one.',
  busy: 'The desk is still busy with the last step.',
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
let releases;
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

// Edits

const MAX_SUMMARY = 45;
const MAX_MODE = 24;
/** What Hubs and launchers accept for a list. */
const MAX_SIDE = 640;
const MAX_BYTES = 96 * 1024;

/** The picture as it is if it is small enough, and otherwise a smaller JPEG. */
async function fitting(file) {
  const image = await createImageBitmap(file);
  const scale = Math.min(1, MAX_SIDE / Math.max(image.width, image.height));
  if (scale === 1 && file.size <= MAX_BYTES && ['image/png', 'image/jpeg'].includes(file.type)) return file;
  const canvas = h('canvas', { width: Math.max(1, Math.round(image.width * scale)), height: Math.max(1, Math.round(image.height * scale)) });
  const context = canvas.getContext('2d');
  // JPEG has no transparency, and would show black.
  context.fillStyle = '#151515';
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.drawImage(image, 0, 0, canvas.width, canvas.height);
  for (const quality of [0.9, 0.8, 0.65, 0.5, 0.3]) {
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, 'image/jpeg', quality));
    if (blob && blob.size <= MAX_BYTES) return blob;
  }
  throw new Error(t('This picture cannot be used. Take another one.'));
}

const base64 = async (blob) => btoa(Array.from(new Uint8Array(await blob.arrayBuffer()), (byte) => String.fromCharCode(byte)).join(''));

/** A picture in the form. `own` is that of the server, and `edited` the one in its place. */
function pictureField(id, label, own, edited) {
  // `undefined` leaves the picture of the server, and an empty text shows none.
  let chosen = edited ?? undefined;
  let file;
  const place = h('div', { class: 'edit-picture' });
  const showChosen = () => place.replaceChildren(picture(chosen === undefined ? own : chosen));
  const choose = (hash) => () => {
    chosen = hash;
    file = undefined;
    input.value = '';
    showChosen();
  };
  const input = h('input', { type: 'file', id, accept: 'image/*', onchange: async () => {
    const [picked] = input.files;
    if (!picked) return;
    try {
      const fits = await fitting(picked);
      if (input.files[0] !== picked) return;
      file = fits;
      place.replaceChildren(h('img', { class: 'shot', alt: '', src: URL.createObjectURL(file) }));
    } catch {
      choose(chosen)();
      place.replaceChildren(h('p', { class: 'notice-line problem' }, t('This picture cannot be used. Take another one.')));
    }
  } });
  showChosen();
  return {
    parts: [
      h('label', { for: id }, label),
      place,
      input,
      h('p', { class: 'hint' }, t('Any size: the desk makes it smaller if it has to. Best is 640 × 280 with the important part in the middle.')),
      h('div', { class: 'actions' },
        button('btn-ghost', t('Take the picture of the server'), choose(undefined)),
        button('btn-ghost', t('Show no picture'), choose(''))),
    ],
    value: () => chosen ?? null,
    file: async () => (file ? base64(file) : null),
  };
}

/** A text in the form. An unchanged one stays the word of the server. */
function textField(id, label, own, edited, maxlength = MAX_SUMMARY) {
  const input = h('input', { type: 'text', id, maxlength, value: edited ?? own ?? '', placeholder: own ?? '' });
  return {
    parts: [h('label', { for: id }, label), input, edited != null && h('p', { class: 'hint' }, t('The server says: '), text(own))],
    value: () => {
      const value = input.value.trim();
      return value === (own ?? '').trim() ? null : value;
    },
  };
}

async function editServer(row) {
  const { edit } = row;
  const said = row.now ?? row.approved ?? row.shown;
  const { project } = said;
  const fields = {
    name: textField('edit-name', t('Name'), said.name, edit.name),
    summary: textField('edit-summary', t('Summary'), said.summary, edit.summary),
    mode: textField('edit-mode', t('Mode'), said.mode, edit.mode, MAX_MODE),
    picture: pictureField('edit-file', t('Picture of the server'), said.picture, edit.picture),
  };
  if (project) {
    fields.project_name = textField('edit-project-name', t('Name of the project'), project.name, edit.project_name);
    fields.project_summary = textField('edit-project-summary', t('Summary of the project'), project.summary, edit.project_summary);
    fields.project_picture = pictureField('edit-project-file', t('Picture of the project'), project.picture, edit.project_picture);
  }
  const body = [
    Object.values(fields).map((field) => field.parts),
    h('p', { class: 'muted' }, t('Your version stays when the server changes its own. To go back, enter the text of the server or take its picture.')),
  ].flat(2).filter(Boolean);
  if (!(await confirm(t('Edit {0}', said.name || shortKey(row.key.id)), body, t('Save')))) return;
  const change = Object.fromEntries(Object.entries(fields).map(([name, field]) => [name, field.value()]));
  await run(
    async () => api('edits', { key: row.key, edit: change, file: await fields.picture.file(), project_file: (await fields.project_picture?.file()) ?? null }),
    t('Saved. Now publish the list.'),
  );
}

async function block(row) {
  const name = (row.now ?? row.approved)?.name ?? shortKey(row.key.id);
  const text = h('p', {}, t('Players no longer see it, whatever it says later. That counts after you publish the list. You can bring it back at any time.'));
  if (await confirm(t('Remove {0}?', name), text, t('Remove'))) await decide(row, 'block', t('Removed. Now publish the list.'));
}

/** What publishing would change for players. */
function changes() {
  const { list, published } = state;
  const before = published ?? { open: false, refused: [], rejected: [], servers: [] };
  const has = (servers, id) => servers.some((server) => server.id === id);
  const named = (ids) => ids.map((id) => ({ id, name: nameOf(id) }));
  const isOther = (server) => {
    const old = before.servers.find((other) => other.id === server.id);
    return old && !same(old, server);
  };
  return {
    opens: !before.open,
    edited: list.servers.filter(isOther),
    added: list.servers.filter((server) => !has(before.servers, server.id)),
    dropped: before.servers.filter((server) => !has(list.servers, server.id) && !list.refused.includes(server.id)),
    refused: named(list.refused.filter((id) => !before.refused.includes(id))),
    back: named(before.refused.filter((id) => !list.refused.includes(id))),
    isDifferent: !published || ['open', 'refused', 'rejected', 'servers'].some((part) => !same(list[part], before[part])),
  };
}

function nameOf(id) {
  const row = state.rows.find((other) => other.key.id === id);
  return (row?.shown ?? row?.now ?? row?.approved)?.name || shortKey(id);
}

function changeList(change) {
  const lines = (servers, sign, kind, what) =>
    servers.map((server) => h('li', { class: kind }, `${sign} `, foreign(server.name), ` · ${what}`));
  const items = [
    change.opens && h('li', {}, t('New servers appear to players at once, without pictures and below the others')),
    lines(change.added, '+', 'plus', t('checked')),
    lines(change.back, '+', 'plus', t('back again')),
    lines(change.refused, '−', 'minus', t('removed')),
    lines(change.dropped, '−', 'minus', t('without pictures, below the others')),
    lines(change.edited, '~', null, t('other texts or pictures')),
  ].flat().filter(Boolean);
  return h('ul', { class: 'changes' }, items.length ? items : h('li', {}, t('Only the order changes, or what the owners of servers read about their pictures')));
}

async function publish() {
  const body = [
    changeList(changes()),
    h('p', { class: 'muted' }, t('Windows asks for the PIN of the key. After that the list goes to Bunny and to the Hubs, and players get it within a few minutes. Any one of these places is enough for them.')),
  ].filter(Boolean);
  const { list, published } = state;
  if (await confirm(t('Publish the list?'), body, t('Sign and publish'))) {
    await run(() => api('publish', { list, published }), t('Published'));
  }
}

// Parts

const text = (value) => (value ? foreign(value) : h('span', { class: 'muted' }, '—'));

const STATUS = {
  new: ['notice', 'To check'],
  changed: ['notice', 'New picture'],
  approved: ['good', 'Checked'],
  rejected: ['problem', 'Shown without its picture'],
  plain: ['good', 'Shown, has no picture'],
  blocked: ['problem', 'Removed'],
};

/** One picture with what players see of it. */
function slot(row, label, get, edited) {
  const now = row.now && get(row.now);
  const shown = row.shown && get(row.shown);
  if (!now && !shown && edited == null) return null;
  const isWaiting = ['new', 'changed'].includes(row.status);
  const [level, state] =
    edited != null ? ['good', t('Your version')]
    : shown && (shown === now || !row.now) ? ['good', t('Players see it')]
    : now && isWaiting ? ['notice', t('Waits for you')]
    : ['problem', t('Players do not see it')];
  // The one that needs a decision is the large one.
  const main = edited != null ? shown : (now ?? shown);
  const other = edited != null ? now : shown;
  return h('figure', { class: `slot ${level}` },
    h('figcaption', {}, h('strong', {}, label), h('span', { class: `pill ${level}` }, state)),
    picture(main),
    other && other !== main && h('div', { class: 'other' }, h('span', { class: 'hint' }, edited != null ? t('The server has this one') : t('Players see this one now')), picture(other)));
}

/** A text as players see it, and that of the server if it is another one. */
function line(name, row, get, edited) {
  const own = row.now && get(row.now);
  const shown = get(row.shown ?? row.now ?? row.approved ?? { name: '', languages: [] });
  if (!own && !shown) return null;
  return h('div', {}, h('dt', {}, name), h('dd', {}, text(shown),
    edited != null && h('span', { class: 'own' }, ` ${t('Your version')}. `, t('The server says: '), text(own))));
}

const plainLine = (name, ...value) => h('div', {}, h('dt', {}, name), h('dd', {}, ...value));

/** A server without a node. Only its name and its players are known. */
function outsideCard(row) {
  const isBlocked = row.status === 'blocked';
  const [level, label] = isBlocked ? STATUS.blocked : row.is_held ? ['notice', 'Players do not see it'] : ['good', 'Players see it'];
  return h('article', { class: 'card server' },
    h('div', { class: 'server-head' }, h('h2', {}, foreign(row.now.name)), h('span', { class: `pill ${level}` }, t(label))),
    row.is_held && !isBlocked && h('p', { class: 'notice-line' }, t('A checked server has the same name, so this one is not shown.')),
    h('dl', { class: 'data' },
      plainLine(t('Players'), t('{0} of {1}, as the server says', row.players, row.max_players)),
      plainLine(t('Game'), row.key.game)),
    h('div', { class: 'actions' }, isBlocked
      ? button('btn-primary', t('Bring it back'), () => decide(row, 'unblock', t('It is back. Now publish the list.')))
      : button('btn-danger', t('Hide'), () => block(row))));
}

function serverCard(row, _, rows) {
  if (row.is_outside) return outsideCard(row);
  const { status, now, shown, edit } = row;
  const [level, label] = STATUS[status];
  const said = shown ?? now ?? row.approved;
  const isBlocked = status === 'blocked';
  const slots = [
    slot(row, t('Picture of the server'), (c) => c.picture, edit.picture),
    slot(row, t('Picture of the project'), (c) => c.project?.picture, edit.project_picture),
    slot(row, t('Background of the join screen'), (c) => c.screen?.picture),
  ].filter(Boolean);
  const isWaiting = ['new', 'changed'].includes(status);
  const has = now && slots.length > 0;
  const texts = now?.screen?.texts ?? [];
  const listed = rows.filter((other) => other.is_listed);
  const place = listed.indexOf(row);
  return h('article', { class: 'card server' },
    h('div', { class: 'server-head' }, h('h2', {}, foreign(said?.name || shortKey(row.key.id))), h('span', { class: `pill ${level}` }, t(label))),
    row.is_held && h('p', { class: 'notice-line problem' }, t('Players do not see this server yet: a checked server has the same name. Let it in or remove it.')),
    row.has_hidden_characters && h('p', { class: 'notice-line problem' }, t('Its texts contain invisible characters. They are shown as ⟨U+…⟩.')),
    !row.is_complete && h('p', { class: 'notice-line' }, t('The join screen could not be read. Ask the Hubs again.')),
    h('div', { class: 'review' },
      h('div', { class: 'slots' }, slots.length ? slots : h('p', { class: 'no-picture' }, t('No picture'))),
      h('dl', { class: 'data' },
        line(t('Name'), row, (c) => c.name, edit.name),
        line(t('Summary'), row, (c) => c.summary, edit.summary),
        line(t('Mode'), row, (c) => c.mode, edit.mode),
        line(t('Languages'), row, (c) => c.languages.join(', ')),
        line(t('Project'), row, (c) => c.project?.name, edit.project_name),
        line(t('Summary of the project'), row, (c) => c.project?.summary, edit.project_summary),
        line(t('Title of the join screen'), row, (c) => c.screen?.title),
        texts.length > 0 && plainLine(t('Texts of the join screen'), h('ul', {}, texts.map((one) => h('li', {}, foreign(one))))),
        now ? plainLine(t('Players'), t('{0} of {1}, as the server says', row.players, row.max_players)) : plainLine(t('Now'), t('on no Hub')),
        now && plainLine(t('Hubs'), t('{0} of {1}', row.hubs, state.hubs)),
        row.at && plainLine(t('Last changed'), dateTime.format(new Date(row.at))),
        plainLine(t('Game'), row.key.game),
        plainLine('ServerID', h('span', { class: 'mono' }, row.key.id)))),
    h('div', { class: 'actions' },
      isBlocked && button('btn-primary', t('Bring it back'), () => decide(row, 'unblock', t('It is back. Now publish the list.'))),
      !isBlocked && isWaiting && button('btn-primary', !has ? t('Let it in') : slots.length > 1 ? t('Show the pictures') : t('Show the picture'), () => decide(row, 'approve', t('Checked. Now publish the list.')), !row.is_complete),
      !isBlocked && isWaiting && has && !row.is_held && button('btn-ghost', t('Do not show'), () => decide(row, row.approved ? 'keep' : 'reject', t('Refused. The server stays in the list.'))),
      !isBlocked && status === 'rejected' && now && button('btn-ghost', t('Show it after all'), () => decide(row, 'approve', t('Checked. Now publish the list.')), !row.is_complete),
      !isBlocked && status === 'plain' && now && !row.is_listed && button('btn-ghost', t('Put it with the checked ones'), () => decide(row, 'approve', t('Checked. Now publish the list.')), !row.is_complete),
      !isBlocked && button('btn-ghost', t('Edit'), () => editServer(row)),
      !isBlocked && button('btn-danger', t('Remove the server'), () => block(row)),
      !isWaiting && !isBlocked && place >= 0 && listed.length > 1 && [
        button('btn-ghost', t('Higher'), () => decide(row, 'up'), place === 0),
        button('btn-ghost', t('Lower'), () => decide(row, 'down'), place === listed.length - 1),
      ]));
}

// Releases

const megabytes = (size) => t('{0} MB', new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(size / 1e6));

const PLATFORMS = { 'linux-x86_64': 'Linux', 'windows-x86_64': 'Windows' };

const step = (name, body, done) =>
  run(async () => {
    try {
      releases = await api(`releases/${name}`, body);
    } catch (error) {
      if (error instanceof SignedOut) throw error;
      // Half of a step may be done, such as one of two Hubs.
      releases = await api('releases').catch(() => releases);
      throw error;
    }
    return api('overview'); // For the journal.
  }, done);

const button = (kind, label, onclick, disabled = false) =>
  h('button', { class: `btn btn-small ${kind}`, type: 'button', onclick, disabled }, label);

/** Says what goes on while the page waits. */
async function longStep(text, ...rest) {
  byId('working').textContent = text;
  byId('working').hidden = false;
  try {
    await step(...rest);
  } finally {
    byId('working').hidden = true;
  }
}

const prepare = ({ version }) =>
  longStep(t('Downloading the files and comparing them with the build. This can take some minutes.'), 'prepare', { version }, t('Prepared. Now sign it.'));

async function signHere({ version, fingerprint }) {
  const text = h('p', {}, t('Windows asks for the PIN of the key of this computer. The window may be behind this one.'));
  if (await confirm(t('Sign {0}?', version), text, t('Sign'))) {
    await longStep(t('Waiting for the PIN in the window of Windows'), 'sign', { fingerprint }, t('Signed'));
  }
}

async function signWithDrive({ version, fingerprint }, drive) {
  const text = h('p', {}, t('After this, go to the black window of the desk and type the passphrase of {0}. It stays invisible while you type. This page never sees it.', drive.name));
  if (await confirm(t('Sign {0}?', version), text, t('Sign'))) {
    await longStep(t('Waiting for the passphrase of {0} in the black window', drive.name), 'sign', { fingerprint, drive: drive.name }, t('Signed'));
  }
}

async function release({ version, fingerprint }) {
  const text = h('p', {}, t('It goes to all Hubs, and servers install it by themselves. A released version cannot be changed or taken back, only followed by a newer one.'));
  if (await confirm(t('Release {0} to everybody?', version), text, t('Release'))) {
    await longStep(t('Sending it to the Hubs'), 'publish', { fingerprint }, t('Released'));
  }
}

async function discard({ version }) {
  const text = h('p', {}, t('The signatures are lost. You can prepare it again.'));
  if (await confirm(t('Discard {0}?', version), text, t('Discard'))) await step('discard', {});
}

function candidateCard(candidate) {
  return h('article', { class: 'card server' },
    h('div', { class: 'server-head' }, h('h2', {}, candidate.version), h('span', { class: 'pill notice' }, t('Not signed'))),
    h('p', { class: 'facts' }, candidate.files.map((file) => `${PLATFORMS[file.platform] ?? file.platform}, ${megabytes(file.size)}`).join(' · ')),
    h('div', { class: 'actions' },
      button('btn-primary', t('Prepare'), () => prepare(candidate), Boolean(releases.staged)),
      h('a', { class: 'btn btn-small btn-ghost', href: candidate.url, target: '_blank', rel: 'noreferrer' }, t('Open on GitHub'))));
}

function stagedCard(staged) {
  const isSigned = staged.signed_by.length >= staged.needed;
  const missing = staged.waiting.filter((name) => !staged.drives.some((drive) => drive.name === name));
  return h('article', { class: 'card server' },
    h('div', { class: 'server-head' }, h('h2', {}, staged.version), h('span', { class: `pill ${isSigned ? 'good' : 'notice'}` }, t('{0} of {1} signatures', staged.signed_by.length, staged.needed))),
    h('p', { class: 'facts' }, t('Before each signature the desk compares these files with the log of the build on GitHub.')),
    h('dl', { class: 'files' }, staged.files.filter((file) => file.platform).map((file) =>
      h('div', {}, h('dt', {}, `${PLATFORMS[file.platform] ?? file.platform}, ${megabytes(file.size)}`), h('dd', { class: 'mono' }, file.hash)))),
    staged.signed_by.length > 0 && h('p', { class: 'facts' }, t('Signed by: {0}', staged.signed_by.join(', '))),
    !isSigned && !staged.laptop && !staged.drives.length && h('p', { class: 'notice-line' }, t('Connect the drive with one of these keys: {0}', missing.join(', '))),
    h('div', { class: 'actions' },
      isSigned && button('btn-primary', t('Release'), () => release(staged)),
      !isSigned && staged.laptop && button('btn-primary', t('Sign with this computer'), () => signHere(staged)),
      !isSigned && staged.drives.map((drive) => button('btn-primary', t('Sign with {0}', drive.name), () => signWithDrive(staged, drive))),
      !isSigned && button('btn-ghost', t('Look for drives'), () => step('look', {})),
      button('btn-ghost', t('Discard'), () => discard(staged))));
}

function hubLine(hub) {
  const says =
    hub.problem ? ['problem', t('does not answer: {0}', hub.problem)]
    : hub.version == null ? ['notice', t('has no release yet')]
    : hub.version < releases.timestamp ? ['notice', t('has an older state')]
    : ['good', t('up to date')];
  return h('div', {}, h('dt', { class: 'mono' }, hub.address), h('dd', { class: says[0] }, says[1]));
}

function releasedCard() {
  const { versions, hubs } = releases;
  const days = Math.floor((new Date(releases.timestamp_expires) - Date.now()) / 86_400_000);
  const isBehind = hubs.some((hub) => hub.version !== releases.timestamp);
  return h('article', { class: 'card server' },
    h('div', { class: 'server-head' },
      h('h2', {}, versions.length ? t('Released: {0}', versions.join(', ')) : t('Nothing is released yet')),
      h('span', { class: `pill ${days < 3 ? 'problem' : 'good'}` }, days < 0 ? t('Expired') : t('Days left: {0}', days))),
    h('p', { class: 'facts' }, t('Servers accept releases until {0}. The desk renews this once a day while it is open.', dateTime.format(new Date(releases.timestamp_expires)))),
    h('p', { class: 'facts' }, t('The signatures of the keys with a PIN or a passphrase last until {0}.', dateTime.format(new Date(releases.keys_expire)))),
    h('dl', { class: 'files' }, hubs.map(hubLine)),
    h('div', { class: 'actions' },
      versions.length > 0 && isBehind && button('btn-primary', t('Send to the Hubs'), () => longStep(t('Sending it to the Hubs'), 'send', {}, t('Sent'))),
      versions.length > 0 && button('btn-ghost', t('Renew now'), () => longStep(t('Sending it to the Hubs'), 'renew', {}, t('Renewed'))),
      releases.can_be_daily && (releases.is_daily
        ? button('btn-ghost', t('Stop renewing by itself'), () => step('not-daily', {}))
        : button('btn-ghost', t('Renew every day by itself'), () => step('daily', {}, t('Windows now starts the desk every day for a moment to renew this. Do not move its folder.'))))),
    releases.can_be_daily && !releases.is_daily && h('p', { class: 'notice-line' }, t('If the desk stays closed for seven days, servers stop accepting releases. Let Windows renew this every day.')));
}

const releasesPage = () =>
  releases
    ? [
        releases.problem && h('p', { class: 'notice-line problem' }, t('GitHub cannot be asked: {0}', releases.problem)),
        releases.staged && stagedCard(releases.staged),
        releases.candidates.map(candidateCard),
        releasedCard(),
      ].flat().filter(Boolean)
    : [h('p', { class: 'empty' }, t('Loading'))];

// Views

const withStatus = (...statuses) => () => state.rows.filter((row) => statuses.includes(row.status));

const TABS = [
  { path: '', title: 'To check', rows: withStatus('new', 'changed'), empty: 'Nothing to check. New pictures appear here.' },
  { path: 'list', title: 'All servers', rows: () => withStatus('new', 'changed', 'approved', 'rejected', 'plain')().filter((row) => !row.is_outside).sort((a, b) => b.is_listed - a.is_listed), empty: 'There is no server yet.' },
  { path: 'outside', title: 'Not connected', rows: () => state.rows.filter((row) => row.is_outside && row.status !== 'blocked').sort((a, b) => b.players - a.players), empty: 'The Hubs name no servers without a node.' },
  { path: 'removed', title: 'Removed servers', rows: withStatus('blocked'), empty: 'No server was removed.' },
  { path: 'releases', title: 'Releases', page: releasesPage, count: () => (releases?.staged ? 1 : 0) + (releases?.candidates.length ?? 0) },
  { path: 'journal', title: 'Journal', page: () => [journal()] },
];

const DEEDS = { approve: 'Checked', keep: 'New picture refused', edit: 'Edited', reject: 'Picture refused', block: 'Removed', unblock: 'Brought back', up: 'Moved up', down: 'Moved down', publish: 'List published', sign: 'Release signed', release: 'Released' };

const journal = () =>
  state.journal.length
    ? h('div', { class: 'card table-card' }, h('table', {}, h('tbody', {}, state.journal.map((note) =>
        h('tr', {},
          h('td', {}, h('time', { datetime: new Date(note.at).toISOString() }, dateTime.format(note.at))),
          h('td', {}, t(DEEDS[note.action] ?? note.action)),
          h('td', {}, note.version, note.key && [foreign(note.content?.name ?? ''), ' ', h('span', { class: 'mono muted', title: note.key.id }, shortKey(note.key.id))]))))))
    : h('p', { class: 'empty' }, t('Your decisions appear here.'));

function draw() {
  if (!state) return;
  const path = location.hash.replace(/^#\//, '');
  const tabs = TABS.filter((tab) => tab.path !== 'releases' || state.can_release);
  const tab = tabs.find((tab) => tab.path === path) ?? tabs[0];
  const isAboutServers = tab.path !== 'releases';
  byId('tabs').replaceChildren(...tabs.map((other) => {
    const count = other === tabs[0] ? other.rows().length : (other.count?.() ?? 0);
    return h('a', { href: `#/${other.path}`, 'aria-current': other === tab && 'page' }, t(other.title), count > 0 && h('span', { class: 'count' }, count));
  }));
  byId('seen-at').textContent = state.seen_at ? t('Hubs asked {0}', dateTime.format(state.seen_at)) : t('Asking the Hubs');
  byId('notices').hidden = !isAboutServers;
  byId('notices').replaceChildren(
    ...[
      state.problem && h('p', { class: 'notice-line problem' }, t('The Hubs did not answer: {0}', state.problem)),
      ...state.places.filter((place) => place.problem).map((place) => h('p', { class: 'notice-line' }, t('{0} does not have the latest published list: {1}. The desk tries again when you ask the Hubs.', place.name, place.problem))),
      !state.can_publish && h('p', { class: 'notice-line' }, t('Without --approved-key the desk only collects decisions and publishes nothing.')),
    ].filter(Boolean),
  );
  const change = changes();
  byId('publish').hidden = !isAboutServers || !state.can_publish || !change.isDifferent;
  byId('publish').replaceChildren(
    h('div', {}, h('strong', {}, t('Players do not have your latest list')), changeList(change)),
    h('button', { class: 'btn btn-primary', type: 'button', onclick: publish }, t('Sign and publish')));
  const rows = tab.rows?.();
  byId('view').replaceChildren(
    h('div', { class: 'page-head' }, h('h1', {}, t(tab.title))),
    ...(rows ? (rows.length ? rows.map(serverCard) : [h('p', { class: 'empty' }, t(tab.empty))]) : tab.page()));
}

function showSignedOut() {
  byId('desk').hidden = true;
  byId('signed-out').hidden = false;
}

const refresh = () =>
  run(async () => {
    const answer = await api('refresh', {});
    // GitHub is asked only when the owner wants to see it.
    if (answer.can_release) releases = await (isOnReleases() ? api('releases/look', {}) : api('releases'));
    return answer;
  });

const isOnReleases = () => location.hash === '#/releases';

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
  addEventListener('hashchange', () => {
    draw();
    if (isOnReleases() && state?.can_release && !releases?.is_asked) step('look', {});
  });
  await refresh();
  // Not while the owner decides something.
  setInterval(() => {
    if (!byId('confirm').open && !document.hidden && byId('signed-out').hidden) refresh();
  }, REFRESH_MS);
}

start();
