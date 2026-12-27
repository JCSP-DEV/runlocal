// Databases and their users.
const ENGINES = [['mariadb', 'MariaDB'], ['mysql', 'MySQL'], ['postgresql', 'PostgreSQL']];
const collationName = (c) => c === 'C.UTF-8' ? 'C.UTF-8 (by character code)' : c === 'icu:und' ? 'Unicode, any language' : c.startsWith('icu:') ? `Unicode, ${new Intl.DisplayNames(LOCALE, { type: 'language' }).of(c.slice(4))}` : c;
async function databases(tab) {
  const [{ databases: dbs, users, collations, label, version }, apps] = await Promise.all([api('GET', 'databases'), api('GET', 'apps')]), pma = apps.filter((a) => a.program === 'phpmyadmin');
  const names = (list) => list.length ? list.map((n) => [h('code', {}, n), ' ']) : h('span', { class: 'muted' }, 'None'), of = (d) => users.filter((u) => u.databases.includes(d)).map((u) => u.name);
  const showLogin = (user, password, database) => credentials(database ? `Database ${database} is ready` : `Password of ${user}`, 'Copy the password now: it will not be shown again. Web apps of this server connect with these details.', [database && ['Database', database], ['User', user], ['Password', password], ['Host', 'localhost'], ['Port', label === 'PostgreSQL' ? '5432' : '3306']],
    database && h('details', {}, h('summary', {}, 'As lines of .env (Laravel)'), copyable(`DB_CONNECTION=${{ PostgreSQL: 'pgsql', MySQL: 'mysql', MariaDB: 'mariadb' }[label]}\nDB_HOST=localhost\nDB_PORT=${label === 'PostgreSQL' ? 5432 : 3306}\nDB_DATABASE=${database}\nDB_USERNAME=${user}\nDB_PASSWORD=${password}`)),
    database && h('p', { class: 'muted' }, 'To include it in the backups of a web app, choose it as its linked database, in the Settings of the web app.'));
  const addDatabase = () => dialog('Add database', form([
    field('Database name', 'name', '', { required: true, pattern: '[a-z][a-z0-9_]*', hint: 'Lowercase, digits and _' }),
    field('Collation', 'collation', collations[0], { options: collations.map((c) => [c, collationName(c)]), hint: 'How text is sorted and compared. If in doubt, leave it.' }),
    field('User', 'user', '+', { options: [['+', 'New, with the same name'], ['', 'None'], ...users.map((u) => u.name)], hint: 'Gets full access to this database.' })],
  'Add database', async (d) => {
    const { password } = await api('POST', 'databases', { ...d, user: d.user === '+' || d.user });
    password ? showLogin(d.name, password, d.name) : toast('Database added');
  }, { done: null }));
  const addUser = () => dialog('Add database user', form([field('Username', 'name', '', { required: true, pattern: '[a-z][a-z0-9_]*', hint: 'Lowercase, digits and _. The password is generated.' }), field('Access to', 'database', '', { options: [['', 'None'], ...dbs.map((d) => d.name)] })], 'Add user', async (d) => showLogin(d.name, (await api('POST', 'dbusers', d)).password, d.database), { done: null }));
  const access = (d) => {
    const inside = of(d), others = users.map((u) => u.name).filter((n) => !inside.includes(n));
    dialog(`Users of ${d}`, inside.length ? h('ul', { class: 'list' }, inside.map((u) => h('li', {}, h('code', {}, u), h('button', { type: 'button', class: 'danger', onclick: async ({ currentTarget: b }) => { const box = b.closest('dialog'); if (await sure(`Revoke ${u}'s access to ${d}?`, 'Revoke', true) && await act(b, () => api('POST', `dbusers/${u}/grant`, { database: d, revoke: true }), 'Access revoked')) { box.close(); render(); } } }, 'Revoke')))) : h('p', { class: 'muted' }, 'Nobody has access to it yet.'),
      others.length > 0 && form([field('User', 'user', '', { options: others })], 'Give access', (f) => api('POST', `dbusers/${f.user}/grant`, { database: d }), { done: 'Access given' }));
  };
  const load = (d) => {
    const file = h('input', { type: 'file', name: 'file', accept: '.sql,.gz', required: true });
    dialog(`Import into ${d}`, h('p', { class: 'muted' }, `A dump of ${label}${label === 'PostgreSQL' ? ', in plain SQL' : ', and usually also of ' + (label === 'MySQL' ? 'MariaDB' : 'MySQL')}. If something fails, the database goes back to how it was.`),
      form([h('label', { class: 'wide' }, 'File (.sql or .sql.gz)', file), field('Empty the database first', 'empty', false, { type: 'checkbox' })], 'Import', (f) => send(`database=${enc(d)}&empty=${f.empty ? 1 : 0}`, file.files[0])));
  };
  const drop = (n) => dialog(`Delete database ${n}`, h('p', { class: 'muted' }, 'Its content is lost, unless it is in a backup.'), form([field(`Type ${n} to confirm`, 'confirm', '', { required: true })], 'Delete database', (d) => api('DELETE', 'databases/' + n, d), { done: 'Deleted', danger: true }));
  const add = (text, fn) => h('button', { type: 'button', class: 'main', onclick: fn }, text);
  return [head('Databases', pma.map((a) => h('a', { class: 'button', href: `${a.ssl === 'none' ? 'http' : 'https'}://${a.domains.split(' ')[0]}`, target: '_blank', rel: 'noopener noreferrer' }, pma.length > 1 ? `Open phpMyAdmin (${a.name})` : 'Open phpMyAdmin', icon('open'))), h('span', { class: 'muted' }, `${label} ${version.split('-')[0].split(' ')[0]}`)), tabbed('#/databases', tab, [
    ['list', 'Databases', section(null, listing(['Database name', 'Database users', 'Collation', 'Used by', 'Size', ''], dbs.map((d) => row(h('code', {}, d.name), names(of(d.name)), collationName(d.collation).split(' (')[0],
      d.apps.length ? d.apps.map((a) => [h('a', { href: '#/apps/' + a }, a), ' ']) : h('span', { class: 'muted' }, 'No web app'), `${bytes(d.size)}, ${d.tables} ${d.tables === 1 ? 'table' : 'tables'}`,
      end(h('button', { type: 'button', onclick: () => access(d.name) }, 'Users'), ' ', menu(`Actions of ${d.name}`, h('button', { type: 'button', onclick: () => load(d.name) }, 'Import'), btn('Export', () => download({ database: d.name }), { stay: true, done: 'Preparing the file. The download starts by itself.' }), h('button', { type: 'button', class: 'danger', onclick: () => drop(d.name) }, 'Delete'))))), 'No databases yet.', add('Add database', addDatabase)),
    dbs.some((d) => !d.apps.length) && h('p', { class: 'muted' }, '“No web app” means that none has it as its linked database, in Settings. One could still be using it with its own settings, so check before deleting.'))],
    ['users', 'Database users', section(null, listing(['Username', 'Access to', ''], users.map((u) => row(h('code', {}, u.name), names(u.databases),
      end(btn('New password', async () => showLogin(u.name, (await api('POST', `dbusers/${u.name}/password`, {})).password), { done: null, confirm: `Apps using ${u.name} will lose access until you update them. Continue?` }), ' ', btn('Delete', () => api('DELETE', 'dbusers/' + u.name), { class: 'danger', confirm: `Delete user ${u.name}?`, done: 'Deleted' })))), 'No users yet.', add('Add user', addUser)),
    h('p', { class: 'muted' }, `Web apps connect to localhost, port ${label === 'PostgreSQL' ? 5432 : 3306}, which cannot be reached from outside the server.`))]])];
}
