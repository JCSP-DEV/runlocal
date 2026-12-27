'use strict';
// No framework and no innerHTML: everything coming from the server is inserted as text.

const root = document.getElementById('root');
let me = null; // always who is signed in to this panel; the versions installed are those of the server being looked at
let server = '', linked = []; // '' is the server of this panel. Both come from render()

// Every text goes through here, so this is where it is translated, except what is code or comes from a file.
const CODE = new Set(['code', 'pre', 'kbd', 'textarea']), SPOKEN = new Set(['title', 'placeholder', 'aria-label', 'alt', 'label', 'data-label']);
function h(tag, props, ...children) {
  const el = document.createElement(tag), say = CODE.has(tag) || props?.translate === 'no' ? (x) => x : tr;
  for (const [k, v] of Object.entries(props || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === 'href') el.setAttribute(k, full(v));
    else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'value') el.value = v;
    else el.setAttribute(k, v === true ? '' : SPOKEN.has(k) ? tr(v) : v);
  }
  el.append(...children.flat(9).filter((c) => c !== null && c !== undefined && c !== false).map(say));
  return el;
}

const SVG = 'http://www.w3.org/2000/svg';
const ICONS = {
  console: 'M3 4h18v16H3zM7 9l3 3-3 3M13 15h4',
  home: 'M3 11l9-8 9 8M5 9.5V21h14V9.5M10 21v-6h4v6', apps: 'M3 5h18v14H3zM3 9.5h18', databases: 'M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3zM4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3',
  services: 'M3 12h4l3-8 4 16 3-8h4', security: 'M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6z', servers: 'M3 4h18v7H3zM3 13h18v7H3zM7 7.500h.01M7 16.500h.01', keys: 'M12 15a4 4 0 1 1-8 0 4 4 0 0 1 8 0zM11 12l9-9M16 7l3 3',
  'system-users': 'M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM4 21v-1a6 6 0 0 1 6-6h4a6 6 0 0 1 6 6v1M3 3h3M3 3v3M21 3h-3M21 3v3',
  users: 'M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM2 21v-1a6 6 0 0 1 6-6h2a6 6 0 0 1 6 6v1M16 3.200a4 4 0 0 1 0 7.600M18.5 14.500a6 6 0 0 1 3.5 5.500v1', settings: 'M4 6h10M18 6h2M4 12h2M10 12h10M4 18h8M16 18h4M16 8a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM8 14a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM14 20a2 2 0 1 0 0-4 2 2 0 0 0 0 4z',
  deploy: 'M6 3v12M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM18 9a9 9 0 0 1-9 9', files: 'M3 6a1 1 0 0 1 1-1h5l2 3h9a1 1 0 0 1 1 1v10H3z', wordpress: 'M4 20h4L19 9l-4-4L4 16zM13 7l4 4', ssl: 'M5 11h14v10H5zM8 11V7a4 4 0 0 1 8 0v4', php: 'M8 7l-5 5 5 5M16 7l5 5-5 5',
  tasks: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 7v5l3 2', backups: 'M3 4h18v5H3zM5 9v11h14V9M10 13h4', logs: 'M5 3h14v18H5zM9 8h6M9 12h6M9 16h4', copies: 'M9 9h12v12H9zM5 15H3V3h12v2', alert: 'M12 3l10 18H2zM12 10v5M12 18h.01', check: 'M5 13l4 4L19 7',
  workers: 'M20 4v6h-6M4 20v-6h6M20 10a8 8 0 0 0-14.500-3.500M4 14a8 8 0 0 0 14.500 3.500', activity: 'M9 6h11M9 12h11M9 18h11M4.500 6h.01M4.500 12h.01M4.500 18h.01', tokens: 'M3 7h18v10H3zM8 12h.01M12 12h.01M16 12h.01', domains: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM3 12h18M12 3c3.500 3 3.500 15 0 18M12 3c-3.500 3-3.500 15 0 18',
  more: 'M12 5h.01M12 12h.01M12 19h.01', up: 'M6 15l6-6 6 6', down: 'M6 9l6 6 6-6', search: 'M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM16 16l5 5', back: 'M15 5l-7 7 7 7', out: 'M10 4H4v16h6M15 8l4 4-4 4M19 12H9', open: 'M14 4h6v6M20 4l-9 9M18 14v6H4V6h6', close: 'M6 6l12 12M18 6L6 18', menu: 'M4 7h16M4 12h16M4 17h16', todo: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', upload: 'M12 16V4M7 9l5-5 5 5M4 20h16',
};
const TAB_ICONS = { laravel: 'wordpress', phpmyadmin: 'databases', usage: 'services', server: 'servers', protection: 'security', access: 'keys', danger: 'alert', crons: 'tasks', panel: 'settings' };
function svg(tagName, attributes, ...children) {
  const el = document.createElementNS(SVG, tagName);
  for (const [k, v] of Object.entries(attributes)) el.setAttribute(k, v);
  el.append(...children);
  return el;
}
const icon = (name) => svg('svg', { viewBox: '0 0 24 24', class: 'icon', 'aria-hidden': 'true' }, svg('path', { d: ICONS[name] }));

