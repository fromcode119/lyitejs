// A TypeScript app translated to a logic program, run by the Rust executor and compared byte for byte with React.
// Needs the release binary: `cargo build --release` (or LYITE_BIN pointing at one).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import ts from 'typescript';
import { translate } from '../src/translate.ts';

// The React a server runs: the development build adds debugging text to the markup.
process.env.NODE_ENV = 'production';
const here = import.meta.dirname;
const FIXTURE = path.join(here, 'fixtures', 'translate');
const LYITE = process.env.LYITE_BIN ?? path.join(here, '..', '..', 'target', 'release', 'lyite');

/** The fixture as React runs it: each file compiled by TypeScript with the fixture's own options. */
async function reactPage(dir: string): Promise<(data: unknown) => string> {
  const options = ts.getParsedCommandLineOfConfigFile(path.join(FIXTURE, 'tsconfig.json'), {}, { ...ts.sys, onUnRecoverableConfigFileDiagnostic: () => {} })!.options;
  for (const file of fs.readdirSync(FIXTURE).filter((f) => f.endsWith('.tsx'))) {
    const out = ts.transpileModule(fs.readFileSync(path.join(FIXTURE, file), 'utf8'), { compilerOptions: { ...options, module: ts.ModuleKind.ESNext } });
    fs.writeFileSync(path.join(dir, file.replace(/\.tsx$/, '.mjs')), out.outputText.replace(/from '(\.\/[^']+)'/g, "from '$1.mjs'"));
  }
  return (await import(pathToFileURL(path.join(dir, 'app.mjs')).href)).page;
}

const DATA = [
  { title: 'Spring <sale>', image: 'hero.png', items: ['a', 'b', 'c'], body: 'Get **two** for **one**, ** not this **', publishedAt: '2026-11-10 07:07:49+00' },
  { title: 'Plain', image: 'data:image/png;base64,AA', items: ['only'], body: '**x**', publishedAt: '2026-01-02T03:04:05Z' },
];

