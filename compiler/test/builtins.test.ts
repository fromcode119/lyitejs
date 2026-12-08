// A JavaScript built-in the runtime does not implement is named when the app is translated, with its file and line,
// and a call that reaches one anyway stops the render naming it. Needs the release binary: `cargo build --release`
// (or LYITE_BIN pointing at one).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { translate } from '../src/translate.ts';

const here = import.meta.dirname;
const LYITE = process.env.LYITE_BIN ?? path.join(here, '..', '..', 'target', 'release', 'lyite');
const cli = path.join(here, '..', 'src', 'cli.ts');

/** Writes `files` into a fresh directory, runs `fn` in it, and removes it. */
function withApp(files: Record<string, string>, fn: (dir: string) => void): void {
  const dir = fs.mkdtempSync(path.join(here, '.builtins-'));
  try {
    for (const [name, text] of Object.entries(files)) {
      fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
      fs.writeFileSync(path.join(dir, name), text);
    }
    fn(dir);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

const TSCONFIG = JSON.stringify({ compilerOptions: { strict: true, jsx: 'react-jsx', module: 'esnext', moduleResolution: 'bundler', target: 'es2022', lib: ['esnext'], allowJs: true }, include: ['*.tsx'] });

test('a built-in the runtime does not have is named with its file and line; one it has, and an app method of the same name, are not', () => {
  withApp({
    'tsconfig.json': TSCONFIG,
    'price.tsx': [
      "import { money } from 'fmt';",
      '// A class of the app may have a method a built-in also has.',
      'class Label { anchor(): boolean { return true; } }',
      'export function Price(props: { amount: number; name: string; tags: readonly string[] }) {',
      "  const shown = Promise.withResolvers() ? props.amount : 0;",
      "  const ok = props.name.anchor('x') !== '' && new Label().anchor();",
      "  const name = props.name.trim().normalize('NFC').padStart(3);",
      '  const tags = props.tags.toSorted().join(Math.f16round(1) > 0 ? \', \' : \'\');',
      '  const own = Object.groupBy(props.tags, (t) => t);',
      '  const big = new FinalizationRegistry(() => {}) !== null;',
      "  const segments = typeof Intl.Segmenter === 'function' ? 'yes' : 'no';",
      "  const kept = [...props.tags]['copyWithin'](0, 1);",
      '  return <p>{shown}{String(ok)}{name}{tags}{String(own)}{String(big)}{segments}{money(1)}{kept}</p>;',
      '}',
    ].join('\n'),
    // A library that ships JavaScript with type declarations: its code has no types to resolve.
    'node_modules/fmt/package.json': JSON.stringify({ name: 'fmt', type: 'module', module: 'index.mjs', types: 'index.d.ts' }),
    'node_modules/fmt/index.d.ts': 'export declare function money(n: number): string;\n',
    'node_modules/fmt/index.mjs': "export function money(n) {\n  return String(Promise.withResolvers() !== null) + Math.max(n, 0);\n}\n",
  }, (dir) => {
    const program = translate({ tsconfig: path.join(dir, 'tsconfig.json'), entries: [{ file: path.join(dir, 'price.tsx'), name: 'Price' }] });
    const problems = program.problems.join('\n');
    assert.deepEqual(program.problems.map((p) => p.replace(/ is not implemented in lyite: .*$/, '')).sort(), [
      'node_modules/fmt/index.mjs:2 Promise.withResolvers',
      'price.tsx:10 FinalizationRegistry',
      'price.tsx:12 Array.prototype.copyWithin',
      'price.tsx:5 Promise.withResolvers',
      'price.tsx:6 String.prototype.anchor',
      'price.tsx:8 Math.f16round',
      'price.tsx:9 Object.groupBy',
    ], problems);
    // Named as the code wrote the use, so the line reads as it does in the editor.
    assert.match(problems, /^price\.tsx:5 Promise\.withResolvers is not implemented in lyite: Promise\.withResolvers\(\)/m);
    assert.match(problems, /^price\.tsx:6 String\.prototype\.anchor is not implemented in lyite: props\.name\.anchor\('x'\)$/m);
    // What the runtime has is not named: trim, normalize, padStart, toSorted, Math.max, and asking with typeof.
    assert.doesNotMatch(problems, /trim|normalize|padStart|toSorted|Math\.max|Segmenter|Label/);
  });
});

test('the build fails on such a built-in unless problems are allowed, and the program carries its name', () => {
  withApp({
    'tsconfig.json': TSCONFIG,
    'page.tsx': "export function Page(props: { n: number }) {\n  return <p>{String(Promise.withResolvers() !== null)}{props.n}</p>;\n}\n",
    'build.json': JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'page.tsx', export: 'Page' }], out: 'out/program.json' }),
  }, (dir) => {
    const run = (...extra: string[]) => execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json'), ...extra], { encoding: 'utf8', stdio: 'pipe' });
    assert.throws(() => run(), (e: { status: number; stdout: string }) => e.status === 1 && /page\.tsx:2 Promise\.withResolvers is not implemented in lyite/.test(e.stdout));
    run('--allow-problems');
    const written = JSON.parse(fs.readFileSync(path.join(dir, 'out', 'program.json'), 'utf8'));
    assert.match(written.problems.join('\n'), /^page\.tsx:2 Promise\.withResolvers is not implemented in lyite/);
    // Reaching it fails the render with its name, even inside a `try`.
    fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [{ n: 3 }], env: {}, now: 0 }));
    assert.throws(() => execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'Page', path.join(dir, 'call.json')], { encoding: 'utf8', stdio: 'pipe' }), /Promise\.withResolvers is not implemented in lyite/);
  });
});

