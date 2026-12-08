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
  T(() => new Uint8Array({ length: 2 ** 20 }).length);
  T(() => { const a = new Uint8Array([1, 2, 3]); const it = a.values(); const r = [it.next().value]; a[1] = 9; r.push(it.next().value, it.next().value, it.next().done); return r.join(); });
  T(() => { const ab = new ArrayBuffer(4, { maxByteLength: 4 }); const a = new Uint8Array(ab); a.set([1,2,3,4]); const r = []; for (const x of a) { r.push(x); if (x === 1) ab.resize(2); } return r.join(); });
`));
});
