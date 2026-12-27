// Menus, search, sign-in and what is shown at each address. It is the last one: it starts the panel.
// [page, title, who else sees it besides admins]. A page that has no function yet is left out of the menu.
const PANEL_NAV = [['', [['', 'Servers']]], ['Access', [['users', 'Users'], ['keys', 'Saved SSH keys'], ['tokens', 'API tokens']]], ['Panel', [['panel', 'Panel settings'], ['activity', 'Activity']]]];
const SERVER_NAV = [
  ['', [['', 'Summary', 'all'], ['apps', 'Web apps', 'all'], ['databases', 'Databases', 'manager'], ['system-users', 'System users', 'manager'], ['php', 'PHP'], ['services', 'Services', 'manager']]],
  ['Utility', [['crons', 'Cron jobs', 'manager'], ['workers', 'Supervisor', 'manager'], ['keys', 'SSH keys'], ['console', 'Console']]],
  ['More', [['activity', 'Activity', 'all'], ['security', 'Security'], ['logs', 'Logs'], ['settings', 'Settings']]],
];
const PANEL_PAGES = { __proto__: null, '': serversPage, users, keys: keysPage, tokens: tokensPage, panel: panelPage, activity: panelActivity, account };
const SERVER_PAGES = { __proto__: null, '': overview, apps: (...r) => r[0] ? appPage(...r) : appList(), databases, 'system-users': systemUsers, php: phpServer, services, crons: cronsPage, workers: workersPage, keys: keysPage, console: consolePage, activity: serverActivity, security: securityPage, logs: logsPage, settings, users, tokens: tokensPage };
const seenBy = (nav, pages) => nav.map(([title, items]) => [title, items.filter(([k, , who]) => pages[k] && (me.role === 'admin' || who === 'all' || who === me.role))]).filter(([, items]) => items.length);
let turn = 0, appTabs = null, onServer = false;
let shownAt = null; // the address of the page on the screen

// Every page of a server has the server in its address: #/servers/2/apps/shop, or #/servers/local/…
const at = (path = '') => `#/servers/${server || 'local'}${path && '/' + path}`;
// The pages write short addresses (#/apps/shop), which are also the ones from before: here they get the server being looked at.
function full(to) {
  if (!to.startsWith('#/')) return to;
  const [, page, tab] = to.split('/');
  if (page === 'settings' && tab === 'access' && !server) return '#/panel';
  if (page === 'settings' && tab === 'activity') return at('activity');
  return (page in SERVER_PAGES && !(page in PANEL_PAGES)) || (page === 'keys' && tab === 'access') ? at(to.slice(2)) : to;
}
function serverInfo() {
  if (!server) return { name: me.server, address: location.hostname };
  const s = linked.find((x) => String(x.id) === server);
  return s ? { name: s.name, address: new URL(s.url).hostname } : { name: `Server ${server}`, address: 'Not linked' };
}

// Ctrl+K: jump to any page or web app.
async function jump() {
  if (!localStorage.token || document.querySelector('dialog[open]')) return;
  const here = onServer ? seenBy(SERVER_NAV, SERVER_PAGES).flatMap(([, items]) => items.map(([k, x]) => [`${serverInfo().name}: ${tr(x)}`, at(k)])) : [];
  const places = [...(appTabs ? appTabs.groups.flatMap(([, tabs]) => tabs.map(([k, x]) => [`${appTabs.name}: ${tr(x)}`, `#/apps/${appTabs.name}${k && '/' + k}`])) : []), ...here,
    ...(me.role === 'admin' ? [['', me.server], ...linked.map((s) => [String(s.id), s.name])].map(([id, name]) => [name, `#/servers/${id || 'local'}`, tr('Server')]) : []), ...(me.role === 'admin' ? seenBy(PANEL_NAV, PANEL_PAGES).flatMap(([, items]) => items.map(([k, x]) => [tr(x), '#/' + k])) : []), [tr('My account'), '#/account'],
    ...(onServer && runsAll() ? [[tr('Create web app'), newApp, serverInfo().name]] : []), ...(me.role === 'admin' ? [[tr('Add server'), addServer]] : [])];
  const list = h('div', { class: 'places' });
  const draw = () => {
    const words = input.value.toLowerCase().split(/\s+/), found = places.filter(([t, , more = '']) => words.every((w) => `${t} ${more}`.toLowerCase().includes(w))).slice(0, 12);
    list.replaceChildren(...(found.length ? found.map(([t, to, more]) => h(typeof to === 'string' ? 'a' : 'button', { ...(typeof to === 'string' ? { href: to } : { type: 'button' }), onclick: () => { d.close(); if (typeof to !== 'string') to(); } }, h('span', {}, raw(t)), more && h('small', { class: 'muted' }, raw(' ' + more)))) : [h('p', { class: 'muted' }, 'Nothing found.')]));
  };
  const input = h('input', { type: 'search', 'aria-label': 'Search', placeholder: 'Web app, server, page or action', oninput: draw });
  const d = dialog('Go to', input, list);
  d.classList.add('go');
  d.addEventListener('keydown', (e) => {
    const links = [...list.querySelectorAll('a, button')], at = links.indexOf(document.activeElement);
    if (e.key === 'ArrowDown') (links[at + 1] || links[0])?.focus();
    else if (e.key === 'ArrowUp') (at > 0 ? links[at - 1] : input).focus();
    else if (e.key === 'Enter' && e.target === input) links[0]?.click();
    else return;
    e.preventDefault();
  });
  draw(); input.focus();
  for (const { id, name } of [{ id: '', name: me.server }, ...linked]) {
    api('GET', 'apps', undefined, id && String(id)).then((apps) => { places.unshift(...apps.map((a) => [a.name, `#/servers/${id || 'local'}/apps/${a.name}`, linked.length ? `${a.domains} · ${name}` : a.domains])); draw(); }, () => {});
  }
}
document.addEventListener('keydown', (e) => { if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); jump(); } });

