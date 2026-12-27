// Settings of a server and of the panel, activity and logs.
// A web app that this server does not have, back from one of its backups.
async function recoverApp(app) {
  const [here, stored, owners] = await Promise.all([api('GET', `apps/${app}/backups`), api('GET', `apps/${app}/stored`), sharedUsers()]);
  const names = [...new Set([...here, ...stored].map((b) => b.name))].sort().reverse();
  dialog(`Restore ${app}`, h('p', { class: 'muted' }, 'It is created again with the settings, files, database, cron jobs and workers that it had in that backup.'),
    form([field('Backup', 'backup', names[0], { options: names.map((n) => [n, backupTitle(n)]), class: 'wide' }), field('Domains', 'domains', '', { placeholder: 'The ones it had', hint: 'Write others to try it out first.' }), field('System user', 'owner', 'runlocal', { options: owners })], 'Restore web app', (d) => api('POST', 'leftovers/' + app, d)));
}
const recoverButton = (app) => btn('Restore', () => recoverApp(app), { stay: true, done: null, label: `Restore ${app}` });
// It is asked for apart, because the storage can be slow or not answer.
function lostApps() {
  const box = h('div', { role: 'status' }, h('p', { class: 'muted' }, 'Looking in the storage…'));
  api('GET', 'stored').then((list) => box.replaceChildren(table(['Web app', 'Backups', 'Size', 'Last one', ''], list.map((l) => row(h('code', {}, l.name), l.backups, bytes(l.size), backupTitle(l.last), end(recoverButton(l.name)))), 'All the web apps in the storage are on this server.')), (e) => box.replaceChildren(h('p', { class: 'bad' }, e.message)));
  return section('Web apps that this server does not have', h('p', { class: 'muted' }, 'Lost a server? Install RunLocal on a new one, set up the same storage, and bring its web apps back from here.'), box);
}
const PANEL_COPY = 'People and their access, API tokens, linked servers, saved SSH keys, nginx templates, and the settings for alerts, GitHub and allowed addresses';
function restorePanel(fields, body) {
  dialog('Restore the panel', h('p', {}, `${PANEL_COPY} are replaced with the ones in the copy. Web apps are not touched: bring them back first, so that people keep their access to them.`), h('p', { class: 'muted' }, 'You will have to sign in again, with a user of the copy. If it only allowed other addresses to reach the panel and yours is not one of them, run on its server: ', h('code', {}, 'sudo runlocal allow-any')),
    form([fields, field('Password of the copy', 'password', '', { type: 'password', required: true, autocomplete: 'off' })], 'Replace and restore', async (d) => { await api('POST', 'settings/panel/restore', { password: d.password, ...await body() }); if (!server) location.reload(); }, { done: 'Restored', danger: true }));
}
function panelCopies(s) {
  const box = h('div', { role: 'status' }), file = h('input', { type: 'file', accept: '.backup', required: true });
  if (s.s3_bucket) api('GET', 'settings/panel').then((list) => box.replaceChildren(table(['Copy (UTC)', 'Size', ''], list.map((c) => row(h('code', {}, c.name), bytes(c.size), end(btn('Restore', () => restorePanel(null, () => ({ file: c.name })), { stay: true, done: null, label: `Restore ${c.name}` })))), 'No copies in the storage yet.')), (e) => box.replaceChildren(h('p', { class: 'bad' }, e.message)));
  return section('The panel itself', h('p', { class: 'muted' }, `${PANEL_COPY}. ${s.s3_bucket ? 'With a password, a copy goes to the storage every day.' : 'Download a copy now and then, or set up the storage to have one there every day.'}`),
    form([field('Password', 'password', '', { type: 'password', autocomplete: 'new-password', minlength: 12, required: !s.panel_backup, hint: s.panel_backup ? 'There is one. Empty keeps it; the copies already made keep the one they had.' : 'The copy is encrypted with it. Keep it somewhere else: without it nobody can open the copy.' })], s.s3_bucket ? 'Save and copy now' : 'Save password', (d) => api('POST', 'settings/panel', d),
      { extra: [s.panel_backup && btn('Download a copy', () => download({ panel: true }), { stay: true, done: null }), btn('Restore from a file', () => restorePanel(h('label', {}, 'File', file), async () => ({ text: await file.files[0].text() })), { stay: true, done: null })] }), box);
}
async function settings(tab) {
  const [s, left] = await Promise.all(['settings', 'leftovers'].map((p) => api('GET', p)));
  return [head('Settings', h('span', { class: 'muted' }, 'RunLocal ' + me.version)),
    tabbed('#/settings', tab, [['general', 'General', section('Server details', form([field('Server name', 'name', serverInfo().name, { required: true, maxlength: 60, hint: 'Only for this panel. The hostname of the server does not change.' })], 'Save', (d) => server ? api('PATCH', 'servers/' + server, d, '') : api('POST', 'settings/name', d))),
      server && h('section', { class: 'danger' }, h('h2', {}, 'Unlink server'), h('p', { class: 'muted' }, 'This panel stops managing it. Nothing on it is deleted, and its web apps keep working.'), unlink({ id: server, name: serverInfo().name }))],
    ['alerts', 'Alerts', section('Notifications', form([field("Email for Let's Encrypt", 'email', s.email, { type: 'email' }), field('Alert address', 'alert_url', s.alert_url, { type: 'url', hint: 'Slack, Discord or Telegram webhook (…/sendMessage?chat_id=…)' }), h('h3', { class: 'wide' }, 'Resource alerts'), ...[['CPU', 'cpu'], ['Memory', 'memory'], ['Disk', 'disk']].map(([t, k]) => field(`${t}: alert above (%)`, 'alert_' + k, s.limits[k], { type: 'number', min: 0, max: 100, hint: 'For 5 minutes. 0: never.' }))], 'Save', (d) => api('POST', 'settings', d),
      { extra: (s.alert_url || s.mail.host) && btn('Send test alert', () => api('POST', 'settings/test-alert', {}), { done: 'Sent' }) })),
    section('Email alerts', h('p', { class: 'muted' }, 'Through the mail server of your provider. Saving sends a test message. Leave the server empty to turn it off.'),
      form([field('Server', 'host', s.mail.host, { placeholder: 'smtp.example.com' }), field('Port', 'port', s.mail.port || 587, { type: 'number', min: 1, max: 65535, hint: '587 or 465. The connection is always encrypted.' }), field('User', 'user', s.mail.user), field('Password', 'password', '', { type: 'password', autocomplete: 'new-password', hint: s.mail.host && 'Empty keeps the saved one.' }),
        field('Sender', 'from', s.mail.from, { placeholder: 'server@example.com' }), field('Recipients', 'to', s.mail.to, { hint: 'One or more addresses, separated by spaces.' })], 'Send test and save', (d) => api('POST', 'settings/mail', d)))],
    ['git', 'GitHub and GitLab', section('GitHub and GitLab', ['github', 'gitlab'].filter((p) => s.git[p]).map((p) => h('p', {}, `Connected to ${s.git[p]} `, btn('Disconnect', () => api('POST', 'settings/git', { provider: p, token: '' }), { class: 'danger', confirm: 'Delete the saved token? Web apps already connected keep deploying.', label: `Disconnect ${p}` }))),
      h('p', { class: 'muted' }, 'GitHub: a fine-grained token with the repository permissions Administration, Webhooks (both read and write) and Contents (read). GitLab: a token with the api scope. Admins and managers can then connect web apps to any repository it reaches.'),
      form([field('Provider', 'provider', '', { options: [['github', 'GitHub'], ['gitlab', 'GitLab']] }), field('Access token', 'token', '', { type: 'password', required: true }), field('Address', 'url', '', { placeholder: 'https://git.example.com', hint: 'Only for your own GitLab or GitHub Enterprise.' })], 'Check and save', (d) => api('POST', 'settings/git', d)))],
    ['certificates', 'Wildcard certificates', section('Wildcard certificates', h('p', { class: 'muted' }, s.cloudflare ? 'A Cloudflare token is saved. Save it empty to delete it.' : "To get *.example.com from Let's Encrypt, the domain has to use Cloudflare's DNS. Create an API token there with the permission Zone / DNS / Edit, only for that domain."),
      form([field('Cloudflare API token', 'token', '', { type: 'password' })], 'Save', (d) => api('POST', 'settings/cloudflare', d)))],
    ['storage', 'Backup storage', section('External backup storage', h('p', { class: 'muted' }, s.s3_bucket ? `Backups are also uploaded to ${s.s3_bucket}. Save with an empty bucket to turn it off.` : 'Any S3-compatible storage: AWS, Backblaze B2, Cloudflare R2, MinIO…'),
      form([field('Server', 'endpoint', '', { placeholder: 'https://s3.eu-west-1.amazonaws.com' }), field('Region', 'region', ''), field('Bucket', 'bucket', s.s3_bucket, { hint: 'If several servers use it, give each one a folder: bucket/server-1' }), field('Access key', 'key', ''), field('Secret', 'secret', '', { type: 'password', hint: s.s3_bucket && 'Leave the server and both keys empty to change only the copies to keep.' }),
        field('Automatic copies to keep', 'keep', s.s3_keep ?? (s.s3_bucket ? 0 : 30), { type: 'number', min: 0, max: 3650, hint: 'Of each web app, in the storage. The older ones are deleted there, except the ones made by hand. 0: keep them all.' })], 'Check and save', (d) => api('POST', 'settings/s3', d))), s.s3_bucket && lostApps(), panelCopies(s)],
    // The server of this panel has these in the menu of the panel.
    ['access', 'Its own panel', server && [section('Its own panel', h('p', { class: 'muted' }, 'That server also runs RunLocal, with its own people and tokens. The token called “link” is the one this panel uses: without it, it can no longer manage the server.'), h('div', { class: 'row' }, h('a', { class: 'button', href: at('users') }, 'Its users'), h('a', { class: 'button', href: at('tokens') }, 'Its API tokens'))), whoReaches(s)]],
    ['cleanup', 'Cleanup', section('Backups of deleted web apps', h('p', { class: 'muted' }, 'Deleting a web app keeps its backups. Restoring one creates the web app again.'),
      table(['Web app', 'Backups', 'Size', 'Last one', ''], left.map((l) => row(h('code', {}, l.name), l.backups, bytes(l.size), backupTitle(l.last), end(l.last && [recoverButton(l.name), ' '], h('button', { class: 'danger', onclick: () => dialog(`Delete the backups of ${l.name}`, h('p', {}, `${l.backups} backups will be deleted for good.`), form([field(`Type ${l.name} to confirm`, 'confirm', '', { required: true })], 'Delete backups', (d) => api('DELETE', 'leftovers/' + l.name, d), { done: 'Deleted', danger: true })) }, 'Delete')))), 'Nothing to clean up.')),
      section('Databases', h('p', { class: 'muted' }, 'Deleting a web app also keeps its database. The ones that no web app uses are marked in ', h('a', { href: '#/databases' }, 'Databases'), '.'))],
  ])];
}
const whoReaches = (s) => section('Who can reach the panel', h('p', { class: 'muted' }, `Only these addresses or networks will be able to sign in. Your address now is ${s.your_ip}. Leave it empty to allow any. Webhooks keep working. If you lock yourself out, run on the server: `, h('code', {}, 'sudo runlocal allow-any')),
  form([field('Allowed addresses', 'allowed_ips', s.allowed_ips, { placeholder: '203.0.113.5 10.0.0.0/8', class: 'wide' })], 'Save', (d) => api('POST', 'settings/ips', d)));
