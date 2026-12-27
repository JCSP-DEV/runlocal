// PHP versions, services and security of a server.
function phpVersions(list) {
  const today = new Date().toISOString().slice(0, 10), day = (d) => new Date(d).toLocaleDateString(LOCALE, { day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' });
  return section('PHP versions', h('p', { class: 'muted' }, 'Each web app chooses one of the installed versions in its PHP settings. They come from the repository of Ondřej Surý, with the same extensions (the newest one may lack some for a while), and get their security patches together with the server’s.'),
    table(['Version', 'Security patches', 'State', 'Web apps', ''], list.map((v) => row(h('b', {}, `PHP ${v.version}`), v.end < today ? tag(`Ended ${day(v.end)}`, 'warn') : `Until ${day(v.end)}`,
      v.installed ? [tag('Installed', 'ok'), v.default && [' ', tag('Server version')]] : h('span', { class: 'muted' }, 'Not installed'), v.apps.length ? h('span', {}, v.apps.map((a, i) => [i > 0 && ', ', h('a', { href: `#/apps/${a}/php` }, a)])) : 'None',
      end(!v.installed ? btn('Install', () => api('POST', 'php', { version: v.version }), { label: `Install PHP ${v.version}`, confirm: v.end < today ? `PHP ${v.version} no longer gets security patches from its authors. Install it anyway?` : undefined })
        : v.default ? '' : [btn('Use on the server', () => api('POST', 'php/cli', { version: v.version }), { label: `Use PHP ${v.version} as the version of the server`, done: `The server now uses PHP ${v.version}` }), ' ',
          !v.apps.length && btn('Remove', () => api('DELETE', 'php/' + v.version), { class: 'danger', label: `Remove PHP ${v.version}`, confirm: `Remove PHP ${v.version} from the server?` })])))),
    h('p', { class: 'muted' }, 'The server version is the one that “php” runs over SSH and the one new web apps start with. Changing it does not touch the web apps that already exist: each one keeps its own, also in its deployments, cron jobs and workers. A version can be removed when no web app uses it and it is not the one of the server.'));
}

const phpServer = async () => [head('PHP'), phpVersions(await api('GET', 'php')),
  section('Extras', h('p', { class: 'muted' }, `Redis: ${me.redis ? 'installed' : 'not installed (sudo runlocal install redis)'}. Node.js: ${me.node ? 'installed' : 'not installed (sudo runlocal install node)'}.`))];

async function services(tab) {
  const [list, top, healing] = await Promise.all([api('GET', 'services'), ...(me.role === 'admin' ? ['processes', 'healing'] : []).map((p) => api('GET', p))]);
  const ago = (s) => s < 3600 ? `${Math.floor(s / 60)} min` : s < 86400 ? `${Math.floor(s / 3600)} h` : `${Math.floor(s / 86400)} d`;
  const go = (s, action) => () => api('POST', 'services/' + s.name, { action });
  const checkAll = async () => { const all = await api('GET', 'checks'); dialog('Configuration', h('p', { class: 'muted' }, 'What each service says about its configuration files right now. Nothing was restarted.'), all.map((c) => h('div', {}, h('p', { class: c.error ? 'bad' : 'ok checked' }, icon(c.error ? 'alert' : 'check'), ` ${c.name}: ${c.error ? 'has a problem' : 'correct'}`), c.error && h('pre', {}, c.error)))); };
  return [head('Services', me.role === 'admin' && btn('Check configuration', checkAll, { stay: true, done: null })), tabbed('#/services', tab, [['list', 'Services', section(null, table(['Service', 'Status', 'Memory', ''], list.map((s) => row(h('code', {}, s.name), tag(SERVICE[s.active] || s.active, s.active === 'active' ? 'ok' : 'bad'), s.memory ? bytes(s.memory) : '—',
    end(s.active === 'active' ? [btn('Restart', go(s, 'restart'), { done: 'Restarted' }), ' ', me.role === 'admin' && btn('Stop', go(s, 'stop'), { class: 'danger', confirm: `Stop ${s.name}?`, done: 'Stopped' })] : me.role === 'admin' && btn('Start', go(s, 'start'), { done: 'Started' })))), '')),
  healing && section('Automatic restart', h('p', { class: 'muted' }, 'A service that crashes is started again within a minute, and you get an alert. If it crashes more than 3 times in an hour it stays down, so that someone looks at it. What you stop yourself stays stopped.'),
    h('p', {}, healing.on ? tag('On', 'ok') : tag('Off', 'warn'), ' ', btn(healing.on ? 'Turn off' : 'Turn on', () => api('POST', 'healing', { on: !healing.on }), { label: `Turn automatic restart ${healing.on ? 'off' : 'on'}` })))],
  ['processes', 'Processes', top && [section('Use by user', h('p', { class: 'muted' }, 'CPU is the share of the whole server during the last second. Memory that processes share counts once.'), h('div', { class: 'row' }, btn('Refresh', () => null, { done: null })),
    table(['User', 'CPU', 'Memory', 'Processes'], top.users.map((u) => row(h('code', {}, u.user), `${u.cpu} %`, bytes(u.memory), u.count)), '')),
  top.apps.length > 0 && section('Use by web app', h('p', { class: 'muted' }, 'PHP, workers, Redis, cron jobs and deployments of each one.'), table(['Web app', 'CPU', 'Memory', 'Processes'], top.apps.map((u) => row(h('a', { href: '#/apps/' + u.app }, u.app), `${u.cpu} %`, bytes(u.memory), u.count)), '')),
  section('Top processes', table(['Process', 'User', 'Web app', 'CPU', 'Memory', 'Running for', 'Command'], top.processes.map((p) => row(p.pid, h('code', {}, p.user), p.app || '—', h('td', { class: 'nowrap' }, `${p.cpu} %`), h('td', { class: 'nowrap' }, bytes(p.memory)), h('td', { class: 'nowrap' }, ago(p.seconds)), wrap(p.command))), ''))]]])];
}

async function securityPage(tab) {
  const safe = (p) => p.catch((e) => ({ failed: e.message }));
  const [up, fw, f2b, ssh, review] = await Promise.all(['updates', 'firewall', 'fail2ban', 'ssh', 'security'].map((p) => safe(api('GET', p))));
  const part = (title, data, draw) => section(title, data.failed ? h('p', { class: 'bad' }, data.failed) : draw());
  return [head('Security'),
    up.late?.length > 0 && section('Needs attention', up.late.map((l) => h('p', { class: 'bad' }, l))),
    tabbed('#/security', tab, [['review', 'Review', part('Review', review, () => {
      const todo = review.filter((r) => !r.ok), well = review.filter((r) => r.ok);
      const topics = Object.values(Object.groupBy(todo, (r) => r.what || r.text)); // the same thing in several web apps, once
      return [h('p', { class: 'muted' }, 'What is worth changing on this server and its web apps. Nothing here changes by itself.'),
        todo.length ? h('ul', { class: 'list review' }, topics.map(([r, ...more]) => h('li', {}, h('span', { class: r.urgent ? 'bad' : 'warn' }, icon('alert')),
          h('div', {}, r.what || r.text, r.urgent && [' ', tag('Important', 'bad')], r.app && h('small', { class: 'names' }, [r, ...more].map((x) => h('a', { href: x.to, 'aria-label': `Change in ${x.app}: ${x.what}` }, x.app)))),
          !r.app && h('a', { href: r.to, 'aria-label': `Change: ${r.text}` }, 'Change')))) : h('p', { class: 'ok' }, 'There is nothing left to improve.'),
        h('h3', {}, 'Already done'), h('ul', { class: 'list review' }, well.map((r) => h('li', {}, h('span', { class: 'ok' }, icon('check')), h('span', {}, r.text))))];
    })],
    ['updates', 'Updates', part('Updates', up, () => [up.reboot_required && h('p', { class: 'bad' }, 'A reboot is needed to finish updating. ', btn('Reboot server', () => api('POST', 'reboot', {}), { class: 'danger', confirm: 'Reboot the server now? All web apps will be down for a moment.', done: 'Rebooting…' })),
      form([field('Install automatically', 'mode', up.mode, { options: [['security', 'Security patches only'], ['all', 'All updates'], ['off', 'Nothing']] }), field('Reboot if needed at', 'reboot_time', up.reboot_time, { type: 'time', hint: 'Empty: never reboot automatically.' })], 'Save', (d) => api('POST', 'updates', d),
        { extra: [btn('Apply security patches now', () => api('POST', 'updates/run', {})), btn('Update everything now', () => api('POST', 'updates/run', { all: true }), { confirm: 'Update every package? Some services will restart.' })] }), h('br'),
      table(['Pending package', 'Installed version', 'New version', ''], up.pending.map((p) => row(h('code', {}, p.name), wrap(p.from), wrap(p.version), p.security ? h('span', { class: 'bad' }, 'Security') : '')), 'Everything is up to date.'),
      up.log && h('details', {}, h('summary', {}, 'Automatic update log'), h('pre', {}, up.log))])],
    ['firewall', 'Firewall', part('Firewall', fw, () => [h('p', {}, fw.active ? 'On: only the ports listed below are reachable. ' : 'Off. Turning it on opens SSH, 80, 443 and this panel first. ', btn(fw.active ? 'Turn off' : 'Turn on', () => api('POST', 'firewall', { active: !fw.active }), { confirm: fw.active ? 'Turn the firewall off?' : undefined })),
      listing(['Rule', ''], fw.rules.map((r) => row(h('code', {}, r), end(btn('Delete', () => api('DELETE', 'firewall/rules', { rule: r }), { class: 'danger', confirm: 'Delete this rule? If it is the one for SSH or the panel you could lock yourself out.', done: 'Deleted' })))), 'No rules.', creator('Add rule', () => form([field('Action', 'action', 'allow', { options: [['allow', 'Allow'], ['deny', 'Deny']] }), field('Port', 'port', '', { type: 'number', min: 1, max: 65535, required: true }), field('Protocol', 'proto', 'tcp', { options: ['tcp', 'udp'] }), field('Only from', 'source', '', { hint: 'IP or network. Empty: anywhere.' })], 'Add rule', (d) => api('POST', 'firewall/rules', d))))])],
    ['blocked', 'Blocked addresses', part('Blocked addresses', f2b, () => [h('p', { class: 'muted' }, 'fail2ban blocks an address for a while after several failed attempts. Each rule watches one service.'), table(['Rule', 'Failed attempts', 'Blocked'], f2b.map((j) => row(h('code', {}, j.jail), j.failed, j.banned.length ? j.banned.map((ip) => [h('code', {}, ip), ' ', btn('Unblock', () => api('POST', 'fail2ban', { jail: j.jail, ip, ban: false }), { done: 'Unblocked' }), ' ']) : 'None')), 'No active rules.'),
      f2b.length > 0 && form([field('Address', 'ip', '', { required: true }), field('Rule', 'jail', '', { options: f2b.map((j) => j.jail) })], 'Block address', (d) => api('POST', 'fail2ban', { ...d, ban: true }))])],
    ['ssh', 'SSH', part('SSH', ssh, () => [h('p', { class: 'muted' }, `Port ${ssh.port}. With passwords off, only SSH keys work, which stops brute-force attacks.`), form([field('Allow passwords', 'password', ssh.password, { type: 'checkbox' }), field('Root login', 'root_login', ssh.root_login, { options: [['prohibit-password', 'With an SSH key only'], ['yes', 'Allowed'], ['no', 'Blocked']] })], 'Save', (d) => api('POST', 'ssh', d)),
      h('h3', {}, 'Connected now'), table(['User', 'From', 'Since', 'Type'], (ssh.sessions || []).map((x) => row(h('code', {}, x.user), h('code', {}, x.from), x.since, x.terminal ? 'Terminal' : 'SFTP or command')), 'Nobody is connected over SSH.'),
      h('h3', {}, 'Sign-in alerts'), h('p', { class: 'muted' }, 'Sends a message each time someone signs in over SSH or SFTP, within a minute. It uses the email or address set up in Settings.'),
      form([field('Alert me about SSH sign-ins', 'alert', ssh.alert, { type: 'checkbox' }), field('Except from', 'trusted', ssh.trusted, { placeholder: '203.0.113.5 10.0.0.0/8', hint: 'Addresses or networks you trust, separated by spaces.' })], 'Save', (d) => api('POST', 'ssh/alerts', d))])]])];
}
