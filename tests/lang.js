// Checks how ui/lang.js translates, with the real Spanish texts: node tests/lang.js
const assert = require('assert'), fs = require('fs'), path = require('path');
const ui = path.join(__dirname, '../ui'), texts = JSON.parse(fs.readFileSync(ui + '/lang/es.json', 'utf8'));
const document = { documentElement: { style: { setProperty() {} } } };
const run = new Function('localStorage', 'navigator', 'document', 'fetch', fs.readFileSync(ui + '/lang.js', 'utf8') + '; return { tr, loadLanguage, lang };');
const load = async (languages, chosen = {}) => {
  const page = run(chosen, { languages }, document, async () => ({ json: async () => texts }));
  await page.loadLanguage();
  return page;
};
(async () => {
  const { tr, lang } = await load(['ca', 'es-MX', 'en']);
  assert.equal(lang, 'es');
  assert.equal(tr('Save'), 'Guardar');
  assert.equal(tr(' (done)'), ' ' + texts['(done)']); // keeps the spaces around
  assert.equal(tr('Backup of shop'), texts['Backup of {1}'].replace('{1}', 'shop'));
  assert.equal(tr('Settings of Staging'), texts['Settings of {1}'].replace('{1}', 'Staging')); // a name stays as it is, even if it is also a text
  assert.equal(tr('shop does not work: error 500'), texts['{1} does not work: {2}'].replace('{1}', 'shop').replace('{2}', 'error 500')); // a text inside another
  assert.equal(tr('Backup of $& a.b'), texts['Backup of {1}'].replace('{1}', () => '$& a.b'));
  for (const same of ['shop.example.com', '12 MB', '', 'constructor', 'Something nobody has translated']) assert.equal(tr(same), same);
  assert.equal(tr(7), 7);
  const english = await load(['es'], { lang: 'en' }); // the choice wins over the browser
  assert.equal(english.tr('Save'), 'Save');
  assert.equal((await load(['ja'])).lang, 'en');
  console.log('ok');
})().catch((e) => { console.error(e.message); process.exit(1); });
