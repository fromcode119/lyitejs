// lyite-test262 report <results.jsonl> <test262 checkout> <out.md>
//
// Turns the results of a run into the conformance page: the pass rate per area, and every test that does not pass,
// grouped by the cause it shares with others. A cause is the failure message with what varies between tests taken
// out (values, names a test chose); a message only one or two tests give is grouped with the other assertion
// failures of the same built-in or syntax instead.
import fs from 'node:fs';
import path from 'node:path';

type Result = { path: string; status: string; reason: string };

const NOT_RUN = new Set(['SKIP']);

/** The table row a test belongs to. */
function area(p: string): string {
  const parts = p.split('/');
  if (parts[0] === 'built-ins' || parts[0] === 'intl402') return parts.length > 2 ? `${parts[0]}/${parts[1]}` : parts[0];
  // language/expressions/<x> and language/statements/<x> are each a row; anything else under language is one row.
  return parts.slice(0, parts[1] === 'expressions' || parts[1] === 'statements' ? Math.min(3, parts.length - 1) : 2).join('/');
}

/** The language features the suite is asked about, by where their tests live. */
const FEATURES: [string, RegExp][] = [
  ['statements', /^language\/statements\//],
  ['expressions', /^language\/expressions\//],
  ['destructuring', /dstr|destructuring/],
  ['classes', /^language\/(statements|expressions)\/class\//],
  ['generators', /^language\/(statements|expressions)\/(generators|yield)\/|gen-meth|\/gen-/],
  ['async functions and await', /^language\/(statements|expressions)\/(async-function|async-arrow-function|await|async-generator|for-await-of)\//],
  ['spread', /spread/],
  ['template literals', /^language\/expressions\/(template-literal|tagged-template)\//],
  ['optional chaining', /^language\/expressions\/optional-chaining\//],
  ['labelled statements', /^language\/statements\/labeled\//],
  ['for-in / for-of', /^language\/statements\/(for-in|for-of)\//],
];

/** The built-in or syntax a test is about: what an assertion failure without a shared message is grouped under. */
function feature(p: string): string {
  const parts = p.split('/').slice(0, -1);
  if (parts[0] === 'built-ins' || parts[0] === 'intl402') {
    const i = parts.indexOf('prototype');
    const name = i > 0 ? `${parts.slice(1, i).join('.')}.prototype${parts[i + 1] ? '.' + parts[i + 1] : ''}` : parts.slice(1, 3).join('.');
    return `${parts[0] === 'intl402' ? 'Intl ' : ''}${name}`;
  }
  return parts.slice(0, 3).join('/');
}

/** Engine facts measured by the run (`probe.json` beside the results): which globals and prototypes are missing. */
type Probe = Record<string, string>;

const NO_PROTOTYPE = new Set(['Math.prototype', 'JSON.prototype', 'Reflect.prototype', 'Proxy.prototype', 'Intl.prototype']);

/** A global or prototype the probe found missing that the test's code reads, preferring the one the test is about. */
function missingRead(src: string, p: string, probe: Probe): string | null {
  const own = p.split('/')[0] === 'intl402' ? `Intl.${p.split('/')[1]}` : p.split('/')[1];
  const missing: string[] = [];
  for (const [label, v] of Object.entries(probe)) {
    const m = /^typeof (\S+)$/.exec(label);
    if (!m || (v !== 'undefined' && !v.startsWith('threw'))) continue;
    const name = m[1];
    // These have no prototype in JavaScript either.
    if (NO_PROTOTYPE.has(name)) continue;
    if (name.endsWith('.prototype') && probe[`typeof ${name.slice(0, -10)}`]?.startsWith('undefined')) continue;
    const re = new RegExp(`(^|[^.\\w$])${name.replace(/\./g, '\\.')}(?![\\w$])`);
    if (re.test(src)) missing.push(name);
  }
  if (!missing.length) return null;
  const pick = missing.find((n) => n === own || n === `${own}.prototype`) ?? missing.find((n) => !n.startsWith('Intl') || own.startsWith('Intl')) ?? missing[0];
  return pick.endsWith('.prototype') ? `\`${pick}\` is undefined` : `\`${pick}\` is missing (typeof is "undefined")`;
}

/** What a failure has in common with others of the same cause. */
function normalise(r: Result, src: string, probe: Probe): string {
  let s = r.reason;
  if (r.status === 'TIMEOUT') return `${feature(r.path)}: did not end within the time limit`;
  if (r.status === 'CRASH') return `crash: ${s.replace(/\b\d+\b/g, 'N').slice(0, 160)}`;
  if (r.status === 'UNTRANSLATABLE') return `untranslatable: ${s.replace(/^harness: /, '').split('; ')[0]}`;
  if (/invalid program accepted/.test(s)) {
    if (/TypeScript parser reports/.test(s)) return 'invalid program accepted: a syntax error the TypeScript parser reports, which the compiler ignores';
    if (/TypeScript checker reports/.test(s)) return 'invalid program accepted: an early error the TypeScript checker reports, which the compiler ignores';
    return `invalid program accepted: an early error TypeScript does not detect either (${feature(r.path)})`;
  }
  // Reading something missing: name what is missing, when the probe found it missing and the test reads it.
  if (/undefined|is not a function|is not a constructor|is not defined/.test(s)) {
    const miss = missingRead(src.replace(/\/\*---[\s\S]*?---\*\//, ''), r.path, probe);
    if (miss) return miss;
  }
  // The regular expression engine names what it rejects after the pattern.
  const rx = /regular expression.*regex parse error:.*error: (.*)$/.exec(s);
  if (rx) return `${r.status.toLowerCase()}: regular expression rejected by the regex engine: ${rx[1].replace(/\b\d+\b/g, 'N')}`;
  const rx2 = /^regular expression: ([^/]*?) in \//.exec(s);
  if (rx2) return `${r.status.toLowerCase()}: regular expression: ${rx2[1]}`;
  s = s
    .replace(/«[^»]*»/g, '«…»')
    .replace(/"[^"]*"/g, '"…"')
    .replace(/at line \d+ column \d+/g, 'at line …')
    .replace(/\b\d+(\.\d+)?\b/g, 'N');
  // An assertion compares what the built-in gave with what it must give: the built-in is the cause, not the wording.
  if (r.status === 'FAIL' && s.startsWith('Test262Error')) {
    if (/Expected SameValue|should have the same contents|Expected true but got false|to be true|to be false/.test(s)) return `${feature(r.path)}: wrong result`;
    const t = /Expected a (\S+) to be thrown but no exception was thrown at all/.exec(s);
    if (t) return `${feature(r.path)}: no error thrown where one is required`;
    if (/Expected a \S+ but got a/.test(s)) return `${feature(r.path)}: the wrong kind of error thrown`;
    if (/should (not )?be (an own property|writable|enumerable|configurable)|descriptor/i.test(s)) return `${feature(r.path)}: wrong property descriptor`;
    return `${feature(r.path)}: assertion failed`;
  }
  return `${r.status.toLowerCase()}: ${s.slice(0, 160)}`;
}

/** What JavaScript answers for each probe. */
const EXPECTED: Record<string, string> = {
  ...Object.fromEntries(['Object', 'Function', 'Array', 'String', 'Number', 'Boolean', 'Symbol', 'Error', 'TypeError', 'RangeError', 'SyntaxError', 'ReferenceError', 'EvalError', 'URIError', 'AggregateError', 'Map', 'Set', 'WeakMap', 'WeakSet', 'Promise', 'RegExp', 'Date', 'Proxy', 'Iterator', 'Intl.NumberFormat', 'Intl.DateTimeFormat', 'Intl.PluralRules', 'Intl.Collator', 'Intl.RelativeTimeFormat', 'Intl.ListFormat', 'Intl.Locale', 'Intl.DisplayNames', 'Intl.Segmenter'].map((g) => [`typeof ${g}`, 'function'])),
  'typeof Reflect': 'object', 'typeof JSON': 'object', 'typeof Math': 'object', 'typeof Intl': 'object',
  ...Object.fromEntries(['Object', 'Array', 'String', 'Number', 'Boolean', 'Symbol', 'Error', 'TypeError', 'RangeError', 'SyntaxError', 'ReferenceError', 'EvalError', 'URIError', 'AggregateError', 'Map', 'Set', 'WeakMap', 'WeakSet', 'Promise', 'RegExp', 'Date', 'Iterator', 'Intl.NumberFormat', 'Intl.DateTimeFormat', 'Intl.PluralRules', 'Intl.Collator', 'Intl.RelativeTimeFormat', 'Intl.ListFormat', 'Intl.Locale', 'Intl.DisplayNames', 'Intl.Segmenter'].map((g) => [`typeof ${g}.prototype`, 'object'])),
  'typeof Function.prototype': 'function',
  'typeof Proxy.prototype': 'undefined', 'typeof Reflect.prototype': 'undefined', 'typeof JSON.prototype': 'undefined', 'typeof Math.prototype': 'undefined', 'typeof Intl.prototype': 'undefined',
  'name of a declared function': '"f"',
  'length of a declared function': '2',
  'name of a built-in method': '"map"',
  'length of a built-in method': '1',
  'a var read before its declaration': 'undefined',
  'a function declared after its use': 'function',
  'typeof Math (an object)': 'object',
  'new String("a") is an object': 'object',
  'Object.getOwnPropertyDescriptor(String.prototype, "at")': '{"writable":true,"enumerable":false,"configurable":true}',
  'Object.getOwnPropertyNames(Math).length': '44',
  'Function.prototype.call exists': 'function',
  '({}).hasOwnProperty': 'function',
};

export function report(args: string[]): number {
  const [file, test262, out] = args;
  if (!file || !test262 || !out) { console.error('usage: lyite-test262 report <results.jsonl> <test262 checkout> <out.md>'); return 2; }
  const results: Result[] = fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
  results.sort((a, b) => a.path.localeCompare(b.path));
  const rev = (() => { try { return fs.readFileSync(path.join(test262, '.git', 'HEAD'), 'utf8').trim(); } catch { return ''; } })();
  const sha = /^[0-9a-f]{40}$/.test(rev) ? rev : (() => { try { const ref = rev.replace(/^ref: /, ''); return fs.readFileSync(path.join(test262, '.git', ref), 'utf8').trim(); } catch { return 'unknown'; } })();

  const tally = (rs: Result[]) => {
    const c: Record<string, number> = {};
    for (const r of rs) c[r.status] = (c[r.status] ?? 0) + 1;
    const run = rs.length - (c.SKIP ?? 0);
    return { c, run, rate: run ? (100 * (c.PASS ?? 0)) / run : 0 };
  };
  const row = (name: string, rs: Result[]) => {
    const { c, run, rate } = tally(rs);
    return `| ${name} | ${run} | ${c.PASS ?? 0} | ${c.FAIL ?? 0} | ${c.UNTRANSLATABLE ?? 0} | ${c.UNSUPPORTED ?? 0} | ${(c.TIMEOUT ?? 0) + (c.CRASH ?? 0)} | ${c.SKIP ?? 0} | ${run ? rate.toFixed(1) + '%' : '–'} |`;
  };
  const header = '| Area | Run | Pass | Fail | Untranslatable | Unsupported | Timeout / crash | Skipped | Pass rate |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|';

  const byArea = new Map<string, Result[]>();
  for (const r of results) byArea.set(area(r.path), [...(byArea.get(area(r.path)) ?? []), r]);
  const groups = (prefix: string) => [...byArea.entries()].filter(([k]) => k.startsWith(prefix));

  // Causes: a normalised message shared by at least three tests; the rest under the feature they test.
  const failing = results.filter((r) => r.status !== 'PASS' && !NOT_RUN.has(r.status));
  const probeFile = path.join(path.dirname(file), 'probe.json');
  const probe: Probe = fs.existsSync(probeFile) ? JSON.parse(fs.readFileSync(probeFile, 'utf8')) : {};
  const byKey = new Map<string, Result[]>();
  for (const r of failing) {
    const key = normalise(r, fs.readFileSync(path.join(test262, 'test', r.path), 'utf8'), probe);
    byKey.set(key, [...(byKey.get(key) ?? []), r]);
  }
  const causes = new Map<string, Result[]>();
  for (const [k, rs] of byKey) {
    if (rs.length >= 3) { causes.set(k, rs); continue; }
    for (const r of rs) {
      const kind: Record<string, string> = { FAIL: 'failures', UNSUPPORTED: 'unsupported operations', UNTRANSLATABLE: 'untranslatable code', TIMEOUT: 'timeouts', CRASH: 'crashes' };
      const key = `${feature(r.path)}: other ${kind[r.status] ?? r.status.toLowerCase()} (messages vary)`;
      causes.set(key, [...(causes.get(key) ?? []), r]);
    }
  }
  const ranked = [...causes.entries()].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0]));
  const skipped = new Map<string, Result[]>();
  for (const r of results.filter((x) => x.status === 'SKIP')) skipped.set(r.reason, [...(skipped.get(r.reason) ?? []), r]);

  const all = tally(results);
  const md: string[] = [];
  const esc = (s: string) => s.replace(/\|/g, '\\|').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  md.push('---', 'path: /docs/conformance', 'description: How much of the ECMAScript conformance suite (Test262) the translator and the executor get right, and what fails.', '---', '');
  md.push('# Conformance', '');
  md.push(`Measured against [Test262](https://github.com/tc39/test262), the official ECMAScript conformance suite, at commit \`${sha.slice(0, 12)}\`. Each test is translated by the compiler and run by \`lyite logic\`, one process per test with a 10 s limit. Regenerate with:`, '');
  md.push('```sh', 'cargo build --release', 'git clone --depth 1 https://github.com/tc39/test262 /tmp/test262', 'node compiler/src/test262.ts run /tmp/test262 --out /tmp/t262', 'node compiler/src/test262.ts report /tmp/t262/results.jsonl /tmp/test262 docs/conformance.md', '```', '');
  md.push(`**${all.c.PASS ?? 0} of ${all.run} tests run pass (${all.rate.toFixed(1)}%)**; ${all.c.SKIP ?? 0} more were not run because they cannot apply to a server renderer (listed at the end).`, '');
  md.push('## How a test is run', '');
  md.push('- A test becomes a module of its own: the harness files it names (`assert.js`, `sta.js` and its `includes`), then its code as the body of a function called with `this` set to `globalThis`, and an exported entry that reports whether that call returned or threw. Modules are strict code, so tests marked `noStrict` are skipped and the rest run once, in strict mode.', '- Because the body is a function, not a script, a top-level `var` or function declaration does not become a property of the global object; a handful of tests that check this fail for that reason, not because of the engine.', '- A test marked `negative` with phase `parse`, `early` or `resolution` passes when the compiler reports a problem for it. It is never run.', '- A test marked `negative` with phase `runtime` passes when it throws an instance of the named error.', '- An `async` test passes when it calls `$DONE()` without an error before the entry\'s promise settles.', '');
  md.push('Statuses: **Fail** — an assertion failed or something unexpected was thrown; **Untranslatable** — the compiler reported part of the test\'s own code as something it cannot translate; **Unsupported** — the executor stopped at something it does not run yet (`LyiteUnsupported`); **Timeout / crash** — the run did not end within 10 s, or the executor or compiler failed outright. The pass rate counts every test that was run.', '');
  if (Object.keys(probe).length) {
    md.push('## Engine facts behind many failures', '');
    md.push('Measured by the run itself (`test262.ts probe`): each expression translated and run on its own. A wrong answer here is usually the cause of a large group below.', '');
    md.push('| Expression | lyite | JavaScript |', '|---|---|---|');
    for (const [k, v] of Object.entries(probe)) {
      const want = EXPECTED[k];
      if (want !== undefined && want !== v) md.push(`| \`${esc(k)}\` | ${esc(v)} | ${esc(want)} |`);
    }
    md.push('', 'Only the expressions whose answer differs from JavaScript are listed.', '');
  }
  md.push('## Pass rate by area', '');
  md.push('### Built-in objects', '', header, ...groups('built-ins/').map(([k, rs]) => row(k.replace('built-ins/', ''), rs)), row('**all built-ins**', results.filter((r) => r.path.startsWith('built-ins/'))), '');
  md.push('### Internationalisation (`intl402`)', '', header, ...groups('intl402').map(([k, rs]) => row(k.replace('intl402/', '') || 'intl402', rs)), row('**all intl402**', results.filter((r) => r.path.startsWith('intl402/'))), '');
  md.push('### Language', '', header, ...groups('language/').map(([k, rs]) => row(k.replace('language/', ''), rs)), row('**all language**', results.filter((r) => r.path.startsWith('language/'))), '');
  md.push('### Language features', '', 'The same language tests, gathered by the feature they exercise; a test can count under more than one feature.', '', header, ...FEATURES.map(([name, re]) => row(name, results.filter((r) => re.test(r.path)))), '');
  md.push('## Causes, by the number of tests they fail', '');
  md.push(`${failing.length} tests do not pass. Each cause below is a message the tests share, with the values that vary between them replaced by \`…\` or \`N\`; a message fewer than three tests give is counted under the built-in or syntax those tests are about. The numbers are tests, not distinct bugs: one missing piece usually fails many tests of every kind.`, '');
  md.push('| # | Cause | Tests |', '|---:|---|---:|');
  ranked.forEach(([k, rs], i) => md.push(`| ${i + 1} | ${esc(k)} | ${rs.length} |`));
  md.push('');
  md.push('## Every failing test, by cause', '');
  for (const [k, rs] of ranked) {
    md.push(`### ${esc(k)} — ${rs.length}`, '');
    const ex = rs.slice(0, 3).map((r) => `\`${r.path}\` — ${esc(r.reason.slice(0, 240)) || r.status}`);
    md.push('Examples:', '', ...ex.map((e) => `- ${e}`), '');
    md.push('<details><summary>All tests</summary>', '', ...rs.map((r) => `- \`${r.path}\`${r.status === 'FAIL' ? '' : ` (${r.status.toLowerCase()})`}`), '', '</details>', '');
  }
  md.push('## Not run', '');
  md.push('These tests cannot apply to a server renderer, or need a host the runner does not provide.', '');
  md.push('| Reason | Tests |', '|---|---:|');
  for (const [k, rs] of [...skipped.entries()].sort((a, b) => b[1].length - a[1].length)) md.push(`| ${esc(k)} | ${rs.length} |`);
  md.push('');
  md.push('Outside the measured scope entirely: `test/annexB`, `test/staging`, `test/harness`, and the built-ins `TypedArray`, `ArrayBuffer`, `DataView`, `BigInt`, `Atomics`, `SharedArrayBuffer`, `Temporal`, `WeakRef`, `FinalizationRegistry`, `ShadowRealm`, `AsyncDisposableStack`, `DisposableStack`, `Uint8Array`, `intl402/Temporal` and the iterator and generator prototypes not named in the tables.', '');
  fs.writeFileSync(out, md.join('\n'));
  console.error(`${out}: ${results.length} tests, ${ranked.length} causes`);
  return 0;
}
