// The runtime against Node on the language and the built-ins: each program is a module whose `page()` returns a
// string, run by Node and by the Rust executor, and the two strings must be identical.
// Needs the release binary: `cargo build --release` (or LYITE_BIN pointing at one).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync, spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { translate } from '../src/translate.ts';

const here = import.meta.dirname;
const LYITE = process.env.LYITE_BIN ?? path.join(here, '..', '..', 'target', 'release', 'lyite');

/** `page()` of a module with this source, as Node answers it and as lyite answers it. */
async function both(source: string): Promise<{ node: string; lyite: string; stderr: string }> {
  const dir = fs.mkdtempSync(path.join(here, '.runtime-'));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), source);
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'esnext' }, include: ['*.mjs'] }));
    const program = translate({ tsconfig: path.join(dir, 'tsconfig.json'), entries: [{ file: path.join(dir, 'app.mjs'), name: 'page' }] });
    assert.deepEqual(program.problems, []);
    fs.writeFileSync(path.join(dir, 'program.json'), JSON.stringify(program));
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
    const run = spawnSync(LYITE, ['logic', path.join(dir, 'program.json'), 'page', path.join(dir, 'call.json')], { encoding: 'utf8' });
    const ly = run.status === 0 ? run.stdout : `FAILED ${String(run.stderr || run.error?.message).trim()}`;
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    return { node: String(await page()), lyite: ly, stderr: run.stderr };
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
  T(() => s == Object(s));
  T(() => Object(s) == s);
  T(() => s == Object(s2));
  T(() => s == { valueOf: () => s });
  T(() => s == { toString: () => s });
  T(() => [s == Object(1n), Object(1n) == s, s == { valueOf: () => 1n }, s == [], s == {}].join());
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

test('ArrayBuffer, typed arrays, DataView, TextEncoder/TextDecoder, atob/btoa, escape/unescape and WeakRef', async () => {
  await sameAsNode(checks(`
  T(() => { const u = new Uint8Array(4); u[0] = 257; u[1] = -1; u[5] = 3; return [u[0], u[1], u[5], u.length, u.byteLength].join(); });
  T(() => Array.from(Uint8Array.from('abc', (c) => c.charCodeAt(0))).join());
  T(() => Uint8Array.from(atob('aGVsbG8='), (c) => c.charCodeAt(0)).join('-'));
  T(() => btoa('hello') + atob('aGk'));
  T(() => new TextDecoder().decode(new TextEncoder().encode('héllo €')));
  T(() => new TextEncoder().encode('é').length);
  T(() => { const b = new ArrayBuffer(8); const dv = new DataView(b); dv.setUint16(0, 0x1234); dv.setFloat32(4, 1.5, true); return [new Uint8Array(b).join(), dv.getUint16(0), dv.getUint16(0, true), dv.getFloat32(4, true)].join('|'); });
  T(() => ArrayBuffer.isView(new Int16Array(2)) + ',' + ArrayBuffer.isView(new ArrayBuffer(2)) + ',' + ArrayBuffer.isView(new DataView(new ArrayBuffer(2))));
  T(() => Object.prototype.toString.call(new Float64Array(1)) + Object.prototype.toString.call(new ArrayBuffer(1)));
  T(() => { const a = new Int32Array([5, -3, 10, 1]); a.sort(); return a.join() + '|' + a.map((x) => x * 2).join() + '|' + a.filter((x) => x > 0).join() + '|' + a.slice(1, 3).join() + '|' + a.subarray(2).join(); });
  T(() => { const a = new Uint8ClampedArray([300, -5, 1.5, 2.5, 0.5]); return a.join(); });
  T(() => { const a = new Float32Array([1.1]); return a[0]; });
  T(() => { const a = new BigInt64Array(2); a[0] = -5n; a[1] = 2n ** 64n + 3n; return String(a[0]) + ',' + String(a[1]); });
  T(() => { const a = new BigUint64Array([-1n]); return String(a[0]); });
  T(() => { const buf = new ArrayBuffer(8); const a = new Uint8Array(buf, 2, 4); a[0] = 9; return [new Uint8Array(buf).join(), a.byteOffset, a.buffer === buf].join('|'); });
  T(() => [...new Uint16Array([1, 2, 3])].join() + [...new Uint8Array([4]).entries()].join() + [...new Uint8Array([4, 5]).keys()].join());
  T(() => { const a = new Uint8Array([1, 2, 3]); let s = 0; for (const x of a) s += x; return s; });
  T(() => Object.keys(new Uint8Array(3)).join() + JSON.stringify(new Uint8Array([1, 2])));
  T(() => { const a = new Uint8Array([1, 2, 3, 4, 5]); a.set([9, 8], 2); a.copyWithin(0, 3); return a.join(); });
  T(() => { const a = new Uint8Array(3).fill(7, 1); return a.join() + a.indexOf(7) + a.includes(7) + a.reduce((x, y) => x + y) + a.at(-1); });
  T(() => String(new Uint8Array([1, 2])) + new Uint8Array([3]).toString());
  T(() => Uint8Array.BYTES_PER_ELEMENT + Float64Array.prototype.BYTES_PER_ELEMENT + Uint8Array.name + Uint8Array.length);
  T(() => Object.getPrototypeOf(Uint8Array) === Object.getPrototypeOf(Int8Array) && Object.getPrototypeOf(Uint8Array.prototype) === Object.getPrototypeOf(Int8Array.prototype));
  T(() => new Uint8Array([1, 2]) instanceof Uint8Array);
  T(() => Uint8Array(2));
  T(() => new Uint8Array(-1));
  T(() => { class B extends Uint8Array { sum() { return this.reduce((a, b) => a + b, 0); } } const b = new B([1, 2, 3]); return b.sum() + ',' + (b instanceof Uint8Array) + ',' + b.length + ',' + (b.map((x) => x) instanceof B); });
  T(() => new Uint8Array(new ArrayBuffer(4)).length + new Uint32Array(new Uint8Array([1, 2])).join());
  T(() => escape('a b+é€/@') + '|' + unescape('%u20AC%E9%zz'));
  T(() => { const o = { x: 1 }; const w = new WeakRef(o); return w.deref() === o && Object.prototype.toString.call(w); });
  T(() => new ArrayBuffer(10).slice(2, 5).byteLength);
  T(() => Object.getOwnPropertyDescriptor(new Uint8Array([5]), '0'));
  T(() => { const a = new Uint8Array(2); return [delete a[0], delete a[5], '0' in a, '2' in a, a['-0'], a[1.5]].join(); });
  T(() => new Uint8Array([3, 1, 2]).toSorted().join() + new Uint8Array([1, 2]).toReversed().join() + new Uint8Array([1, 2]).with(0, 9).join());
  T(() => new Uint8Array([1, 2, 3]).every((x, i, arr) => arr instanceof Uint8Array));
  T(() => new Float64Array([NaN, -0, 0, -1]).sort().join() + Object.is(new Float64Array([0, -0]).sort()[0], -0));
  T(() => { const u = new Uint8Array([104, 105]); return String.fromCharCode(...u) + String.fromCharCode.apply(null, u); });
  T(() => { const ab = new ArrayBuffer(4, { maxByteLength: 16 }); const u = new Uint8Array(ab); const f = new Uint8Array(ab, 0, 2); const r = [ab.resizable, ab.maxByteLength, u.length, f.length]; ab.resize(10); u[9] = 7; r.push(ab.byteLength, u.length, u[9]); ab.resize(1); r.push(u.length, f.length, f.byteLength); return r.join(); });
  T(() => { const ab = new ArrayBuffer(4, { maxByteLength: 8 }); const f = new Uint8Array(ab, 0, 4); ab.resize(2); return f.fill(1); });
  T(() => { const ab = new ArrayBuffer(4); const u = new Uint8Array(ab); const t = ab.transfer(6); return [ab.detached, ab.byteLength, t.byteLength, t.resizable, u.length].join(); });
  T(() => { const ab = new ArrayBuffer(4); ab.transfer(); return ab.slice(0); });
  T(() => new ArrayBuffer(3).transferToFixedLength(5).byteLength);
  T(() => { const dv = new DataView(new ArrayBuffer(2, { maxByteLength: 8 })); dv.buffer.resize(8); return dv.byteLength; });
`));
});

