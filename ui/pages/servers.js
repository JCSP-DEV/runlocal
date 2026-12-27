// The list of servers, and adding one.
const gauge = (value, detail) => h('div', { class: 'gauge', title: detail }, h('span', { class: value >= 90 && 'bad' }, `${Math.round(value)} %`), h('i', { class: value >= 90 && 'c', style: `width:${Math.min(100, value)}%` }));
const SERVER_COLUMNS = ['Server', 'Status', 'System', 'CPU', 'Memory', 'Disk', 'Web apps', 'Updates', ''];
// One row of the list of servers. `s` is empty while it loads, and `error` says why it could not.
function serverRow({ id, name, address }, s, error) {
  const to = `#/servers/${id || 'local'}`, old = /does not exist/.test(error); // a version of RunLocal from before this list
  return row(h('td', { class: 'name' }, h('a', { href: to }, raw(name)), h('small', { class: 'muted' }, address, !id && ' (this panel)')),
    h('td', {}, s ? tag('Connected', 'ok') : old ? tag('Connected', 'ok') : error ? tag('Not answering', 'bad') : tag('Checking', 'busy'), s?.reboot_required && [' ', tag('Reboot needed', 'warn')], error && h('small', { class: 'why muted' }, old ? 'Update RunLocal there to see the rest.' : error)),
    ...(s ? [s.os.replace(/^(Ubuntu|Debian)\D*(\d+(?:\.\d+)?).*/, '$1 $2'), gauge(s.cpu, `Load ${s.load[0]} on ${s.cores} cores`), gauge(100 * s.mem_used / s.mem_total, `${bytes(s.mem_used)} of ${bytes(s.mem_total)}`), gauge(100 * s.disk_used / s.disk_total, `${bytes(s.disk_total - s.disk_used)} free of ${bytes(s.disk_total)}`), [h('a', { href: to + '/apps' }, s.apps), s.down > 0 && [' ', tag(`${s.down} not working`, 'bad')]],
      s.pending ? h('a', { href: to + '/security/updates', class: 'nowrap' + (s.security ? ' warn' : '') }, s.security ? `${s.security} security` : `${s.pending} pending`) : 'Up to date'] : Array(6).fill('')),
    end(menu(`Actions of ${name}`, h('a', { href: to }, 'Open'), h('a', { href: to + '/apps' }, 'Web apps'), h('a', { href: to + '/security/updates' }, 'Updates'), h('a', { href: to + '/settings' }, 'Settings'), id && unlink({ id, name }))));
}
const unlink = ({ id, name }) => btn('Unlink', async () => { await api('DELETE', 'servers/' + id, undefined, ''); location.hash = '#/'; }, { class: 'danger', confirm: `Unlink ${name}? Nothing on it is deleted.`, done: 'Unlinked' });
function serversPage() {
  const rows = [{ id: '', name: me.server, address: location.hostname }, ...linked.map((s) => ({ id: String(s.id), name: s.name, address: new URL(s.url).hostname }))].map((s) => {
    const r = serverRow(s);
    // Each one on its own, so that a server that is down does not hold up the rest.
    (async () => {
      for (await new Promise((next) => setTimeout(next)); r.isConnected; await new Promise((next) => setTimeout(next, 30000))) {
        if (document.hidden) continue;
        const fresh = await api('GET', 'summary', undefined, s.id).then((x) => serverRow(s, x), (x) => serverRow(s, null, x.message));
        if (!r.querySelector(':popover-open') && !r.contains(document.activeElement)) { r.replaceChildren(...fresh.children); named(SERVER_COLUMNS, r); }
      }
    })();
    return r;
  });
  return [head('Servers'), section(null, listing(SERVER_COLUMNS, rows, '', h('button', { type: 'button', class: 'main', onclick: addServer }, 'Add server')))];
}
function addServer() {
  const box = h('div'), name = () => field('Name', 'name', '', { required: true, maxlength: 60 });
  const engine = () => field('Database', 'database', 'mariadb', { options: ENGINES, hint: 'It cannot be changed later. WordPress needs MariaDB or MySQL.' });
  const address = () => field('IP address', 'address', '', { required: true, placeholder: '203.0.113.5', hint: 'Clean Ubuntu 22.04, 24.04 or 26.04, or Debian 12 or 13. TCP port 8443 must be open to this panel.' });
  const views = {
    ssh: (method = 'password') => {
      const f = form([name(), address(), engine(), field('SSH user', 'user', 'root', { required: true, hint: 'root, or a user with sudo.' }), field('SSH port', 'port', 22, { type: 'number', min: 1, max: 65535 }),
        field('Sign in with', 'method', method, { options: [['password', 'Password'], ['key', 'Private key']], class: 'wide' }),
        method === 'password' ? field('Password', 'password', '', { type: 'password', required: true, autocomplete: 'new-password' })
          : [field('Private key', 'key', '', { type: 'textarea', class: 'wide' }), field('Key passphrase', 'passphrase', '', { type: 'password', hint: 'Only if the key has one.', autocomplete: 'new-password' }), field('sudo password', 'sudo_password', '', { type: 'password', hint: 'Only if the user is not root and sudo asks for it.', autocomplete: 'new-password' })],
        h('p', { class: 'muted wide' }, 'The credentials are used once to install the agent and are not saved.')], 'Add server', async (d) => {
        const { job } = await api('POST', 'servers/ssh', d, '');
        if (await showJob(job) === 'ok') await open(d.name);
      }, { done: null });
      f.elements.method.onchange = (e) => show('ssh', e.target.value);
      return f;
    },
    command: () => {
      const out = h('div');
      const local = /^(localhost|127\.|\[::1\])/.test(location.hostname);
      return h('div', {}, local && h('p', { class: 'muted' }, 'You are using this panel at a local address. Write below the one the new server can reach it at.'),
        h('form', { class: 'grid', onsubmit: async (e) => {
          e.preventDefault();
          const f = e.currentTarget, wanted = f.elements.name.value.trim();
          await act(f.querySelector('button'), async () => {
            const { command } = await api('POST', 'servers/invite', { name: wanted, address: f.elements.address.value, database: f.elements.database.value, hub: f.elements.hub.value.trim() }, '');
            out.replaceChildren(h('br'), h('p', {}, 'Run this on the new server. It works once, for one hour.'), copyable(command), h('p', { class: 'muted', role: 'status' }, 'Waiting for the server…'));
            (async () => {
              while (out.isConnected) {
                await new Promise((r) => setTimeout(r, 3000));
                const list = await api('GET', 'servers', undefined, '').catch(() => []);
                if (list.some((s) => s.name === wanted)) { out.closest('dialog')?.close(); toast(`${wanted} added`); open(wanted); return; }
              }
            })();
          }, null);
        } }, name(), address(), engine(), field('Address of this panel', 'hub', local ? '' : location.host, { required: true, placeholder: '203.0.113.5:8443', hint: 'How the new server reaches it, with its port.' }), h('div', { class: 'row wide' }, h('button', { class: 'main' }, 'Get command'))), out);
    },
    code: () => h('div', {}, h('p', { class: 'muted' }, 'If RunLocal is already installed there, run “sudo runlocal link” on it and paste what it prints.'), form([field('Name', 'name', '', { required: true }), field('Link code', 'code', '', { required: true, placeholder: 'https://203.0.113.5:8443#…' })], 'Link server', async (d) => { await api('POST', 'servers', d, ''); await open(d.name); }, { done: 'Server linked' })),
  };
  const labels = { ssh: 'Over SSH', command: 'With a command', code: 'Already installed' };
  // The new server is the next thing anybody wants to see.
  const open = async (wanted) => { const added = (await api('GET', 'servers', undefined, '')).find((s) => s.name === wanted); if (added) location.hash = `#/servers/${added.id}`; };
  const show = (view, ...args) => {
    const old = box.querySelector('form');
    draw(view, ...args);
    if (old) { const method = args[0], f = box.querySelector('form'); carry(old, f); if (method) f.elements.method.value = method; }
  };
  const draw = (view, ...args) => box.replaceChildren(h('div', { class: 'choice' }, Object.entries(labels).map(([k, t]) => h('button', { type: 'button', 'aria-pressed': String(k === view), onclick: () => show(k) }, t))), views[view](...args));
  show('ssh');
  dialog('Add server', box);
}
