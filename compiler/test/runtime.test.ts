// The runtime against Node on the language and the built-ins: each program is a module whose `page()` returns a
// string, run by Node and by the Rust executor, and the two strings must be identical.
// Needs the release binary: `cargo build --release` (or LYITE_BIN pointing at one).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { translate } from '../src/translate.ts';

const here = import.meta.dirname;
const LYITE = process.env.LYITE_BIN ?? path.join(here, '..', '..', 'target', 'release', 'lyite');

/** `page()` of a module with this source, as Node answers it and as lyite answers it. */
async function both(source: string): Promise<{ node: string; lyite: string }> {
  const dir = fs.mkdtempSync(path.join(here, '.runtime-'));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), source);
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'esnext' }, include: ['*.mjs'] }));
    const program = translate({ tsconfig: path.join(dir, 'tsconfig.json'), entries: [{ file: path.join(dir, 'app.mjs'), name: 'page' }] });
    assert.deepEqual(program.problems, []);
    fs.writeFileSync(path.join(dir, 'program.json'), JSON.stringify(program));
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
    let ly: string;
    try {
      ly = execFileSync(LYITE, ['logic', path.join(dir, 'program.json'), 'page', path.join(dir, 'call.json')], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
    } catch (e: any) {
      ly = `FAILED ${String(e.stderr || e.message).trim()}`;
    }
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    return { node: String(await page()), lyite: ly };
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

/** A module whose `page()` runs each check and returns what each gave, or the message it threw. */
function checks(body: string, prelude = ''): string {
  return `${prelude}
export function page() {
  const out = [];
  const T = (f) => { try { out.push(f()); } catch (e) { out.push('threw ' + (e && e.constructor && e.constructor.name)); } };
${body}
  return JSON.stringify(out);
}
`;
}

async function sameAsNode(source: string): Promise<void> {
  const { node, lyite } = await both(source);
  assert.equal(lyite, node);
}

test('symbol-keyed properties: listed, copied and spread as JavaScript does', async () => {
  await sameAsNode(checks(`
  const s = Symbol('x');
  const s2 = Symbol('y');
  const o = { [s2]: 0, a: 1, [s]: 2, 1: 3 };
  T(() => Reflect.ownKeys(o).map(String).join());
  T(() => Reflect.ownKeys(o)[3] === s);
  T(() => Object.getOwnPropertySymbols(o).map(String).join());
  T(() => Object.getOwnPropertySymbols(o)[0] === s2);
  T(() => Object.getOwnPropertySymbols({}).length);
  T(() => ({ ...o })[s]);
  T(() => Reflect.ownKeys({ ...o }).length);
  T(() => Object.assign({}, o)[s]);
  T(() => Object.keys(o).join());
  T(() => JSON.stringify(o));
  T(() => { const r = []; for (const k in o) r.push(k); return r.join(); });
  T(() => { const r = []; for (const k in Object.create(o)) r.push(k); return r.join(); });
  T(() => Object.getOwnPropertyNames(o).join());
  T(() => Object.getOwnPropertyDescriptors(o)[s].value);
  T(() => { const { a, ...rest } = o; return rest[s]; });
  T(() => Reflect.ownKeys({ [Symbol.for('q')]: 1 })[0] === Symbol.for('q'));
  T(() => Reflect.ownKeys({ [Symbol.iterator]: 1 })[0] === Symbol.iterator);
  T(() => Symbol('x') === Symbol('x'));
  T(() => { Object.defineProperty(o, s2, { enumerable: false }); return [Reflect.ownKeys({ ...o }).length, Object.getOwnPropertySymbols(o).length]; });
  T(() => Reflect.ownKeys(new Proxy({}, { ownKeys: () => ['a', s] }))[1] === s);
  T(() => new Map([[s, 1]]).get(Object.getOwnPropertySymbols(o)[1]));
  `));
});

test('Number.prototype.toString with a radix, fractions and huge numbers included', async () => {
  await sameAsNode(checks(`
  for (const r of [2, 3, 7, 8, 16, 32, 36])
    for (const x of [0.5, -0.1, 3.14159, 1e-7, 255.255, 1e21, 2 ** 60 + 0.5, 123456789.123, -0, NaN, -Infinity, 5e-324, 1.7976931348623157e308, 0.1 + 0.2, 1 / 3])
      T(() => x.toString(r));
  T(() => (1).toString(1));
  T(() => (1).toString(37));
  T(() => (1).toString(NaN));
  T(() => (10).toString(16.9));
  `));
});

test('RegExp.escape', async () => {
  await sameAsNode(checks(`
  T(() => RegExp.escape('foo.bar'));
  T(() => RegExp.escape('1a,-=<>#&!%:;@~\\'\`"/\\\\^$*+?()[]{}|\\t\\n\\v\\f\\r x\\u00a0\\u2028\\ufeff\\u3000é'));
  T(() => RegExp.escape(''));
  T(() => RegExp.escape('Zz9'));
  T(() => new RegExp(RegExp.escape('a.b*c')).test('xa.b*cx'));
  T(() => RegExp.escape(1));
  T(() => RegExp.escape.length + RegExp.escape.name);
  `));
});

test('a default parameter reads the parameters before it; one after it, or itself, is in its temporal dead zone', async () => {
  await sameAsNode(checks(`
  T(() => (function (a, b = a + 1) { return b; })(1));
  T(() => (function (a = b, b) { return a; })(undefined, 2));
  T(() => (function (a = b, b) { return a; })(5, 2));
  T(() => (function (a = a) { return a; })());
  T(() => (function (a = a) { return a; })(3));
  T(() => ((a = () => b, b = 2) => a())());
  T(() => (function ({ x } = { x: y }, y = 1) { return x; })());
  T(() => (function (x = 1, { y } = { y: x + 1 }) { return y; })());
  T(() => (function (a, b = arguments.length) { return b; })(1));
  T(() => (function (a = 1, ...r) { return r.length; })(undefined, 2, 3));
  T(() => { var x = 'outer'; return (function (a = x) { var x = 'inner'; return a + x; })(); });
  T(() => { var x = 'outer'; return (function (a = () => x) { var x = 'inner'; return a() + x; })(); });
  T(() => { let y = 'o'; return (function (a = y) { let y = 'i'; function g() { return y; } return a + g(); })(); });
  T(() => (function (a = 1) { var a; return a; })());
  T(() => (function (a) { var a; return a; })(4));
  T(() => (function (a = 1) { var a = 2; return a; })());
  T(() => (function (a, b = 2) { if (a) { var c = a + b; } return c; })(1));
  `));
});

test('Map and Set iteration is live: added entries are visited, deleted ones skipped, clear() starts over', async () => {
  await sameAsNode(checks(`
  T(() => { const m = new Map([[1, 'a'], [2, 'b'], [3, 'c']]); const r = []; for (const [k] of m) { r.push(k); if (k === 1) { m.delete(2); m.set(4, 'd'); } } return r.join(); });
  T(() => { const s = new Set([1, 2, 3]); const r = []; for (const k of s) { r.push(k); if (k === 1) s.delete(1); if (k === 2) s.add(5); } return r.join(); });
  T(() => { const s = new Set([1, 2, 3]); const r = []; for (const k of s) { r.push(k); if (k === 2) { s.clear(); s.add(9); } } return r.join(); });
  T(() => { const s = new Set([1, 2]); const it = s.values(); const r = [it.next().value]; s.delete(1); s.delete(2); s.add(3); r.push(it.next().value, it.next().done); s.add(4); r.push(it.next().done); return r.join(); });
  T(() => { const m = new Map([[1, 1]]); const r = []; m.forEach((v, k) => { r.push(k); if (k < 5) m.set(k + 1, 0); }); return r.join(); });
  T(() => { const s = new Set([1, 2, 3, 4]); const r = []; s.forEach((v) => { r.push(v); s.delete(v + 1); }); return r.join(); });
  T(() => { const m = new Map([['a', 1], ['b', 2]]); const it = m.entries(); m.delete('a'); m.set('a', 3); return [...it].map(String).join('|'); });
  T(() => { const s = new Set([1, 2, 3]); const it = s[Symbol.iterator](); it.next(); s.delete(1); return [...it].join(); });
  T(() => { const s = new Set(['x']); const keys = s.keys(); const ents = s.entries(); return JSON.stringify([keys.next(), ents.next(), keys.next()]); });
  T(() => { const m = new Map([[1, 2]]); return Object.prototype.toString.call(m.keys()) + [...m.values()]; });
  T(() => { const s = new Set([1, 2, 3]); const r = []; for (const a of s) for (const b of s) { r.push('' + a + b); if (a === 1 && b === 1) s.delete(2); } return r.join(); });
  `));
});

test('a promise resolved with a thenable or a promise adopts it in jobs of its own, in the order Node runs them', async () => {
  await sameAsNode(`
export function page() {
  const log = [];
  const p1 = Promise.resolve(1);
  const p2 = new Promise((r) => r(p1));
  p2.then(() => log.push('p2'));
  p1.then(() => log.push('a')).then(() => log.push('b')).then(() => log.push('c')).then(() => log.push('d'));
  const th = { then(r) { log.push('then called'); r(5); } };
  const p3 = Promise.resolve().then(() => th);
  p3.then((v) => log.push('p3 ' + v));
  log.push('sync');
  new Promise((r) => r({ then(ok) { log.push('thenable job'); ok(1); } }));
  log.push('after');
  const p4 = Promise.reject(new Error('x'));
  const p5 = new Promise((r) => r(p4));
  p5.catch(() => log.push('p5 rejected'));
  p4.catch(() => log.push('p4 caught')).then(() => log.push('p4 then'));
  const pp = Promise.resolve(2);
  Object.defineProperty(pp, 'then', { get() { log.push('then read'); return Promise.prototype.then; } });
  new Promise((r) => r(pp));
  log.push('end');
  let w = Promise.resolve();
  for (let i = 0; i < 20; i++) w = w.then(() => {});
  return w.then(() => log.join(', '));
}
`);
});

test('a resolving function is no constructor, has length 1 and no name', async () => {
  await sameAsNode(checks(`
  let res, rej;
  new Promise((a, b) => { res = a; rej = b; });
  T(() => [res.length, res.name, rej.length, rej.name].join());
  T(() => new res());
  T(() => new [].map());
  T(() => new Math.max());
  `));
});