test('a typed array past the end of its buffer, copyWithin out of range and a large array-like never stop the render', async () => {
  await sameAsNode(checks(`
  T(() => { const ab = new ArrayBuffer(8, { maxByteLength: 8 }); const u = new Uint8Array(ab, 4, 4); ab.resize(2); return new TextDecoder().decode(u); });
  T(() => { const ab = new ArrayBuffer(8); const u = new Uint8Array(ab, 4); ab.transfer(); return new TextDecoder().decode(u); });
  T(() => { const ab = new ArrayBuffer(8); const d = new DataView(ab, 4); ab.transfer(); return new TextDecoder().decode(d); });
  T(() => { const ab = new ArrayBuffer(8, { maxByteLength: 16 }); const u = new Uint8Array(ab, 4); ab.resize(2); return new TextDecoder().decode(u); });
  T(() => new Uint8Array([1, 2, 3, 4]).copyWithin(10, 0).join());
  T(() => new Uint8Array([1, 2, 3, 4]).copyWithin(0, 10).join());
  T(() => new Uint8Array([1, 2, 3, 4]).copyWithin(3, 0, 4).join());
  T(() => new Uint8Array([1, 2, 3, 4]).copyWithin(-1, -4).join());
  T(() => { const ab = new ArrayBuffer(8, { maxByteLength: 8 }); const u = new Uint8Array(ab); return u.copyWithin(6, { valueOf() { ab.resize(4); return 0; } }).join(); });
  T(() => { const ab = new ArrayBuffer(8, { maxByteLength: 8 }); const u = new Uint8Array(ab); return u.copyWithin(0, { valueOf() { ab.resize(3); return 5; } }).join(); });
  T(() => { const ab = new ArrayBuffer(8, { maxByteLength: 8 }); const u = new Uint8Array(ab, 0, 8); return u.copyWithin(0, { valueOf() { ab.resize(3); return 5; } }).join(); });
  T(() => { const ab = new ArrayBuffer(8); const u = new Uint8Array(ab); return u.copyWithin(0, { valueOf() { ab.transfer(); return 1; } }).join(); });
  T(() => { const ab = new ArrayBuffer(16, { maxByteLength: 16 }); const d = new DataView(ab); try { d.setFloat64(8, { valueOf() { ab.resize(4); return 1; } }); return 'wrote'; } catch (e) { return e.constructor.name; } });
  T(() => { const ab = new ArrayBuffer(16, { maxByteLength: 16 }); const d = new DataView(ab, 0); try { d.setUint32(4, { valueOf() { ab.resize(6); return 7; } }); return 'wrote'; } catch (e) { return e.constructor.name; } });
  T(() => { const ab = new ArrayBuffer(16); const d = new DataView(ab); try { d.setInt16(2, { valueOf() { ab.transfer(); return 1; } }); return 'wrote'; } catch (e) { return e.constructor.name; } });
  T(() => { const ab = new ArrayBuffer(16, { maxByteLength: 16 }); const d = new DataView(ab); try { return d.getFloat64({ valueOf() { ab.resize(4); return 8; } }); } catch (e) { return e.constructor.name; } });
  T(() => new Uint8Array({ length: 2 ** 20 }).length);
  T(() => { const a = new Uint8Array([1, 2, 3]); const it = a.values(); const r = [it.next().value]; a[1] = 9; r.push(it.next().value, it.next().value, it.next().done); return r.join(); });
  T(() => { const ab = new ArrayBuffer(4, { maxByteLength: 4 }); const a = new Uint8Array(ab); a.set([1,2,3,4]); const r = []; for (const x of a) { r.push(x); if (x === 1) ab.resize(2); } return r.join(); });
`));
});

