// The pages of a web app.
// The server decides what each role may do; this only avoids showing what it would reject.
const runsAll = () => me.role === 'admin' || me.role === 'manager';
const HIDDEN_TABS = { developer: ['phpmyadmin', 'domains', 'ssl', 'copies', 'server', 'protection', 'danger'], viewer: ['phpmyadmin', 'deploy', 'files', 'wordpress', 'laravel', 'copies', 'domains', 'settings', 'ssl', 'php', 'server', 'protection', 'tasks', 'access', 'danger'] };
const appMenu = (a) => [
  ['', [['', 'Summary'], ['usage', 'Monitoring'], ['files', 'File manager'], ['domains', 'Domains'], ['ssl', 'HTTPS'], ['copies', a.staging_of ? 'Staging and clone' : 'Clone'], a.program ? ['phpmyadmin', 'phpMyAdmin'] : ['deploy', 'Deployment'], ['backups', 'Backups'], a.wordpress && ['wordpress', 'WordPress'], a.laravel && ['laravel', 'Laravel']]],
  ['Web settings', [['server', 'NGINX config'], ['protection', 'Firewall'], (a.type === 'php' || me.role !== 'developer') && ['php', a.type === 'php' ? 'PHP' : 'Limits'], ['settings', 'Settings']]],
  ['Utility', [['tasks', 'Cron and supervisor'], ['access', 'SSH access'], ['logs', 'Logs'], ['activity', 'Activity'], ['danger', 'Danger zone']]],
].map(([title, tabs]) => [title, tabs.filter((t) => t && !HIDDEN_TABS[me.role]?.includes(t[0]))]).filter(([, tabs]) => tabs.length);
const RANGES = [['1', 'Last hour'], ['24', 'Last 24 hours'], ['168', 'Last 7 days']];
async function usagePage(a, url, range) {
  let hours = RANGES.some(([k]) => k === range) ? range : '24';
  const load = () => api('GET', `${url}/usage?hours=${hours}`);
  const readouts = h('div', { class: 'readouts four' }), charts = h('div'), here = server;
  const draw = (u) => {
    const one = (label, value, detail) => h('div', {}, h('span', {}, label), h('b', {}, value), h('small', { class: 'muted' }, detail));
    const sum = (key) => u.history.reduce((n, p) => n + p[key], 0), requests = sum('requests'), errors = sum('errors'), d = u.disk, time = RANGES.find(([k]) => k === hours)[1].toLowerCase();
    readouts.replaceChildren(
      one('CPU', u.now ? percent(u.now.cpu) : '…', `Of the server's ${u.cores} ${u.cores === 1 ? 'core' : 'cores'}`),
      one('Memory', u.now ? bytes(u.now.memory) : '…', u.now ? `${u.now.processes} ${u.now.processes === 1 ? 'process' : 'processes'}, ${percent(100 * u.now.memory / u.memory_total)} of the server` : ''),
      one('Disk', d ? bytes(d.files + d.logs + d.database) : '…', d ? `Files ${bytes(d.files)}, database ${bytes(d.database)}, logs ${bytes(d.logs)}` : 'Measured every hour'),
      one('Requests', requests.toLocaleString(LOCALE), `${bytes(sum('bytes'))} sent, ${errors.toLocaleString(LOCALE)} server ${errors === 1 ? 'error' : 'errors'} in the ${time}`));
    const top = (key, least) => roundUp(Math.max(least, ...u.history.map((p) => p[key])));
    const part = (title, key, name, colour, scale, say, more) => h('section', { class: 'usage' }, h('h2', {}, title), lineChart(u.history, { lines: [[key, name, colour]], top: scale, say, label: `${tr(title)}, ${tr(time)}`, gap: 3 * u.step, more }));
    // Powers of 1024, so that the scale reads 64 MB and not 61.
    const memory = 2 ** Math.ceil(Math.log2(Math.max(16 << 20, ...u.history.map((p) => p.memory))));
    const each = u.step === 60 ? 'minute' : `${u.step / 60} minutes`;
    if (u.history.length < 2) return charts.replaceChildren(section('History', h('p', { class: 'muted' }, hours === '1' ? 'The charts of CPU, memory and requests start a few minutes after creating the web app.' : 'Not enough measurements for this period yet. Shorter periods have charts sooner.')));
    charts.replaceChildren(part('CPU', 'cpu', 'CPU', 'a', Math.min(100, top('cpu', 1)), percent), part('Memory', 'memory', 'Memory', 'b', memory, bytes),
      part(`Requests every ${each}`, 'requests', 'Requests', 'a', top('requests', 10), (n) => Math.round(n).toLocaleString(LOCALE), (p) => tr(`, ${p.errors} server errors, ${bytes(p.bytes)} sent`)));
  };
  let first = await load();
  if (!range && first.history.length < 2) { hours = '1'; first = await load(); } // a new web app: the last hour is what has a chart first
  draw(first);
  (async () => {
    for (await new Promise((r) => setTimeout(r, 10000)); readouts.isConnected && here === server; await new Promise((r) => setTimeout(r, 10000))) {
      // Not while somebody is reading a point of a chart.
      if (!document.hidden && !charts.matches(':hover, :focus-within')) await load().then(draw).catch(() => {});
    }
  })();
  const visits = h('div', {}, section('Visits', h('p', { class: 'muted' }, 'Reading the access log…')));
  api('GET', `${url}/visits?hours=${hours}`).then((v) => visits.replaceChildren(...visitSections(a, v)), (e) => visits.replaceChildren(section('Visits', h('p', { class: 'bad' }, e.message))));
  const slow = a.type === 'php' && await api('GET', `${url}/slow?hours=${hours}`).then((s) => slowSection(a, s), (e) => section('Slow PHP requests', h('p', { class: 'bad' }, e.message)));
  return [h('div', { class: 'tabs' }, RANGES.map(([k, t]) => h('a', { href: `#/apps/${a.name}/usage/${k}`, 'aria-current': k === hours && 'page' }, t))), section('Usage', readouts), charts, visits, slow,
    h('p', { class: 'muted' }, a.type === 'proxy' ? 'Counts the processes that run as this web app. A program started outside the panel, as another user, is not included.' : 'Counts PHP, workers, cron jobs and deployments of this web app. The work nginx and the database do for it is not included: they serve all the web apps together.')];
}
// The ten first of each, with a way to see them in the log.
function visitSections(a, v) {
  const number = (n) => n.toLocaleString(LOCALE), all = v.statuses.reduce((n, s) => n + s.requests, 0), log = (q, status, text) => h('a', { href: `#/apps/${a.name}/logs/access/${enc(q)}/${status}` }, text);
  const kind = (s) => (s >= 500 ? 'bad' : s >= 400 ? 'warn' : ''), errors = (r) => (r.errors ? h('span', { class: 'warn' }, number(r.errors)) : '0');
  const list = (name, rows, show, q) => table([name, 'Requests', 'With errors'], rows.map((r) => row(h('td', { class: 'wrap mono' }, log(q(r.name), '', show(r.name))), number(r.requests), errors(r))), 'No visits in this period.');
  return [section('Most visited pages', !v.complete && h('p', { class: 'warn' }, 'The access log is very large and was not read to the end: these numbers are only a part.'), list('Page', v.pages, (p) => p, (p) => p), h('p', { class: 'muted after' }, 'Images, styles, scripts and fonts are not in this list. An error is any answer from 400 up.')),
    section('Who visits most', list('Address', v.visitors, (ip) => ip, (ip) => ip), h('p', { class: 'muted after' }, `${v.many ? 'More than ' : ''}${number(v.different)} different ${v.different === 1 ? 'address' : 'addresses'} in this period, robots included.`)),
    section('Status codes', table(['Status', 'Requests', 'Share'], v.statuses.map((s) => row(log('', s.name, tag(s.name, kind(s.name))), number(s.requests), percent(100 * s.requests / all))), 'No visits in this period.'))];
}
// What the usual functions wait for.
const WAITS = [[/^(mysqli|mysql|pg)_|^PDO|^mysqli/, 'Waiting for the database'], [/^(curl|fsockopen|stream_socket_client|file_get_contents|gethostbyname|dns_)|^SoapClient/, 'Waiting for another server'], [/^u?sleep|^time_nanosleep/, 'A pause in the code']];
function slowSection(a, s) {
  const waits = (f) => WAITS.find(([like]) => like.test(f))?.[1];
  const detail = (p) => dialog(p.function, facts([['Last time', clock(p.last)], ['Script', h('code', {}, p.script)], waits(p.function) && ['What it is', waits(p.function)]]), h('p', { class: 'muted' }, 'What was running, from the inside out:'), h('pre', {}, p.stack.join('\n')));
  return section('Slow PHP requests', !a.slow_seconds ? h('p', { class: 'muted' }, 'Off. Set the seconds in the PHP settings of this web app to turn it on.') : [h('p', { class: 'muted' }, `Requests that took more than ${Math.min(a.slow_seconds, a.max_seconds)} s, by what they were doing at that moment.${s.total ? ` ${s.total} in this period.` : ''}`),
    table(['Running', 'Called from', 'Times', 'Last', ''], s.places.map((p) => row(h('td', { class: 'wrap' }, h('code', {}, p.function), waits(p.function) && h('small', { class: 'muted' }, waits(p.function))), wrap(p.place), p.count, h('td', { class: 'nowrap' }, ago(p.last)), end(h('button', { type: 'button', onclick: () => detail(p) }, 'Details')))), 'None in this period.')]);
}
// Settings kept as lines of php_ini that have a field of their own: [name, usual value, hint, kind].
const PHP_FIELDS = [['date.timezone', 'UTC', 'For example Europe/Madrid.', 'zone'], ['max_input_time', '60', 'Seconds to receive the data of a request.', 'number'], ['max_input_vars', '1000', 'Fields that a form can have.', 'number'], ['session.gc_maxlifetime', '1440', 'Seconds that an unused session lasts.', 'number'],
  ['allow_url_fopen', 'on', 'Open web addresses as if they were files.'], ['short_open_tag', 'off', 'Accept <? as well as <?php.'], ['display_errors', 'off', 'Shows paths and code to visitors: only while developing.']];
