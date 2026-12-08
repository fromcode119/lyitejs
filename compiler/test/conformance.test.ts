// What the translator accepts and how it translates JavaScript that Test262 and real React libraries showed it got
// wrong: invalid programs, BigInt, destructuring, tagged templates, strings the runtime cannot hold, a `var` read in
// its own initialiser, long operator runs, and packages imported from node_modules. Each program is rendered by
// React in Node and by the Rust executor, and the two must be identical.
// Needs the release binary: `cargo build --release` (or LYITE_BIN pointing at one).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { translate, type Program } from '../src/translate.ts';

process.env.NODE_ENV = 'production';
const here = import.meta.dirname;
const LYITE = process.env.LYITE_BIN ?? path.join(here, '..', '..', 'target', 'release', 'lyite');

/** A directory of files (`node_modules/...` included) under the test directory, removed when `body` ends. */
async function inDir(files: Record<string, string>, body: (dir: string) => Promise<void> | void): Promise<void> {
  const dir = fs.mkdtempSync(path.join(here, '.conformance-'));
  try {
    for (const [name, text] of Object.entries(files)) {
      fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
      fs.writeFileSync(path.join(dir, name), text);
    }
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, strict: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022', jsx: 'react-jsx' }, include: ['*.mjs', '*.ts'] }));
    await body(dir);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

function translated(dir: string, file = 'app.mjs', names = ['page']): Program {
  return translate({ tsconfig: path.join(dir, 'tsconfig.json'), entries: names.map((name) => ({ file: path.join(dir, file), name })) });
}

/** Runs an entry with lyite; its output, or what it failed with. */
function lyite(dir: string, program: Program, entry = 'page', args: unknown[] = []): string {
  fs.writeFileSync(path.join(dir, 'program.json'), JSON.stringify(program));
  fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args, env: {}, now: 0 }));
  try {
    return execFileSync(LYITE, ['logic', path.join(dir, 'program.json'), entry, path.join(dir, 'call.json')], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  } catch (e: any) {
    return `FAILED ${String(e.stderr || e.message).trim()}`;
  }
}

/** The page `app.mjs` exports, rendered by React and by lyite, which must agree; the translation has no problem. */
async function sameAsReact(dir: string, args: unknown[] = []): Promise<string> {
  const program = translated(dir);
  assert.deepEqual(program.problems, []);
  const { renderToString } = await import('react-dom/server');
  const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
  const expected = renderToString(page(...args));
  assert.equal(lyite(dir, program, 'page', args), expected);
  return expected;
}

test('a program that is not valid JavaScript is refused; a type error in a valid one is not', async () => {
  const invalid: Record<string, string> = {
    'redeclared.mjs': 'let a = 1; let a = 2; export const page = () => a;',
    'syntax.mjs': 'export const page = () => { var = 1; };',
    'break.mjs': 'export const page = () => { break; };',
    'cover-initializer.mjs': 'export const page = () => ({ a = 1 });',
    'label.mjs': 'export const page = () => { a: a: 1; };',
    'mixed-nullish.mjs': 'export const page = (a, b, c) => a || b ?? c;',
    'static-await.mjs': 'class C { static { function await() {} } } export const page = () => C;',
    'heritage-private.mjs': 'class C extends class { x = this.#f; } { #f; } export const page = () => C;',
    'async-await-name.mjs': 'export const page = async function () { var await; };',
  };
  await inDir(invalid, (dir) => {
    for (const file of Object.keys(invalid)) {
      const { problems } = translated(dir, file);
      assert.ok(problems.some((p) => p.startsWith(`${file}:1 invalid JavaScript`)), `${file}: ${problems.join('; ')}`);
    }
  });
  // Valid programs TypeScript's checker objects to: a type error, a static method named `constructor` that is a
  // generator or an accessor, `await` naming a function inside a static block, and a private method read from a
  // static method of its class.
  await inDir({
    'typed.ts': "const n: number = 'not a number' as unknown as string; export function page() { return String(n).length; }",
    'app.mjs': [
      'class A { static *constructor() {} static get constructor() { return 1; } }',
      'class B { static { (function await(await) {}); (() => { function await() {} }); } }',
      'L: var labelled = 1;',
      'class D { static async constructor() {} }',
      'class C { #f() { return 42; } static g(o) { return o.#f(); } }',
      'export function page() { return [typeof A, typeof B, C.g(new C())].join(); }',
    ].join('\n'),
  }, (dir) => {
    const typed = translated(dir, 'typed.ts');
    assert.deepEqual(typed.problems, []);
    assert.equal(lyite(dir, typed), '12');
    const program = translated(dir);
    assert.deepEqual(program.problems, []);
    assert.equal(lyite(dir, program), 'function,function,42');
  });
});

