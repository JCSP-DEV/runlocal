// Creating a web app.
const COMPOSER = 'composer install --no-dev --no-interaction --prefer-dist --optimize-autoloader\n', NPM = 'npm install --no-audit --no-fund\nnpm run build\n';
// These two are also in src/apps/programs.rs, for the apps created without a form.
const NODE_BUILD = 'npm install --no-audit --no-fund\nnpm run build --if-present\n', PYTHON_BUILD = 'if [ -f requirements.txt ]; then\n  [ -d .venv ] || python3 -m venv .venv\n  .venv/bin/pip install -r requirements.txt\nfi\n';
// The Laravel one is LARAVEL_DEPLOY in src/apps/mod.rs, which the assisted setup uses.
const DEPLOY_SCRIPTS = {
  Laravel: `${COMPOSER}if [ -f package.json ] && command -v npm > /dev/null; then npm install --no-audit --no-fund; npm run build --if-present; fi\nphp artisan migrate --force\nphp artisan optimize\n`,
  Symfony: `export APP_ENV=prod\n${COMPOSER}php bin/console doctrine:migrations:migrate --no-interaction --allow-no-migration\nphp bin/console cache:clear\n`,
  'PHP with Composer': COMPOSER,
  'Front end with npm': NPM,
  'Node.js': NODE_BUILD,
  Python: PYTHON_BUILD,
};
// Beside every choice of version: only the installed ones can be chosen.
const otherPhp = () => me.role === 'admin' ? ['Only installed versions. ', h('a', { href: '#/php', onclick: (e) => e.target.closest('dialog')?.close() }, 'Install others')] : 'Only installed versions. An admin can install others.';
const missingProgram = (type) => type === 'node' && !me.node ? h('p', { class: 'warn wide' }, 'Node.js is not installed on this server. An administrator can add it from its console: ', h('code', {}, 'sudo runlocal install node 24'))
  : type === 'python' && !me.python && h('p', { class: 'muted wide' }, 'To install the packages of requirements.txt, an administrator has to run this once in the console of the server: ', h('code', {}, 'sudo runlocal install python'));