test('Function.prototype.toString gives the text a function or class was written as, and [native code] for a built-in', async () => {
  await sameAsNode(checks(`
  T(() => plain.toString());
  T(() => arrow.toString());
  T(() => agen.toString());
  T(() => Point.toString());
  T(() => Point.of.toString());
  T(() => Object.getOwnPropertyDescriptor(Point.prototype, 'len').get.toString());
  T(() => anon.toString());
  T(() => obj.m.toString() + Object.getOwnPropertyDescriptor(obj, 'g').get.toString() + obj.computed.toString());
  T(() => named.toString());
  T(() => '' + arrow);
  T(() => \`\${(function () {})}\`);
  T(() => Math.max.toString());
  T(() => plain.bind(null).toString());
  T(() => Function.prototype.toString.call({}));
  T(() => /\\[native code\\]/.test(Function.prototype.toString.call(Array.prototype.map)));
  T(() => Object.getOwnPropertyDescriptor(Map.prototype, 'size').get.toString());
`, `
function plain(a, b = 2) { return a + b; /* é */ }
const arrow = (x) => x * 2;
async function* agen() { yield 1; }
class Point { constructor(x) { this.x = x; } get len() { return 1; } static of() { return new Point(0); } }
const anon = class {};
const obj = { m() { return 'é€'; }, get g() { return 1; }, ['comp' + 'uted']() {} };
export default function named() {}
`));
});

test('class members with computed names: their keys are evaluated when the class is made', async () => {
  await sameAsNode(`let x = 'h';
class G { ["g"]() { return 1; } [x]() { return 2; } get ['k' + 1]() { return 3; } static [x + 's']() { return 4; } set [x + "z"](v) { this.z = v; } }
export function page() {
  const out = [];
  const T = (f) => { try { out.push(String(f())); } catch (e) { out.push('threw ' + e.constructor.name + e.message); } };
  T(() => new G().g() + new G().h() + new G().k1 + G.hs());
  T(() => Object.getOwnPropertyNames(G.prototype).join());
  T(() => Function.prototype.toString.call(new Proxy(() => {}, {})));
  T(() => new Proxy(() => {}, { apply() {} }).apply.toString());
  T(() => G.prototype.g.toString()); T(() => { const g = new G(); g.hz = 5; return g.z + Object.keys(G.prototype).length + G.prototype.h.toString(); }); T(() => class { static /* c */ m() {} }.m.toString());
  return out.join('\\n');
}
`);
});

test('Array.fromAsync over async and sync iterables and array-likes, mapped, as Node gives it', async () => {
  await sameAsNode(`export async function page() {
  const out = [];
  const T = async (f) => { try { out.push(JSON.stringify(await f())); } catch (e) { out.push('threw ' + e.constructor.name); } };
  async function* gen() { yield 1; yield Promise.resolve(2); yield 3; }
  await T(() => Array.fromAsync(gen()));
  await T(() => Array.fromAsync([Promise.resolve(4), 5, Promise.resolve(6)]));
  await T(() => Array.fromAsync({ length: 2, 0: 'a', 1: Promise.resolve('b') }));
  await T(() => Array.fromAsync([1, 2], async (x, i) => x * 10 + i));
  await T(() => Array.fromAsync([1], 5));
  await T(() => Array.fromAsync(null));
  await T(() => Array.fromAsync([Promise.reject(new RangeError('x'))]));
  await T(() => { class A { constructor() { this.made = true; } } return Array.fromAsync.call(A, [7]).then((a) => [a instanceof A, a.length, a[0]]); });
  await T(() => Array.fromAsync(new Set([8, 9]), function (x) { return x + this.d; }, { d: 1 }));
  await T(() => Array.fromAsync.length + Array.fromAsync.name);
  await T(() => { let closed = 0; const it = { [Symbol.iterator]() { return { next: () => ({ value: 1, done: false }), return() { closed++; return {}; } }; } }; return Array.fromAsync(it, () => { throw new TypeError('m'); }).catch((e) => e.constructor.name + closed); });
  return out.join('|');
}
`);
});

test('isWellFormed and toWellFormed on well-formed text', async () => {
  await sameAsNode(checks(`
  T(() => 'abc'.isWellFormed() + '😀é'.isWellFormed());
  T(() => '😀é'.toWellFormed() + ''.toWellFormed());
  T(() => String.prototype.isWellFormed.length + String.prototype.toWellFormed.length);
`));
});

test('Map and Set iteration stays on its entry while the table squeezes its holes out many times, and after clear()', async () => {
  await sameAsNode(`export function page() {
  const out = [];
  const T = (f) => { try { out.push(String(f())); } catch (e) { out.push('threw ' + e.constructor.name); } };
  T(() => { const m = new Map([[1, 'a'], [2, 'b'], [3, 'c']]); const seen = []; m.forEach((v, k) => { seen.push(k); if (k === 1) { for (let i = 10; i < 2000; i++) m.set(i, i); for (let i = 10; i < 2000; i++) m.delete(i); m.set(4, 'd'); } }); return seen.join(); });
  T(() => { const s = new Set([1, 2, 3, 4, 5]); const it = s.values(); const r = [it.next().value]; for (let i = 0; i < 20; i++) { for (let j = 100; j < 300; j++) s.add(j); for (let j = 100; j < 300; j++) s.delete(j); } s.delete(2); r.push(...it); return r.join(); });
  T(() => { const s = new Set([1, 2, 3]); const it = s.values(); it.next(); s.clear(); s.add(9); return [...it].join(); });
  T(() => { const m = new Map(); for (let i = 0; i < 50; i++) m.set(i, i); const r = []; for (const [k] of m) { r.push(k); if (k < 40) m.delete(k + 1); } return r.join(); });
  T(() => { const s = new Set([1]); const a = s.values(); const b = s.entries(); s.add(2); s.delete(1); return [...a].join() + '|' + [...b].join(';'); });
  return out.join('|');
}
`);
});