test('BigInt values: literals, arithmetic, comparison, conversion, typeof, and as text React renders', async () => {
  await inDir({
    'app.mjs': [
      "import { jsxs } from 'react/jsx-runtime';",
      'function caught(f) { try { return String(f()); } catch (e) { return e.constructor.name; } }',
      'export function page() {',
      '  const big = 2n ** 64n, n = 0x10n, sep = 1_000n;',
      '  const parts = [big, big * big - 1n, -7n / 2n, -7n % 2n, big >> 3n, -5n >> 1n, 1n << 70n, 6n & -3n, 6n | -3n, 6n ^ 3n, ~5n, -n, sep,',
      "    typeof big, typeof BigInt, String(n === 16n), String(1n == 1), String(1n == '1'), String(2n > 1), String(2n < '3'), String(0n ? 'yes' : 'no'),",
      "    big.toString(16), (255n).toString(2), BigInt('0x1f'), BigInt(' 42 '), BigInt(true), BigInt(-12), Number(2n ** 53n + 1n), BigInt.asIntN(8, 255n), BigInt.asUintN(8, -1n),",
      "    `${12n}`, 'x' + 3n, String([1n, 2n].includes(2n)), String(new Set([5n, 5n]).size),",
      "    caught(() => 1n + 1), caught(() => 1n / 0n), caught(() => BigInt(1.5)), caught(() => BigInt('x')), caught(() => 1n >>> 1n), caught(() => Math.abs(1n)), caught(() => 2n ** -1n)];",
      '  let i = 0n; i++; i += 2n;',
      "  return jsxs('p', { children: [parts.join(' '), ' ', i, 5n] });",
      '}',
    ].join('\n'),
  }, async (dir) => { await sameAsReact(dir); });
});

test('a BigInt is a primitive to the object built-ins: Object(), its prototype, JSON, setPrototypeOf, instanceof', async () => {
  await inDir({
    'app.mjs': [
      "import { jsxs } from 'react/jsx-runtime';",
      'function caught(f) { try { return String(f()); } catch (e) { return e.constructor.name; } }',
      'export function page() {',
      '  const w = Object(1n);',
      '  const parts = [typeof w, String(w instanceof BigInt), String(Object.getPrototypeOf(w) === BigInt.prototype), String(w.valueOf() === 1n), w + 1n, w.toString(16),',
      '    String(Object.getPrototypeOf(5n) === BigInt.prototype), Object.prototype.toString.call(3n), BigInt.length, String(BigInt.prototype.valueOf.call(7n) * 2n),',
      '    caught(() => Object.setPrototypeOf(1n, {}) === 1n), caught(() => JSON.stringify(1n)), caught(() => JSON.stringify({ a: [2n] })), caught(() => Object.keys(1n).length),',
      '    caught(() => Reflect.ownKeys(1n)), caught(() => Object.isFrozen(1n)), caught(() => BigInt.prototype.toString.call(1)),',
      "    String(new Number(1) instanceof Number), String(Object('a') instanceof String), String(new Boolean(false) instanceof Boolean)];",
      "  return jsxs('p', { children: parts.join(' ') });",
      '}',
    ].join('\n'),
  }, async (dir) => { await sameAsReact(dir); });
});

test('a BigInt past the size limit is a RangeError, refused before the work: asUintN, BigInt() of long text, **', async () => {
  await inDir({
    'app.mjs': [
      'function caught(f) { try { return typeof f(); } catch (e) { return e.constructor.name; } }',
      'export function page() {',
      '  return [',
      '    caught(() => BigInt.asUintN(2 ** 53 - 1, -1n)), caught(() => BigInt.asIntN(2 ** 53 - 1, -1n)), caught(() => BigInt.asUintN(2 ** 53 - 1, 5n)),',
      "    caught(() => BigInt('9'.repeat(100000))), caught(() => BigInt('0x' + 'f'.repeat(100000))), caught(() => BigInt('9'.repeat(1000))),",
      '    caught(() => 3n ** 50000n), caught(() => 2n ** 40000n), caught(() => 2n ** 100n),',
      '  ].join();',
      '}',
    ].join('\n'),
  }, (dir) => {
    const program = translated(dir);
    assert.deepEqual(program.problems, []);
    // A BigInt in JavaScript may be far larger; lyite's limit is 65536 bits.
    assert.equal(lyite(dir, program), 'RangeError,bigint,bigint,RangeError,RangeError,bigint,RangeError,RangeError,bigint');
  });
});