test('a call the checker cannot see (typed any) that reaches a missing built-in stops the render naming it, even inside a try', () => {
  withApp({
    'tsconfig.json': TSCONFIG,
    'page.tsx': [
      '// `any` hides from the checker what is called; the runtime names it when the call is made.',
      'function shown(n: number, how: string): string {',
      "  if (how === 'number') { try { return String((Promise as any).withResolvers()); } catch { return '0'; } }",
      "  if (how === 'new') { try { return String((Math as any).f16round(n)); } catch { return '0'; } }",
      "  if (how === 'string') { try { return String((String(n) as any).anchor('x')); } catch { return '0'; } }",
      "  if (how === 'mine') { try { return (({} as any).anchor('x')); } catch { return 'caught'; } }",
      '  return String(n);',
      '}',
      'export function Page(props: { n: number; how: string }) { return <p>{shown(props.n, props.how)}</p>; }',
    ].join('\n'),
    'build.json': JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'page.tsx', export: 'Page' }], out: 'out/program.json' }),
  }, (dir) => {
    assert.doesNotMatch(execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' }), /could not be translated/);
    const render = (how: string) => {
      fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [{ n: 3, how }], env: {}, now: 0 }));
      try {
        return execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'Page', path.join(dir, 'call.json')], { encoding: 'utf8', stdio: 'pipe' });
      } catch (e) {
        return String((e as { stderr: string }).stderr);
      }
    };
    assert.match(render('number'), /Promise\.withResolvers is not implemented in lyite \(called as Promise\.withResolvers\)/);
    assert.match(render('new'), /Math\.f16round is not implemented in lyite/);
    assert.match(render('string'), /String\.prototype\.anchor is not implemented in lyite/);
    // An object of the app that has no such method is the app's own TypeError, which its `catch` takes.
    assert.equal(render('mine'), '<p>caught</p>');
    assert.equal(render('plain'), '<p>3</p>');
  });
});

test('builtins.json is what the runtime provides now', () => {
  // A built binary sits in target/, away from the repository's data file: the probe of Intl.Collator reads it.
  const data = path.join(here, '..', '..', 'data', 'lyite-icu.dat');
  const out = execFileSync(process.execPath, [cli, 'builtins', LYITE, '--check'], { encoding: 'utf8', env: { ...process.env, LYITE_ICU_DATA: data } });
  assert.equal(out, '');
});