function phpPage(a, url, patch, split) {
  const php = a.type === 'php', group = (t) => h('h3', { class: 'wide' }, t), num = (label, name, value, hint, min = 0) => field(label, name, value, { type: 'number', min, hint, required: true });
  if (!php) return section('Limits', form([num('Maximum upload (MB)', 'upload_mb', a.upload_mb, '', 1), num('Time limit (s)', 'max_seconds', a.max_seconds, '', 5)], 'Save', patch));
  const boss = me.role !== 'developer', lines = a.php_ini.split('\n').filter(Boolean).map((l) => l.split(' = ')), own = Object.fromEntries(lines), named = PHP_FIELDS.map(([k]) => k);
  const onOff = (v) => v === undefined ? '' : ['on', '1', 'yes', 'true'].includes(v.toLowerCase()) ? 'on' : 'off';
  const zones = boss && h('datalist', { id: 'zones' }, ['UTC', ...(Intl.supportedValuesOf?.('timeZone') || [])].map((z) => h('option', { value: z })));
  const ini = (...keys) => keys.map((key) => { const [, usual, hint, kind] = PHP_FIELDS.find(([k]) => k === key); return kind ? field(key, key, own[key], { hint, placeholder: `${usual} (usual)`, ...(kind === 'zone' ? { list: 'zones' } : { inputmode: 'numeric', pattern: '-?[0-9]+' }) }) : field(key, key, onOff(own[key]), { hint, options: [['', `Usual: ${usual}`], ['on', 'On'], ['off', 'Off']] }); });
  // What goes to the server: the fields that are lines of php_ini go back there, before what is written by hand.
  const pack = (d) => { const out = Object.fromEntries(Object.entries(d).filter(([k]) => !named.includes(k))); out.php_ini = [...named.filter((k) => d[k]).map((k) => `${k} = ${d[k]}`), d.php_ini].join('\n'); return out; };
  const version = field('PHP version', 'php', a.php, { options: me.php, hint: otherPhp() });
  const cache = ['cache', 'Cache', section('Page cache', form([field('Page cache (minutes)', 'cache_minutes', a.cache_minutes, { type: 'number', hint: '0 turns it off. Visitors with a session skip it.' })], 'Save', patch, { extra: a.cache_minutes > 0 && btn('Purge cache', () => api('POST', url + '/purge', {}), { done: 'Cache purged' }) })),
    boss && section('Redis', h('p', { class: 'muted' }, me.redis ? 'Only this web app can use it. Up to 128 MB.' : 'Redis is not installed on this server. To install it: sudo runlocal install redis'), me.redis && btn(a.redis ? 'Turn off' : 'Turn on', () => patch({ redis: !a.redis }), { label: `Turn Redis ${a.redis ? 'off' : 'on'}` }),
      a.redis > 0 && [h('br'), h('p', { class: 'muted' }, 'For Laravel, in .env:'), h('pre', {}, `REDIS_CLIENT=phpredis\nREDIS_HOST=/run/runlocal-redis-${a.name}/redis.sock\nREDIS_PORT=0\nCACHE_STORE=redis\nQUEUE_CONNECTION=redis`), h('br'), h('p', { class: 'muted' }, 'For WordPress, in wp-config.php, with the “Redis Object Cache” plugin:'), h('pre', {}, `define('WP_REDIS_SCHEME', 'unix');\ndefine('WP_REDIS_PATH', '/run/runlocal-redis-${a.name}/redis.sock');`)])];
  if (!boss) return split(['options', 'PHP', section('PHP', form([version], 'Save', patch))], cache);

  const idle = (label, name, hint) => field(label, name, a[name], { type: 'number', min: 0, hint });
  const f = form([version, zones,
    group('Processes'), field('Process manager', 'php_pm', a.php_pm, { options: [['ondemand', 'On demand: saves memory'], ['dynamic', 'Dynamic: some always ready'], ['static', 'Static: all always running']] }),
    num('Maximum processes', 'max_children', a.max_children, 'Requests that PHP can handle at once.', 1), idle('Processes at the start', 'pm_start', '0: chosen from the maximum.'), idle('Fewest idle processes', 'pm_min_spare', '0: chosen from the maximum.'), idle('Most idle processes', 'pm_max_spare', '0: chosen from the maximum.'),
    num('Requests per process', 'max_requests', a.max_requests, 'Then it restarts. 0: never.'),
    group('PHP settings'), ini('date.timezone'), num('max_execution_time (s)', 'max_seconds', a.max_seconds, 'Also the longest that nginx waits.', 5), num('Slow request (s)', 'slow_seconds', a.slow_seconds, 'Those that take longer are listed in Monitoring, with what they were doing. 0: off.'), ini('max_input_time', 'max_input_vars'),
    num('memory_limit (MB)', 'memory_mb', a.memory_mb, 'For each process.', 32), num('post_max_size (MB)', 'post_mb', a.post_mb || a.upload_mb, 'The whole form, files included.', 1), num('upload_max_filesize (MB)', 'upload_mb', a.upload_mb, 'Each file.', 1),
    ini('session.gc_maxlifetime', 'allow_url_fopen', 'short_open_tag', 'display_errors'),
    group('Security'), field('disable_functions', 'disable_functions', a.disable_functions, { type: 'textarea', class: 'wide', hint: 'Functions that this web app cannot call, separated by commas. If the app fails because it needs one, take only that one out. Deployments, cron jobs and workers can use them all.' }),
    h('p', { class: 'muted wide' }, 'Always on, and the code of the app cannot change it: open_basedir keeps PHP inside the folders of its system user, and allow_url_include, expose_php and cgi.fix_pathinfo are off.'),
    group('Advanced'), editor({ label: 'Other PHP options', name: 'php_ini', value: lines.filter(([k]) => !named.includes(k)).map((l) => l.join(' = ')).join('\n'), mode: 'ini', rows: 6, hint: 'One per line, for example: default_socket_timeout = 30' })], 'Save', (d) => patch(pack(d)));
  const all = () => pack(Object.fromEntries([...f.elements].filter((el) => el.name).map((el) => [el.name, el.type === 'number' ? Number(el.value) : el.value])));
  withCheck(f, url, 'php_ini', all);
  f.elements.disable_functions.rows = 6;
  const box = f.elements.disable_functions, reset = () => { box.value = a.disable_functions_default; toast('The usual list is back. Press Save to apply it.'); };
  box.closest('label').after(h('div', { class: 'row wide' }, h('button', { type: 'button', onclick: reset }, 'Restore the usual list')));
  const show = () => ['pm_start', 'pm_min_spare', 'pm_max_spare'].forEach((k) => { f.elements[k].closest('label').hidden = f.elements.php_pm.value !== 'dynamic'; });
  f.elements.php_pm.addEventListener('change', show);
  show();
  return split(['options', 'PHP', section('PHP', f)], cache);
}
// What a web app that has just been created still needs. It can be hidden, for those who do it another way.
function appSteps(a) {
  const key = `steps:${server}:${a.id}`, url = `#/apps/${a.name}`, domain = a.domains.split(' ')[0], can = (tab) => !HIDDEN_TABS[me.role]?.includes(tab);
  const steps = [
    ['php', 'static'].includes(a.type) && !a.wordpress && !a.program && [a.repo || a.has_code, 'Put your code in', 'From a Git repository, or upload it with the file manager or SFTP.', ['deploy', 'Connect Git'], ['files', 'Upload files']],
    a.type === 'proxy' && [a.workers.length, 'Start your program', `Visitors go to port ${a.port} of the server. A worker keeps your program running there.`, ['tasks/supervisor', 'Add worker']],
    [a.ssl !== 'none', 'Turn on HTTPS', isLocal(domain) ? 'A self-signed certificate is enough for a local address.' : `First point ${domain} to ${serverInfo().address} at your DNS provider.`, ['ssl', 'HTTPS']],
    [a.ssh_keys.length, 'Add your SSH key', `To connect over SSH and SFTP as ${a.owner}.`, ['access', 'Add key']],
    runsAll() && [a.backup_daily, 'Back it up every night', 'Files and database together.', ['backups/schedule', 'Schedule']],
  ].filter((s) => s && can(s[3][0].split('/')[0]));
  if (me.role === 'viewer' || localStorage[key] || steps.every(([done]) => done)) return null;
  const box = section(null, h('div', { class: 'head' }, h('h2', {}, 'What is left to set up'), h('button', { type: 'button', onclick: () => { localStorage[key] = 1; box.remove(); } }, 'Hide')), h('ul', { class: 'list steps' }, steps.map(([done, title, text, ...links]) => h('li', { class: !!done && 'done' }, icon(done ? 'check' : 'todo'),
    h('div', {}, h('b', {}, title, !!done && h('span', { class: 'unseen' }, ' (done)')), !done && h('small', { class: 'muted' }, text)), !done && h('div', { class: 'row' }, links.filter(([to]) => can(to.split('/')[0])).map(([to, t]) => h('a', { class: 'button', href: `${url}/${to}` }, t)))))));
  return box;
}
async function appPage(name, tab = '', ...rest) {
  const a = await api('GET', 'apps/' + name), url = 'apps/' + name;
  const scheme = a.ssl === 'none' ? 'http' : 'https', link = `${scheme}://${a.domains.split(' ')[0]}`;
  const patch = (d) => api('PATCH', url, d);
  const split = (...list) => tabbed(`#/apps/${name}/${tab}`, rest[0], list);
  const pages = {
    '': async () => {
      const jobs = await api('GET', 'jobs?app=' + name), last = (...kinds) => { const j = jobs.find((x) => kinds.includes(x.kind)); return j ? [jobTag(j.status), ' ', when(j.created)] : ['None yet']; };
      const works = me.role !== 'viewer';
      return [appSteps(a), h('div', { class: 'home' }, h('div', {},
        section('Summary', facts([['Site', !a.uptime ? 'Not checked' : a.maintenance ? 'In maintenance' : !a.checked ? 'Not checked yet' : a.checked.problem ? [tag('Not working', 'bad'), ` ${a.checked.problem}. It started `, ago(a.checked.since)] : [tag('Working', 'ok'), ` It answered in ${a.checked.ms} ms `, ago(a.checked.at)]], ['Domains', a.domains.split(' ').map((d, i) => [i > 0 && ', ', h('a', { href: `${scheme}://${d}`, target: '_blank', rel: 'noopener noreferrer' }, d)])],
          ['Type', a.wordpress ? `WordPress on ${kindOf(a)}` : kindOf(a) + (a.type === 'proxy' ? ` to port ${a.port}` : '')], a.type === 'proxy' && works && ['Program', a.workers.length ? a.workers.map((w) => [h('a', { href: `#/apps/${name}/tasks/supervisor` }, w.command), ' ', copiesUp(w), ' ']) : 'Started outside the panel'],
          ['HTTPS', HOW[a.ssl], a.ssl_expires && ` until ${onDay(a.ssl_expires)}`], ['Database', a.db_name || 'None linked'],
          !a.program && ['Last deployment', a.repo || !works ? last('deploy', 'laravel') : 'Not connected to Git'], ['Last backup', last('backup')], ['Automatic backups', a.backup_daily ? `On, keeps ${a.backup_keep}` : tag('Off', 'warn')], works && ['Web firewall', { off: 'Off', detect: 'Log only', block: 'Blocks attacks' }[a.waf]]])),
        section('Recent jobs', jobTable(jobs.slice(0, 5)), jobs.length > 5 && h('p', { class: 'after' }, h('a', { href: `#/apps/${name}/activity` }, 'All the activity')))),
      h('div', {}, section('Where it is', values([['Folder', `${a.path}/${a.public_path}`.replace(/\/$/, '')], ['System user', a.owner], ...(works ? sshCommands(a.owner) : [])]),
        works && h('p', { class: 'muted after' }, 'With an SSH key: ', h('a', { href: `#/apps/${name}/access` }, a.ssh_keys.length ? 'the ones that can connect' : 'add yours'), '.'))))];
    },
    usage: () => usagePage(a, url, rest[0]),
    activity: async () => section(null, jobTable(await api('GET', 'jobs?app=' + name))),
    copies: async () => {
      const [staging, owners] = await Promise.all([a.staging_of ? api('GET', url + '/sync').catch(() => null) : null, sharedUsers()]);
      return split(['staging', 'Staging', staging && section('Staging', h('p', { class: 'muted' }, `This is a copy of ${staging.production}. Copying replaces what is on the other side, after backing it up. Credentials (.env and wp-config.php) always stay, and in WordPress the domain is changed in the content.`),
        form([field('Direction', 'direction', 'push', { options: [['push', `This app → ${staging.production}`], ['pull', `${staging.production} → this app`]] }),
          field('Files', 'files', true, { type: 'checkbox' }), field('Database', 'database', false, { type: 'checkbox' }),
          field('Paths to leave alone', 'keep', '', { class: 'wide', hint: 'Files and folders not to touch on the other side, for example: wp-content/uploads' }),
          staging.tables.length > 0 && field('Only these tables', 'tables', '', { class: 'wide', hint: `Empty: all of them, which overwrites orders, comments and users made meanwhile. Tables: ${staging.tables.join(' ')}` })],
        'Copy', async (d) => { if (!await sure(d.direction === 'push' ? `Replace the live ${staging.production} with this copy?` : 'Replace this copy with the live one?', 'Copy', true)) throw new Error('Nothing was copied.'); return api('POST', url + '/sync', d); }))],
      ['clone', 'Clone', section('Clone', h('p', { class: 'muted' }, 'Copies files and database into a new web app, for example as a staging site.'),
        form([field('New name', 'name', name.slice(0, 22) + '-staging', { required: true }), field('Domains', 'domains', '', { required: true }), field('System user', 'owner', owners.includes(a.owner) ? a.owner : 'runlocal', { options: owners }), a.type === 'proxy' && field('Local port', 'port', a.port + 1, { type: 'number' }),
          field('User to see it', 'hide_user', 'staging', { hint: 'The copy asks visitors for this user and password, and search engines leave it out. Leave it empty if anyone may see it.' }), field('Password to see it', 'hide_password', [...crypto.getRandomValues(new Uint8Array(12))].map((n) => (n % 36).toString(36)).join(''), { hint: 'Write it down: it is not shown again.' })], 'Clone web app', (d) => api('POST', url + '/clone', d)))]);
    },
    access: () => section('SSH keys', h('p', { class: 'muted' }, 'These are the keys of the system user ', h('code', {}, a.owner), '. Whoever holds one can sign in as it over SSH or SFTP.'),
      a.same_user.length > 0 && h('p', { class: 'note' }, `This user is shared: the same keys also reach ${a.same_user.join(', ')}.`),
      listing(['Alias', 'Key', 'Valid', ''], a.ssh_keys.map((k) => row(aliasOf(k), shortKey(k), until(k), end(btn('Remove', () => api('DELETE', url + '/keys', { key: k }), { class: 'danger', confirm: `Remove this key? It will no longer be able to sign in as ${a.owner}.`, done: 'Removed' })))), 'No keys yet. Add yours to connect over SSH and SFTP.', creator('Add SSH key', () => form([field('Alias', 'name', '', { required: true, maxlength: 60, placeholder: 'Ana’s laptop' }), field('Public key', 'key', '', { class: 'wide', required: true, placeholder: 'ssh-ed25519 AAAA…' }), field('Only for the next 12 hours', 'temporary', false, { type: 'checkbox' })], 'Add key', async (d) => { await api('POST', url + '/keys', d); keyAdded(a.owner); }, { done: null })))),
    deploy: async () => {
      const [rel, repos] = await Promise.all([a.atomic ? api('GET', url + '/releases') : null, runsAll() ? api('GET', 'git/repositories').catch((e) => e.message) : []]);
      const connect = runsAll() && section('Connect a repository', a.repo_link && h('p', {}, 'Connected to ', h('code', {}, a.repo_link), '. If you change the main domain or its HTTPS, connect it again to update the webhook.'),
        typeof repos === 'string' ? h('p', { class: 'bad' }, repos) : !repos.length ? h('p', { class: 'muted' }, me.role === 'admin' ? [h('a', { href: '#/settings/git' }, 'Connect your GitHub or GitLab account'), ' to choose from your repositories here. Then each push deploys by itself.'] : 'An admin can connect a GitHub or GitLab account in the settings of the server, to choose from its repositories here.')
          : [h('p', { class: 'muted' }, 'Adds the read-only deploy key and the webhook to the repository, so each push deploys it.'), h('datalist', { id: 'repos' }, repos.map((r) => h('option', { value: r.id }))),
            form([field('Repository', 'repo', '', { list: 'repos', required: true, placeholder: 'Type to search', class: 'wide' }), field('Branch', 'branch', '', { hint: 'Empty: the main one.' })], 'Connect', (d) => api('POST', url + '/connect', d), { done: 'Connected' })]);
      const code = editor({ label: 'Commands', name: 'deploy_script', value: a.deploy_script, mode: 'shell', placeholder: 'Empty: only the code is updated.' }), box = code.area;
      const save = () => patch({ deploy_script: box.value }), check = checker(url, box, () => ({ deploy_script: box.value }));
      return split(['repository', 'Repository', section('Git repository', h('p', { class: 'muted' }, 'For private repositories, add this deploy key (read-only) to the repository:'), copyable(a.deploy_key),
        form([field('Repository', 'repo', a.repo, { placeholder: 'git@github.com:you/site.git' }), field('Branch', 'branch', a.branch),
          field('Zero-downtime releases', 'atomic', a.atomic, { type: 'checkbox' }), field('Shared paths', 'shared', a.shared, { hint: 'Only with releases: kept between deployments. Laravel: .env storage' })], 'Save', patch,
        { extra: a.repo && [btn('Deploy now', () => api('POST', url + '/deploy', {})), !a.atomic && btn('Force deploy', () => api('POST', url + '/deploy', { force: true }), { class: 'danger', confirm: 'Changes made on the server to files tracked by Git will be lost. Continue?' })] })), connect],
      ['script', 'Deploy script', section('Deploy script', h('p', { class: 'muted' }, `Runs as ${a.owner}, inside the app folder, after each update of the code. It stops at the first error${a.atomic ? ', and then the new release is not published' : ''}.`),
        form([h('label', {}, 'Start from a template', h('select', { onchange: async ({ target }) => { const t = DEPLOY_SCRIPTS[target.value]; target.value = ''; if (t && (!box.value.trim() || await sure('Replace the commands below with this template? Nothing is saved until you press Save.', 'Replace'))) { box.value = t; box.typed = true; } box.focus(); } }, h('option', { value: '' }, 'Choose one'), Object.keys(DEPLOY_SCRIPTS).map((t) => h('option', {}, t)))), code, check.out,
          h('details', { class: 'wide' }, h('summary', {}, 'Variables you can use'), facts([[h('code', {}, '$RUNLOCAL_APP'), 'Name of the web app'], [h('code', {}, '$RUNLOCAL_BRANCH'), 'Branch being deployed'], [h('code', {}, '$RUNLOCAL_COMMIT'), 'Full ID of the commit'], [h('code', {}, '$RUNLOCAL_DIR'), 'Folder with the new code']])),
          !me.node && h('p', { class: 'muted wide' }, 'npm is not installed on this server. An administrator can add it from its console: ', h('code', {}, 'sudo runlocal install node 24'))],
        'Save script', (d) => patch({ deploy_script: d.deploy_script }), { extra: [check.button, a.repo ? btn('Save and deploy', async () => { await save(); return api('POST', url + '/deploy', {}); }) : h('span', { class: 'muted' }, 'It runs once a Git repository is set.')] }))],
      ['push', 'Deploy on push', a.repo && section('Deploy on push', h('p', { class: 'muted' }, 'Add this address as a webhook in your Git provider. Keep it secret: anyone who has it can trigger a deployment.'), copyable(`${link}/.runlocal/hook/${a.hook_token}`))],
      ['laravel', 'Laravel setup', runsAll() && a.type === 'php' && a.repo && !a.db_name && !a.atomic && section('Laravel', h('p', { class: 'muted' }, 'Downloads the repository, creates a database, writes its credentials to .env, installs the dependencies and runs the migrations. If the repository is private, add the deploy key shown in Repository to it first.'),
        form([LARAVEL_TASKS()], 'Set up Laravel', (d) => api('POST', url + '/laravel', d)))],
      ['releases', 'Releases', rel && section('Releases', h('p', { class: 'muted' }, 'If the site worked before a deployment and does not answer after it, the previous release goes live again by itself.'), table(['Release', ''], rel.releases.map((r) => row(wrap(r), end(r === rel.current ? h('span', { class: 'ok' }, 'Live') : btn('Roll back to this', () => api('POST', url + '/rollback', { release: r }), { confirm: `Publish release ${r}?` })))), 'No releases yet.'))],
      ['history', 'History', section('History', jobTable((await api('GET', 'jobs?app=' + name)).filter((j) => ['deploy', 'laravel'].includes(j.kind))))]);
    },
    files: () => files(a, rest.map(decodeURIComponent).join('/')),
    ssl: () => [section('HTTPS', a.ssl === 'none' ? h('p', {}, tag('Off', 'warn'), ' ', isLocal(a.domains.split(' ')[0]) ? 'This is a local address: only a self-signed certificate works for it.' : `Before asking for a certificate, point ${a.domains.split(' ')[0]} to ${serverInfo().address} at your DNS provider.`) : h('p', {}, tag('On', 'ok'), ` ${HOW[a.ssl]}`, a.ssl_expires && `, until ${onDay(a.ssl_expires)}`),
      form([field('Certificate', 'mode', a.ssl !== 'none' ? a.ssl : isLocal(a.domains.split(' ')[0]) ? 'selfsigned' : 'letsencrypt', { options: [['letsencrypt', "Let's Encrypt (free, public domains)"], ['custom', 'Your own certificate'], ['selfsigned', 'Self-signed (local use)'], ['none', 'No HTTPS']], hint: "Let's Encrypt needs every domain to point to this server and port 80 to be open. Wildcards (*.example.com) use DNS instead: save a Cloudflare token in Settings." }),
        field('Your certificate', 'certificate', '', { type: 'textarea', class: 'wide own', hint: 'PEM format, with the intermediate certificates after it. Empty keeps the saved one. It does not renew by itself; you get an alert 14 days before it expires.' }),
        field('Its private key', 'private_key', '', { type: 'textarea', class: 'wide own' }),
        field('Redirect HTTP to HTTPS', 'force', a.ssl === 'none' || a.force_https, { type: 'checkbox' })], 'Apply', (d) => api('POST', url + '/ssl', d)))],
    tasks: () => split(['cron', 'Cron jobs', section('Cron jobs', cronList(a.crons.map((c) => ({ ...c, app: name })), creator('Add cron job', () => cronForm(name))))],
      ['supervisor', 'Supervisor', section('Supervisor', workerList(a.workers.map((w) => ({ ...w, app: name })), creator('Add worker', () => workerForm(name))))]),
    wordpress: async () => {
      const w = await api('GET', url + '/wordpress'), pending = w.items.filter((i) => i.new).length + (w.new ? 1 : 0);
      const update = (items) => () => api('POST', url + '/wordpress/update', { items });
      const signIn = async (d) => {
        const tab = window.open('', '_blank'); // before waiting, or the browser blocks it
        try { const { url: link } = await api('POST', url + '/wordpress/login', { user: Number(d.user) }); if (tab) { tab.opener = null; tab.location = link; } else location.href = link; } catch (e) { tab?.close(); throw e; }
      };
      return split(['login', 'Sign in', section('Sign in', w.admins.length ? form([field('Administrator', 'user', '', { options: w.admins })], 'Open the WordPress admin', signIn, { done: null }) : h('p', { class: 'muted' }, 'This WordPress has no administrators.'))],
        ['updates', pending ? `Updates (${pending})` : 'Updates', section('Updates', h('p', { class: 'muted' }, 'Everything is backed up first. If the site stops working after updating, it goes back to how it was.', a.repo && ' This site is deployed from Git: update it in the repository too, or the next deployment will conflict.'),
          h('p', {}, `WordPress ${w.version} `, w.new ? btn(`Update to ${w.new}`, update(['core'])) : h('span', { class: 'ok' }, 'Up to date')),
          pending > 0 && h('div', { class: 'row' }, btn(`Update everything (${pending})`, update([]), { class: 'main' })),
          table(['Name', 'Type', 'Version', ''], w.items.map((i) => row(wrap(i.name), i.active ? i.type : `${i.type} (inactive)`, i.version, end(i.new ? btn(`Update to ${i.new}`, update([i.id]), { label: `Update ${i.name} to ${i.new}` }) : ''))), 'No plugins or themes.'))],
        ['debug', 'Debug mode', section('Debug mode', h('p', { class: 'muted' }, 'Writes WordPress errors and warnings to the PHP log, without showing them to visitors. Turn it off when you finish.'),
          h('div', { class: 'row' }, btn(w.debug ? 'Turn off' : 'Turn on', () => api('POST', url + '/wordpress/debug', { on: !w.debug })), h('a', { href: `#/apps/${name}/logs/php` }, 'See the log')))]);
    },
    laravel: async () => {
      const [{ state: s, error, commands }, env] = await Promise.all([api('GET', url + '/laravel'), api('GET', url + '/laravel/env')]);
      const run = (id, text, cls) => btn(text, () => api('POST', url + '/laravel/run', { command: id }), { class: cls });
      const scheduler = a.crons.some((c) => /schedule:run/.test(c.command)), queue = a.workers.filter((w) => /queue:(work|listen)|horizon/.test(w.command));
      const on = (yes, text) => tag(text, yes ? 'ok' : 'warn'), code = editor({ label: 'Content', name: 'text', value: env, mode: 'ini', rows: 24 });
      return split(['state', 'Summary', section('Summary', error ? h('p', { class: 'bad' }, error) : [s.problem && h('p', { class: 'bad' }, s.problem), facts([['Laravel', s.version], ['Environment', s.env], ['Debug mode', s.debug ? tag('On: visitors see errors', 'warn') : 'Off'],
          ['Configuration', s.cached ? 'Cached' : ['Not cached ', run('optimize', 'Cache it')]],
          ['Maintenance mode', s.down ? [tag('On', 'warn'), ' ', run('up', 'Turn off')] : ['Off ', run('down', 'Turn on')]],
          ['Migrations', s.pending === null ? 'Unknown' : s.pending.length ? [tag(`${s.pending.length} pending`, 'warn'), ' ', run('migrate', 'Migrate')] : 'Up to date'],
          ['Public storage link', s.storage ? 'Ready' : ['Missing ', run('storage-link', 'Create')]]])])],
        ['tasks', 'Scheduler and queue', section('Scheduler and queue', facts([
          ['Scheduler', scheduler ? [on(true, 'On'), ' ', h('a', { href: `#/apps/${name}/tasks/cron` }, 'See the cron job')] : [on(false, 'Off'), ' ', btn('Set up', () => api('POST', url + '/crons', { schedule: '* * * * *', command: 'php artisan schedule:run' }), { label: 'Set up the scheduler', done: 'The scheduler runs every minute' })]],
          ['Queue worker', queue.length ? [queue.map((w) => [copiesUp(w), ' ']), h('a', { href: `#/apps/${name}/tasks/supervisor` }, 'See the worker')] : [on(false, 'None'), ' ', btn('Set up', () => api('POST', url + '/workers', { command: 'exec php artisan queue:work --sleep=3 --tries=3 --max-time=3600', procs: 1 }), { label: 'Set up a queue worker', done: 'Queue worker started' })]],
          s && ['Queue connection', s.queue, s.queue === 'sync' && ': jobs run during the request, without a worker'], s && s.waiting !== null && ['Waiting jobs', s.waiting],
          s && s.failed !== null && ['Failed jobs', s.failed ? [tag(s.failed, 'bad'), ' ', run('queue-failed', 'List'), ' ', run('queue-retry', 'Retry all')] : 'None']]))],
        ['commands', 'Commands', section('Commands', table(['Command', 'What it does', ''], commands.map((c) => row(wrap('php artisan ' + c.command), c.what, end(btn('Run', () => api('POST', url + '/laravel/run', { command: c.id }), { label: 'Run ' + c.command })))), ''))],
        ['env', '.env', section('.env', h('p', { class: 'muted' }, 'The settings and passwords of the app. If Laravel does not start with the new ones, nothing is saved. The queue workers restart with them.'),
          form([code], 'Save', (d) => api('POST', url + '/laravel/env', { text: d.text })))]);
    },
    phpmyadmin: async () => {
      const p = await api('GET', url + '/phpmyadmin');
      return [a.ssl === 'none' && h('section', { class: 'attention' }, 'HTTPS is off, so the passwords of your databases travel in the clear. ', h('a', { href: `#/apps/${name}/ssl` }, 'Turn it on'), ' before signing in from another computer.'),
        !a.auth_user && h('section', { class: 'attention' }, 'Anyone can reach the sign-in page. ', h('a', { href: `#/apps/${name}/protection/password` }, 'Ask for a visitor password'), '.'),
        section('Version', h('p', {}, `phpMyAdmin ${p.version} `, p.new ? btn(`Update phpMyAdmin to ${p.new}`, () => api('POST', url + '/phpmyadmin/update', {}), { class: 'main' }) : p.problem ? h('span', { class: 'bad' }, p.problem) : h('span', { class: 'ok' }, 'Up to date')),
          h('p', { class: 'muted' }, 'Updating keeps config.inc.php. If it stops answering, the previous version comes back.')),
        section('Signing in', h('p', { class: 'muted' }, 'Use a user from ', h('a', { href: '#/databases/users' }, 'Databases'), ': each one sees only the databases it has access to. root cannot sign in here, and after 20 attempts in ten minutes an address has to wait.'))];
    },
    backups: async () => {
      const [here, stored] = await Promise.all([api('GET', url + '/backups'), api('GET', url + '/stored').catch((e) => { toast(e.message, 'bad'); return []; })]);
      const local = new Set(here.map((b) => b.name)), away = new Set(stored.map((b) => b.name));
      const list = [...here, ...stored.filter((b) => !local.has(b.name))].sort((x, y) => (x.name < y.name ? 1 : -1));
      const places = (b) => [local.has(b.name) && tag('Server'), ' ', away.has(b.name) && tag('Storage')];
      const elsewhere = async (backup) => {
        const others = (await api('GET', 'apps')).filter((o) => o.name !== name && o.type === a.type).map((o) => o.name);
        dialog(`Restore the backup of ${backupTitle(backup)}`, h('h3', {}, 'In a new web app'),
          form([field('New name', 'name', '', { required: true }), field('Domains', 'domains', '', { required: true }), a.type === 'proxy' && field('Local port', 'port', a.port + 1, { type: 'number' })], 'Create it', (d) => api('POST', url + '/clone', { ...d, backup })),
          others.length > 0 && [h('h3', {}, 'On an existing one'), h('p', { class: 'muted' }, 'It replaces its files and database, after backing them up. It keeps its own credentials.'),
            form([field('Web app', 'to', '', { options: others })], 'Replace it', async (d) => { if (!await sure(`Replace everything in ${d.to}?`, 'Replace', true)) throw new Error('Nothing was changed.'); return api('POST', `${url}/backups/${backup}`, d); })]);
      };
      const get = (file) => () => download({ app: name, backup: file }), now = me.role !== 'viewer' && btn('Back up now', () => api('POST', url + '/backups', {}), { class: 'main' });
      return split(['list', 'Backups', section('Backups', listing(['Backup', 'Size', 'Kept in', ''], list.map((b) => row(h('td', { class: 'name' }, backupTitle(b.name), h('small', { class: 'muted mono' }, b.name)), h('td', { class: 'nowrap' }, bytes(b.size + (b.database_size || 0))), h('td', { class: 'nowrap' }, places(b)), end(me.role !== 'viewer' && [
        btn('Restore', () => api('POST', `${url}/backups/${b.name}`, {}), { confirm: 'Replace the current files and database with this backup? The current state is backed up first.' }), ' ',
        menu(`Actions of ${backupTitle(b.name)}`, btn('Download files', get(b.name), { stay: true, done: null }), b.database && btn('Download database', get(b.database), { stay: true, done: null }), runsAll() && [btn('Restore elsewhere', () => elsewhere(b.name), { stay: true, done: null }),
          local.has(b.name) && btn('Delete', () => api('DELETE', `${url}/backups/${b.name}`), { class: 'danger', confirm: away.has(b.name) ? 'Delete this backup from the server? The copy in the storage stays.' : 'Delete this backup?', done: 'Deleted' })])]))), 'No backups yet. Each one has the files and the database together.', now))],
      ['schedule', 'Schedule', runsAll() && section('Schedule', form([field('Back up automatically', 'backup_daily', a.backup_daily, { type: 'checkbox' }), field('How often', 'backup_every', a.backup_every, { options: [[6, 'Every 6 hours'], [12, 'Every 12 hours'], [24, 'Every night'], [168, 'Every week']] }), field('Automatic backups to keep', 'backup_keep', a.backup_keep, { type: 'number', min: 1, max: 90 }),
        field('Folders to leave out', 'backup_exclude', a.backup_exclude, { hint: 'Separated by spaces, for example: wp-content/cache node_modules. Restoring keeps the current ones.' }), field('Tables to leave out', 'backup_skip_tables', a.backup_skip_tables, { hint: 'Their structure is saved, but not their rows. Restoring keeps the current ones.' })], 'Save', (d) => patch({ ...d, backup_every: Number(d.backup_every) })), h('br'),
        h('p', { class: 'muted' }, 'Backups stay on this server unless you set up external storage in Settings. Without it, losing the disk means losing them too. If an automatic backup fails, or stops being made, you get an alert.'))]);
    },
    logs: async () => {
      const [which = 'access', q = '', status = '', method = '', range = ''] = rest.map(decodeURIComponent), [from = '', to = ''] = range.split('-');
      const log = await api('GET', `${url}/logs/${which}?q=${enc(q)}&status=${enc(status)}&method=${enc(method)}&from=${from}&to=${to}`);
      const go = (d, period = range) => { location.hash = `#/apps/${name}/logs/${which}/${enc(d.q)}/${d.status || ''}/${d.method || ''}/${period}`; };
      const time = (at) => at.replace(':', ' ').split(' ').slice(0, 2).join(' ');
      const detail = (r) => dialog(`${r.method} ${r.path}`.slice(0, 80), facts([['Time', r.at], ['Status', r.status], ['Address', h('code', {}, r.path)], ['Size', bytes(r.bytes)], ['From', h('code', {}, r.ip)], ['Came from', r.referer], ['Browser', r.agent]]));
      return [h('div', { class: 'tabs' }, ['access', 'error', 'php', 'cron'].map((l) => h('a', { href: `#/apps/${name}/logs/${l}`, 'aria-current': l === which && 'page' }, { access: 'Access', error: 'Errors', php: 'PHP', cron: 'Cron' }[l]))),
        section(null, form([field('Contains', 'q', q, { type: 'search', hint: 'Text, address, IP… It also looks in the logs of past weeks.' }), which === 'access' && [field('Status', 'status', status, { options: [['', 'Any'], ['2', '2xx: correct'], ['3', '3xx: redirects'], ['4', '4xx: not found or denied'], ['5', '5xx: server errors']] }), field('Method', 'method', method, { options: [['', 'Any'], 'GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS'] })]], 'Search', (d) => go(d), { done: null })),
        log.chart && section('Requests', range && h('p', {}, `From ${stamp(from)} to ${stamp(to)}. `, h('button', { type: 'button', onclick: () => go({ q, status, method }, '') }, 'Show the whole period')), requestChart(log.chart, (a, b) => go({ q, status, method }, `${a}-${b}`))),
        (log.full || !log.complete) && h('p', { class: 'muted' }, log.complete ? 'The list below shows only the latest 300 matches.' : 'The logs are very large and the search stopped before the end: these are the latest matches found.'),
        log.rows ? section(null, table(['Time', 'Status', 'Request', 'Size', 'From', ''], log.rows.map((r) => row(h('td', { class: 'nowrap' }, time(r.at)), tag(r.status, r.status >= 500 ? 'bad' : r.status >= 400 ? 'warn' : ''), wrap(`${r.method} ${r.path}`), h('td', { class: 'nowrap' }, bytes(r.bytes)), h('code', {}, r.ip), end(h('button', { type: 'button', onclick: () => detail(r) }, 'Details')))), 'Nothing found.'))
          : h('pre', {}, log.lines.join('\n') || 'Nothing found.')];
    },
    domains: () => section(null, form([field('Domains', 'domains', a.domains, { class: 'wide', hint: 'Separated by spaces. The first one is the main one.' }),
      field('www', 'www', a.www, { options: [['', 'Do not redirect'], ['remove', 'www.example.com → example.com'], ['add', 'example.com → www.example.com']], hint: 'Both have to be in the list of domains.' }),
      field('Default web app: receives unknown domains and the IP', 'default_app', a.default_app, { type: 'checkbox' })], 'Save', patch)),
    settings: async () => {
      const folder = field('Public path', 'public_path', a.public_path, { hint: 'Inside the folder of the web app. For Laravel and Symfony: public.' });
      if (me.role === 'developer') return section(null, form([folder], 'Save', patch));
      const [dbs, owners] = await Promise.all([api('GET', 'databases').then((r) => r.databases.map((d) => d.name)), sharedUsers()]), others = owners.filter((o) => o !== a.owner);
      return split(['general', 'General', section('General', form([folder, a.type === 'proxy' && field('Local port', 'port', a.port, { type: 'number' }),
        field('Linked database', 'db_name', a.db_name, { options: [['', 'None'], ...dbs], hint: 'Included in backups and clones.' }),
        field('Check that the site answers, and alert me when it stops', 'uptime', a.uptime, { type: 'checkbox' }), h('p', { class: 'muted wide' }, 'Every 5 minutes, the server opens the front page. After three failures in a row it sends an alert, and another one when the site is back. It looks from inside the server, so it does not notice problems with the domain or the network.')], 'Save', patch))],
      ['owner', 'System user', section('System user', h('p', {}, 'It runs as ', h('code', {}, a.owner), ', in ', h('code', {}, a.path), a.same_user.length > 0 && `, and shares that user with ${a.same_user.join(', ')}`, '.'),
        h('p', { class: 'muted' }, `Moving it takes along its files, releases, cron jobs, workers and deploy key. It is backed up first, visitors see the maintenance page while the files are copied, and if something fails it stays as it is. SSH keys are not moved: they belong to ${a.owner}.`),
        others.length ? form([field('New system user', 'owner', '', { options: others, hint: 'The web apps of the same user can reach each other.' })], 'Move web app', async (d) => { if (!await sure(`Move ${name} to ${d.owner}?`, 'Move')) throw new Error('Nothing was changed.'); return api('POST', url + '/owner', d); })
          : h('p', {}, 'There is no other system user. Create one in ', h('a', { href: '#/system-users' }, 'System users'), '.'))]);
    },
    php: () => phpPage(a, url, patch, split),
    server: async () => {
      const base = `#/apps/${name}/server`, config = me.role === 'admin' && await api('GET', url + '/config');
      const own = me.role === 'admin' ? await nginxPage(a, url, rest[0], base) : {};
      if (own.form) return own.form;
      return split(['configs', 'NGINX config', own.configs],
        ['options', 'Response headers', section('Response headers', withCheck(form([field('Headers', 'headers', a.headers, { type: 'textarea', class: 'wide', hint: 'One per line, for example: Content-Security-Policy: default-src \'self\'. One with the same name replaces the one that the panel sends.' }),
          field('HSTS: browsers always use HTTPS', 'hsts', a.hsts, { type: 'checkbox' }), h('p', { class: 'muted wide' }, 'HSTS lasts a year in each browser and needs HTTPS with a valid certificate and the redirect on.')], 'Save', patch), url, 'headers'))],
        ['templates', 'My templates', own.templates],
        ['generated', 'Generated file', config && section('Generated file', h('p', { class: 'muted' }, 'Read only: it comes from the options of this web app and its configs.'), h('details', { open: true }, h('summary', {}, 'nginx'), h('pre', {}, config.nginx)), a.type === 'php' && h('details', {}, h('summary', {}, 'PHP-FPM'), h('pre', {}, config.php)))]);
    },
    protection: async () => {
      // The rest of the options say nothing while it is off.
      const onlyOn = (f) => { const show = () => ['waf_level', 'waf_app', 'waf_exclude'].forEach((k) => { f.elements[k].closest('label').hidden = f.elements.waf.value === 'off'; }); f.elements.waf.addEventListener('change', show); show(); return f; };
      const caught = runsAll() && a.waf !== 'off' ? await api('GET', url + '/waf') : [], ignored = a.waf_exclude.split(' ').filter(Boolean);
      return split(['firewall', 'Web firewall', a.program ? section('Web firewall', h('p', { class: 'muted' }, 'Off for phpMyAdmin, whose job is to send SQL: that is exactly what the firewall blocks. The visitor password protects it instead.'),
        form([field('Block SEO crawlers and scanners', 'block_bots', a.block_bots, { type: 'checkbox' })], 'Save', patch)) : section('Web firewall', onlyOn(form([field('Web firewall (WAF)', 'waf', a.waf, { options: [['off', 'Off'], ['detect', 'Log only'], ['block', 'Block attacks']], disabled: !me.waf, hint: me.waf ? 'Start with “Log only” to spot false positives.' : 'Not available on Ubuntu 22.04.' }),
        field('Strictness', 'waf_level', a.waf_level, { options: [[1, '1: few false positives'], [2, '2: stricter'], [3, '3: very strict'], [4, '4: everything looks suspicious']], hint: 'From 2 up, expect to have to ignore some rules.' }),
        field('Made with', 'waf_app', a.waf_app, { options: [['', 'Something else'], ['wordpress', 'WordPress'], ['drupal', 'Drupal'], ['nextcloud', 'Nextcloud'], ['dokuwiki', 'DokuWiki'], ['xenforo', 'XenForo']], hint: 'Adds the known exceptions, so that its admin pages work.' }),
        field('Ignored rules', 'waf_exclude', a.waf_exclude, { hint: 'Their numbers, separated by spaces.' }), field('Block SEO crawlers and scanners', 'block_bots', a.block_bots, { type: 'checkbox' })], 'Save', (d) => patch({ ...d, waf_level: Number(d.waf_level) })))),
      a.waf !== 'off' && runsAll() && section('What it has caught', h('p', { class: 'muted' }, 'The rules matched lately. If one of them stops something legitimate on your site, ignore it.'), table(['Rule', 'What it looks for', 'Times', 'Last request', ''], caught.map((r) => row(h('code', {}, r.rule), [r.message, r.attack && [' ', tag(a.waf === 'block' ? 'Blocked' : 'Would be blocked', 'warn')]], r.count, wrap(r.request),
        end(ignored.includes(r.rule) ? h('span', { class: 'muted' }, 'Ignored') : btn('Ignore', () => patch({ waf_exclude: [...ignored, r.rule].join(' ') }), { label: `Ignore rule ${r.rule}`, confirm: `Stop using rule ${r.rule} on ${name}?` })))), 'Nothing yet.'))],
      ['password', 'Password protection', section('Password protection', h('p', { class: 'muted' }, 'Asks every visitor for a user and password. Leave the user empty to turn it off.'), form([field('User', 'auth_user', a.auth_user), field('Password', 'auth_password', '', { type: 'password', autocomplete: 'new-password' })], 'Save', patch))]);
    },
    danger: () => [h('section', { class: 'danger' }, h('h2', {}, 'Maintenance mode'), h('p', { class: 'muted' }, 'Visitors see a “Back soon” page until you turn it off. Nothing is deleted.'),
      btn(a.maintenance ? 'Turn off' : 'Turn on', () => patch({ maintenance: !a.maintenance }), { confirm: a.maintenance ? undefined : `Take ${name} offline for visitors?`, label: `Turn maintenance mode ${a.maintenance ? 'off' : 'on'}` })),
    h('section', { class: 'danger' }, h('h2', {}, 'Delete web app'), h('p', { class: 'muted' }, `Deletes its folder${a.own_user ? ', its system user' : ''} and its settings. Its database and backups are kept${a.own_user ? '' : `, and so are the system user ${a.owner} and its other web apps`}.`), form([field(`Type ${name} to confirm`, 'confirm', '', { required: true }), field('Keep a final backup', 'backup', true, { type: 'checkbox' })], 'Delete web app', async (d) => { const r = await api('DELETE', url, d); location.hash = '#/apps'; return r; }, { danger: true }))],
  };
  const groups = appMenu(a); // the links at the side
  if (!groups.some(([, tabs]) => tabs.some(([k]) => k === tab))) tab = '';
  const title = tab ? groups.flatMap(([, tabs]) => tabs).find(([k]) => k === tab)[1] : name;
  const quick = !tab && me.role !== 'viewer' && [a.cache_minutes > 0 && btn('Purge cache', () => api('POST', url + '/purge', {}), { done: 'Cache purged' }), btn('Back up now', () => api('POST', url + '/backups', {})), a.repo && btn('Deploy now', () => api('POST', url + '/deploy', {}), { class: 'main' })];
  const page = [head(title, quick, h('a', { class: 'button', href: link, target: '_blank', rel: 'noopener noreferrer' }, 'Open site', icon('open'))),
    a.maintenance && h('section', { class: 'attention' }, 'Maintenance mode is on: visitors see a “Back soon” page. ', runsAll() && btn('Turn it off', () => patch({ maintenance: false }))),
    await pages[tab]()];
  page.menu = { name, tab, groups, domain: a.domains.split(' ')[0] };
  return page;
}

