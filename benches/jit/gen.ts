import fs from 'node:fs';
import path from 'node:path';
import { translate } from '../../compiler/src/translate.ts';
const dir = path.resolve(process.argv[2]);
const n = Number(process.argv[3]);
const bodies: Record<string, string> = {
  calls: `const add = (a, b) => a + b; const mul = (a, b) => add(a, b) * 2; let s = 0; for (let i = 0; i < N; i++) s += mul(i, 1) + add(i, 2); return s;`,
  props: `const o = { a: 1, b: 2, c: 3, d: 4 }; let s = 0; for (let i = 0; i < N; i++) { s += o.a + o.b + o.c + o.d; o.a = i & 7; } return s;`,
  strcat: `let n = 0; for (let i = 0; i < N; i++) { let s = ''; s += 'a'; s += 'b-'; s += i; s += ';'; n += s.length; } return n;`,
  numstr: `let n = 0; for (let i = 0; i < N; i++) { n += String(i * 31).length + (i + '').length; } return n;`,
  keys: `const o = { alpha: 1, beta: 2, gamma: 3, delta: 4, eps: 5 }; let s = 0; for (let i = 0; i < N; i++) { for (const k in o) s += o[k]; for (const k of Object.keys(o)) s += k.length; } return s;`,
  dmerge: `const merge = (a, b) => { if (!b || typeof b !== 'object') return a || {}; const out = { ...(a || {}) }; for (const [key, value] of Object.entries(b)) { if (value && typeof value === 'object' && !Array.isArray(value) && out[key] && typeof out[key] === 'object' && !Array.isArray(out[key])) { out[key] = merge(out[key], value); } else { out[key] = value; } } return out; }; const x = { a: 'x', b: { c: 'y', d: 'z' }, e: 'w', g: { h: { i: 'j' } } }; const y = { b: { c: 'q' }, f: 'r', g: { h: { k: 'l' } } }; let s = 0; for (let i = 0; i < N; i++) { const m = merge(x, y); s += m.b.c.length + m.f.length; } return s;`,
  merge: `const merge = (a, b) => { const out = {}; for (const k in a) out[k] = a[k]; for (const k in b) { const v = b[k]; out[k] = v && typeof v === 'object' && out[k] && typeof out[k] === 'object' ? merge(out[k], v) : v; } return out; }; const x = { a: 1, b: { c: 2, d: 3 }, e: 4 }; const y = { b: { c: 5 }, f: 6 }; let s = 0; for (let i = 0; i < N; i++) { const m = merge(x, y); s += m.b.c + m.f; } return s;`,
  regex: `let n = 0; for (let i = 0; i < N; i++) { const t = 'margin-left-' + (i & 15); n += t.replace(/[A-Z]|-/g, (m) => '_').length + t.split('-').length; } return n;`,
  hash: `let n = 0; const str = 'css-1x2y3z-margin-left-padding'; for (let i = 0; i < N; i++) { let h = 0; for (let j = 0; j < str.length; j++) { h = Math.imul(h ^ str.charCodeAt(j), 0x5bd1e995); h ^= h >>> 13; } n += h & 255; } return n;`,
  nums: `let s = 0; for (let i = 0; i < N; i++) { s += (i * 3) % 7 + (i & 5) - (i >> 2); } return s;`,
  xorshift: `let h = 2463534242, s = 0; for (let i = 0; i < N; i++) { h ^= h << 13; h ^= h >>> 17; h ^= h << 5; s += h & 255; } return s;`,
  nested: `let s = 0; for (let i = 0; i < N / 100; i++) { for (let j = 0; j < 100; j++) { s += i * j; if (s > 1e12) s -= 1e12; } } return s;`,
  arrays: `let s = 0; for (let i = 0; i < N; i++) { const a = [i, 2, 3, 4, 5]; s += a.map((x) => x + 1).filter((x) => x & 1).reduce((p, c) => p + c, 0); } return s;`,
};
fs.mkdirSync(dir, { recursive: true });
for (const [name, body] of Object.entries(bodies)) {
  const d = path.join(dir, name);
  fs.mkdirSync(d, { recursive: true });
  fs.writeFileSync(path.join(d, 'app.ts'), `export function page() { const N = ${n}; ${body} }\n`);
  fs.writeFileSync(path.join(d, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'esnext', strict: false, noImplicitAny: false }, include: ['*.ts'] }));
  const program = translate({ tsconfig: path.join(d, 'tsconfig.json'), entries: [{ file: path.join(d, 'app.ts'), name: 'page' }] });
  if (program.problems.length) console.error(name, program.problems);
  fs.writeFileSync(path.join(d, 'program.json'), JSON.stringify(program));
  fs.writeFileSync(path.join(d, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
  fs.writeFileSync(path.join(d, 'run.ts'), `import { page } from './app.ts'; console.log(String(page()));\n`);
}
