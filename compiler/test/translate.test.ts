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