test('getters and setters on array items: read, written, listed, described, spread, joined and removed', async () => {
  await sameAsNode(`export function page() {
  const out = [];
  const T = (f) => { try { out.push(JSON.stringify(f())); } catch (e) { out.push('threw ' + e.constructor.name); } };
  const mk = () => { const a = [1, 2, 3]; let n = 0; Object.defineProperty(a, 1, { get() { n++; return 'g' + n; }, set(v) { out.push('set ' + v); }, enumerable: true, configurable: true }); return a; };
  T(() => { const a = mk(); return [a[1], a[1], a.length, 1 in a]; });
  T(() => { const a = mk(); a[1] = 9; return a[1]; });
  T(() => { const a = mk(); return [...a]; });
  T(() => { const a = mk(); return a.map((x) => x); });
  T(() => { const a = mk(); return a.join('-') + String(a); });
  T(() => { const a = mk(); return JSON.stringify(a); });
  T(() => { const a = mk(); const [x, y] = a; return [x, y]; });
  T(() => { const a = mk(); const r = []; for (const x of a) r.push(x); return r; });
  T(() => { const a = mk(); return Object.keys(a).concat(Object.getOwnPropertyNames(a)); });
  T(() => { const a = mk(); const d = Object.getOwnPropertyDescriptor(a, 1); return [typeof d.get, typeof d.set, d.enumerable, d.configurable, 'value' in d]; });
  T(() => { const a = mk(); Object.defineProperty(a, 1, { value: 5, writable: true }); return [a[1], Object.getOwnPropertyDescriptor(a, 1).configurable, [...a]]; });
  T(() => { const a = [1]; Object.defineProperty(a, 3, { get: () => 'far' }); return [a.length, a[3], a[2], Object.getOwnPropertyDescriptor(a, 3).enumerable]; });
  T(() => { const a = mk(); delete a[1]; return [a[1], a.length]; });
  T(() => { const a = mk(); a.length = 1; return [a.length, a[1], Object.keys(a)]; });
  T(() => { const a = [1]; Object.defineProperty(a, 0, { get: () => 7 }); a[0] = 3; return a[0]; });
  T(() => { 'use strict'; const a = [1]; Object.defineProperty(a, 0, { get: () => 7 }); a[0] = 3; return a[0]; });
  T(() => { const a = mk(); return a.indexOf('g1') + ',' + a.includes(3) + ',' + Array.from(a); });
  T(() => { const a = mk(); for (const k in a) out.push('k' + k); return a.slice(1); });
  T(() => { const a = mk(); return Math.max.apply(null, [1, ...[]]) + structuredClone(a).join(); });
  return out.join('|');
}
`);
});

test('String.prototype.normalize in the four forms', async () => {
  await sameAsNode(checks(`
  const cases = ['Amélie', 'Ångström Å', 'ﬁne ① Ａ', '각 각', 'ệ ệ', 'ą́̂', 'ཀཱིྀ', 'abc'];
  for (const f of ['NFC', 'NFD', 'NFKC', 'NFKD']) T(() => cases.map((c) => [...c.normalize(f)].map((x) => x.codePointAt(0).toString(16)).join(' ')).join('|'));
  T(() => 'x'.normalize() + 'x'.normalize(undefined));
  T(() => 'x'.normalize('nfc'));
  T(() => String.prototype.normalize.length);
`));
});

test('strings with a lone surrogate: made, joined, read by code unit, compared, keyed, iterated and written out', async () => {
  await sameAsNode(checks(`
  const e = '😀';
  const h = String.fromCharCode(0xd83d), l = String.fromCharCode(0xde00);
  T(() => e.length);
  T(() => e.slice(0, 1).length);
  T(() => e.charCodeAt(1));
  T(() => e[0] + e[1] === e);
  T(() => String.fromCharCode(0xd83d).length);
  T(() => String.fromCharCode(0xd83d) + String.fromCharCode(0xde00) === e);
  T(() => encodeURIComponent(e.slice(0,1)));
  T(() => [...e.split('')].length);
  T(() => e.split('').reverse().join('').length);
  T(() => e.slice(0, 1).isWellFormed());
  T(() => e.slice(0, 1).toWellFormed().charCodeAt(0));
  T(() => [...(h + 'a' + l)].length);
  T(() => (h + 'x').codePointAt(0));
  T(() => \`\${h}\${l}\` === '\\u{1F600}');
  T(() => \`a\${h}b\`.length);
  T(() => h.concat(l).length);
  T(() => (h + 'abc').slice(1));
  T(() => (h + 'abc').substring(2, 0).length);
  T(() => (h + 'abc').at(-1));
  T(() => (h + 'abc').charAt(0) === h);
  T(() => typeof h);
  T(() => h == String.fromCharCode(0xd83d));
  T(() => new Map([[h, 1]]).get(String.fromCharCode(0xd83d)));
  T(() => JSON.stringify(h));
  T(() => String.fromCodePoint(0xd800).length);
  T(() => (h + 'A').toUpperCase().length);
  T(() => (h + 'abc').indexOf('b'));
  T(() => Object.keys({...'\\u{1F600}'}).length);
  T(() => [...('a' + h)].map(x => x.length).join());
  T(() => Array.from(h + l).length);
  T(() => h === String.fromCharCode(0xd83d));
  T(() => h !== 'x');
  T(() => h == 0);
  T(() => h == h.slice(0));
  T(() => Object.keys(h + 'a').length);
  T(() => typeof Object(h));
  T(() => h instanceof String);
  T(() => [h].includes(String.fromCharCode(0xd83d)));
  T(() => [h].indexOf(String.fromCharCode(0xd83d)));
  T(() => new Set([h, String.fromCharCode(0xd83d)]).size);
  T(() => ({ [h]: 1 })[h]);
  T(() => \`\${h}\`.length);
  T(() => String(h).length);
  T(() => (h + 1).length);
  T(() => (1 + h).length);
  T(() => h.length + h.toString().length);
  T(() => !!h);
  T(() => h ? 1 : 2);
  T(() => isNaN(h));
  T(() => { 'use strict'; const s = h; try { s.x = 1; return 'no'; } catch (e) { return e.constructor.name; } });
  T(() => h.x);
  T(() => [...h].length);
  T(() => h.split('').length);
  T(() => h.repeat(2).length);
  T(() => h < 'z');
  T(() => Array.from({length: 1}, () => h)[0] === h);
  T(() => [h, 'a'].join('-').length);
  T(() => JSON.stringify({a: h}));
  T(() => Object.entries(h + "b").length);
  T(() => decodeURI(h) === h);
  T(() => decodeURIComponent('%41' + h + '%42').length);
  T(() => decodeURIComponent('%E2' + h));
  T(() => String.fromCodePoint(0xd800, 0x41).length);
`));
});

