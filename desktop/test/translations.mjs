// Keeps desktop/ui/i18n/en.json in step with the text in the page and the Android app, and checks
// that every translation keeps the placeholders and inline tags. Pass --write to update en.json.
import { readFile, readdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import vm from 'node:vm';

const root = path.resolve(import.meta.dirname, '../..');
const ui = path.join(root, 'desktop/ui');
const read = (file) => readFile(path.join(root, file), 'utf8');
const messages = new Set();
const problems = [];

const page = vm.createContext({});
vm.runInContext(await read('desktop/ui/i18n.js'), page);
const { eachMessage } = page;
const packLanguages = vm.runInContext('packLanguages', page);

// index.html is plain, well-formed HTML, so a tag matcher is enough to read its structure.
const voidTags = new Set(['meta', 'link', 'input', 'img', 'br']);
const entities = { amp: '&', lt: '<', gt: '>', quot: '"' };
const decode = (text) => text.replace(/&(\w+);/g, (whole, name) => entities[name] ?? whole);
function parse(html) {
  const element = (tagName, attributes = {}) => ({
    nodeType: 1, tagName, childNodes: [], getAttribute: (name) => attributes[name] ?? null,
    get children() { return this.childNodes.filter((node) => node.nodeType === 1); }
  });
  const top = element('top');
  const open = [top];
  for (const [part, close, tag, attributes] of html.matchAll(/<!--[^]*?-->|<!doctype[^>]*>|<(\/?)([a-z][\w-]*)((?:[^>"]|"[^"]*")*)>|[^<]+/gi)) {
    if (!tag) {
      if (!part.startsWith('<!')) open.at(-1).childNodes.push({ nodeType: 3, data: decode(part) });
    } else if (close) {
      const ended = open.pop();
      if (ended.tagName !== tag) throw new Error(`index.html closes <${ended.tagName}> with </${tag}>`);
    } else {
      const node = element(tag, Object.fromEntries([...attributes.matchAll(/([\w-]+)="([^"]*)"/g)].map(([, name, value]) => [name, decode(value)])));
      open.at(-1).childNodes.push(node);
      if (tag === 'template') { node.content = element('content'); open.push(Object.assign(node.content, { tagName: tag })); }
      else if (!voidTags.has(tag)) open.push(node);
    }
  }
  return top;
}
const find = (node, tag) => node.children.map((child) => child.tagName === tag ? child : find(child, tag)).find(Boolean);
eachMessage(find(parse(await read('desktop/ui/index.html')), 'body'), (text) => messages.add(text));

const app = await read('desktop/ui/app.js');
for (const [, text] of app.matchAll(/(?<![\w.$])t\('((?:[^'\\]|\\.)*)'/g)) messages.add(text.replace(/\\(.)/g, '$1'));

const shared = await read('desktop/ui/shared.js');
for (const group of Object.values(JSON.parse(shared.slice(shared.indexOf('{\n'), shared.lastIndexOf('};') + 1)))) {
  for (const text of Object.values(group)) for (const host of ['computer', 'phone']) messages.add(text.replaceAll('{host}', host));
}

const android = 'android/app/src/main/java';
for (const file of (await readdir(path.join(root, android), { recursive: true })).sort()) {
  if (!file.endsWith('.kt')) continue;
  const source = await read(path.join(android, file));
  for (const [, text] of source.matchAll(/(?<![\w.])tr\(\s*"((?:[^"\\]|\\.)*)"/g)) {
    if (/(?<!\\)\$/.test(text)) problems.push(`${file}: use {name} instead of $name in tr("${text}")`);
    messages.add(text.replace(/\\n/g, '\n').replace(/\\(.)/g, '$1'));
  }
}

const english = JSON.stringify(Object.fromEntries([...messages].map((text) => [text, text])), null, 2) + '\n';
if (process.argv.includes('--write')) await writeFile(path.join(ui, 'i18n/en.json'), english);
else if (await read('desktop/ui/i18n/en.json') !== english) problems.push('en.json is out of date. Run node desktop/test/translations.mjs --write.');

const marks = (text) => (text.match(/\{\w+\}|<\/?\d+\/?>|[<>{}]/g) || []).sort().join(' ');
const files = (await readdir(path.join(ui, 'i18n'))).filter((file) => file !== 'en.json').map((file) => file.replace('.json', '')).sort();
if (files.join() !== [...packLanguages].sort().join()) problems.push('packLanguages in i18n.js does not match the files in desktop/ui/i18n.');
const served = (await read('desktop/core/src/bin/headless.rs')).match(/languages!\(\s*([^)]*)\)/)[1].match(/[\w-]+/g);
if (files.join() !== served.sort().join()) problems.push('The languages in headless.rs do not match the files in desktop/ui/i18n.');
let count = 0;
for (const language of files) {
  for (const [text, translated] of Object.entries(JSON.parse(await read(`desktop/ui/i18n/${language}.json`)))) {
    count++;
    // A string that was removed from Pack may stay in a translation until Weblate cleans it up.
    if (translated && messages.has(text) && marks(translated) !== marks(text)) problems.push(`${language}: placeholders or tags changed in "${text}": "${translated}"`);
  }
}
for (const problem of problems) console.error(problem);
console.log(`${messages.size} English strings, ${count} translations in ${files.length} languages.`);
if (problems.length || !messages.size) process.exit(1);
