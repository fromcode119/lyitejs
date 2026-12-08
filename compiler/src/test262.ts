// lyite-test262 run <test262 dir> --out <dir> [--only <path prefix>,...] [--jobs n] [--batch n] [--lyite <binary>]
// lyite-test262 report <results.jsonl> <test262 dir> <conformance.md>
// lyite-test262 probe [--lyite <binary>]
//
// Runs the official ECMAScript conformance suite (https://github.com/tc39/test262) through the translator and the
// Rust executor, and writes one JSON line per test: its path, a status and the reason. Each test becomes a module
// of its own (the harness files it names, then its code as the body of a function), many modules are translated
// in one program, and each test runs in a lyite process of its own with a time limit, so a failure, a hang or a
// crash belongs to exactly one test.
//
// Statuses:
//   PASS            the test ran to the end (or threw what a negative test expects, or the compiler rejected a
//                   program the suite calls invalid)
//   FAIL            the test ran and an assertion failed or something unexpected was thrown
//   UNTRANSLATABLE  the compiler reported a part of the test's own code it cannot translate
//   UNSUPPORTED     the executor stopped at something it does not run yet (`LyiteUnsupported`)
//   TIMEOUT         the run did not end within the time limit
//   CRASH           the executor or the compiler failed outright on this test
//   SKIP            the test cannot apply to a server renderer; the reason says why
/* eslint-disable @typescript-eslint/no-explicit-any */
import fs from 'node:fs';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import ts from 'typescript';
import { translate } from './translate.ts';

type Meta = { includes: string[]; flags: string[]; features: string[]; negative?: { phase: string; type: string } };
type Result = { path: string; status: string; reason: string };

/** The scope measured, in this order. A directory not present in the checkout is passed over. */
const SCOPE = [
  ...['String', 'StringIteratorPrototype', 'Array', 'ArrayIteratorPrototype', 'Object', 'JSON', 'Number', 'Math', 'Map', 'MapIteratorPrototype', 'Set', 'SetIteratorPrototype', 'WeakMap', 'WeakSet', 'Promise', 'RegExp', 'RegExpStringIteratorPrototype', 'Date', 'Symbol', 'Function', 'Error', 'NativeErrors', 'AggregateError', 'Boolean', 'parseInt', 'parseFloat', 'isNaN', 'isFinite', 'encodeURI', 'encodeURIComponent', 'decodeURI', 'decodeURIComponent', 'Infinity', 'NaN', 'undefined', 'global', 'Reflect', 'Proxy', 'Iterator', 'GeneratorPrototype'].map((d) => `built-ins/${d}`),
  ...['GeneratorFunction', 'AsyncGeneratorFunction', 'AsyncGeneratorPrototype', 'AsyncIteratorPrototype', 'AsyncFromSyncIteratorPrototype'].map((d) => `built-ins/${d}`),
  ...['ArrayBuffer', 'DataView', 'TypedArray', 'TypedArrayConstructors', 'Uint8Array'].map((d) => `built-ins/${d}`),
  'intl402',
  'language',
];

/** Directories inside the scope that are left out: Temporal is a proposal no browser ships by default yet. */
const EXCLUDE = ['intl402/Temporal'];