async function api(method, path, body, base = server) {
  const res = await fetch('/api/' + (base ? `@${base}/` : '') + path, {
    method,
    headers: { Authorization: 'Bearer ' + (localStorage.token || ''), 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (res.status === 401 && path !== 'login') { delete localStorage.token; me ? signInAgain() : login(); }
  const data = await res.json();
  if (data.error) throw new Error(data.error);
  return data.ok;
}

const toasts = document.getElementById('toasts');
function toast(text, kind = 'ok') {
  const el = h('div', { class: 'toast ' + kind, role: kind === 'bad' && 'alert' }, icon(kind === 'ok' ? 'check' : 'alert'), h('span', {}, text), h('button', { type: 'button', 'aria-label': 'Dismiss', onclick: () => el.remove() }, icon('close')));
  // An open dialog covers everything outside it and makes it unusable, so messages go inside.
  const over = document.querySelector('.editor[popover]') || [...document.querySelectorAll('dialog[open]')].pop() || document.body;
  if (toasts.parentNode !== over) over.append(toasts);
  toasts.append(el);
  setTimeout(() => el.remove(), (kind === 'ok' ? 4000 : 9000) + text.length * 40);
}

// What has been typed and not saved in `box`. Searches and filters do not count.
const unsaved = (box = document) => [...box.querySelectorAll('input, select, textarea')].filter((x) => x.typed && !x.closest('dialog:not([open])') && !x.form?.querySelector('[type=search]'));
document.addEventListener('input', ({ target: x }) => { if ((x.name || x.closest('.editor, .parts')) && !['search', 'file'].includes(x.type)) x.typed = true; });
const saved = (box) => unsaved(box).forEach((x) => { x.typed = false; });
// Takes what is in one form to another that replaces it, by the name of each field.
function carry(from, to, only = [...from.elements]) {
  for (const x of only) {
    const y = x.name && x.type !== 'radio' && to.elements[x.name];
    if (!y || !y.type || (y.options && ![...y.options].some((o) => o.value === x.value))) continue;
    if (x.type === 'checkbox') y.checked = x.checked; else y.value = x.value;
    y.typed = x.typed;
  }
}
// Asks before doing something. Answers true or false.
function sure(text, action = 'Continue', danger = false) {
  text = tr(text);
  return new Promise((answer) => {
    const [, question, rest] = text.match(/^((?:(?!\. )[^?])+\?)\s*([^]*)$/) || [null, `${tr(action)}?`, text];
    const d = dialog(question, rest && h('p', {}, rest), h('div', { class: 'row' }, h('button', { type: 'button', class: danger ? 'main danger' : 'main', autofocus: true, onclick: () => { answer(true); d.close(); } }, action), h('button', { type: 'button', onclick: () => d.close() }, 'Cancel')));
    d.classList.add('sure');
    d.addEventListener('close', () => answer(false));
  });
}
let acted = null; // the last button pressed: while it works it is disabled and loses the focus
// Runs an action with its button disabled, and reports the outcome.
async function act(button, fn, done) {
  acted = button;
  if (button) { button.disabled = true; button.setAttribute('aria-busy', 'true'); }
  try {
    const r = await fn();
    if (r && r.job) await showJob(r.job);
    else if (r && r.password) secret('Database password', r.password);
    else if (r && r.token) secret('API token', r.token);
    else if (r && r.warning) toast(r.warning, 'warn');
    else if (done !== null) toast(done || 'Saved');
    return true;
  } catch (e) { toast(e.message, 'bad'); return false; } finally { if (button) { button.disabled = false; button.removeAttribute('aria-busy'); } }
}
const btn = (text, fn, opts = {}) => h('button', {
  type: 'button', class: opts.class, translate: opts.translate, 'aria-label': opts.label,
  onclick: async (e) => {
    const button = e.currentTarget;
    if (opts.confirm && !await sure(opts.confirm, text, opts.class === 'danger')) return;
    if (await act(button, fn, opts.done) && !opts.stay) render();
  },
}, text);

function field(label, name, value, opts = {}) {
  const { hint, options, type = 'text', class: cls, ...rest } = opts;
  if (type === 'checkbox') return h('label', { class: 'check' }, h('input', { type, name, checked: !!value }), label);
  const control = options
    ? h('select', { name }, options.map((o) => { const [v, t] = Array.isArray(o) ? o : [o, o]; return h('option', { value: v, selected: String(v) === String(value) }, t); }))
    : type === 'textarea' ? h('textarea', { name, class: 'code ' + (rest.tall ? 'tall' : ''), spellcheck: 'false' }, value || '')
      : h('input', { type, name, value: value ?? '', autocomplete: 'off', ...rest });
  return h('label', { class: cls }, label, control, hint && h('small', {}, hint));
}
function form(fields, submit, action, opts = {}) {
  return h('form', {
    class: 'grid', onsubmit: async (e) => {
      e.preventDefault();
      const f = e.currentTarget, data = {};
      for (const el of f.elements) if (el.name && (el.type !== 'radio' || el.checked)) data[el.name] = el.type === 'checkbox' ? el.checked : el.type === 'number' ? Number(el.value) : el.value;
      if (await act(f.querySelector('button.main'), async () => { const r = await action(data); saved(f); return r; }, opts.done)) { f.closest('dialog')?.close(); if (!opts.stay) render(); }
    },
  }, fields, h('div', { class: 'row wide' }, h('button', { class: opts.danger ? 'main danger' : 'main' }, submit), opts.extra));
}
// What a check found, with a way to go to each line of `box`.
function findings(box, r) {
  const jumpTo = (n) => { const start = box.value.split('\n').slice(0, n - 1).join('\n').length + (n > 1 ? 1 : 0); box.focus(); box.setSelectionRange(start, start + (box.value.split('\n')[n - 1] || '').length); box.scrollTop = (n - 4) * parseFloat(getComputedStyle(box).lineHeight); };
  const line = (kind) => (p) => h('li', {}, h('span', { class: kind }, icon('alert')), h('span', {}, p.text), p.line && h('button', { type: 'button', onclick: () => jumpTo(p.line) }, `Line ${p.line}`));
  box.mark?.(r.problems);
  return r.problems.length + r.warnings.length ? h('ul', { class: 'list' }, r.problems.map(line('bad')), r.warnings.map(line('warn'))) : h('p', { class: 'ok' }, icon('check'), 'No problems found.');
}
// Checks without saving: by itself when leaving `box`, and with the button.
function checker(url, box, body) {
  const out = h('div', { class: 'wide checked', role: 'status', hidden: true });
  let last = 0;
  const run = async () => {
    const mine = ++last, r = await api('POST', url + '/check', body());
    if (mine !== last) return;
    out.hidden = false;
    out.replaceChildren(findings(box, r));
  };
  box.addEventListener('change', () => run().catch(() => {}));
  return { out, button: btn('Check', run, { stay: true, done: null }) };
}
// Adds the check to a form, for the field called `name`.
function withCheck(f, url, name, more = () => ({})) {
  const box = f.elements[name], check = checker(url, box, () => ({ [name]: box.value, ...more(f.elements) }));
  f.querySelector('.row.wide').before(check.out);
  f.querySelector('button.main').after(' ', check.button);
  return f;
}
function dialog(title, ...content) {
  const leave = async () => { if (!unsaved(d).length || await sure('Discard what you have written?', 'Discard', true)) d.close(); };
  const id = 'd' + Math.random().toString(36).slice(2);
  const d = h('dialog', { 'aria-labelledby': id, oncancel: (e) => { if (e.target === d && unsaved(d).length) { e.preventDefault(); leave(); } }, onclose: () => { if (d.contains(toasts)) document.body.append(toasts); d.remove(); } }, h('div', { class: 'head' }, h('h2', { id }, title), h('button', { type: 'button', class: 'bare', 'aria-label': 'Close', title: 'Close', onclick: leave }, icon('close'))), content);
  document.body.append(d);
  d.showModal();
  return d;
}
const copyable = (text) => h('div', { class: 'copy' }, h('pre', {}, text), h('button', { type: 'button', onclick: (e) => act(e.currentTarget, () => navigator.clipboard.writeText(text), 'Copied') }, 'Copy'));
function secret(title, value) {
  dialog(title, h('p', {}, 'Copy it now: it will not be shown again.'), copyable(value)).classList.add('keep');
}
// Values to take somewhere else, each with its button to copy it: [label, value].
const values = (pairs) => h('dl', { class: 'values' }, pairs.filter(Boolean).map(([label, value]) => h('div', {}, h('dt', {}, label), h('dd', {}, h('code', {}, value.split(/(?<=[/@])/).map((part) => [part, h('wbr')])),
  h('button', { type: 'button', class: 'bare', 'aria-label': `Copy ${label}`, title: 'Copy', onclick: (e) => act(e.currentTarget, () => navigator.clipboard.writeText(value), 'Copied') }, icon('copies'))))));
// What somebody needs after creating something. It stays open when the page behind changes.
function credentials(title, text, pairs, ...more) {
  const d = dialog(title, h('p', {}, text), values(pairs), more, h('div', { class: 'row' }, h('button', { type: 'button', class: 'main', onclick: () => d.close() }, 'Done')));
  d.classList.add('keep');
}
// The exact commands to connect as a user of the server.
const sshCommands = (user) => { const other = me.ssh_port && me.ssh_port !== '22', to = `${user}@${serverInfo().address}`; return [['SSH', `ssh ${other ? `-p ${me.ssh_port} ` : ''}${to}`], ['SFTP', `sftp ${other ? `-P ${me.ssh_port} ` : ''}${to}`]]; };
// What to do about the usual failures, which the log only tells to those who know the program that wrote it.
const ADVICE = [
  [/public suffix|Cannot issue for/, "Let's Encrypt only works with public domains. For a local address, choose a self-signed certificate in HTTPS."],
  [/DNS problem|NXDOMAIN|no valid A/, () => `The domain does not point to this server yet. At your DNS provider, create an A record with the value ${serverInfo().address}, wait a few minutes and try again.`],
  [/Timeout during connect|likely firewall problem/, "Let's Encrypt could not reach this server on port 80. Open it in the firewall of the server and in the one of your provider."],
  [/rateLimited|too many certificates/, "Let's Encrypt limits how many certificates it gives to a domain in a week. Wait until the time in the log."],
  [/Permission denied \(publickey|Could not read from remote repository/, 'The server could not read the repository. Check its address and, if it is private, add the deploy key shown in Deployment to it.'],
  [/could not read Username|Authentication failed for/, 'The repository is private. Use its SSH address (git@…) and add the deploy key shown in Deployment to it.'],
  [/npm: (command )?not found/, 'npm is not installed on this server. From its console: sudo runlocal install node 24'],
  [/No space left on device/, 'The disk of the server is full. Free some space and try again.'],
];
async function showJob(id) {
  const pre = h('pre', {}, tr('Waiting for its turn…')), state = h('p', { role: 'status' }, jobTag('queued'));
  const d = dialog('Job', state, pre);
  d.classList.add('job'); // stays open when deleting an app sends you back to the list
  const from = server;
  let shown = 'queued';
  for (;;) {
    let j;
    try { j = await api('GET', 'jobs/' + id, undefined, from); } catch (e) { state.textContent = tr(e.message); return; }
    d.querySelector('h2').textContent = tr(j.title);
    if (shown !== j.status) state.replaceChildren(jobTag(shown = j.status));
    if (j.log && pre.textContent !== j.log) { pre.textContent = j.log; pre.scrollTop = pre.scrollHeight; }
    if (j.status === 'ok' || j.status === 'error') {
      const advice = j.status === 'error' && ADVICE.find(([about]) => about.test(j.log))?.[1];
      if (advice) pre.before(h('p', { class: 'note', role: 'alert' }, typeof advice === 'string' ? advice : advice()));
      if (d.open) d.append(h('div', { class: 'row' }, h('button', { type: 'button', class: 'main', onclick: () => d.close() }, 'Close')));
      return j.status;
    }
    if (!d.open) return;
    await new Promise((r) => setTimeout(r, 1000));
  }
}
const JOB = { queued: 'queued', running: 'running', ok: 'finished', error: 'failed' };
const jobTag = (status) => tag(JOB[status][0].toUpperCase() + JOB[status].slice(1), { ok: 'ok', error: 'bad', running: 'busy' }[status]);
const SERVICE = { active: 'Running', inactive: 'Stopped', failed: 'Failed' };
// On phones each row becomes a card, where every value carries the name of its column.
const named = (head, r) => { head.forEach((x, i) => { x = x?.dataset?.label || x; if (x && typeof x === 'string') r.children[i]?.setAttribute('data-label', tr(x)); }); r.classList.toggle('one', r.querySelectorAll('.end > button').length === 1); return r; };
const table = (head, rows, empty) => rows.length
  ? h('div', { class: 'scroll' }, h('table', {}, h('thead', {}, h('tr', {}, head.map((t) => h('th', {}, t)))), h('tbody', {}, rows.map((r) => named(head, r)))))
  : h('p', { class: 'muted empty' }, empty);
const row = (...cells) => h('tr', {}, cells.map((c) => c instanceof HTMLTableCellElement ? c : h('td', {}, c)));
const end = (...c) => h('td', { class: 'end' }, c);
const wrap = (c) => h('td', { class: 'wrap mono' }, c);
// Every list looks the same: search, what can be created, and the table.
function listing(head, rows, empty, ...actions) {
  if (!rows.length) return h('div', { class: 'empty blank' }, h('p', {}, empty), actions.some(Boolean) && h('div', { class: 'row' }, actions));
  const none = h('p', { class: 'muted empty', hidden: true }, 'Nothing matches that search.');
  const search = rows.length > 1 && h('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search this list', oninput: (e) => { const q = e.target.value.toLowerCase(); for (const r of rows) r.hidden = !r.textContent.toLowerCase().includes(q); none.hidden = rows.some((r) => !r.hidden); } });
  return [(search || actions.some(Boolean)) && h('div', { class: 'tools' }, search, h('div', { class: 'row' }, actions)), table(head, rows, empty), none];
}
// A button that opens the form to create something.
const creator = (title, make) => h('button', { type: 'button', class: 'main', onclick: () => dialog(title, make()) }, title);
// The actions of a row, behind a button. The browser closes it with Escape or a click outside.
function menu(label, ...items) {
  const list = h('div', { class: 'menu', popover: true, onclick: () => list.hidePopover() }, items);
  const b = h('button', { type: 'button', class: 'bare', 'aria-label': label, title: 'Actions' }, icon('more'));
  b.popoverTargetElement = list;
  list.addEventListener('beforetoggle', (e) => {
    if (e.newState !== 'open') return;
    const at = b.getBoundingClientRect(), below = innerHeight - at.bottom > 46 * list.children.length;
    // On phones the button is at the left of its card, and at its right there is more room.
    const left = at.right < 200;
    list.style.left = left ? at.left + 'px' : 'auto';
    list.style.right = left ? 'auto' : Math.max(8, document.documentElement.clientWidth - at.right) + 'px';
    list.style.top = below ? at.bottom + 4 + 'px' : 'auto';
    list.style.bottom = below ? 'auto' : Math.min(innerHeight - at.top + 4, innerHeight - 46 * list.children.length) + 'px';
    addEventListener('scroll', () => list.hidePopover(), { capture: true, once: true });
  });
  return [b, list];
}
// The date of a certificate or the like.
// 20261223-111635-auto.tar.gz: when it was made, in the time of whoever looks, and why.
const BACKUPS = { auto: 'Automatic', manual: 'Manual', final: 'Before deleting it', 'before-restore': 'Before a restore', 'before-update': 'Before an update', 'before-move': 'Before changing its user', clone: 'For a clone' };
function backupTitle(name) {
  const m = name?.match(/^(\d{4})(\d\d)(\d\d)-(\d\d)(\d\d)(\d\d)-(.+?)\.tar\.gz$/);
  if (!m) return name || '—';
  const at = new Date(Date.UTC(m[1], m[2] - 1, m[3], m[4], m[5], m[6]));
  return `${at.toLocaleString(LOCALE, { day: 'numeric', month: 'short', year: 'numeric', hour: '2-digit', minute: '2-digit' })} · ${tr(BACKUPS[m[7]] || m[7])}`;
}
const onDay = (d) => new Date(d).toLocaleDateString(LOCALE, { day: 'numeric', month: 'short', year: 'numeric' });
const isLocal = (domain) => /(^|\.)(localhost|local|test)$/.test(domain);
const section = (title, ...c) => h('section', {}, title && h('h2', {}, title), c);
const head = (title, ...actions) => h('div', { class: 'head' }, h('h1', {}, title), h('div', { class: 'row' }, actions));
// Splits a long page. Every tab stays in the page, so changing does not lose what was typed and not saved.
// Each one is [key, label, ...content]; those without content are left out.
function tabbed(base, current, list) {
  const shown = list.filter(Boolean).filter(([, , ...content]) => content.flat(9).some(Boolean));
  if (!shown.some(([k]) => k === current)) current = shown[0][0];
  const parts = shown.map(([k, label, ...content]) => ({ k, link: h('a', { href: `${base}/${k}`, onclick: (e) => { if (e.ctrlKey || e.metaKey || e.shiftKey) return; e.preventDefault(); history.pushState(null, '', full(`${base}/${k}`)); shownAt = location.hash; show(k); } }, label), body: h('div', {}, content) }));
  const show = (key) => { for (const { k, link, body } of parts) { body.hidden = k !== key; k === key ? link.setAttribute('aria-current', 'page') : link.removeAttribute('aria-current'); } };
  show(current);
  // A heading that only repeats its tab stays for screen readers.
  if (parts.length > 1) for (const { link, body } of parts) { const h2 = body.querySelector('h2'); if (h2?.textContent === link.textContent.replace(/ \(\d+\)$/, '')) h2.classList.add('unseen'); }
  return [parts.length > 1 && h('div', { class: 'tabs' }, parts.map((x) => x.link)), parts.map((x) => x.body)];
}
const bytes = (n) => { let i = 0; while (n >= 1024 && i < 4) { n /= 1024; i++; } return `${n.toFixed(i && n < 10 ? 1 : 0)} ${['B', 'KB', 'MB', 'GB', 'TB'][i]}`; };
const enc = encodeURIComponent;
const tag = (text, kind = '') => h('span', { class: 'tag ' + kind }, text);
const facts = (pairs) => h('dl', { class: 'facts' }, pairs.filter(Boolean).map(([k, ...v]) => h('div', {}, h('dt', {}, k), h('dd', {}, v))));
const HOW = { none: 'Off', selfsigned: 'Self-signed', letsencrypt: "Let's Encrypt", custom: 'Own certificate' };
const kindOf = (a) => a.type === 'php' ? `${a.program ? 'phpMyAdmin, ' : ''}PHP ${a.php}` : a.type === 'static' ? 'Static' : 'Proxy';