const LARAVEL_TASKS = () => [field('Run scheduled tasks (schedule:run)', 'scheduler', true, { type: 'checkbox' }), field('Run a queue worker (queue:work)', 'queue', false, { type: 'checkbox' })];
const randomPassword = () => [...crypto.getRandomValues(new Uint8Array(20))].map((n) => 'abcdefghijkmnpqrstuvwxyz23456789'[n % 32]).join('');
// Users of older versions, with a single app each, do not take more.
const sharedUsers = async () => (await api('GET', 'system-users')).filter((u) => u.shared).map((u) => u.name).sort((a, b) => (b === 'runlocal') - (a === 'runlocal'));
async function newApp() {
  const owners = await sharedUsers().catch((e) => { toast(e.message, 'bad'); });
  if (!owners) return;
  const box = h('div'), kinds = [['php', 'PHP', 'Your own code, Symfony…'], ...(me.database === 'postgresql' ? [] : [['wordpress', 'WordPress', 'Installed, ready to use']]), ['laravel', 'Laravel', 'New, or from Git'], ['static', 'Static site', 'HTML or a built front end'], ['node', 'Node.js', 'It stays running'], ['python', 'Python', 'Django, Flask, FastAPI…'], ['proxy', 'Proxy', 'To a program you start'], ...(me.phpmyadmin ? [['phpmyadmin', 'phpMyAdmin', 'Manage the databases']] : [])];
  const draw = (type, old) => {
    const f = form([
      h('fieldset', { class: 'wide kinds' }, h('legend', {}, 'What will it be?'), kinds.map(([k, t, about]) => h('label', {}, h('input', { type: 'radio', name: 'type', value: k, checked: k === type }), h('span', {}, t), h('small', {}, about))), me.database === 'postgresql' && h('small', { class: 'muted' }, 'WordPress is not here because it needs MySQL or MariaDB, and this server has PostgreSQL.')),
      field('Name', 'name', '', { required: true, pattern: '[a-z][a-z0-9\\-]*[a-z0-9]', maxlength: 30, placeholder: 'my-site', title: 'Lowercase letters, digits and hyphens, starting with a letter', hint: 'Lowercase, digits and hyphens. Also the name of its folder.' }),
      field('Domains', 'domains', '', { required: true, placeholder: 'example.com www.example.com', hint: 'Separated by spaces. On your own computer: mysite.localhost' }),
      field('System user', 'owner', 'runlocal', { options: owners, hint: 'Its folder goes in webapps, in the home of this user. Web apps of the same user can reach each other.' }),
      ['php', 'laravel', 'wordpress', 'phpmyadmin'].includes(type) && field('PHP version', 'php', me.php.includes(me.php_default) ? me.php_default : me.php[me.php.length - 1], { options: me.php, hint: otherPhp() }),
      (type === 'php' || type === 'static') && field('Public path', 'public_path', '', { hint: 'Symfony: public. Otherwise leave empty.' }),
      type === 'laravel' && [field('Repository', 'repo', '', { placeholder: 'git@github.com:you/site.git', hint: 'Leave empty to start a new Laravel project.' }), field('Branch', 'branch', 'main'), LARAVEL_TASKS()],
      type === 'proxy' && field('Local port', 'port', 3000, { type: 'number', min: 1024, max: 65535, hint: 'Where your program listens.' }),
      (type === 'node' || type === 'python') && [missingProgram(type),
        field('Repository', 'repo', '', { placeholder: 'git@github.com:you/site.git', hint: 'Leave empty to start with an example, and replace it with your files.' }), field('Branch', 'branch', 'main'),
        field('Start command', 'command', type === 'node' ? 'npm start' : 'python3 app.py', { required: true, hint: type === 'node' ? 'It stays running, and starts again if it stops and after each deployment.' : 'It stays running. With the packages of requirements.txt, for example: gunicorn app:app -b 127.0.0.1:$PORT' }),
        field('Port', 'port', '', { type: 'number', min: 1024, max: 65535, placeholder: 'Automatic', hint: 'Your program receives it in $PORT and has to listen on it.' }),
        field('Folder of the program', 'directory', '', { hint: 'Only if it is not at the root of the repository, for example server/api.' }),
        field('Commands after each deployment', 'deploy_script', type === 'node' ? NODE_BUILD : PYTHON_BUILD, { type: 'textarea', class: 'wide', hint: 'They run at the root of the repository, before the program starts.' })],
      type === 'wordpress' && [field('Site title', 'wp_title', '', { required: true }), field('Admin user', 'wp_user', '', { required: true }), field('Admin email', 'wp_email', '', { type: 'email', required: true }),
        field('Admin password', 'wp_password', randomPassword(), { minlength: 10, required: true, class: 'secret', hint: 'You can write your own. It is shown once more at the end.' })],
      type === 'phpmyadmin' && [h('p', { class: 'muted wide' }, 'Manage the databases of this server from the browser. Strangers look for it all day, so it asks for this user and password before showing anything. Then sign in with a user from Databases; root cannot.'),
        field('User to see it', 'auth_user', 'admin', { hint: 'Leaving it empty lets anyone reach the sign-in page. Not recommended.' }), field('Password to see it', 'auth_password', randomPassword(), { class: 'secret', hint: 'It is shown once more at the end.' })],
    ], 'Create web app', async (d) => {
      const r = await api('POST', 'apps', d), site = `http://${d.domains.trim().split(/[\s,]+/)[0]}`;
      f.closest('dialog').close();
      location.hash = `#/apps/${d.name}`;
      if (r.job) {
        const how = await showJob(r.job);
        if (how === 'error') { if (!d.repo) location.hash = '#/apps'; return; }
        if (how === 'ok') document.querySelectorAll('dialog.job').forEach((x) => x.close());
      }
      if (!r.job || ['laravel', 'node', 'python'].includes(type)) toast(`${d.name} is ready`);
      if (type === 'wordpress') credentials('WordPress is ready', 'Keep these details now: the password will not be shown again.', [['Admin page', `${site}/wp-admin/`], ['User', d.wp_user], ['Password', d.wp_password]]);
      if (type === 'phpmyadmin' && d.auth_user) credentials('phpMyAdmin is ready', 'The site asks for these first. The password will not be shown again.', [['Address', site], ['User', d.auth_user], ['Password', d.auth_password]]);
    }, { done: null });
    if (old) carry(old, f, [...old.elements].filter((x) => x.typed)); // the rest are the defaults of the other type
    for (const x of f.elements.type) x.onchange = () => { draw(x.value, f); box.querySelector('input:checked').focus(); };
    box.replaceChildren(f);
  };
  draw('php');
  dialog('Create web app', box);
  box.querySelector('[name=name]').focus();
}