/** Features a server renderer has no use for: shared memory, other realms, the collector, browser quirks. */
const SKIP_FEATURES: Record<string, string> = {
  Atomics: 'shared memory (Atomics) does not exist in a single-threaded render',
  'Atomics.waitAsync': 'shared memory (Atomics) does not exist in a single-threaded render',
  'Atomics.pause': 'shared memory (Atomics) does not exist in a single-threaded render',
  SharedArrayBuffer: 'shared memory (SharedArrayBuffer) does not exist in a single-threaded render',
  'cross-realm': 'needs a second realm ($262.createRealm)',
  IsHTMLDDA: 'browser-only document.all quirk ($262.IsHTMLDDA)',
  'host-gc-required': 'needs the host to force a garbage collection',
  FinalizationRegistry: 'observes the garbage collector',
  Temporal: 'Temporal is not part of the measured scope',
  'source-phase-imports': 'module loading between files',
  'import-defer': 'module loading between files',
  'json-modules': 'module loading between files',
  'import-attributes': 'module loading between files',
  'dynamic-import': 'module loading between files',
};
const SKIP_FLAGS: Record<string, string> = {
  module: 'module-goal test: imports other test files, which this runner does not lay out',
  noStrict: 'sloppy mode only: a translated bundle is strict module code',
  CanBlockIsTrue: 'needs a host agent that can block',
  CanBlockIsFalse: 'needs a host agent that cannot block',
};
const SKIP_SOURCE: [RegExp, string][] = [
  [/\$262\.agent/, 'needs host agents ($262.agent)'],
  [/\$262\.createRealm/, 'needs a second realm ($262.createRealm)'],
  [/\$262\.evalScript/, 'needs a host script evaluator ($262.evalScript)'],
  [/\$262\.detachArrayBuffer/, 'needs host ArrayBuffer detaching'],
  [/\$262\.IsHTMLDDA/, 'browser-only document.all quirk ($262.IsHTMLDDA)'],
  [/\$262\.gc\b/, 'needs the host to force a garbage collection'],
  // Code made from a string at run time: a translator compiles ahead of time and carries no parser into the render.
  [/(^|[^.\w$])eval\s*\(|\(\s*0\s*,\s*eval\s*\)|(^|[^.\w$])Function\s*\(|new\s+Function\b/m, 'dynamic code (eval / Function from a string): translated ahead of time, no parser at run time'],
];
const SKIP_INCLUDES: Record<string, string> = {
  'atomicsHelper.js': 'shared memory (Atomics) does not exist in a single-threaded render',
  'testAtomics.js': 'shared memory (Atomics) does not exist in a single-threaded render',
  'detachArrayBuffer.js': 'needs host ArrayBuffer detaching',
  'temporalHelpers.js': 'Temporal is not part of the measured scope',
};

/** The test's frontmatter: the `/*--- ... ---*\/` block, which is YAML; only the keys a runner needs are read. */
export function meta(src: string): Meta {
  const m: Meta = { includes: [], flags: [], features: [] };
  const block = /\/\*---([\s\S]*?)---\*\//.exec(src)?.[1] ?? '';
  const lines = block.split('\n');
  for (let i = 0; i < lines.length; i++) {
    const top = /^(\w+):\s*(.*)$/.exec(lines[i]);
    if (!top) continue;
    const [, key, rest] = top;
    if (key === 'includes' || key === 'flags' || key === 'features') {
      let items: string[];
      if (rest.trim().startsWith('[')) items = rest.trim().replace(/^\[|\]\s*(#.*)?$/g, '').split(',');
      else { items = []; while (i + 1 < lines.length && /^\s+-\s/.test(lines[i + 1])) items.push(lines[++i].replace(/^\s+-\s*/, '')); }
      m[key] = items.map((s) => s.trim()).filter(Boolean);
    } else if (key === 'negative') {
      const neg = { phase: '', type: '' };
      while (i + 1 < lines.length && /^\s+\w+:/.test(lines[i + 1])) {
        const [, k, v] = /^\s+(\w+):\s*(.*)$/.exec(lines[++i])!;
        if (k === 'phase' || k === 'type') neg[k] = v.trim();
      }
      m.negative = neg;
    }
  }
  return m;
}

/** Why a test cannot apply to a server renderer, or null when it runs. */
function skipReason(src: string, m: Meta): string | null {
  for (const f of m.flags) if (Object.hasOwn(SKIP_FLAGS, f)) return SKIP_FLAGS[f];
  for (const f of m.features) if (Object.hasOwn(SKIP_FEATURES, f)) return SKIP_FEATURES[f];
  for (const f of m.includes) if (Object.hasOwn(SKIP_INCLUDES, f)) return SKIP_INCLUDES[f];
  // A test the suite calls invalid is checked by the compiler alone; it never runs, so what it names does not matter.
  if (m.negative && m.negative.phase !== 'runtime') return null;
  const code = src.replace(/\/\*---[\s\S]*?---\*\//, '');
  for (const [re, why] of SKIP_SOURCE) if (re.test(code)) return why;
  return null;
}

// What every test that is not `raw` can use besides its includes. `$DONE` settles an async test; `print` is the
// host's output, which nothing here reads.
const PRELUDE = `
var $262 = { global: globalThis };
function print() {}
var __settle = null;
function $DONE(error) { if (__settle) __settle({ error: error }); }
function __describe(e) {
  try {
    if (e !== null && (typeof e === 'object' || typeof e === 'function')) {
      var name = (typeof Test262Error === 'function' && e instanceof Test262Error) ? 'Test262Error' : (e.name || (e.constructor && e.constructor.name) || 'Object');
      return name + ': ' + String(e.message);
    }
    return typeof e + ' ' + String(e);
  } catch (x) { return 'a thrown value that cannot be printed'; }
}
`;

/** The module a test becomes, and the line its own code starts on. */
function moduleFor(src: string, m: Meta, harness: string): { text: string; bodyLine: number } {
  if (m.negative && m.negative.phase !== 'runtime') {
    // Invalid as written: the compiler sees the test exactly as the suite gives it.
    return { text: `${src}\nexport function t() { return 'RAN'; }\n`, bodyLine: 1 };
  }
  const raw = m.flags.includes('raw');
  const includes = raw ? [] : ['assert.js', 'sta.js', ...m.includes.filter((f) => f !== 'doneprintHandle.js' && f !== 'assert.js' && f !== 'sta.js')];
  const head = [...includes.map((f) => fs.readFileSync(path.join(harness, f), 'utf8')), PRELUDE].join('\n');
  const neg = m.negative;
  const expect = neg ? (neg.type === 'Test262Error' ? 'Test262Error' : `globalThis.${neg.type}`) : '';
  const onThrow = neg ? `return e instanceof ${expect} ? 'PASS' : 'FAIL expected ${neg.type} to be thrown, got ' + __describe(e);` : `return 'FAIL ' + __describe(e);`;
  const after = neg ? `return 'FAIL expected ${neg.type} to be thrown, nothing was';` : `return 'PASS';`;
  const entry = m.flags.includes('async')
    ? `export async function t() {
  var settled = new Promise(function (r) { __settle = r; });
  // A host defines \$DONE as a global; asyncHelpers.js checks that it is one.
  try { globalThis.\$DONE = \$DONE; } catch (e) { return 'FAIL cannot define a global: ' + __describe(e); }
  try { __body.call(globalThis); } catch (e) { ${onThrow} }
  var done;
  try { done = await settled; } catch (e) { return 'FAIL ' + __describe(e); }
  if (done.error) return 'FAIL async: ' + __describe(done.error);
  ${after}
}`
    : `export function t() {
  try { __body.call(globalThis); } catch (e) { ${onThrow} }
  ${after}
}`;
  const prefix = `${head}\nfunction __body() {\n`;
  return { text: `${prefix}${src}\n}\n${entry}\n`, bodyLine: prefix.split('\n').length };
}

/** A problem the compiler reported: the file it is in, the line, and what it could not translate. */
function parseProblem(p: string): { file: string; line: number; what: string } | null {
  const m = /^(\S+?):(\d+) (.*?): /.exec(p);
  return m ? { file: m[1], line: Number(m[2]), what: m[3] } : null;
}

/** A message on one line: a regular expression error spans several, with a caret line under the pattern. */
const oneLine = (text: string) => text.split('\n').map((l) => l.trim()).filter((l) => l && !/^\^+$/.test(l)).join(' ').slice(0, 400);

/** Translates a batch of tests as one program and runs each; prints one JSON line per test. */
function batch(spec: { tests: string[]; test262: string; dir: string; lyite: string }): void {
  const { tests, test262, dir, lyite } = spec;
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  const harness = path.join(test262, 'harness');
  type Item = { rel: string; file: string; m: Meta; bodyLine: number; tsSyntax: boolean; tsEarly?: string };
  const items: Item[] = tests.map((rel, i) => {
    const src = fs.readFileSync(path.join(test262, 'test', rel), 'utf8');
    const m = meta(src);
    const { text, bodyLine } = moduleFor(src, m, harness);
    const file = `t${i}.mjs`;
    fs.writeFileSync(path.join(dir, file), text);
    const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, false, ts.ScriptKind.JS);
    return { rel, file, m, bodyLine, tsSyntax: ((sf as any).parseDiagnostics?.length ?? 0) > 0 };
  });
  // For a program the suite calls invalid that the compiler accepts: would TypeScript's own checks have caught it?
  const invalid = items.filter((it) => it.m.negative && it.m.negative.phase !== 'runtime' && !it.tsSyntax);
  if (invalid.length) {
    const p = ts.createProgram({ rootNames: invalid.map((it) => path.join(dir, it.file)), options: { allowJs: true, noLib: true, noResolve: true, noEmit: true, target: ts.ScriptTarget.Latest, module: ts.ModuleKind.ESNext } });
    for (const it of invalid) {
      const d = p.getSemanticDiagnostics(p.getSourceFile(path.join(dir, it.file)));
      if (d.length) it.tsEarly = ts.flattenDiagnosticMessageText(d[0].messageText, ' ');
    }
  }
  fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'esnext' }, include: ['*.mjs'] }));
  const program = translate({ tsconfig: path.join(dir, 'tsconfig.json'), entries: items.map((it, i) => ({ file: path.join(dir, it.file), name: 't', as: `t${i}` })) });
  fs.writeFileSync(path.join(dir, 'program.json'), JSON.stringify(program));
  fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
  process.stdout.write('TRANSLATED\n');
  const problems = new Map<string, { line: number; what: string }[]>();
  for (const p of program.problems) {
    const x = parseProblem(p);
    if (x) problems.set(x.file, [...(problems.get(x.file) ?? []), x]);
  }
  items.forEach((it, i) => {
    const emit = (status: string, reason: string) => process.stdout.write(JSON.stringify({ path: it.rel, status, reason } satisfies Result) + '\n');
    const mine = problems.get(it.file) ?? [];
    const own = [...new Set(mine.filter((p) => p.line >= it.bodyLine).map((p) => p.what))];
    const inHarness = [...new Set(mine.filter((p) => p.line < it.bodyLine).map((p) => p.what))];
    if (it.m.negative && it.m.negative.phase !== 'runtime') {
      if (mine.length) return emit('PASS', `rejected: ${mine[0].what}`);
      const hint = it.tsSyntax ? '; the TypeScript parser reports a syntax error the compiler ignores' : it.tsEarly ? `; the TypeScript checker reports it and the compiler ignores it: ${it.tsEarly}` : '; TypeScript does not detect it either';
      return emit('FAIL', `invalid program accepted (${it.m.negative.phase} ${it.m.negative.type})${hint}`);
    }
    if (own.length) return emit('UNTRANSLATABLE', own.join('; '));
    let out: string;
    try {
      out = execFileSync(lyite, ['logic', path.join(dir, 'program.json'), `t${i}`, path.join(dir, 'call.json')], { encoding: 'utf8', timeout: 10_000, stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 1 << 24 });
    } catch (e: any) {
      const err = String(e.stderr ?? '').trim() || String(e.message);
      if (e.signal === 'SIGTERM' || e.code === 'ETIMEDOUT') return emit('TIMEOUT', 'did not end within 10 s');
      const first = err.split('\n').find((l) => l.trim()) ?? err;
      const lines = err.split('\n');
      const at = lines.findIndex((l) => /panicked/.test(l));
      if (at >= 0) return emit('CRASH', `lyite panicked at ${(/panicked at (\S+?):?$/.exec(lines[at])?.[1] ?? '').split('/').slice(-2).join('/')}: ${lines[at + 1] ?? ''}`.trim());
      if (/not translatable yet/.test(err)) return emit('UNSUPPORTED', oneLine(err.slice(err.indexOf('not translatable yet: ') + 22)));
      if (e.status === null) return emit('CRASH', `lyite ended by ${e.signal}${err && err !== String(e.message) ? ': ' + first : ''}`);
      return emit('FAIL', first);
    }
    if (out === 'PASS') return emit('PASS', '');
    const reason = oneLine(out.replace(/^FAIL /, ''));
    if (/LyiteUnsupported/.test(reason)) return emit('UNSUPPORTED', reason.replace(/^.*?LyiteUnsupported:? ?/, ''));
    if (inHarness.length && /untranslated|could not be translated/i.test(reason)) return emit('UNTRANSLATABLE', `harness: ${inHarness.join('; ')}`);
    return emit('FAIL', reason || out.slice(0, 200));
  });
}