test('destructuring with computed names and rest elements that are patterns or places', async () => {
  await inDir({
    'app.mjs': [
      "import { jsx } from 'react/jsx-runtime';",
      'export function page(key) {',
      '  const { [key]: picked, [`${key}2`]: second = "default", ...rest } = { a: 1, b: 2, a2: undefined, c: 3 };',
      '  const [first, ...[x, y, ...[z]]] = [1, 2, 3, 4];',
      '  const f = ({ [key]: v }, [...{ length }]) => v + length;',
      '  const target = { list: null, value: null };',
      '  [, ...target.list] = [9, 8, 7];',
      '  ({ [key]: target.value } = { a: "set" });',
      '  let thrown = "none";',
      '  try { const { [(() => { throw new Error("key") })()]: never } = {}; } catch (e) { thrown = e.message; }',
      "  return jsx('p', { children: JSON.stringify({ picked, second, rest, first, x, y, z, f: f({ a: 5 }, 'abc'), target, thrown }) });",
      '}',
    ].join('\n'),
  }, async (dir) => { await sameAsReact(dir, ['a']); });
});

test('an object a parent constructor returns is `this` after super(), for the constructor, its arrows and its fields', async () => {
  await inDir({
    'app.mjs': [
      "import { jsxs } from 'react/jsx-runtime';",
      '// A callable instance, as unified makes its processor.',
      'class CallableInstance {',
      '  constructor(property) {',
      '    const proto = this.constructor.prototype;',
      '    const value = proto[property];',
      '    const apply = function (...a) { return value.apply(apply, a); };',
      '    Object.setPrototypeOf(apply, proto);',
      '    return apply;',
      '  }',
      '}',
      'class Processor extends CallableInstance {',
      "  tag = 'f:' + typeof this;",
      "  constructor() { super('copy'); this.attachers = [1, 2]; const count = () => this.attachers.length; this.n = count(); }",
      "  copy() { return 'copied ' + this.attachers.length + ' ' + this.n; }",
      '}',
      'class Plain extends Processor {}',
      '// unified writes its parent as a plain function, not a class.',
      'const Callable = function (property) { const value = this.constructor.prototype[property]; const apply = function () { return value.apply(apply, arguments); }; Object.setPrototypeOf(apply, this.constructor.prototype); return apply; };',
      "class Unified extends Callable { constructor() { super('copy'); this.ready = true; } copy() { return 'unified ' + this.ready; } }",
      'function Counter(n) { this.n = n; }',
      'class Counted extends Counter { constructor() { super(3); this.m = this.n * 2; } }',
      'class Other { constructor() { return { x: 1 }; } }',
      'class Sub extends Other { constructor() { const r = super(); this.y = r === this; } }',
      'class Kept extends Other { constructor() { super(); return undefined; } }',
      'export function page() {',
      '  const p = new Processor(), q = new Plain(), s = new Sub();',
      "  const parts = [typeof p, p(), p instanceof Processor, p.tag, typeof q, q(), q.tag, JSON.stringify(s), s instanceof Sub, JSON.stringify(new Kept()), new Unified()(), typeof new Unified(), new Counted().m, new Counted() instanceof Counter];",
      "  return jsxs('p', { children: parts.join(' ') });",
      '}',
    ].join('\n'),
  }, async (dir) => { await sameAsReact(dir); });
});

test('a tagged template gets its strings, frozen and the same array every time the place runs', async () => {
  await inDir({
    'app.mjs': [
      "import { jsx } from 'react/jsx-runtime';",
      'const seen = [];',
      'function tag(strings, ...values) { seen.push(strings); return strings.raw.join("|") + ":" + strings.join("|") + ":" + values.join(","); }',
      'const css = { prefix: "c-", rule(s, ...v) { return this.prefix + s.join(v[0]); } };',
      'const loose = (s) => String(s[0]) + "/" + s.raw[0];',
      'export function page() {',
      '  const out = [];',
      '  for (let i = 0; i < 2; i++) out.push(tag`a\\n${i}b${i * 2}`);',
      '  out.push(String(seen[0] === seen[1]), String(Object.isFrozen(seen[0])), String(Object.isFrozen(seen[0].raw)), Object.keys(seen[0]).join());',
      '  out.push(css.rule`x${"-"}y`, tag`plain`, loose`\\unicode`, String.raw`a\\nb${1}`);',
      "  return jsx('p', { children: out.join(' ') });",
      '}',
    ].join('\n'),
  }, async (dir) => { await sameAsReact(dir); });
});