// While a slow page loads, its title and the shape of a page: never the previous one, whose buttons would act on something else.
function skeleton(main, title) {
  main.replaceChildren(...(onServer ? [h('div', { class: 'crumbs' }, '\u00a0')] : []), h('div', { class: 'head' }, h('h1', {}, title)), h('section', { class: 'skeleton', 'aria-hidden': 'true' }, [70, 100, 45, 85].map((w) => h('i', { style: `width:${w}%` }))));
}
// After drawing a page again, what was being written in its other forms and the focus go back to where they were.
const formKey = (f) => [...f.elements].map((x) => x.name || x.textContent).join();
function remember() {
  const forms = [...new Set(unsaved().map((x) => x.form))].filter((f) => f && !f.closest('dialog')).map((f) => [formKey(f), f]);
  const sign = (x) => [x.tagName, x.getAttribute('aria-label') || x.name || x.textContent, x.hash].join(), was = root.contains(document.activeElement) ? document.activeElement : root.contains(acted) ? acted : null, key = was && sign(was);
  return () => {
    for (const [k, old] of forms) {
      const f = [...document.forms].find((x) => formKey(x) === k);
      if (!f) continue;
      const typed = unsaved(old).filter((x) => x.name);
      carry(old, f, typed);
      for (const x of typed) f.elements[x.name].dispatchEvent?.(new Event(x.tagName === 'SELECT' ? 'change' : 'input', { bubbles: true }));
    }
    const back = key && [...root.querySelectorAll(was.tagName)].find((x) => sign(x) === key);
    (back || root.querySelector('main h1'))?.focus({ preventScroll: true });
  };
}
async function render() {
  if (!localStorage.token) return login();
  const mine = ++turn;
  const long = full(location.hash);
  if (long !== location.hash) history.replaceState(null, '', long);
  const moving = location.hash !== shownAt;
  let parts = location.hash.replace(/^#\/?/, '').split('/');
  onServer = parts[0] === 'servers' && /^(local|\d+)$/.test(parts[1]);
  const main = document.querySelector('main');
  server = onServer && parts[1] !== 'local' ? parts[1] : '';
  main?.setAttribute('aria-busy', 'true');
  const links = [...root.querySelectorAll('nav a')], to = links.find((a) => a.hash === location.hash);
  if (to) links.forEach((a) => (a === to ? a.setAttribute('aria-current', 'page') : a.removeAttribute('aria-current')));
  if (main && moving) {
    main.inert = true; // its buttons could now act on another server
    setTimeout(() => { if (mine === turn && main.inert) skeleton(main, to?.textContent || (parts[2] === 'apps' && parts[3]) || 'Loading…'); }, 250);
  }
  let content, page, rest;
  try {
    const own = me = await api('GET', 'me', undefined, '');
    if (mine !== turn) return;
    // Only admins have a list of servers: the rest go straight to what they work on.
    if (!onServer && own.role !== 'admin' && parts[0] !== 'account') {
      onServer = true;
      parts = ['servers', 'local', ...(own.role === 'manager' ? [] : ['apps'])];
      history.replaceState(null, '', '#/' + parts.join('/'));
    }
    [page = '', ...rest] = onServer ? parts.slice(2) : parts;
    if (own.role === 'admin') { const list = await api('GET', 'servers', undefined, ''); if (mine !== turn) return; linked = list; }
    if (server) { const there = await api('GET', 'me'); if (mine !== turn) return; me = { ...there, name: own.name, role: own.role, server: own.server }; }
    const pages = onServer ? SERVER_PAGES : PANEL_PAGES;
    if (!pages[page]) page = '';
    content = await pages[page](...rest);
  } catch (e) {
    if (!localStorage.token) return;
    content = [h('p', { class: 'bad failed', role: 'alert' }, icon('alert'), e.message), h('div', { class: 'row' }, h('button', { type: 'button', onclick: render }, 'Try again'), onServer && me?.role === 'admin' && h('a', { class: 'button', href: '#/' }, 'All servers'))];
  }
  if (mine !== turn) return; // a newer navigation has already taken over
  if (main) main.inert = false;
  if (!me) { root.replaceChildren(h('main', {}, content)); return; }
  appTabs = content.menu || null;
  const admin = me.role === 'admin', here = serverInfo(), nav = onServer ? SERVER_NAV : PANEL_NAV, title = nav.flatMap(([, items]) => items).find(([k]) => k === page)?.[1];
  document.title = [appTabs?.name || tr(page === 'account' ? 'My account' : onServer && !page ? '' : title), onServer && here.name, 'RunLocal'].filter(Boolean).join(' · ');
  const link = (to, name, text, current) => h('a', { href: to, 'aria-current': current && 'page' }, icon(name), text);
  const groups = (list) => list.map(([title, items]) => h('div', {}, title && h('small', {}, title), items));
  const menuOf = (nav, pages, to) => groups(seenBy(nav, pages).map(([title, items]) => [title, items.map(([k, t]) => link(to(k), ICONS[k] ? k : TAB_ICONS[k] || (onServer ? 'home' : 'servers'), t, k === page))]));
  const card = onServer && (appTabs ? h('a', { class: 'card', href: at('apps/' + appTabs.name) }, h('b', {}, raw(appTabs.name)), h('small', { class: 'muted' }, appTabs.domain)) : h('a', { class: 'card', href: at() }, h('b', {}, raw(here.name)), h('small', { class: 'muted' }, here.address)));
  // Changing server stays in the same section, except inside a web app, which the other one does not have.
  const others = admin && linked.length > 0 && h('select', { 'aria-label': 'Change server', onchange: (e) => { location.hash = `#/servers/${e.target.value || 'local'}${page && '/' + page}`; e.target.value = server; } }, [['', me.server], ...linked.map((x) => [String(x.id), x.name])].map(([v, t]) => h('option', { value: v, selected: v === server }, raw(t))));
  const steps = !onServer ? [] : [admin && h('a', { href: '#/' }, 'Servers'), others || h('a', { href: at() }, raw(here.name)), appTabs && h('a', { href: at('apps') }, 'Web apps'), appTabs?.tab && h('a', { href: at('apps/' + appTabs.name) }, raw(appTabs.name))].filter(Boolean);
  const restore = !moving && remember(), scrolled = moving ? 0 : scrollY, oldNav = root.querySelector('nav'), navAt = oldNav?.scrollTop;
  const side = h('div', { class: 'side', onclick: (e) => { if (e.target.closest('nav a')) open(false); } }), open = (on) => { side.classList.toggle('open', on); burger.setAttribute('aria-expanded', String(on)); };
  const burger = h('button', { type: 'button', class: 'bare burger', 'aria-label': 'Menu', 'aria-expanded': 'false', onclick: () => open(!side.classList.contains('open')) }, icon('menu'));
  side.append(...[h('a', { class: 'brand', href: '#/' }, h('i'), 'RunLocal'),
      h('button', { class: 'jump', onclick: jump, 'aria-label': 'Search' }, icon('search'), h('span', {}, 'Search'), h('kbd', {}, 'Ctrl K')), burger, card,
      appTabs ? h('nav', { 'aria-label': `Web app ${appTabs.name}` }, link(at('apps'), 'back', 'Web apps'), groups(appTabs.groups.map(([title, tabs]) => [title, tabs.map(([k, t]) => link(at(`apps/${appTabs.name}${k && '/' + k}`), TAB_ICONS[k] || k || 'home', t, k === appTabs.tab))])))
        : onServer ? h('nav', { 'aria-label': `Server ${here.name}` }, admin && link('#/', 'back', 'Servers'), menuOf(SERVER_NAV, SERVER_PAGES, at))
          : h('nav', { 'aria-label': 'Main' }, admin ? menuOf(PANEL_NAV, PANEL_PAGES, (k) => '#/' + k) : link('#/', 'back', 'Web apps')),
      h('div', { class: 'who' }, h('a', { href: '#/account', 'aria-current': page === 'account' && 'page' }, h('b', {}, raw(me.name)), h('small', { class: 'muted' }, ROLES[me.role]?.[0])),
        h('button', { 'aria-label': 'Sign out', title: 'Sign out', onclick: async () => { await api('POST', 'logout', {}, '').catch(() => {}); delete localStorage.token; login(); } }, icon('out')))].filter(Boolean));
  root.replaceChildren(h('div', { class: 'shell' }, side,
    h('main', {}, steps.length > 0 && h('div', { class: 'crumbs', role: 'navigation', 'aria-label': 'Breadcrumb' }, steps.map((x, i) => [i > 0 && h('span', { 'aria-hidden': 'true' }, '/'), x])), [content].flat(9).filter(Boolean))));
  // A heading that only repeats the title of the page stays for screen readers.
  const name = root.querySelector('main h1')?.textContent;
  root.querySelector('main h1')?.setAttribute('tabindex', '-1');
  root.querySelectorAll('main h2').forEach((x) => { if (x.textContent === name) x.classList.add('unseen'); });
  const nav2 = root.querySelector('nav');
  if (oldNav?.getAttribute('aria-label') === nav2.getAttribute('aria-label')) nav2.scrollTop = navAt;
  root.querySelectorAll('nav [aria-current], .tabs [aria-current]').forEach((a) => a.scrollIntoView({ block: 'nearest', inline: 'center' })); // the menu and, on phones, the tabs can be scrolled
  // The first page is left alone; from then on, whoever uses a keyboard or a screen reader starts at the title of the new one.
  if (restore) restore(); else if (shownAt !== null) root.querySelector('main h1')?.focus({ preventScroll: true });
  scrollTo(0, scrolled);
  shownAt = location.hash;
}
// The session has ended with a page open: what was being written has to survive.
function signInAgain() {
  if (document.querySelector('dialog.again')) return;
  const name = me.name, d = dialog('Your session has ended', h('p', {}, `Sign in again as ${name} to go on. What you were writing is still here.`), form([field('Password', 'password', '', { type: 'password', required: true, autocomplete: 'current-password' })], 'Sign in', async ({ password }) => {
    localStorage.token = (await api('POST', 'login', { name, password }, '')).token;
    d.close();
    if (document.querySelector('main[aria-busy]')) render();
  }, { stay: true, done: 'Signed in. Repeat the last thing you did.', extra: h('button', { type: 'button', onclick: () => { d.close(); saved(document); login(); } }, 'Use another user') }));
  d.classList.add('keep', 'again');
  d.addEventListener('close', () => { if (!localStorage.token) login(); });
}
function login() {
  shownAt = me = null; turn++; // whatever was still loading is no longer wanted
  const error = h('p', { class: 'bad', role: 'alert' });
  root.replaceChildren(h('main', { class: 'login' }, h('span', { class: 'brand' }, h('i'), 'RunLocal'), h('form', {
    onsubmit: async (e) => {
      e.preventDefault();
      const b = e.currentTarget.querySelector('button'); b.disabled = true; b.setAttribute('aria-busy', 'true');
      const { name, password } = e.currentTarget.elements;
      try { localStorage.token = (await api('POST', 'login', { name: name.value, password: password.value }, '')).token; localStorage.user = name.value; me = null; linked = []; render(); } catch (x) { error.textContent = tr(x.message); b.disabled = false; b.removeAttribute('aria-busy'); }
    },
  }, h('h1', {}, 'Sign in'), h('p', { class: 'muted' }, location.hostname), h('label', {}, 'User', h('input', { name: 'name', required: true, autocomplete: 'username', value: localStorage.user || 'admin' })), h('label', {}, 'Password', h('input', { type: 'password', name: 'password', required: true, autocomplete: 'current-password', autofocus: true })), error, h('button', { class: 'main' }, 'Sign in')), h('p', { class: 'muted' }, 'Forgot the password? On the server, run ', h('code', {}, 'sudo runlocal passwd')), languagePicker()));
}
addEventListener('hashchange', async () => {
  const to = location.hash;
  if (to === shownAt) return;
  if (shownAt !== null && unsaved().length) {
    history.replaceState(null, '', shownAt);
    if (document.querySelector('dialog.sure') || !await sure('Leave without saving? What you have written on this page will be lost.', 'Leave', true)) return;
    saved(document);
    location.hash = to;
    return;
  }
  document.querySelectorAll('dialog:not(.job, .keep)').forEach((d) => d.close());
  render();
});
loadLanguage().then(render);