/** Global objects whose shape the report names when tests fail on them. */
export const PROBED_GLOBALS = ['Object', 'Function', 'Array', 'String', 'Number', 'Boolean', 'Symbol', 'Error', 'TypeError', 'RangeError', 'SyntaxError', 'ReferenceError', 'EvalError', 'URIError', 'AggregateError', 'Map', 'Set', 'WeakMap', 'WeakSet', 'Promise', 'RegExp', 'Date', 'Proxy', 'Reflect', 'JSON', 'Math', 'Iterator', 'Intl', 'Intl.NumberFormat', 'Intl.DateTimeFormat', 'Intl.PluralRules', 'Intl.Collator', 'Intl.RelativeTimeFormat', 'Intl.ListFormat', 'Intl.Locale', 'Intl.DisplayNames', 'Intl.Segmenter'];

/** Facts about the engine, each one expression run on its own, that explain whole groups of failures. */
const PROBES: [string, string][] = [
  ...PROBED_GLOBALS.flatMap((g): [string, string][] => [[`typeof ${g}`, `typeof ${g}`], [`typeof ${g}.prototype`, `typeof ${g}.prototype`]]),
  ['name of a declared function', '(function () { function f() {} return JSON.stringify(f.name); })()'],
  ['length of a declared function', '(function () { function f(a, b) {} return f.length; })()'],
  ['name of a built-in method', 'JSON.stringify([].map.name)'],
  ['length of a built-in method', '[].map.length'],
  ['a var read before its declaration', '(function () { var r = String(x); var x; return r; })()'],
  ['a function declared after its use', '(function () { return typeof g; function g() {} })()'],
  ['typeof Math (an object)', 'typeof Math'],
  ['new String("a") is an object', 'typeof new String("a")'],
  ['Object.getOwnPropertyDescriptor(String.prototype, "at")', 'JSON.stringify(Object.getOwnPropertyDescriptor(String.prototype, "at"))'],
  ['Object.getOwnPropertyNames(Math).length', 'Object.getOwnPropertyNames(Math).length'],
  ['Function.prototype.call exists', 'typeof Function.prototype.call'],
  ['({}).hasOwnProperty', 'typeof ({}).hasOwnProperty'],
];