// Local time of the server, which the agent sends as if it were UTC.
const stamp = (t) => new Date(t * 1000).toLocaleString(LOCALE, { timeZone: 'UTC', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
const CLASSES = [['Answered (2xx, 3xx)', 'a'], ['Denied or not found (4xx)', 'b'], ['Server errors (5xx)', 'c']];
function requestChart({ from, step, bars }, zoom) {
  const sum = (b) => b[0] + b[1] + b[2], most = Math.max(...bars.map(sum)), number = (n) => n.toLocaleString(LOCALE), tip = h('p', { class: 'tip', role: 'status' });
  const total = CLASSES.map((_, i) => bars.reduce((n, b) => n + b[i], 0));
  const rest = tr(`Up to ${number(most)} requests per ${step < 3600 ? step / 60 + ' min' : step < 86400 ? step / 3600 + ' h' : step / 86400 + ' d'}. Choose a bar to see only that period.`);
  tip.textContent = rest;
  return [h('div', { class: 'legend' }, CLASSES.map(([t, c], i) => h('span', {}, h('i', { class: c }), `${tr(t)}: `, h('b', {}, number(total[i]))))),
    h('div', { class: 'bars', onmouseleave: () => { tip.textContent = rest; } }, bars.map((b, i) => {
      const start = from + i * step, text = tr(`${stamp(start)} – ${stamp(start + step)}: ${number(sum(b))} requests, ${number(b[1])} 4xx, ${number(b[2])} 5xx`), show = () => { tip.textContent = text; };
      return h('button', { type: 'button', 'aria-label': text, disabled: !sum(b), onmouseenter: show, onfocus: show, onclick: () => zoom(start, start + step) },
        CLASSES.map(([, c], k) => b[k] > 0 && h('i', { class: c, style: `flex-basis:${100 * b[k] / most}%` })).reverse());
    })),
    h('div', { class: 'ends muted' }, h('span', {}, stamp(from)), h('span', {}, stamp(from + step * bars.length))), tip];
}