const panelPage = async () => [head('Panel settings', h('span', { class: 'muted' }, 'RunLocal ' + me.version)), whoReaches(await api('GET', 'settings')),
  section('What belongs to each server', h('p', { class: 'muted' }, 'Alerts, GitHub and GitLab, wildcard certificates and the storage for backups are set on each server, in its Settings.'), h('a', { href: '#/settings' }, `Settings of ${me.server}`))];
const tokensPage = async () => [head('API tokens'), section(null, h('p', { class: 'muted' }, 'A token can do everything you can, including acting as root. Send it as “Authorization: Bearer …”. Everything the panel does is in the ', h('a', { href: '/api.md', target: '_blank' }, 'API reference'), ', and AI assistants can use it through MCP, as the README explains.'),
  listing(['Name', 'Created by', 'Created (UTC)', ''], (await api('GET', 'tokens')).map((t) => row(raw(t.name), t.user ? raw(t.user) : 'Server console', t.created, end(btn('Revoke', () => api('DELETE', 'tokens/' + t.id), { class: 'danger', confirm: `Revoke ${t.name}?`, done: 'Revoked' })))), 'No tokens.',
    creator('Create token', () => form([field('Name', 'name', '', { required: true })], 'Create token', (d) => api('POST', 'tokens', d)))))];