test('normalize of a string that expands past the longest string a render may make stops the render before building it', async () => {
  // U+FDFA is eighteen code units in NFKD: this many of them is just past 32 MB, as many code units.
  const { lyite } = await both(`export function page() {
  const s = '\\u{FDFA}'.repeat(Math.ceil(((32 << 20) + 2) / 18));
  return String(s.normalize('NFKD').length);
}
`);
  assert.match(lyite, /^FAILED .*a string longer than 32 MB/s);
});

test('for…of, for…in, try and destructuring, run by the register machine as Node runs them', async () => {
  await sameAsNode(checks(`
  const log = [];
  const iter = (n, tag) => ({ [Symbol.iterator]() { let i = 0; return { next() { log.push(tag + 'n' + i); return i < n ? { value: i++, done: false } : { value: undefined, done: true }; }, return() { log.push(tag + 'r'); return {}; } }; } });
  T(() => { log.length = 0; let s = 0; for (const x of iter(5, 'a')) { if (x === 2) break; s += x; } return s + log.join(); });
  T(() => { log.length = 0; const f = () => { for (const x of iter(5, 'b')) { if (x === 1) return 'ret' + x; } }; return f() + log.join(); });
  T(() => { log.length = 0; try { for (const x of iter(5, 'c')) { if (x === 1) throw new Error('boom'); } } catch (e) { return e.message + log.join(); } });
  T(() => { log.length = 0; let c = 0; for (const x of iter(4, 'd')) { if (x % 2) continue; c++; } return c + log.join(); });
  T(() => { log.length = 0; for (const x of iter(3, 'e')) { for (const y of iter(2, 'f')) { if (y === 1) break; } } return log.join(); });
  T(() => { log.length = 0; const f = () => { for (const x of iter(3, 'g')) { try { return 'r'; } finally { log.push('fin'); } } }; return f() + log.join(); });
  T(() => { let s = ''; for (const [k, v] of Object.entries({ a: 1, b: 2 })) s += k + v; return s; });
  T(() => { let s = ''; for (const { x, y: [z] } of [{ x: 1, y: [2] }, { x: 3, y: [4] }]) s += x + z; return s; });
  T(() => { for (const [a] of [null]) return a; });
  T(() => { for (const { a } of [undefined]) return a; });
  T(() => { const [a, b] = 'xy'; return a + b; });
  T(() => { const [a, , c] = new Set([1, 2, 3]); return a + c; });
  T(() => { const { length, 0: first } = 'abc'; return length + first; });
  T(() => { const { a } = null; return a; });
  T(() => { const o = { a: 1, b: 2, c: 3 }; const r = []; for (const k in o) { r.push(k); delete o.b; } return r.join(); });
  T(() => { const r = []; for (const k in 'ab') r.push(k); return r.join(); });
  T(() => { const o = Object.create({ inherited: 1 }); o.own = 2; const r = []; for (const k in o) r.push(k); return r.join(); });
  T(() => { const r = []; for (const k in null) r.push(k); for (const k in undefined) r.push(k); return r.length; });
  T(() => { const r = []; for (const [i, c] of 'ab') r.push(i); return r.join(); });
  T(() => { const f = () => { try { return 'try'; } finally { log.push('fin'); } }; log.length = 0; return f() + log.join(); });
  T(() => { const f = () => { try { throw 1; } catch (e) { return 'c' + e; } finally { return 'f'; } }; return f(); });
  T(() => { const f = () => { try { try { throw 1; } finally { log.push('in'); } } catch (e) { return 'out' + e; } }; log.length = 0; return f() + log.join(); });
  T(() => { const f = () => { try { throw 1; } finally { return 'swallowed'; } }; return f(); });
  T(() => { const f = () => { try { return 1; } finally { throw 2; } }; return f(); });
  T(() => { let n = 0; for (let i = 0; i < 3; i++) { try { if (i === 1) continue; n++; } finally { n += 10; } } return n; });
  T(() => { try { null.x; } catch { return 'caught'; } });
  T(() => { let e = 'outer'; try { throw 'inner'; } catch (e) { e += '!'; } return e; });
  T(() => { let r = ''; for (const x of new Set([1, 2])) for (const y of 'ab') r += x + y; return r; });
  T(() => { let r = ''; for (const x of new Map([[1, 'a']])) r += x; return r; });
  T(() => { for (const c of 5) {} });
  T(() => { const a = [1, 2, 3]; let s = 0; for (const x of a) { if (x === 1) a.push(4); s += x; } return s; });
  T(() => { let r = 0; for (const x of [1, 2]) { const [a, , b = 5] = [x, 0]; r += a + b; } return r; });
  T(() => { function* g() { try { yield 1; yield 2; } finally { log.push('gen-fin'); } } log.length = 0; for (const x of g()) { if (x === 1) break; } return log.join(); });
  T(() => { const fns = []; for (const x of [1, 2, 3]) fns.push(() => x); return fns.map((f) => f()).join(); });
  T(() => { const r = []; for (const k in { a: 1, b: 2 }) r.push(() => k); return r.map((f) => f()).join(); });
`));
});

