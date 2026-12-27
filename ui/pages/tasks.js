// Cron jobs and workers, of one web app or of all of them.
// How many copies of a worker are running.
const copiesUp = (w) => tag(`${w.running} of ${w.procs} running`, w.running >= w.procs ? 'ok' : w.running || w.auto_start ? 'bad' : '');
const SCHEDULES = [['* * * * *', 'Every minute'], ['*/5 * * * *', 'Every 5 minutes'], ['*/30 * * * *', 'Every 30 minutes'], ['0 * * * *', 'Every hour'], ['0 3 * * *', 'Every night at 3:00'], ['0 3 * * 1', 'Mondays at 3:00'], ['0 3 1 * *', 'The first day of the month at 3:00']];
const everyName = (s) => SCHEDULES.find(([k]) => k === s)?.[1];
function cronForm(app, c = { schedule: '*/5 * * * *', command: '' }) {
  const f = form([field('Runs', '', everyName(c.schedule) ? c.schedule : '', { options: [...SCHEDULES, ['', 'Another schedule']] }), field('Schedule', 'schedule', c.schedule, { required: true, hint: 'Minute, hour, day, month, weekday, in the time of the server. Also @daily, @hourly…' }),
    field('Command', 'command', c.command, { required: true, class: 'wide', hint: `Runs in the folder of ${app}, as its user.` })], c.id ? 'Save' : 'Add cron job', (d) => c.id ? api('PATCH', `apps/${app}/crons/${c.id}`, d) : api('POST', `apps/${app}/crons`, d));
  const often = f.querySelector('select'), schedule = f.elements.schedule;
  often.onchange = () => { if (often.value) schedule.value = often.value; else schedule.focus(); };
  schedule.oninput = () => { often.value = everyName(schedule.value) ? schedule.value : ''; };
  return withCheck(f, 'apps/' + app, 'command');
}
const workerForm = (app, w = { command: '', procs: 1, directory: '', auto_start: 1, auto_restart: 1, stop_signal: 'TERM', stop_seconds: 90 }) => withCheck(form([field('Command', 'command', w.command, { required: true, class: 'wide', placeholder: 'php artisan queue:work' }), field('Copies', 'procs', w.procs, { type: 'number', min: 1, max: 20 }),
  field('Folder', 'directory', w.directory, { hint: `Inside the folder of ${app}. Empty: that one.` }),
  field('Start with the server and after each deployment', 'auto_start', w.auto_start, { type: 'checkbox' }), field('Start again if it stops', 'auto_restart', w.auto_restart, { type: 'checkbox' }),
  field('Signal to stop', 'stop_signal', w.stop_signal, { options: ['TERM', 'INT', 'QUIT', 'HUP', 'USR1', 'USR2'] }), field('Seconds to stop', 'stop_seconds', w.stop_seconds, { type: 'number', min: 1, max: 3600, hint: 'After them it is closed by force. For a queue, more than its longest job.' })],
w.id ? 'Save' : 'Add worker', (d) => w.id ? api('PATCH', `apps/${app}/workers/${w.id}`, d) : api('POST', `apps/${app}/workers`, d)), 'apps/' + app, 'command');
const lastRun = (c) => c.last ? [c.last.code ? tag(`Failed (${c.last.code})`, 'bad') : tag('Correct', 'ok'), ` ${clock(c.last.at)}, ${c.last.seconds} s`] : h('span', { class: 'muted' }, 'Not yet');
const cronList = (list, add, all) => listing([all && 'Web app', 'Schedule', 'Command', 'Last run', ''].filter((t) => typeof t === 'string'), list.map((c) => { const url = `apps/${c.app}/crons/${c.id}`; return row(...[all && h('a', { href: `#/apps/${c.app}/tasks/cron` }, c.app), everyName(c.schedule) ? h('span', { title: c.schedule }, everyName(c.schedule)) : h('code', {}, c.schedule), wrap(c.command), h('td', {}, lastRun(c)),
  end(btn('Run now', () => api('POST', url, {})), ' ', menu(`Actions of ${c.command}`, h('button', { type: 'button', onclick: () => dialog('Edit cron job', cronForm(c.app, c)) }, 'Edit'), h('a', { href: `#/apps/${c.app}/logs/cron` }, 'Log'),
    btn('Delete', () => api('DELETE', url), { class: 'danger', confirm: 'Delete this cron job?', done: 'Deleted' })))].filter(Boolean)); }), 'No cron jobs yet.', add);
const workerList = (list, add, all) => [h('p', { class: 'muted' }, 'Processes that stay running in the background: queues, Node servers…'),
  listing([all && 'Web app', 'Command', 'Status', ''].filter((t) => typeof t === 'string'), list.map((w) => { const url = 'apps/' + w.app, action = (a, done) => [() => api('POST', `${url}/workers/${w.id}`, { action: a }), { done }]; return row(...[all && h('a', { href: `#/apps/${w.app}/tasks/supervisor` }, w.app), wrap(w.command), copiesUp(w),
    end(btn('Log', () => workerLog(w), { stay: true, done: null }), ' ', w.running ? btn('Restart', ...action('restart', 'Restarted')) : btn('Start', ...action('start', 'Started')), ' ', menu(`Actions of ${w.command}`, h('button', { type: 'button', onclick: () => dialog('Edit worker', workerForm(w.app, w)) }, 'Edit'),
      w.running > 0 && btn('Stop', ...action('stop', 'Stopped')), btn('Delete', () => api('POST', `${url}/workers/${w.id}`, { action: 'delete' }), { class: 'danger', confirm: 'Stop and delete this worker?', done: 'Deleted' })))].filter(Boolean)); }), 'No workers yet.', add)];
// Its latest lines, and the new ones while it is open.
async function workerLog(w) {
  const read = () => api('GET', `apps/${w.app}/logs/worker-${w.id}`), pre = h('pre', {}, await read() || 'Empty'), d = dialog('Worker log', h('p', { class: 'mono' }, w.command), pre);
  d.classList.add('job');
  pre.scrollTop = pre.scrollHeight;
  const timer = setInterval(async () => {
    if (!d.open) return clearInterval(timer);
    const text = await read().catch(() => null), below = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 20;
    if (text && text !== pre.textContent) { pre.textContent = text; if (below) pre.scrollTop = pre.scrollHeight; }
  }, 3000);
}
// Asks which web app first, and then shows the form for it.
function forApp(apps, make) {
  const box = h('div'), which = field('Web app', 'app', '', { options: apps.map((a) => a.name) }), select = which.querySelector('select'), draw = () => box.replaceChildren(make(select.value));
  select.onchange = draw; draw();
  return [h('div', { class: 'grid' }, which), h('br'), box];
}
const gathered = (title, path, list, add, make) => async () => {
  const [rows, apps] = await Promise.all([api('GET', path), api('GET', 'apps')]);
  return [head(title), section(null, list(rows, apps.length ? creator(add, () => forApp(apps, make)) : h('a', { class: 'button', href: '#/apps' }, 'Create a web app first'), true))];
};
const cronsPage = gathered('Cron jobs', 'crons', cronList, 'Add cron job', cronForm);
const workersPage = gathered('Supervisor', 'workers', workerList, 'Add worker', workerForm);