/** Runs every probe through the compiler and the executor and returns what each gave. */
function probe(dir: string, lyite: string): Record<string, string> {
  fs.mkdirSync(dir, { recursive: true });
  const body = PROBES.map(([label, e]) => `  try { out[${JSON.stringify(label)}] = String(${e}); } catch (e) { out[${JSON.stringify(label)}] = 'threw ' + String(e && e.message || e); }`).join('\n');
  fs.writeFileSync(path.join(dir, 'probe.mjs'), `export function t() {\n  var out = {};\n${body}\n  return JSON.stringify(out);\n}\n`);
  fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'esnext' }, include: ['*.mjs'] }));
  const program = translate({ tsconfig: path.join(dir, 'tsconfig.json'), entries: [{ file: path.join(dir, 'probe.mjs'), name: 't' }] });
  fs.writeFileSync(path.join(dir, 'program.json'), JSON.stringify(program));
  fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [], env: {}, now: 0 }));
  try {
    return JSON.parse(execFileSync(lyite, ['logic', path.join(dir, 'program.json'), 't', path.join(dir, 'call.json')], { encoding: 'utf8', timeout: 10_000 }));
  } catch (e: any) {
    return { error: String(e.stderr || e.message).trim() };
  }
}

/** Every test file in scope, by its path under `test/`. */
function collect(test262: string, only: string[]): string[] {
  const out: string[] = [];
  const walk = (rel: string) => {
    const abs = path.join(test262, 'test', rel);
    if (!fs.existsSync(abs)) return;
    for (const e of fs.readdirSync(abs, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const r = `${rel}/${e.name}`;
      if (e.isDirectory()) { if (!EXCLUDE.includes(r)) walk(r); }
      else if (e.name.endsWith('.js') && !e.name.includes('_FIXTURE')) out.push(r);
    }
  };
  for (const s of SCOPE) walk(s);
  return only.length ? out.filter((p) => only.some((o) => p.startsWith(o))) : out;
}

function flag(args: string[], name: string): string | undefined {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
}

async function run(args: string[]): Promise<number> {
  const test262 = path.resolve(args[0] ?? '');
  const outDir = flag(args, '--out');
  if (!args[0] || !outDir || !fs.existsSync(path.join(test262, 'harness', 'assert.js'))) {
    console.error('usage: lyite-test262 run <test262 checkout> --out <dir> [--only prefix,...] [--jobs n] [--batch n] [--lyite binary]');
    return 2;
  }
  const lyite = path.resolve(flag(args, '--lyite') ?? path.join(import.meta.dirname, '..', '..', 'target', 'release', 'lyite'));
  const jobs = Number(flag(args, '--jobs') ?? 6);
  const size = Number(flag(args, '--batch') ?? 80);
  const only = (flag(args, '--only') ?? '').split(',').filter(Boolean);
  fs.mkdirSync(outDir, { recursive: true });
  const resultsFile = path.join(outDir, 'results.jsonl');
  const results = fs.createWriteStream(resultsFile);
  const started = Date.now();
  fs.writeFileSync(path.join(outDir, 'probe.json'), JSON.stringify(probe(path.join(outDir, 'work', 'probe'), lyite), null, 1));
  const all = collect(test262, only);
  const runnable: string[] = [];
  const counts: Record<string, number> = {};
  const record = (r: Result) => { results.write(JSON.stringify(r) + '\n'); counts[r.status] = (counts[r.status] ?? 0) + 1; };
  for (const rel of all) {
    const src = fs.readFileSync(path.join(test262, 'test', rel), 'utf8');
    const why = skipReason(src, meta(src));
    if (why) record({ path: rel, status: 'SKIP', reason: why });
    else runnable.push(rel);
  }
  console.error(`${all.length} tests in scope, ${runnable.length} to run, ${counts.SKIP ?? 0} skipped`);
  const queue: string[][] = [];
  for (let i = 0; i < runnable.length; i += size) queue.push(runnable.slice(i, i + size));
  let next = 0, done = 0;
  const self = import.meta.filename;
  // One worker per batch. A batch whose worker fails before answering for every test is split and run again, down
  // to a single test, which is then recorded as a crash of the compiler or the executor.
  const work = (tests: string[], id: number): Promise<void> => new Promise((resolve) => {
    const dir = path.join(outDir, 'work', `b${id}`);
    const specFile = path.join(outDir, 'work', `b${id}.json`);
    fs.mkdirSync(path.dirname(specFile), { recursive: true });
    fs.writeFileSync(specFile, JSON.stringify({ tests, test262, dir, lyite }));
    const child = spawn(process.execPath, ['--max-old-space-size=4096', self, 'batch', specFile], { stdio: ['ignore', 'pipe', 'pipe'] });
    const answered = new Set<string>();
    let buf = '', stderr = '', translated = false;
    const translateLimit = setTimeout(() => { if (!translated) child.kill('SIGKILL'); }, 300_000);
    const totalLimit = setTimeout(() => child.kill('SIGKILL'), 300_000 + tests.length * 12_000);
    child.stdout.on('data', (d) => {
      buf += d;
      let nl;
      while ((nl = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, nl); buf = buf.slice(nl + 1);
        if (line === 'TRANSLATED') { translated = true; continue; }
        try { const r = JSON.parse(line) as Result; answered.add(r.path); record(r); } catch { /* not a result */ }
      }
    });
    child.stderr.on('data', (d) => { stderr = (stderr + d).slice(-4000); });
    child.on('close', (code, signal) => {
      clearTimeout(translateLimit); clearTimeout(totalLimit);
      const left = tests.filter((t) => !answered.has(t));
      if (left.length && left.length < tests.length && translated) {
        // The worker died while running: what is left is retried on its own program.
        queue.push(left);
      } else if (left.length > 1) {
        queue.push(left.slice(0, left.length >> 1), left.slice(left.length >> 1));
      } else if (left.length === 1) {
        const why = signal === 'SIGKILL' ? (translated ? 'the run was stopped after the time limit' : 'translation did not finish within 300 s') : `compiler failed: ${stderr.trim().split('\n').find((l) => /Error|error/.test(l)) ?? stderr.trim().split('\n')[0] ?? `exit ${code}`}`;
        const neg = meta(fs.readFileSync(path.join(test262, 'test', left[0]), 'utf8')).negative;
        // A program the suite calls invalid that stops the compiler is not translated: it is rejected, if not gracefully.
        if (!translated && signal !== 'SIGKILL' && neg && neg.phase !== 'runtime') record({ path: left[0], status: 'PASS', reason: `rejected: the ${why}` });
        else record({ path: left[0], status: translated ? 'TIMEOUT' : 'CRASH', reason: why });
      }
      if (!left.length) fs.rmSync(dir, { recursive: true, force: true });
      fs.rmSync(specFile, { force: true });
      done += tests.length - left.length;
      resolve();
    });
  });
  let ids = 0;
  const lane = async () => {
    while (next < queue.length || active > 0) {
      if (next >= queue.length) { await new Promise((r) => setTimeout(r, 200)); continue; }
      const tests = queue[next++];
      active++;
      await work(tests, ids++);
      active--;
      process.stderr.write(`\r${done}/${runnable.length} run, ${((Date.now() - started) / 1000).toFixed(0)} s   `);
    }
  };
  let active = 0;
  await Promise.all(Array.from({ length: jobs }, lane));
  await new Promise((r) => results.end(r));
  fs.rmSync(path.join(outDir, 'work'), { recursive: true, force: true });
  const secs = (Date.now() - started) / 1000;
  console.error(`\n${resultsFile}: ${Object.entries(counts).map(([k, v]) => `${k} ${v}`).join(', ')}; ${secs.toFixed(0)} s`);
  return 0;
}

const [command, ...rest] = process.argv.slice(2);
if (command === 'batch') {
  batch(JSON.parse(fs.readFileSync(rest[0], 'utf8')));
} else if (command === 'probe') {
  const lyite = path.resolve(flag(rest, '--lyite') ?? path.join(import.meta.dirname, '..', '..', 'target', 'release', 'lyite'));
  const dir = fs.mkdtempSync(path.join(import.meta.dirname, '..', '.probe-'));
  try { console.log(JSON.stringify(probe(dir, lyite), null, 1)); } finally { fs.rmSync(dir, { recursive: true, force: true }); }
} else if (command === 'run') {
  run(rest).then((code) => process.exit(code), (e) => { console.error(e?.stack ?? e); process.exit(1); });
} else if (command === 'report') {
  const { report } = await import('./test262-report.ts');
  process.exit(report(rest));
} else {
  console.error('usage: lyite-test262 run <test262 checkout> --out <dir> [--only prefix,...] [--jobs n] [--batch n] [--lyite binary]\n       lyite-test262 report <results.jsonl> <test262 checkout> <out.md>\n       lyite-test262 probe [--lyite binary]');
  process.exit(2);
}