// What was asked to a linked server is written as “POST @2/apps/shop”.
const eventRows = (events, all) => events.map((e) => { const [, , id, rest] = e.action.match(/^(\S+) (?:@(\d+)\/)?(.*)/), method = e.action.split(' ')[0]; return row(...[e.at, e.user, h('code', {}, e.ip), all && (id ? linked.find((s) => String(s.id) === id)?.name || 'Unlinked server' : me.server), wrap(`${method} ${rest}`)].filter(Boolean)); });
async function panelActivity() {
  return [head('Activity'), section(null, h('p', { class: 'muted' }, 'What people have done from this panel, on any server.'), listing(['When (UTC)', 'User', 'From', 'Server', 'Action'], eventRows(await api('GET', 'events'), true), 'No activity yet.'))];
}
async function serverActivity(tab) {
  const [jobs, events] = await Promise.all([api('GET', 'jobs'), me.role === 'admin' ? api('GET', 'events') : null]);
  return [head('Activity'), tabbed(at('activity'), tab, [['jobs', 'Jobs', section('Jobs', jobTable(jobs))], ['changes', 'Changes', events && section('Changes', server && h('p', { class: 'muted' }, 'What was done from this panel is under “token: link”. The Activity of the panel says who it was.'),
    listing(['When (UTC)', 'User', 'From', 'Action'], eventRows(events.filter((e) => !/^\w+ @/.test(e.action))), 'No changes yet.'))]])];
}
const SERVER_LOGS = { system: 'System warnings', nginx: 'nginx errors', database: 'Database', ssh: 'SSH', fail2ban: 'fail2ban', panel: 'RunLocal' };
async function logsPage(which = 'system') {
  const lines = await api('GET', 'server-logs/' + which), pre = h('pre', {}, lines.join('\n') || tr('Empty.'));
  setTimeout(() => { pre.scrollTop = pre.scrollHeight; }); // the latest is at the end
  return [head('Logs'), h('div', { class: 'tabs' }, Object.entries(SERVER_LOGS).map(([k, t]) => h('a', { href: at('logs/' + k), 'aria-current': k === which && 'page' }, t))),
    section(null, h('div', { class: 'tools' }, h('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search in this log', oninput: (e) => { const q = e.target.value.toLowerCase(); pre.textContent = lines.filter((l) => l.toLowerCase().includes(q)).join('\n') || tr('Nothing found.'); } }), h('div', { class: 'row' }, btn('Refresh', () => null, { done: null }))), pre,
      h('p', { class: 'muted after' }, 'The latest 500 lines. The logs of each web app are in its own page.'))];
}