test('a lone surrogate in a string is named where it is written, and the rest of the program still loads', async () => {
  await inDir({ 'app.mjs': "export function bad() { return '\\uD800'.length; }\nexport function page() { return 'fine'; }\n" }, (dir) => {
    const program = translated(dir, 'app.mjs', ['bad', 'page']);
    assert.match(program.problems.join('\n'), /app\.mjs:1 a string with a lone UTF-16 surrogate/);
    assert.equal(lyite(dir, program, 'page'), 'fine');
    assert.match(lyite(dir, program, 'bad'), /FAILED.*lone UTF-16 surrogate/);
  });
});

test('a date as a number is its time, and its UTC setters take the fields below theirs', async () => {
  await inDir({
    'app.mjs': [
      "import { jsxs } from 'react/jsx-runtime';",
      'const at = () => new Date(Date.UTC(2026, 2, 14, 12, 30, 15, 250));',
      'const set = (f) => { const d = at(); const r = f(d); return d.toISOString() + "=" + r; };',
      'export function page() {',
      '  const parts = [+at(), Number(at()) - at(), at() - new Date(0), String(at() > new Date(0)), String(at() <= new Date(0)), at().getUTCMilliseconds(),',
      '    set((d) => d.setUTCFullYear(2025, 0, 4)), set((d) => d.setUTCFullYear(2024)), set((d) => d.setUTCMonth(5, 30)), set((d) => d.setUTCDate(1)),',
      '    set((d) => d.setUTCHours(0, 0, 0, 0)), set((d) => d.setUTCMinutes(61, 2)), set((d) => d.setUTCSeconds(5, 999)), set((d) => d.setUTCMilliseconds(1)),',
      '    String(new Date(NaN).setUTCMonth(1)), new Date(NaN).setUTCFullYear(2020), at() + 0 === at().toString() + "0"];',
      "  return jsxs('p', { children: parts.join(' ') });",
      '}',
    ].join('\n'),
  }, async (dir) => { await sameAsReact(dir); });
});

test('a let, const or class read before its declaration has run is a ReferenceError, not a name further out', async () => {
  await inDir({
    'app.mjs': [
      'import { jsxs } from \'react/jsx-runtime\';',
      'const r = [];',
      'const t = (name, f) => { try { r.push(name + \':\' + String(f())); } catch (e) { r.push(name + \':\' + e.constructor.name + \':\' + e.message); } };',
      'var x = \'outer\';',
      'export function page() {',
      '  r.length = 0;',
      '  t(\'class-extends-self\', () => { var y = (class y extends y {}); return y; });',
      '  t(\'let-before\', () => { const read = () => z; const v = read(); let z = 1; return v; });',
      '  t(\'shadow\', () => { const f = () => x; { const g = f(); let x = 2; return g + x; } });',
      '  t(\'inner-before\', () => { { const v = x; let x = 3; return v; } });',
      '  t(\'typeof-tdz\', () => { { const v = typeof q; let q = 1; return v; } });',
      '  t(\'typeof-undeclared\', () => typeof nothingHere);',
      '  t(\'assign-before\', () => { { w = 5; let w; return w; } });',
      '  t(\'after\', () => { let a = 1; const b = () => a; return b(); });',
      '  t(\'class-static-self\', () => { class K { static me = K.name; } return K.me; });',
      '  t(\'closure-later\', () => { const f = () => later; let later = 7; return f(); });',
      '  t(\'fn-hoist\', () => { return h(); function h() { return \'h\'; } });',
      '  t(\'var-hoist\', () => { const v = vv; var vv = 1; return v; });',
      '  t(\'switch\', () => { switch (1) { case 0: let s = 1; break; case 1: try { return s; } catch (e) { return e.constructor.name; } } });',
      '  return jsxs(\'p\', { children: r.join(\' | \') });',
      '}',
    ].join('\n'),
  }, async (dir) => { await sameAsReact(dir); });
});

test('a var read in its own initialiser is undefined, and a long run of one operator loads and evaluates in order', async () => {
  const terms = Array.from({ length: 150 }, (_, i) => `c === ${i}`).join(' || ');
  const words = Array.from({ length: 150 }, (_, i) => `'${i % 10}'`).join(' + ');
  await inDir({
    'app.mjs': [
      "import { jsx } from 'react/jsx-runtime';",
      'var Kind = ((Kind2) => { Kind2.A = "a"; return Kind2; })(Kind || {});',
      'var Twice; (function (T) { T.B = "b"; })(Twice || (Twice = {}));',
      'const order = [];',
      'const note = (v) => (order.push(v), v);',
      'export function page(c) {',
      `  const hit = ${terms};`,
      `  const text = ${words};`,
      `  const sum = ${Array.from({ length: 40 }, (_, i) => `note(${i})`).join(' + ')};`,
      `  const first = ${Array.from({ length: 40 }, (_, i) => `note(${i % 3 === 2 ? 'null' : 0})`).join(' ?? ')};`,
      "  return jsx('p', { children: [Kind.A, Twice.B, String(hit), text, sum, String(first), order.length].join(' ') });",
      '}',
    ].join('\n'),
  }, async (dir) => {
    const program = translated(dir);
    assert.match(JSON.stringify(program), /"k":"chain"/);
    await sameAsReact(dir, [149]);
  });
});

