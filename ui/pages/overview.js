// The summary of a server, its jobs and its list of web apps, with the charts that other pages use.
// `created` comes from the database: UTC, without saying so.
const when = (created) => {
  const at = new Date(created.replace(' ', 'T') + 'Z'), min = Math.max(0, Math.round((Date.now() - at) / 60000));
  return h('time', { datetime: at.toISOString(), title: at.toLocaleString(LOCALE) }, min < 1 ? 'just now' : min < 60 ? `${min} min ago` : min < 1440 ? `${Math.round(min / 60)} h ago` : `${Math.round(min / 1440)} d ago`);
};
const ago = (at) => when(new Date(at * 1000).toISOString().slice(0, 19));
const clock = (at) => new Date(at * 1000).toLocaleString(LOCALE, { weekday: 'short', hour: '2-digit', minute: '2-digit' });
// `lines`: [[key, name, colour]]. `top` is the value at the top of the scale and `say` writes a value; `more` adds to what is under the pointer.
function lineChart(points, { lines, top, say, label, empty, gap = 1800, more = () => '' }) {
  if (points.length < 2) return h('p', { class: 'muted nothing' }, empty);
  const t0 = points[0].at, t1 = points[points.length - 1].at, x = (p) => 600 * (p.at - t0) / (t1 - t0);
  // A gap means the server was off: the line must not pretend otherwise.
  const path = (key) => points.map((p, i) => `${i && p.at - points[i - 1].at < gap ? 'L' : 'M'}${x(p).toFixed(1)} ${(100 - 100 * Math.min(1, p[key] / top)).toFixed(2)}`).join('');
  const peak = (key) => points.reduce((a, b) => (b[key] > a[key] ? b : a));
  const rest = lines.map(([k, name]) => tr(`${tr(name)} peaked at ${say(peak(k)[k])} (${clock(peak(k).at)})`)).join('. ') + '.';
  const tip = h('p', { class: 'tip muted' }, rest), cross = h('i', { class: 'cross', hidden: true });
  let at = points.length;
  const show = (i) => { at = Math.min(points.length - 1, Math.max(0, i)); const p = points[at]; cross.hidden = false; cross.style.left = x(p) / 6 + '%'; tip.textContent = `${clock(p.at)}: ${lines.map(([k, name]) => `${tr(name)} ${say(p[k])}`).join(', ')}${more(p)}`; };
  const hide = () => { cross.hidden = true; tip.textContent = rest; };
  const plot = h('div', { class: 'plot', tabindex: 0, role: 'img', 'aria-label': `${label}. ${rest}`, onpointerleave: hide, onblur: hide,
    onpointermove: (e) => { const box = plot.getBoundingClientRect(), t = t0 + (t1 - t0) * (e.clientX - box.left) / box.width; show(points.reduce((best, p, i) => (Math.abs(p.at - t) < Math.abs(points[best].at - t) ? i : best), 0)); },
    onkeydown: (e) => { const step = { ArrowLeft: -1, ArrowRight: 1 }[e.key]; if (step) { e.preventDefault(); show(at + step); } } },
  svg('svg', { viewBox: '0 0 600 100', preserveAspectRatio: 'none', 'aria-hidden': 'true' }, ...lines.map(([k, , c]) => svg('path', { d: path(k), class: 'line ' + c }))), cross);
  return [h('div', { class: 'chart' }, h('div', { class: 'scale', 'aria-hidden': 'true' }, [top, top / 2, 0].map((t) => h('span', {}, say(t)))), plot, h('div', { class: 'ends muted' }, h('span', {}, clock(t0)), h('span', {}, clock(t1)))), tip];
}
const percent = (n) => `${n < 10 && n % 1 ? n.toFixed(1) : Math.round(n)} %`;
const chart = (points) => lineChart(points, { lines: [['cpu', 'CPU', 'a'], ['mem', 'Memory', 'b']], top: 100, say: percent, label: tr('CPU and memory in the last 24 hours'),
  empty: 'The chart of the last 24 hours starts a few minutes after installing.', more: (p) => tr(`, disk ${Math.round(p.disk)} %, load ${p.load}`) });
// The next round number above everything in the chart, so that the scale can be read.
const roundUp = (n) => { const unit = 10 ** Math.floor(Math.log10(n)); return [1, 2, 4, 5, 10].map((x) => x * unit).find((x) => x >= n); };