test('a translated app renders exactly what React renders', async () => {
  const program = translate({ tsconfig: path.join(FIXTURE, 'tsconfig.json'), entries: [{ file: path.join(FIXTURE, 'app.tsx'), name: 'page' }] });
  assert.deepEqual(program.problems, []);
  // Inside the package, so the compiled fixture resolves `react` the way the app would.
  const dir = fs.mkdtempSync(path.join(here, '.translate-'));
  try {
    const page = await reactPage(dir);
    fs.writeFileSync(path.join(dir, 'program.json'), JSON.stringify(program));
    for (const [i, data] of DATA.entries()) {
      const expected = page(data);
      fs.writeFileSync(path.join(dir, `expected-${i}.html`), expected);
      fs.writeFileSync(path.join(dir, `call-${i}.json`), JSON.stringify({ args: [data], env: {}, now: 0 }));
      const out = execFileSync(LYITE, ['logic', path.join(dir, 'program.json'), 'page', path.join(dir, `call-${i}.json`), path.join(dir, `expected-${i}.html`)], { encoding: 'utf8' });
      assert.match(out, /^identical/, `${JSON.stringify(data)}\n${out}\nReact: ${expected}`);
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('lyite-compile build translates what a build file describes', () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const out = path.join(here, '.build-out');
  try {
    const log = execFileSync(process.execPath, [cli, 'build', path.join(FIXTURE, 'build.json')], { encoding: 'utf8' });
    assert.match(log, /entries home;/);
    const program = JSON.parse(fs.readFileSync(path.join(out, 'program.json'), 'utf8'));
    assert.deepEqual(Object.keys(program.entries), ['home']);
    assert.deepEqual(program.problems, []);
    // The program runs under the name the build file gave it.
    const call = path.join(out, 'call.json');
    fs.writeFileSync(call, JSON.stringify({ args: [DATA[1]], env: {}, now: 0 }));
    assert.match(execFileSync(LYITE, ['logic', path.join(out, 'program.json'), 'home', call], { encoding: 'utf8' }), /Plain/);
  } finally {
    fs.rmSync(out, { recursive: true, force: true });
  }
});

test('lyite-compile build names what is wrong with a build file', () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.build-bad-'));
  try {
    const file = path.join(dir, 'build.json');
    fs.writeFileSync(file, JSON.stringify({ tsconfig: 'tsconfig.json', entries: [], out: 'p.json' }));
    assert.throws(() => execFileSync(process.execPath, [cli, 'build', file], { encoding: 'utf8', stdio: 'pipe' }), /"entries" must list at least one entry/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('lyite-compile build writes large data beside the program, read only when a render uses it', () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.build-data-'));
  try {
    const words = (lang: string) => Object.fromEntries(Array.from({ length: 2000 }, (_, i) => [`word${i}`, `${lang} ${i}`]));
    fs.writeFileSync(path.join(dir, 'en.json'), JSON.stringify(words('en')));
    fs.writeFileSync(path.join(dir, 'bg.json'), JSON.stringify(words('bg')));
    fs.writeFileSync(path.join(dir, 'small.json'), JSON.stringify({ hello: 'world' }));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { jsx: 'react-jsx', module: 'esnext', moduleResolution: 'bundler', resolveJsonModule: true, strict: true }, include: ['*.tsx'] }));
    fs.writeFileSync(path.join(dir, 'app.tsx'), [
      "import en from './en.json';",
      "import bg from './bg.json';",
      "import small from './small.json';",
      "export function page(lang: string, key: string) { const words: Record<string, string> = lang === 'bg' ? bg : en; return <p>{words[key]} {small.hello}</p>; }",
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.tsx', export: 'page' }], out: 'out/program.json' }));
    execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    const text = fs.readFileSync(path.join(dir, 'out', 'program.json'), 'utf8');
    // The two dictionaries are files of their own; the small one stays in the program. The module texts
    // Function.prototype.toString reads are under src/.
    assert.deepEqual(fs.readdirSync(path.join(dir, 'out', 'program.data')).sort(), ['0.json', '1.json', 'src']);
    assert.ok(!text.includes('export function page'), 'the module texts are not in the program');
    assert.ok(!text.includes('en 1999') && !text.includes('bg 1999'), 'the dictionaries are not in the program');
    assert.ok(text.includes('world'));
    const call = path.join(dir, 'call.json');
    fs.writeFileSync(call, JSON.stringify({ args: ['bg', 'word1999'], env: {}, now: 0 }));
    assert.match(execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', call], { encoding: 'utf8' }), /<p>bg 1999<!-- --> <!-- -->world<\/p>/);
    // A new build replaces the files of the last one.
    fs.writeFileSync(path.join(dir, 'out', 'program.data', '7.json'), '{}');
    execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.deepEqual(fs.readdirSync(path.join(dir, 'out', 'program.data')).sort(), ['0.json', '1.json', 'src']);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('a built bundle translates as its source does: compiled JSX, class names, files beside a module', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.bundle-'));
  try {
    fs.mkdirSync(path.join(dir, 'i18n'));
    fs.writeFileSync(path.join(dir, 'i18n', 'en.json'), JSON.stringify({ hello: 'Hello', bye: 'Bye' }));
    // Files beside the module that it does not name stay behind, a dotfile above all.
    fs.writeFileSync(path.join(dir, '.env'), 'TOKEN=x');
    fs.writeFileSync(path.join(dir, 'i18n', 'de.json'), '{}');
    fs.writeFileSync(path.join(path.dirname(dir), path.basename(dir) + '.secret.json'), '{}');
    fs.symlinkSync(path.join(path.dirname(dir), path.basename(dir) + '.secret.json'), path.join(dir, 'i18n', 'out.json'));
    // What a bundler writes: `react/jsx-runtime` calls, a class expression that names itself in a static block,
    // `super(...arguments)`, and a dictionary read from beside the module through a Proxy when first used.
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx, jsxs, Fragment } from 'react/jsx-runtime';",
      "import { Component } from 'react';",
      "import { readFileSync } from 'node:fs';",
      'function lazyJson(url) {',
      '  let value;',
      "  const read = () => value ??= JSON.parse(readFileSync(new URL(url, import.meta.url), 'utf8'));",
      '  return new Proxy({}, { get: (_, key) => Reflect.get(read(), key), has: (_, key) => Reflect.has(read(), key), ownKeys: () => Reflect.ownKeys(read()),',
      '    getOwnPropertyDescriptor: (_, key) => ({ ...Reflect.getOwnPropertyDescriptor(read(), key), configurable: true }) });',
      '}',
      "const words = lazyJson('./i18n/en.json');",
      "const outside = './i18n/out.json';",
      'class Base extends Component { constructor(props) { super(props); this.base = props.n * 2; } }',
      'const _Greeting = class _Greeting2 extends Base {',
      '  static { this.registered = _Greeting2.register(); }',
      "  static register() { return 'yes'; }",
      '  constructor() { super(...arguments); this.extra = this.base + 1; }',
      '  render() {',
      "    return jsxs('p', { className: 'g', children: [words.hello, ' ', Object.keys(words).join(','), ' ', String('bye' in words), String('nope' in words), ' ', JSON.stringify(words), ' ', String(Object.prototype.hasOwnProperty.call(words, 'bye')), ' ', _Greeting2.registered, ' ', Intl.getCanonicalLocales(['EN-gb', 'sh', 'eng', 'bh-IN']).join(','), ' ', new Intl.DisplayNames(['en'], { type: 'language', fallback: 'none' }).of('fil'), ' ', String(new Intl.DisplayNames('en', { type: 'language', fallback: 'none' }).of('qaa')), ' ', ['zh-TW', 'ar', 'sr', 'sr-ME', 'und-RU', 'en'].map((t) => new Intl.Locale(t).maximize().toString()).join(','), ' ', String(new Intl.Locale('fil-PH').script), ' ', this.extra] });",
      '  }',
      '};',
      "export function page(n) { return jsxs(Fragment, { children: [jsx(_Greeting, { n }), jsx('i', { children: n }, 'k')] }); }",
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    assert.ok(fs.existsSync(path.join(dir, 'out', 'program.data', 'files', 'i18n', 'en.json')), 'the dictionary ships with the program');
    assert.deepEqual(fs.readdirSync(path.join(dir, 'out', 'program.data', 'files'), { recursive: true }).sort(), ['i18n', 'i18n/en.json'], 'only the file the module names ships');
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(page(5));
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [5], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    fs.rmSync(dir + '.secret.json', { force: true });
  }
});

test('a module variable that destructures its value translates, each name read from the value once made', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.destructure-'));
  try {
    // What a style library's bundle writes at the top of a module: helpers taken out of what a call returns.
    fs.writeFileSync(path.join(dir, 'helpers.mjs'), [
      'let calls = 0;',
      "export function helpers(name) { calls += 1; return { define: (v) => `${name}:${v}`, config: { size: 'md', tones: ['a', 'b', 'c'] }, made: () => calls }; }",
      "export const { define: defineCard, config: { size: cardSize = 'lg', tones: [firstTone, , ...otherTones] }, missing = 'none', made, ...restOfCard } = helpers('card');",
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsxs } from 'react/jsx-runtime';",
      "import { defineCard, cardSize, firstTone, otherTones, missing, made, restOfCard } from './helpers.mjs';",
      "const [head, ...tail] = ['x', 'y', 'z'];",
      "export function page(n) { return jsxs('p', { children: [defineCard(n), ' ', cardSize, ' ', firstTone, otherTones.join('+'), ' ', missing, ' ', made(), ' ', Object.keys(restOfCard).join(','), ' ', head, tail.length] }); }",
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(page(5));
    // The call ran once, however many names were taken out of what it returned.
    assert.match(expected, /card:5.*none<!-- --> <!-- -->1<!-- -->/);
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [5], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('a var belongs to its whole function, and a function may read a name declared below it', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.vars-'));
  try {
    // As library bundles write them: `var` inside blocks and loops, read after them and by closures made earlier.
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      'function make(flag) {',
      '  var read = function () { return cache.size + (flag ? sheet : 0); };',
      '  if (flag) { var sheet = 7; }',
      '  for (var i = 0; i < 3; i++) { var last = i; }',
      '  for (var key in { a: 1, b: 2 }) {}',
      '  try { var inTry = 1; } catch (e) { var inCatch = 2; }',
      '  var cache = { size: 40 };',
      '  const later = () => early();',
      '  const early = () => 2;',
      "  return [read(), i, last, key, inTry, inCatch === undefined ? 'u' : inCatch, sheet === undefined ? 'u' : sheet, later(), more()].join(',');",
      '}',
      // A setter in an object literal, a function expression calling itself by its name, `String.raw` under a name
      // of its own, and `require`, which an ES module does not have.
      'const raw = String.raw;',
      'let optional = 0;',
      "try { optional = require('nothing').default; } catch (_a) { optional = 'none'; }",
      'function more() {',
      '  const box = { value: 1, get current() { return this.value; }, set current(v) { this.value = v * 10; } };',
      '  box.current = 4;',
      '  var count = function countDown(n) { return n <= 0 ? 0 : 1 + countDown(n - 1); };',
      '  return [box.current, count(3), raw`a\\nb${box.value}c`, optional].join(\'|\');',
      '}',
      "export function page(flag) { return jsx('p', { children: make(flag) }); }",
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    for (const flag of [true, false]) {
      const expected = renderToString(page(flag));
      fs.writeFileSync(path.join(dir, 'expected.html'), expected);
      fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [flag], env: {}, now: 0 }));
      const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
      assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('a class that registers itself when its module runs is made then, though nothing names it', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.register-'));
  try {
    // As a library registers its default implementation: a static field calls the registry, and nothing else reads the class.
    fs.writeFileSync(path.join(dir, 'shell.mjs'), [
      'const found = [];',
      'export class Shell { static provide(impl) { found.push(impl.label); return true; } static all() { return found.join(\'+\'); } }',
      "export class Default { static label = 'default'; static registered = Shell.provide(Default); }",
      "class Extra { static label = 'extra'; static { Shell.provide(Extra); } }",
      // A static block acts at load whatever it calls, as one that registers translations does.
      "class Words { static add() { Shell.provide({ label: 'words' }); } static { Words.add(); } }",
      'class Quiet { static size = 3; static named = `q${Quiet.size}`; }',
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      "import { Shell } from './shell.mjs';",
      "export function page() { return jsx('p', { children: Shell.all() }); }",
      // A part the compiler does not translate is named as a problem, and the rest of the program still builds.
      'export const tagged = () => { debugger; return 1; };',
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }, { file: 'app.mjs', export: 'tagged' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json'), '--allow-problems'], { encoding: 'utf8' });
    assert.match(log, /unsupported statement .*debugger/);
    assert.doesNotMatch(log, /shell\.mjs:\d+ /);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(page());
    assert.equal(expected, '<p>default+extra+words</p>');
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('generators run lazily, close when left early, delegate, and drive the iterator helpers', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.generators-'));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      'const log = [];',
      'function* naturals() { let i = 0; try { while (true) yield i++; } finally { log.push(`closed at ${i}`); } }',
      'function* pairs(list) { for (const x of list) { const back = yield x; if (back) log.push(back); } return list.length; }',
      'function* both() { const n = yield* pairs([\'a\', \'b\']); yield n; }',
      'class Bag { constructor(items) { this.items = items; } *[Symbol.iterator]() { yield* this.items; } }',
      'export function page() {',
      '  log.length = 0;',
      '  const firstThree = [];',
      '  for (const n of naturals()) { if (n === 3) break; firstThree.push(n); }',
      '  const [a, b] = naturals();',
      '  const it = pairs([\'x\', \'y\']);',
      '  it.next();',
      '  it.next(\'sent\');',
      '  const picked = naturals().map((n) => n * 2).filter((n) => n % 3 === 0).take(3).toArray();',
      '  const bag = [...new Bag([1, 2, 3])].reverse();',
      '  return jsx(\'p\', { children: [firstThree.join(\',\'), a + b, [...both()].join(\'\'), picked.join(\',\'), bag.join(\'\'), log.join(\';\')].join(\' | \') });',
      '}',
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(page());
    assert.equal(expected, '<p>0,1,2 | 1 | ab2 | 0,6,12 | 321 | closed at 4;closed at 2;sent;closed at 7</p>');
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('an array, a map, a set and a string give iterator objects with next, their own prototype and tag', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.list-iterators-'));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      'export function page() {',
      '  const out = [];',
      '  const it = [1, 2][Symbol.iterator]();',
      '  out.push(typeof it.next, String(it.next().value), JSON.stringify(it.next()), JSON.stringify(it.next()));',
      "  const tag = (x) => Object.prototype.toString.call(x);",
      "  out.push(tag(it), tag(new Map().entries()), tag(new Set().values()), tag(''[Symbol.iterator]()));",
      '  const ap = Object.getPrototypeOf([][Symbol.iterator]());',
      '  const iteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf(Object.getPrototypeOf((function* () {})())));',
      "  out.push(Object.getPrototypeOf(ap) === iteratorPrototype, Object.getOwnPropertyNames(ap).join(), ap.next.name, ap.next.length);",
      "  out.push([...new Map([[1, 'a'], [2, 'b']]).entries()].join(';'), [...'héllo'].join('-'), Array.from(new Set([3, 4]).values()).join());",
      '  const live = [1]; const values = live.values(); live.push(2); out.push([...values].join());',
      "  out.push([...[5, 6].entries()].join(';'), [...[5, 6].keys()].join());",
      "  for (const [k, v] of new Map([['x', 1]])) out.push(k + v);",
      '  out.push(String([1, 2, 3].values().map((x) => x * 2).toArray()));',
      '  try { ap.next.call(new Map().entries()); } catch (e) { out.push(e.constructor.name); }',
      '  out.push(it[Symbol.iterator]() === it);',
      "  return jsx('p', { children: out.join(' | ') });",
      '}',
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(page());
    assert.match(expected, /\[object Array Iterator\]/);
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('a built-in method called with another this, numbers and dates written for a locale, and errors that keep their type', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.methods-'));
  try {
    // Compiled object rest reads `{}.hasOwnProperty` and calls it on another object; an icon passes its props on so.
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      'function without(source, excluded) {',
      '  var target = {};',
      '  for (var key in source) if ({}.hasOwnProperty.call(source, key)) { if (-1 !== excluded.indexOf(key)) continue; target[key] = source[key]; }',
      '  return target;',
      '}',
      'const slice = [].slice;',
      'function numbers(locale) {',
      '  return [1234.5, 12345.678, -9876.54321, 4.75, 0.05, -0.0001, 999.9996].map((x) => [',
      '    x.toLocaleString(locale), x.toLocaleString(locale, { maximumFractionDigits: 1 }),',
      '    x.toLocaleString(locale, { minimumFractionDigits: 2, maximumFractionDigits: 2 }), x.toFixed(2),',
      "  ].join(' ')).join(' | ');",
      '}',
      // Prices as a pricing page writes them: whole amounts without a fraction, in a try because a bad code throws.
      'function prices(locale) {',
      '  return [0, 9, 19.5, 1234.5, -42.125].flatMap((price) => ["USD", "EUR", "BGN", "JPY"].map((currency) => {',
      '    try { return new Intl.NumberFormat(locale, { style: "currency", currency, minimumFractionDigits: Number.isInteger(price) ? 0 : 2 }).format(price); }',
      '    catch (e) { return e.name; }',
      "  })).concat(new Intl.NumberFormat(locale, { style: 'percent', signDisplay: 'exceptZero' }).format(0.256),",
      "    new Intl.NumberFormat(locale, { notation: 'compact' }).format(1234567),",
      "    new Intl.NumberFormat(locale, { style: 'currency', currency: 'EUR', currencyDisplay: 'name' }).format(2),",
      "    JSON.stringify(new Intl.NumberFormat(locale, { style: 'currency', currency: 'EUR' }).formatToParts(-1234.5)),",
      "    (() => { try { return new Intl.NumberFormat(locale, { style: 'currency' }).format(1); } catch (e) { return e.name; } })()).join(' | ');",
      '}',
      // Dates as shops and course pages write them; every one names its time zone, so Node here writes the same.
      'const options = [undefined, { day: "numeric", month: "long", year: "numeric" }, { day: "numeric", month: "short", year: "numeric" },',
      '  { weekday: "long", day: "numeric", month: "long" }, { month: "long" }, { dateStyle: "long" }, { dateStyle: "medium" },',
      '  { hour: "2-digit", minute: "2-digit" }, { day: "numeric", month: "long", year: "numeric", hour: "2-digit", minute: "2-digit" },',
      '  { month: "long", year: "numeric" }, { weekday: "long", day: "numeric", month: "long", year: "numeric" }];',
      'function dates(locale) {',
      '  return [Date.UTC(2026, 0, 5, 7, 4, 9), Date.UTC(2026, 8, 5, 0, 4, 9), Date.UTC(2026, 11, 24, 19, 30)].flatMap((t) => {',
      '    const d = new Date(t);',
      '    return options.map((o) => { const z = { timeZone: "UTC", ...o };',
      '      return [d.toLocaleDateString(locale, z), d.toLocaleString(locale, z), o && o.dateStyle ? "" : d.toLocaleTimeString(locale, z)].join(" / "); })',
      '      .concat(d.toLocaleString(locale, { timeZone: "UTC", dateStyle: "long", timeStyle: "short" }));',
      "  }).concat(new Date(NaN).toLocaleDateString(locale)).join(' | ');",
      '}',
      // Errors keep their type: its constructor and name, and a class that extends one is written as one.
      "class ColorError extends Error { constructor(m) { super(m); this.name = 'ColorError'; } }",
      'function errors() {',
      "  const r = [String(new ColorError('c')), new RangeError('r') instanceof TypeError, new ColorError('c') instanceof Error];",
      '  try { undefined.y; } catch (e) { r.push(e.constructor === TypeError, e.constructor.name, e instanceof RangeError); }',
      "  return r.join(',');",
      '}',
      'export function page(locale) {',
      "  const props = without({ focusable: false, size: 1, className: 'icon' }, ['size']);",
      "  return jsx('div', { children: [jsx('svg', props), slice.call([1, 2, 3], 1).join(','), Object.prototype.toString.bind([])(), numbers(locale), prices(locale), dates(locale), errors()] });",
      '}',
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    for (const locale of ['bg', 'en-US']) {
      const expected = renderToString(page(locale));
      fs.writeFileSync(path.join(dir, 'expected.html'), expected);
      fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [locale], env: {}, now: 0 }));
      const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
      assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('a component library runs as in React: its modules\' top-level code, useId, and the built-ins it reaches for', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.library-'));
  try {
    // A package as style libraries ship one: an ES module build beside a CommonJS one, and a module that decides
    // at its top level whether it runs in a browser.
    const pkg = path.join(dir, 'node_modules', 'styled-lib');
    fs.mkdirSync(path.join(pkg, 'dist'), { recursive: true });
    fs.writeFileSync(path.join(pkg, 'package.json'), JSON.stringify({ name: 'styled-lib', version: '1.0.0', exports: { '.': { module: './dist/lib.esm.js', import: './dist/lib.cjs.mjs', default: './dist/lib.cjs.js' } } }));
    // The same library in both builds, as a package ships it; Node runs the CommonJS one, a translation the other.
    fs.writeFileSync(path.join(pkg, 'dist', 'lib.cjs.js'), [
      "var isBrowser = typeof document !== 'undefined';",
      "var withCache = function (f) { return function () { return f('browser'); }; };",
      "if (!isBrowser) { withCache = function (f) { return function () { return f('server'); }; }; }",
      'exports.withCache = withCache;',
    ].join('\n'));
    fs.writeFileSync(path.join(pkg, 'dist', 'lib.cjs.mjs'), "export { withCache } from './lib.cjs.js';");
    fs.writeFileSync(path.join(pkg, 'dist', 'lib.esm.js'), [
      "var isBrowser = typeof document !== 'undefined';",
      "var withCache = function (f) { return function () { return f('browser'); }; };",
      "if (!isBrowser) { withCache = function (f) { return function () { return f('server'); }; }; }",
      'export { withCache };',
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx, jsxs } from 'react/jsx-runtime';",
      "import { useId } from 'react';",
      "import { withCache } from 'styled-lib';",
      'class ColorError extends Error { constructor(m) { super(m); this.name = "ColorError"; } }',
      "const where = withCache((mode) => mode);",
      'function hash(s) { let h = 0; for (let i = 0; i < s.length; i++) h = Math.imul(31, h) + s.charCodeAt(i) | 0; return h >>> 0; }',
      'function rest(f) { return f.length; }',
      "const root = Function('return this')();",
      'function Field({ label }) { const id = useId(); const hint = useId(); return jsxs("label", { htmlFor: id, children: [label, jsx("i", { id: hint })] }); }',
      'export function page(n) {',
      "  let error = ''; try { throw new ColorError('bad'); } catch (e) { error = e.name + ':' + e.message; }",
      "  const keys = Object.keys(Object.getOwnPropertyDescriptors({ a: 1, get b() { return 2; } })).join('');",
      "  const info = [where(), hash('emotion'), rest((a, b, c = 1) => a), typeof root, error, keys].join(',');",
      "  return jsxs('main', { children: [info, Array.from({ length: n }, (_, i) => jsx(Field, { label: 'f' + i }, i))] });",
      '}',
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    const { renderToString } = await import('react-dom/server');
    // React is resolved from the package, the library from beside the app: as the app imports them.
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    for (const n of [2, 40]) {
      const expected = renderToString(page(n));
      assert.match(expected, /^<main>server,/);
      fs.writeFileSync(path.join(dir, 'expected.html'), expected);
      fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [n], env: {}, now: 0 }));
      const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
      assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('string and regular-expression built-ins answer as JavaScript does, in ASCII text and beyond it', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.strings-'));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      'const AT = [undefined, -1, 0, 1, 2.7, 3, 99, NaN, -99];',
      "const NEEDLES = ['', 'a', 'b', 'ab', 'ñ', '😀', 'zz'];",
      'function row(s) {',
      '  const out = [];',
      '  for (const i of AT) {',
      '    out.push(s.charAt(i), s.charCodeAt(i), s.at(i), s.slice(i), s.slice(1, i), s.substring(i), s.substring(i, 1), s.substr(i, 2));',
      '    for (const n of NEEDLES) out.push(s.indexOf(n, i), s.lastIndexOf(n, i), s.startsWith(n, i), s.endsWith(n, i));',
      '  }',
      '  for (const n of NEEDLES) out.push(s.indexOf(n), s.lastIndexOf(n), s.startsWith(n), s.endsWith(n), s.includes(n));',
      '  out.push(s.trim(), s.trimStart(), s.trimEnd(), s.toLowerCase(), s.toUpperCase());',
      '  out.push(s[0], s[1], s[5], s[99], s.length);',
      '  const g = /b/g; out.push(g.test(s), g.lastIndex, g.test(s), g.lastIndex, g.test(s), g.lastIndex);',
      '  out.push(/(a)(b)?/.test(s), /^(?:x|A)/i.test(s), /c$/.test(s));',
      "  out.push(s.replace(/b/g, '[$&]'), s.replace(/a|ñ/, (m, at) => m + at), s.replace(/(a)/g, '<$1>'), s.replace(/x*/g, '-'));",
      '  out.push(s.split(/b/), s.split(/(b)/), s.match(/b/g), s.match(/b/), s.search(/c/));',
      '  return out;',
      '}',
      "export function page(texts) { return jsx('main', { children: JSON.stringify(texts.map(row)) }); }",
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const texts = ['', 'abc', '  Ab bA\t', 'añbécb', 'ABab', 'b'.repeat(70) + 'é', '\u00a0x\ufeff'];
    const expected = renderToString(page(texts));
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [texts], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('a program built against a prelude uses what the prelude exposes, translated once', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.prelude-'));
  try {
    // The prelude: a module with state set up when it is evaluated, and a dictionary large enough to be written
    // beside the prelude rather than into it.
    fs.writeFileSync(path.join(dir, 'words.json'), JSON.stringify({ hello: 'Hello', filler: 'x'.repeat(20000) }));
    fs.writeFileSync(path.join(dir, 'ui.mjs'), [
      "import { jsxs } from 'react/jsx-runtime';",
      "import words from './words.json' with { type: 'json' };",
      'export const registry = [];',
      "registry.push('booted');",
      "export function Badge({ label }) { return jsxs('b', { children: [label, ' ', registry.length, ' ', words.hello] }); }",
    ].join('\n'));
    // The app, which imports the prelude's module by the specifier the prelude exposes.
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      "import { Badge } from './ui.mjs';",
      "export function page(n) { return jsx('p', { children: jsx(Badge, { label: 'n' + n }) }); }",
    ].join('\n'));
    const tsconfig = (include: string) => ({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022', resolveJsonModule: true }, include: [include] });
    fs.writeFileSync(path.join(dir, 'tsconfig.prelude.json'), JSON.stringify(tsconfig('ui.mjs')));
    fs.writeFileSync(path.join(dir, 'tsconfig.app.json'), JSON.stringify(tsconfig('app.mjs')));
    fs.writeFileSync(path.join(dir, 'prelude.json'), JSON.stringify({ tsconfig: 'tsconfig.prelude.json', entries: [], expose: [{ specifier: './ui.mjs', from: 'app.mjs' }], out: 'pre/prelude.json' }));
    fs.writeFileSync(path.join(dir, 'app.json'), JSON.stringify({ tsconfig: 'tsconfig.app.json', entries: [{ file: 'app.mjs', export: 'page' }], link: 'pre/prelude.json', out: 'out/app.json' }));
    assert.doesNotMatch(execFileSync(process.execPath, [cli, 'build', path.join(dir, 'prelude.json')], { encoding: 'utf8' }), /could not be translated/);
    assert.doesNotMatch(execFileSync(process.execPath, [cli, 'build', path.join(dir, 'app.json')], { encoding: 'utf8' }), /could not be translated/);
    const app = JSON.parse(fs.readFileSync(path.join(dir, 'out', 'app.json'), 'utf8'));
    assert.equal(app.link, '../pre/prelude.json');
    assert.ok(!Object.keys(app.globals).some((id) => id.includes('ui.mjs')), 'the prelude is not translated into the app');
    assert.ok(fs.readdirSync(path.join(dir, 'pre', 'prelude.data')).length > 0, 'the dictionary is a data file of the prelude');
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(page(5));
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [5], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'app.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('for…in visits own then inherited enumerable keys, as JavaScript orders and skips them', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.for-in-'));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      'const keys = (o) => { const out = []; for (const k in o) out.push(k); return out.join(","); };',
      'class Base { constructor() { this.b = 1; } method() {} get acc() { return 1; } static s() {} }',
      'class Child extends Base { constructor() { super(); this.c = 2; } other() {} }',
      'export function page(n) {',
      '  const out = [];',
      "  const grand = { g: 1, shared: 'g', 2: 'two' };",
      "  const parent = Object.create(grand); parent.p = 1; parent.shared = 'p'; parent[1] = 'one';",
      "  Object.defineProperty(parent, 'hiddenParent', { value: 1 });",
      "  Object.defineProperty(grand, 'hiddenParent', { value: 2, enumerable: true });",
      "  const child = Object.create(parent); child.z = 1; child[10] = 'ten'; child.a = 2; child[n] = 'n';",
      "  Object.defineProperty(child, 'hidden', { value: 3 });",
      "  Object.defineProperty(child, 'shown', { value: 4, enumerable: true });",
      "  Object.defineProperty(child, 'g', { value: 5, enumerable: false });",
      '  out.push(keys(child), Object.keys(child).join(","), JSON.stringify(child), String(child.propertyIsEnumerable("hidden")));',
      '  out.push(keys(new Child()), keys(Child), keys(Base.prototype), keys(function f() {}));',
      '  const del = { a: 1, b: 2, c: 3, d: 4 }; const seen = [];',
      '  for (const k in del) { seen.push(k); if (k === "a") { delete del.c; } }',
      '  const delProto = Object.create({ x: 1, y: 2 }); delProto.own = 1; const seen2 = [];',
      '  for (const k in delProto) { seen2.push(k); if (k === "own") delete Object.getPrototypeOf(delProto).y; }',
      "  out.push(seen.join(','), seen2.join(','), keys([7, 8]), keys('ab'), keys(5), keys(null));",
      '  const d = Object.getOwnPropertyDescriptor(child, "hidden"); out.push(String(d.enumerable), String(Object.getOwnPropertyDescriptor(child, "z").enumerable));',
      '  const spread = { ...child }; out.push(Object.keys(spread).join(","));',
      "  let tw = ''; outer: for (const k in { a: 1, b: 2 }) { for (const j in { x: 1, y: 2 }) { if (j === 'y') continue outer; tw += k + j; } } out.push(tw);",
      "  return jsx('pre', { children: out.join('\\n') + topLevel });",
      '}',
    ].join('\n'));
    // The tree walk runs code at the top of a module: the same loop there.
    fs.appendFileSync(path.join(dir, 'app.mjs'), "\nconst top = Object.create({ up: 1, own: 0 }); top.own = 1; delete top.nothing;\nconst topKeys = [];\nfor (const k in top) topKeys.push(k);\nexport const topLevel = topKeys.join(',');\n");
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(page(3));
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [3], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

/** Builds `lines` as a page module and checks lyite renders what React renders for `page(3)`. */
async function rendersAsReact(prefix: string, lines: string[]) {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, prefix));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), lines.join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(page(3));
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [3], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

test('a descriptor without a value changes only the attributes and keeps the value, as Babel\'s class helpers rely on', async () => {
  await rendersAsReact('.define-keep-', [
    "import { jsx } from 'react/jsx-runtime';",
    'function Shape() {} Shape.prototype.area = function () { return 4; };',
    'function _createClass(C) { Object.defineProperty(C, "prototype", { writable: false }); return C; }',
    'class Box { size() { return 2; } }',
    'export function page(n) {',
    '  const proto = Shape.prototype; _createClass(Shape); _createClass(Box);',
    '  const o = { a: n }; Object.defineProperty(o, "a", { enumerable: false });',
    '  const d = Object.getOwnPropertyDescriptor(Shape, "prototype");',
    '  const out = [Shape.prototype === proto, new Shape().area(), typeof Box.prototype, new Box().size(), d.writable, o.a, Object.keys(o).length];',
    "  return jsx('pre', { children: out.join(',') });",
    '}',
  ]);
});

test('a built-in instance finds its constructor on its prototype, so new value.constructor(...) makes another', async () => {
  await rendersAsReact('.builtin-ctor-', [
    "import { jsx } from 'react/jsx-runtime';",
    'function constructFrom(date, value) { return new date.constructor(value); }',
    'export function page(n) {',
    '  const pairs = [[new Date(0), Date], [[], Array], [new Map(), Map], [new Set(), Set], [/a/, RegExp], [new Error("x"), Error], [new TypeError("x"), TypeError],',
    '    [new WeakMap(), WeakMap], [Promise.resolve(1), Promise], [n, Number], ["s", String], [true, Boolean], [function () {}, Function], [{}, Object]];',
    '  const out = pairs.map(([v, C]) => v.constructor === C);',
    '  out.push(constructFrom(new Date(5), n * 1000).getTime(), Object.prototype.hasOwnProperty.call(Date.prototype, "constructor"), Object.prototype.hasOwnProperty.call(new Date(0), "constructor"));',
    "  return jsx('pre', { children: out.join(',') });",
    '}',
  ]);
});

test('a dynamically imported chunk evaluates the chunks it imports first, so their top-level decorators run', async () => {
  const cli = path.join(here, '..', 'src', 'cli.ts');
  const dir = fs.mkdtempSync(path.join(here, '.chunks-'));
  try {
    // What a bundler writes for a component whose `declare`d props are read through a legacy property decorator:
    // the fields are gone, and the decorator installs a getter on the prototype from the chunk's top level.
    fs.writeFileSync(path.join(dir, 'base.mjs'), [
      "import { Component } from 'react';",
      'export class View extends Component { constructor(props) { super(props); this.ready = true; } }',
      'export function field(target, key) {',
      '  Object.defineProperty(target, key, { configurable: true, enumerable: true, get() { return this.props?.[key]; } });',
      '}',
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'window.mjs'), [
      "import { jsx, jsxs } from 'react/jsx-runtime';",
      "import { View, field } from './base.mjs';",
      'var __defProp = Object.defineProperty;',
      'var __getOwnPropDesc = Object.getOwnPropertyDescriptor;',
      'var __decorateClass = (decorators, target, key, kind) => {',
      '  var result = kind > 1 ? void 0 : kind ? __getOwnPropDesc(target, key) : target;',
      '  for (var i = decorators.length - 1, decorator; i >= 0; i--)',
      '    if (decorator = decorators[i]) result = (kind ? decorator(target, key, result) : decorator(result)) || result;',
      '  if (kind && result) __defProp(target, key, result);',
      '  return result;',
      '};',
      'class Window extends View {',
      '  render() {',
      "    const code = String(this.code ?? '').trim();",
      '    if (!code) return null;',
      "    const title = String(this.title ?? '').trim();",
      "    return jsxs('div', { className: 'win', children: [title ? jsx('span', { children: title }) : null, jsx('pre', { children: code }), String(this.ready)] });",
      '  }',
      '}',
      "__decorateClass([field], Window.prototype, 'title', 2);",
      "__decorateClass([field], Window.prototype, 'code', 2);",
      'export { Window };',
    ].join('\n'));
    // The chunk the app imports on demand; it imports the window chunk statically.
    fs.writeFileSync(path.join(dir, 'section.mjs'), [
      "import { jsx, jsxs } from 'react/jsx-runtime';",
      "import { Window } from './window.mjs';",
      "export function Section({ code }) { return jsxs('section', { children: [jsx('h2', { children: 'Commands' }), jsx(Window, { title: 'terminal', code })] }); }",
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'app.mjs'), [
      "import { jsx } from 'react/jsx-runtime';",
      "export async function page(code) { const { Section } = await import('./section.mjs'); return jsx(Section, { code }); }",
    ].join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    const expected = renderToString(await page('lyite build  '));
    assert.match(expected, /<pre>lyite build<\/pre>/);
    fs.writeFileSync(path.join(dir, 'expected.html'), expected);
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: ['lyite build  '], env: {}, now: 0 }));
    const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
    assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