test('packages from node_modules: JavaScript beside its types, re-exports through other packages, CommonJS, require', async () => {
  const pkg = (name: string, json: object) => ({ [`node_modules/${name}/package.json`]: JSON.stringify({ name, ...json }) });
  await inDir({
    // Types beside the code: the code is translated, never the declaration.
    ...pkg('dual', { type: 'module', exports: { '.': { types: './index.d.ts', default: './index.js' }, './*': { types: './lib/*.d.ts', default: './lib/*.js' } } }),
    'node_modules/dual/index.js': "export { format } from './lib/format.js';\nexport * as parts from './lib/parts.js';\n",
    'node_modules/dual/index.d.ts': "export declare function format(n: number): string;\nexport * as parts from './lib/parts.js';\n",
    'node_modules/dual/lib/format.js': "import { pad } from 'helper';\nexport function format(n) { return pad(String(n)); }\n",
    'node_modules/dual/lib/format.d.ts': 'export declare function format(n: number): string;\n',
    'node_modules/dual/lib/parts.js': "export const one = 'one';\nexport let two = 'two';\nexport class Three { get name() { return 'three'; } }\n",
    'node_modules/dual/lib/parts.d.ts': 'export declare const one: string;\nexport declare let two: string;\nexport declare class Three { get name(): string }\n',
    // A dependency whose types live in @types: its code is in its own directory.
    ...pkg('helper', { type: 'module', exports: { '.': { import: './index.js' } } }),
    'node_modules/helper/index.js': "export * from './src/pad.js';\n",
    'node_modules/helper/src/pad.js': "export function pad(s) { return s.padStart(4, '0'); }\n",
    ...pkg('@types/helper', { types: 'index.d.ts' }),
    'node_modules/@types/helper/index.d.ts': 'export declare function pad(s: string): string;\n',
    // CommonJS: a UMD build, a module.exports function, and requires between files.
    ...pkg('umd', { main: 'umd.min.js' }),
    'node_modules/umd/umd.min.js': '!function(t,e){"object"==typeof exports&&"undefined"!=typeof module?module.exports=e():t.umd=e()}(this,function(){var n=0;return function(x){return "umd:"+x+":"+(++n)}});\n',
    ...pkg('cjs', { main: 'index.js' }),
    'node_modules/cjs/index.js': "var helper = require('./helper');\nexports.twice = function (s) { return helper(s) + helper(s); };\nexports.self = this === module.exports;\n",
    'node_modules/cjs/helper.js': "module.exports = function (s) { return '[' + s + ']'; };\n",
    'app.mjs': [
      "import { jsx } from 'react/jsx-runtime';",
      "import { createRequire } from 'node:module';",
      "import { format, parts } from 'dual';",
      "import * as direct from 'dual/parts';",
      "import umd from 'umd';",
      "import cjs, { twice } from 'cjs';",
      'const require = createRequire(import.meta.url);',
      "const React = require('react');",
      "function Counter() { const [n] = React.useState(7); return React.createElement('b', null, n); }",
      'export function page() {',
      "  const text = [format(42), parts.one, parts.two, new parts.Three().name, direct.one, umd('a'), umd('b'), twice('x'), String(cjs.self)].join(' ');",
      "  return jsx('p', { children: [text, React.createElement(Counter)] });",
      '}',
    ].join('\n'),
  }, async (dir) => { await sameAsReact(dir); });
});

test('a declaration with no code behind it is refused, not run as an empty function or undefined', async () => {
  await inDir({
    'app.ts': [
      'declare function helper(): string;',
      'declare const value: string;',
      'declare class Thing { name: string }',
      'export function page() { return helper() + value + new Thing().name; }',
    ].join('\n'),
  }, (dir) => {
    const { problems } = translated(dir, 'app.ts');
    assert.equal(problems.filter((p) => /only a type declaration is available/.test(p)).length, 3, problems.join('\n'));
  });
});
