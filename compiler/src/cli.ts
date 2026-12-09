// lyite-compile build <build.json> [--allow-problems]
// lyite-compile app <app dir>
// lyite-compile compare <app dir> --server <url> [--runs n] <path>...
// lyite-compile compile <host module> <data.json> <out dir> [--check <lyite binary>]
// lyite-compile publish <host module> --pages <dir> --lyite <binary> --token-file <path> [--server http://host:port] [--port n]
// lyite-compile builtins <lyite binary> [--check]
/* eslint-disable @typescript-eslint/no-explicit-any */
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';
import { loadHost } from './host.ts';
import { Session } from './session.ts';
import { Compiler } from './compile.ts';
import { Referee } from './referee.ts';
import { Publisher } from './publish.ts';
import { build, readBuildFile } from './build.ts';
import { prepare } from './app.ts';
import { compare } from './compare.ts';
import { format, generate, REGISTRY_FILE } from './builtins.ts';

const USAGE = `usage:
  lyite-compile compare <app dir> --server <url> [--runs n] <path>...
  lyite-compile app <app dir>
  lyite-compile build <build.json> [--allow-problems]
  lyite-compile compile <host module> <data.json> <out dir> [--check <lyite binary>]
  lyite-compile publish <host module> --pages <dir> --lyite <binary> --token-file <path> [--server http://host:port] [--port n]
  lyite-compile builtins <lyite binary> [--check]`;

function flag(args: string[], name: string): string | undefined {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
}

/** Translates the app a build file describes; code that cannot be translated fails it unless allowed. */
function buildCommand(args: string[]): number {
  const [file] = args;
  if (!file || file.startsWith('--')) { console.error(USAGE); return 2; }
  const { program, out, ms } = build(readBuildFile(file));
  const entries = Object.keys(program.entries).join(', ');
  console.log(`${out}: ${Object.keys(program.globals).length} declarations, ${Object.keys(program.modules).length} modules, entries ${entries}; ${ms.toFixed(0)} ms`);
  if (!program.problems.length) return 0;
  console.log(`${program.problems.length} part(s) could not be translated:`);
  for (const p of program.problems) console.log('  ' + p);
  return args.includes('--allow-problems') ? 0 : 1;
}

/** Finds what an ordinary React app says about itself and writes what the build needs under `<app>/.lyite/`. */
function appCommand(args: string[]): number {
  const [dir] = args;
  if (!dir || dir.startsWith('--')) { console.error(USAGE); return 2; }
  const p = prepare(dir);
  console.log(JSON.stringify({ lyite: p.lyite, buildFile: p.buildFile, ...p.app }));
  return 0;
}

/** Writes builtins.json: the standard library's built-ins, and which of them the runtime provides. With `--check`,
 * only says whether the file is what the runtime answers now. */
function builtinsCommand(args: string[]): number {
  const [lyite] = args;
  if (!lyite || lyite.startsWith('--')) { console.error(USAGE); return 2; }
  const text = format(generate(lyite));
  if (args.includes('--check')) {
    if (fs.readFileSync(REGISTRY_FILE, 'utf8') === text) return 0;
    console.log('builtins.json is not what the runtime provides: run lyite-compile builtins <lyite binary>');
    return 1;
  }
  fs.writeFileSync(REGISTRY_FILE, text);
  return 0;
}

async function compile(args: string[]): Promise<number> {
  const [hostModule, dataFile, out] = args;
  if (!hostModule || !dataFile || !out) { console.error(USAGE); return 2; }
  const data = JSON.parse(fs.readFileSync(dataFile, 'utf8'));
  const session = new Session(await loadHost(hostModule), 'lyite');
  await session.boot();
  const lyite = flag(args, '--check');
  let compiler = new Compiler(session);
  let c = await compiler.compile(data, out);
  // With a check, the page is compiled again with outputs stored for data it has never seen, then proved on both.
  const other = lyite ? compiler.variant(data) : null;
  if (other) { compiler = new Compiler(session); c = await compiler.compile(data, out, [other]); }
  console.log(`compiled in ${c.ms.toFixed(0)} ms: ${c.slots} data slots, ${c.computed.length} computed part(s), ${c.assumptions} values held fixed`);
  for (const p of c.computed) console.log(`  computed: ${p.name} (${p.why}); reads ${p.reads} data path(s)${p.pure ? '' : '; reads the clock'}`);
  for (const i of c.impure) console.log(`  impure call: ${i}`);
  if (!lyite || !other) return 0;
  // Proof: the executor's HTML against React's, for the real data and for data the compiler never saw.
  const referee = new Referee(hostModule);
  let failed = 0;
  try {
    for (const [label, d] of [['real data', data], ['other data', other]] as const) {
      const file = `${out}/check-${label.replace(' ', '-')}.json`;
      fs.writeFileSync(file, JSON.stringify(d));
      const expected = await referee.render(d);
      try {
        const html = execFileSync(lyite, ['page', out, file], { encoding: 'utf8', maxBuffer: 1 << 28 });
        if (html === expected) console.log(`${label}: identical to React (${html.length} bytes)`);
        else { failed++; let k = 0; while (k < html.length && html[k] === expected[k]) k++; console.log(`${label}: differs at ${k}\n  react: ${expected.slice(Math.max(0, k - 80), k + 80)}\n  lyite: ${html.slice(Math.max(0, k - 80), k + 80)}`); }
      } catch (e: any) { failed++; console.log(`${label}: ${String(e.stderr || e.message).trim()}`); }
      fs.rmSync(file);
    }
  } finally { referee.close(); }
  return failed ? 1 : 0;
}

async function publish(args: string[]): Promise<number> {
  const [hostModule] = args;
  const pages = flag(args, '--pages'), lyite = flag(args, '--lyite'), tokenFile = flag(args, '--token-file');
  if (!hostModule || !pages || !lyite || !tokenFile) { console.error(USAGE); return 2; }
  const token = fs.readFileSync(tokenFile, 'utf8').trim();
  if (token.length < 16) { console.error('the token must be at least 16 characters'); return 2; }
  const publisher = await Publisher.start({ host: hostModule, pages, lyite, token, server: flag(args, '--server') });
  const port = Number(flag(args, '--port') ?? 7071);
  publisher.listen(port);
  console.error(`lyite-compile: publishing into ${pages} on 127.0.0.1:${port}`);
  return new Promise(() => undefined);
}

const [command, ...rest] = process.argv.slice(2);
async function compareCommand(args: string[]): Promise<number> {
  const [dir] = args;
  const server = flag(args, '--server');
  const runs = Number(flag(args, '--runs') ?? 200);
  const paths = args.slice(1).filter((a, i, all) => !a.startsWith('--') && !['--server', '--runs'].includes(all[i - 1] ?? ''));
  if (!dir || !server || !paths.length) { console.error(USAGE); return 2; }
  return compare(dir, server.replace(/\/$/, ''), paths, runs);
}

const run = command === 'compare' ? compareCommand(rest) : command === 'app' ? Promise.resolve().then(() => appCommand(rest)) : command === 'build' ? Promise.resolve().then(() => buildCommand(rest)) : command === 'builtins' ? Promise.resolve().then(() => builtinsCommand(rest)) : command === 'compile' ? compile(rest) : command === 'publish' ? publish(rest) : Promise.resolve((console.error(USAGE), 2));
run.then((code) => process.exit(code), (e) => { console.error(e?.stack ?? e); process.exit(1); });