/** What lyite alone answers for `page()`: for a program Node would never finish. */
function lyiteOnly(source: string): string {
  const dir = fs.mkdtempSync(path.join(here, '.runtime-'));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), source);
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'esnext' }, include: ['*.mjs'] }));
    const program = translate({ tsconfig: path.join(dir, 'tsconfig.json'), entries: [{ file: path.join(dir, 'app.mjs'), name: 'page' }] });
    fs.writeFileSync(path.join(dir, 'program.json'), JSON.stringify(program));
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
    try {
      return execFileSync(LYITE, ['logic', path.join(dir, 'program.json'), 'page', path.join(dir, 'call.json')], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
    } catch (e: any) {
      return `FAILED ${String(e.stderr || e.message).trim()}`;
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

test('timers run in order of their delay while something awaits, as under Node', async () => {
  await sameAsNode(`
const log = [];
export async function page() {
  await new Promise((resolve) => {
    setTimeout(() => log.push('b'), 20);
    setTimeout(() => log.push('a'), 5);
    const gone = setTimeout(() => log.push('never'), 1);
    clearTimeout(gone);
    setTimeout(() => { log.push('c'); resolve(); }, 30);
  });
  return log.join(',');
}`);
});

test('a page that sets timers without end stops at the cap on jobs', () => {
  const out = lyiteOnly(`
export async function page() {
  await new Promise(() => {
    const again = () => setTimeout(again, 1);
    again();
  });
  return 'done';
}`);
  assert.match(out, /FAILED[\s\S]*more than a million promise jobs and timers/);
});

test('spread, delete, member updates, destructuring assignment, objects with accessors and elements, run by the register machine as Node runs them', async () => {
  await sameAsNode(checks(`
  const log = [];
  const sum = (...xs) => xs.reduce((a, b) => a + b, 0);
  class P { constructor(...a) { this.a = a; } }
  T(() => sum(...[1, 2, 3]));
  T(() => sum(1, ...[2, 3], 4, ...'56'.split('').map(Number)));
  T(() => Math.max(...new Set([3, 9, 4])));
  T(() => { const o = { m(...a) { return this.k + a.join(); }, k: 'k' }; return o.m(...[1, 2]); });
  T(() => { const o = { m(...a) { return this.k + a.join(); }, k: 'k' }; const key = 'm'; return o[key](...[1, 2]); });
  T(() => new P(...[1, 2]).a.join());
  T(() => [...'ab', ...[1, 2], 3].join());
  T(() => { const a = [1, 2]; const b = [...a, ...a]; a.push(9); return b.join(); });
  T(() => { const f = null; return f(...[1]); });
  T(() => { const o = {}; return o.m(...[1]); });
  T(() => { const it = { [Symbol.iterator]() { log.push('it'); return [1, 2][Symbol.iterator](); } }; log.length = 0; return [...it].join() + log.join(); });
  T(() => { return [...5]; });
  T(() => { const o = { a: 1, b: 2 }; const r = [delete o.a, delete o['b'], delete o.zz, 'a' in o]; return r.join(); });
  T(() => { const o = Object.freeze({ a: 1 }); return delete o.a; });
  T(() => { 'use strict'; const o = Object.freeze({ a: 1 }); try { return delete o.a; } catch (e) { return e.constructor.name; } });
  T(() => { const o = { n: 1 }; const r = [o.n++, ++o.n, o.n--, --o.n]; return r.join() + o.n; });
  T(() => { const o = { n: '5' }; o.n++; return typeof o.n + o.n; });
  T(() => { const o = { n: 10n }; o.n++; return o.n + ''; });
  T(() => { const a = [1, 2]; let i = 0; a[i++]++; return a.join() + i; });
  T(() => { const a = [1, 2, 3]; let i = 0; a[i++] += 10; a[i++] ||= 7; return a.join() + i; });
  T(() => { const r = []; const o = {}; o[(r.push('k'), 'a')] = (r.push('v'), 1); return r.join(); });
  T(() => { const r = []; const o = { a: 1 }; o[(r.push('k'), 'a')] += (r.push('v'), 1); return r.join() + o.a; });
  T(() => { const r = []; const o = { a: 1 }; o[(r.push('k'), 'a')]++; return r.join() + o.a; });
  T(() => { const o = null; o.n++; });
  T(() => { let a = 1, b = 2; [a, b] = [b, a]; return a + ':' + b; });
  T(() => { let a, b; const r = ({ a, b } = { a: 1, b: 2 }); return a + b + ':' + r.a; });
  T(() => { let a, b; [a, [b]] = [1, [2]]; return a + b; });
  T(() => { let a; [a] = null; });
  T(() => { let a; ({ a } = undefined); });
  T(() => { let a; const r = ([a] = 'xy'); return a + r; });
  T(() => { const o = { get g() { return 1; }, set g(v) { log.push(v); }, h: 2, h2: 3 }; log.length = 0; o.g = 5; return o.g + o.h + log.join(); });
  T(() => { const k = 'dyn'; const o = { [k]: 1, ['a' + 1]: 2, get [k + 'g']() { return 3; } }; return Object.keys(o).join() + o.dyng; });
  T(() => { const o = { a: 1, b: 2, a: 3 }; return Object.keys(o).join() + o.a; });
  T(() => { const o = { a: 1, get b() { return this.a; }, a: 2 }; return o.b; });
  T(() => { const x = { y: 1 }; const o = { ...x, z: 2, get w() { return 4; } }; return JSON.stringify(o) + o.w; });
  T(() => { const o = { get a() { return 1; } }; const d = Object.getOwnPropertyDescriptor(o, 'a'); return typeof d.get + typeof d.set + d.enumerable; });
  T(() => { const o = { get a() { return 1; }, set a(v) {} }; const d = Object.getOwnPropertyDescriptor(o, 'a'); return typeof d.get + typeof d.set; });
  T(() => { const r = []; for (const k in { a: 1, get b() { return 2; } }) r.push(k); return r.join(); });
  T(() => { const key = {}; const o = { [key]: 1 }; return Object.keys(o).join(); });
  T(() => { const f = () => { let n = 0; const o = { get v() { return n; } }; n = 5; return o.v; }; return f(); });
`));
});

test('loops of numbers and booleans, compiled to machine code on their first round (LYITE_JIT=all), give what Node gives', async () => {
  const before = process.env.LYITE_JIT;
  process.env.LYITE_JIT = 'all';
  process.env.LYITE_JIT_STATS = '1';
  try {
    const { node, lyite, stderr } = await both(checks(`
  const same = (x) => Object.is(x, -0) ? '-0' : String(x);
  T(() => { let s = 0; for (let i = 0; i < 50; i++) s += (i * 3) % 7 + (i & 5) - (i >> 2) + (i | 9) + (i ^ 6); return s; });
  T(() => { let s = 0; for (let i = -20; i < 20; i++) s += i % 7 + (i << 3) + (i >>> 28) + (i >> 1) + (~i) + (-i); return s; });
  T(() => { const v = [0, -0, 1, -1, 0.5, 2 ** 31, 2 ** 32, 2 ** 53, 1e300, -1e300, NaN, Infinity, -Infinity, 4294967297, -2147483649, 1e19, 3.9, -3.9]; const r = []; for (const x of v) { let a = x, b = 7, c = 0; for (let i = 0; i < 3; i++) { c += (a & b) + (a | b) + (a ^ b) + (a << b) + (a >> b) + (a >>> b) + (~a); a = a + 1; } r.push(c); } return r.join(); });
  T(() => { let a = 5.5, r = ''; for (let i = 0; i < 4; i++) { r += same(a % 2) + same(-a % 2) + same(a % 0) + same(a / 0) + same(-a / 0) + same(0 / 0) + ','; a += 1.5; } return r; });
  T(() => { let r = ''; for (let i = -3; i < 3; i++) { const z = i * 0; r += same(z) + same(-z) + same(0 * -1) + (z === -z) + (z < 1) + (z >= 0) + (NaN === NaN) + (NaN !== NaN) + (NaN < 1) + (1 <= NaN) + ','; } return r; });
  T(() => { let n = 0; for (let i = 0; i < 100; i++) { if (i % 2 === 0) continue; if (i > 61) break; n += i; } return n; });
  T(() => { let n = 0, i = 0; do { n += i; i++; } while (i < 10); return n + ':' + i; });
  T(() => { let n = 0; for (let i = 0; i < 10; i++) { for (let j = 0; j < i; j++) { if (j === 5) break; n += i * j; } } return n; });
  T(() => { let n = 0; outer: for (let i = 0; i < 10; i++) { for (let j = 0; j < 10; j++) { if (j === 3) continue outer; if (i === 7) break outer; n += j; } } return n; });
  T(() => { let i = 0, n = 0; while (true) { if (++i > 30) break; n += i--; i += 2; } return n + ':' + i; });
  T(() => { let a = 0, r = []; for (let i = 0; i < 6; i++) { r.push(a++, ++a, a--, --a); } return r.join(); });
  T(() => { let t = true, f = false, n = 0; for (let i = 0; i < 6; i++) { t = !t; f = !f; n += (t === f) + (t !== f) + (!i) + (!!i); } return n + ':' + t + f; });
  T(() => { let u, n = 0; for (let i = 0; i < 6; i++) { if (!u) n++; u = undefined; } return n; });
  T(() => { let x = 0, s = 0; for (let i = 0; i < 8; i++) { x = i % 2 ? true : 1; s += x ? 1 : 0; } return s; });
  T(() => { let x = 0, s = ''; for (let i = 0; i < 8; i++) { s += x; x = i; } return s; });
  T(() => { const f = (a) => { let s = 0; for (let i = 0; i < 5; i++) s += a; return s; }; return [f(1), f('x'), f(2.5), f(true), f(null), f(undefined), f(1), f(3)].join(); });
  T(() => { let s = 0; for (let i = 0; i < 1e6; i += 1000) s += i; return s; });
  T(() => { let a = 1; for (let i = 0; i < 40; i++) a = a * 3 % 1000003; return a; });
  T(() => { let a = 0.1, s = 0; for (let i = 0; i < 20; i++) { s += a; a *= 1.7; } return s; });
  T(() => { let x = 12345; const r = []; for (let i = 0; i < 6; i++) { x ^= x << 13; x ^= x >>> 17; x ^= x << 5; r.push(x); } return r.join(); });
  T(() => { let n = 0; for (let i = 0; i < 20; i++) { n += i < 5 && i > 1 ? 1 : 0; n += i < 3 || i > 15 ? 10 : 0; } return n; });
  T(() => { let hi = 0; for (let i = 0; i < 3; i++) { hi = hi + 2 ** 32; hi = hi | 0; } return hi; });
  T(() => { let s = 0; for (let i = 0; i < 5; i++) { s = s + i; if (s > 100) throw new Error('x'); } return s; });
  T(() => { let s = 0; for (let i = 0; i < 3; i++) { s += i; } return s + 'a'; });
  T(() => { let i = 0; for (; i < 10; i += 3); return i; });
  // The loop leaves right after a bit operation gave an integer: what it wrote back must be that value.
  T(() => { let x = 0.5, k = 0, y = 0.25; for (;;) { x = (k * 7) & 12; y = (k + 1) | 0; if (k > 4) break; k++; } return [x, y, k].join(); });
  T(() => { let x = 0.5, k = 0; while (k < 9) { x = ~k; if (k === 6) break; k++; } return x + ':' + k; });
  T(() => { let x = 1.5, k = 0; do { x = (k << 2) >>> 1; k++; } while (k < 5); return x + ':' + k; });
  const edge = [0, -0, 1, -1, 5, -5, 7, 2147483647, -2147483648, 2147483648, 4294967296, 4294967297, 0.5, -0.5, 3.7, -3.7, 1e19, 1e300, -1e300, NaN, Infinity, -Infinity];
  const rem = (a, b) => { let r = 0; for (let k = 0; k < 2; k++) r = a % b; return r; };
  const ops = (a, b) => { let r = 0; for (let k = 0; k < 2; k++) r = (a | b) + (a & b) * 3 + (a ^ b) * 5 + (a << b) * 7 + (a >> b) * 11 + (a >>> b) * 13 + ~a; return r; };
  const mixed = (a) => { let h = a, s = 0; for (let k = 0; k < 4; k++) { h = h | 0; s += h * 0.5; h = h + 0.25; h ^= 7; s += h; } return s; };
  T(() => { const r = []; for (const a of edge) for (const b of edge) r.push(same(rem(a, b))); return r.join(); });
  T(() => { const r = []; for (const a of edge) for (const b of edge) r.push(same(ops(a, b))); return r.join(); });
  T(() => edge.map((a) => same(mixed(a))).join());
`));
    assert.equal(lyite, node);
    // The loops that hold only numbers and booleans were compiled, not left to the machine: this is what the run proves.
    const compiled = Number(/compiled: (\d+)/.exec(stderr)?.[1]);
    assert.ok(compiled >= 18, `compiled ${compiled} loops: ${stderr}`);
  } finally {
    delete process.env.LYITE_JIT_STATS;
    if (before === undefined) delete process.env.LYITE_JIT;
    else process.env.LYITE_JIT = before;
  }
});

test('a result the machine gives for an operator may be a BigInt, which compiled loops never read as a number (LYITE_JIT=all)', async () => {
  const before = process.env.LYITE_JIT;
  process.env.LYITE_JIT = 'all';
  try {
    const { node, lyite } = await both(checks(`
  const big = { valueOf: () => 7n };
  const each = (f) => { const r = []; for (let i = 0; i < 4; i++) r.push(String(f(i))); return r.join(); };
  T(() => each((i) => { const a = 5n + BigInt(i), b = 2n; const t = a - b; return t - t; }));
  T(() => each((i) => { const a = 5n + BigInt(i), b = 2n; const t = a * b; return t * t; }));
  T(() => each((i) => { const a = 5n + BigInt(i), b = 2n; const t = a | b; return t | t; }));
  T(() => each((i) => { const a = 5n + BigInt(i), b = 2n; const t = a / b; return t / b; }));
  T(() => each((i) => { const a = 5n + BigInt(i); const t = -a; return t - t; }));
  T(() => each((i) => { const a = 5n + BigInt(i); const t = ~a; return t - t; }));
  T(() => each((i) => { let a = 5n + BigInt(i); a++; a++; return a * a; }));
  T(() => each((i) => { let a = 5n + BigInt(i); --a; return a - a; }));
  T(() => each((i) => { const t = big - i * 0n; return t - t; }));
  T(() => each((i) => { const t = -big; return t - t; }));
  T(() => each((i) => { const t = big * 2n; return t * t; }));
`));
    assert.equal(lyite, node);
  } finally {
    if (before === undefined) delete process.env.LYITE_JIT;
    else process.env.LYITE_JIT = before;
  }
});

test('a fault inside the machine-code compiler leaves the process and the result as they were (LYITE_JIT=fault)', async () => {
  const before = process.env.LYITE_JIT;
  process.env.LYITE_JIT = 'fault';
  try {
    const { node, lyite } = await both(checks(`
  T(() => { let s = 0; for (let i = 0; i < 50; i++) s += i % 7 + (i & 5); return s; });
  T(() => { let s = 0; for (let i = 0; i < 5; i++) for (let j = 0; j < 5; j++) s += i * j; return s; });
`));
    assert.equal(lyite, node);
  } finally {
    if (before === undefined) delete process.env.LYITE_JIT;
    else process.env.LYITE_JIT = before;
  }
});

test('unary minus, ~ and ++/-- of an object whose valueOf gives a BigInt give a BigInt, as in Node', async () => {
  const { node, lyite } = await both(checks(`
  const big = { valueOf: () => 7n };
  const each = (f) => { const r = []; for (let i = 0; i < 4; i++) r.push(String(f(i))); return r.join(); };
  T(() => each((i) => { const a = 5n + BigInt(i), b = 2n; const t = a - b; return t - t; }));
  T(() => each((i) => { const a = 5n + BigInt(i), b = 2n; const t = a * b; return t * t; }));
  T(() => each((i) => { const a = 5n + BigInt(i), b = 2n; const t = a | b; return t | t; }));
  T(() => each((i) => { const a = 5n + BigInt(i), b = 2n; const t = a / b; return t / b; }));
  T(() => each((i) => { const a = 5n + BigInt(i); const t = -a; return t - t; }));
  T(() => each((i) => { const a = 5n + BigInt(i); const t = ~a; return t - t; }));
  T(() => each((i) => { let a = 5n + BigInt(i); a++; a++; return a * a; }));
  T(() => each((i) => { let a = 5n + BigInt(i); --a; return a - a; }));
  T(() => each((i) => { const t = big - i * 0n; return t - t; }));
  T(() => each((i) => { const t = -big; return t - t; }));
  T(() => each((i) => { const t = big * 2n; return t * t; }));
  T(() => each((i) => { const t = ~big; return t - t + 1n; }));
  T(() => each((i) => { let o = { valueOf: () => 3n }; o++; return typeof o + o; }));
  T(() => each((i) => { let o = { valueOf: () => 3n }; const old = o--; return typeof old + old + ':' + o; }));
`));
  assert.equal(lyite, node);
});

test('bit operations on numbers beyond the 64-bit integers cut them modulo 2^32, as Node does', async () => {
  await sameAsNode(checks(`
  const v = [1e19, -1e19, 2 ** 63, 2 ** 64, 2 ** 64 + 2 ** 20, -(2 ** 70), 1e300, -1e300, 4294967297, 1e10, NaN, Infinity];
  T(() => v.map((x) => [x | 0, x >>> 0, x << 1, x >> 1, ~x].join('/')).join(' '));
`));
});