const jobList = (jobs) => jobs.length ? h('ul', { class: 'list' }, jobs.map((j) => h('li', {}, h('button', { type: 'button', class: 'plain', onclick: () => showJob(j.id) }, h('span', {}, j.title), h('small', { class: j.status === 'error' ? 'bad' : 'muted' }, JOB[j.status], ' ', when(j.created))))))
  : h('p', { class: 'muted' }, 'Deployments, backups and updates will show up here.');

async function overview() {
  const boss = me.role === 'admin', none = () => null;
  const [s, m, jobs, apps, up, list] = await Promise.all([api('GET', 'status'), api('GET', 'metrics'), api('GET', 'jobs'), api('GET', 'apps'), boss ? api('GET', 'updates').catch(none) : null, runsAll() ? api('GET', 'services').catch(none) : null]);
  const security = up ? up.pending.filter((p) => p.security).length : 0;
  const down = (list || []).filter((x) => x.active !== 'active');
  const attention = [
    ...down.map((x) => [`${x.name} is not running (${x.active})`, '#/services', 'Services', 'bad']),
    ...apps.filter((a) => a.down).map((a) => [`${a.name} does not work: ${a.down}`, `#/apps/${a.name}`, 'Look into it', 'bad']),
    ...apps.flatMap((a) => [a.last_deploy === 'error' && [`The last deployment of ${a.name} failed`, `#/apps/${a.name}/${me.role === 'viewer' ? '' : 'deploy/history'}`, 'Look into it', 'bad'], a.last_backup === 'error' && [`The last backup of ${a.name} failed`, `#/apps/${a.name}/backups`, 'Backups', 'bad']]),
    ...(up?.late || []).map((l) => { const app = l.match(/automatic backup of (\S+)/)?.[1]; return app ? [l, `#/apps/${app}/backups`, 'Backups', 'bad'] : [l, '#/security/updates', 'Security', 'bad']; }),
    up?.reboot_required && ['A reboot is needed to finish updating', '#/security/updates', 'Reboot', 'warn'],
    security > 0 && [`${security} security ${security === 1 ? 'patch is' : 'patches are'} pending`, '#/security/updates', 'Install', 'warn'],
  ].filter(Boolean);

  const readouts = h('div', { class: 'readouts' }), up_time = h('span', { class: 'muted' }), jobBox = h('div', {}, jobList(jobs.slice(0, 7)));
  const draw = (s) => {
    const days = Math.floor(s.uptime / 86400), hours = Math.floor(s.uptime / 3600) % 24;
    up_time.textContent = [s.hostname !== serverInfo().name && s.hostname, s.os, tr(`up ${days ? `${days} d ${hours} h` : `${hours} h ${Math.floor(s.uptime / 60) % 60} min`}`)].filter(Boolean).join(', ');
    const one = (label, key, value, detail) => h('div', {}, h('span', {}, key && h('i', { class: key }), label, value >= 90 && [' ', tag('High', 'bad')]), h('b', {}, `${Math.round(value)} %`), h('small', { class: 'muted' }, detail));
    readouts.replaceChildren(one('CPU', 'a', s.cpu, `Load ${s.load[0]} on ${s.cores} ${s.cores === 1 ? 'core' : 'cores'}`), one('Memory', 'b', 100 * s.mem_used / s.mem_total, `${bytes(s.mem_used)} of ${bytes(s.mem_total)}`), one('Disk', '', 100 * s.disk_used / s.disk_total, `${bytes(s.disk_total - s.disk_used)} free of ${bytes(s.disk_total)}`));
  };
  draw(s);
  const use = new Map();
  const measure = () => drawUse(use);
  (async () => {
    let shown = JSON.stringify(jobs);
    const here = server;
    for (await new Promise((r) => setTimeout(r)); readouts.isConnected && here === server; await new Promise((r) => setTimeout(r, 5000))) {
      if (document.hidden) continue;
      try {
        const [now, latest] = await Promise.all([api('GET', 'status'), api('GET', 'jobs'), measure()]);
        draw(now);
        if (JSON.stringify(latest) !== shown) { shown = JSON.stringify(latest); jobBox.replaceChildren(jobList(latest.slice(0, 7))); }
      } catch { up_time.textContent = tr('No connection to the server. Trying again…'); }
    }
  })();

  return [head(serverInfo().name, up_time, apps.length > 0 && createApp()),
    attention.length ? h('section', { class: 'attention' }, h('h2', {}, `${attention.length} ${attention.length === 1 ? 'thing needs' : 'things need'} attention`), h('ul', { class: 'list' }, attention.map(([text, to, go, kind]) => h('li', {}, h('span', { class: kind }, icon('alert')), h('span', {}, text), h('a', { href: to, 'aria-label': `${go}: ${text}` }, go)))))
      : h('p', { class: 'calm' }, icon('check'), 'Nothing needs your attention.'),
    h('div', { class: 'home' },
      h('div', {}, h('section', { class: 'usage' }, h('h2', {}, 'Usage'), readouts, chart(m)), h('section', { class: 'apps' }, h('h2', {}, 'Web apps'), appTable(apps, use))),
      h('div', {}, me.role !== 'viewer' && section('Connect', values([['IP or address', serverInfo().address], ...(runsAll() ? sshCommands('runlocal') : [])]), boss && h('p', { class: 'after' }, h('a', { href: '#/keys/access' }, 'SSH keys'))),
        list && section('Services', h('ul', { class: 'list' }, down.map((x) => h('li', {}, h('code', {}, x.name), h('span', { class: 'bad' }, SERVICE[x.active] || x.active))), down.length < list.length && h('li', {}, h('span', { class: 'ok' }, `${list.length - down.length} running`), h('a', { href: '#/services' }, 'Manage')))),
        h('section', {}, h('h2', {}, 'Recent jobs'), jobBox, h('p', { class: 'after' }, h('a', { href: at('activity') }, 'All the activity')))))];
}
const jobTable = (jobs) => table(['Job', 'Status', 'Started', ''], jobs.map((j) => row(j.title, jobTag(j.status), when(j.created),
  end(btn('View log', () => ({ job: j.id }), { stay: true })))), 'No jobs yet.');

const appState = (a) => a.maintenance ? tag('Maintenance', 'warn') : a.down ? [tag('Not working', 'bad'), h('small', { class: 'why muted' }, a.down)] : a.last_deploy === 'error' ? tag('Deployment failed', 'bad') : a.last_backup === 'error' ? tag('Backup failed', 'bad')
  : ['queued', 'running'].includes(a.last_deploy) ? tag('Deploying') : tag('No problems', 'ok');
// What each app uses, in cells that are filled in when the numbers arrive.
async function drawUse(use) {
  for (const u of await api('GET', 'usage')) use.get(u.app)?.forEach((cell, i) => { cell.textContent = [percent(u.cpu), u.processes ? bytes(u.memory) : tr('Idle'), u.disk === null ? '…' : bytes(u.disk)][i]; });
}
const appRows = (apps, use) => apps.map((a) => {
  const all = a.domains.split(' '), url = '#/apps/' + a.name, can = (tab) => !HIDDEN_TABS[me.role]?.includes(tab);
  return row(...[h('td', { class: 'name' }, h('a', { href: url }, a.name), h('small', { class: 'muted' }, all[0] + (all.length > 1 ? ` and ${all.length - 1} more` : ''))), appState(a), h('td', { class: 'nowrap' }, kindOf(a)), h('td', { class: 'nowrap' }, HOW[a.ssl]), ...(use ? cells(use, a) : []),
    end(menu(`Actions of ${a.name}`, h('a', { href: `${a.ssl === 'none' ? 'http' : 'https'}://${all[0]}`, target: '_blank', rel: 'noopener noreferrer' }, 'Open site'), h('a', { href: url }, 'Manage'),
      [['files', 'File manager'], ['domains', 'Domains'], ['ssl', 'HTTPS'], ['backups', 'Backups'], ['settings', 'Settings'], ['danger', 'Delete web app']].filter(([k]) => can(k)).map(([k, t]) => h('a', { href: `${url}/${k}`, class: k === 'danger' && 'bad' }, t))))].filter((c) => c !== undefined && c !== false && c !== null));
});
function cells(use, a) {
  use.set(a.name, ['CPU', 'Memory', 'Disk'].map(() => h('td', { class: 'nowrap' }, '…')));
  return use.get(a.name);
}
const appHead = ['Name', 'Status', 'Type', 'HTTPS', 'CPU', 'Memory', 'Disk', ''];
const noApps = () => runsAll() ? 'No web apps yet. Create the first one to host a site on this server.' : 'You have no web apps assigned yet. Ask an admin.';
const appTable = (apps, use) => apps.length ? table(appHead, appRows(apps, use)) : listing(appHead, [], noApps(), createApp());
const createApp = () => runsAll() && h('button', { type: 'button', class: 'main', onclick: newApp }, 'Create web app');
const appList = async () => {
  const use = new Map(), rows = appRows(await api('GET', 'apps'), use);
  drawUse(use).catch(() => {});
  return [head('Web apps'), section(null, listing(appHead, rows, noApps(), createApp()))];
};
