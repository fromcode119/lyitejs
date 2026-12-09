// `lyite-compile compare <app dir> --server <url> <path>...`: renders each path with the app's own React in Node
// (`renderToString` of the same server entry) and asks a running `lyite serve` for the same page, and says whether
// the HTML is identical, how long each took per request and how much memory each process holds.
//
//   lyite serve my-app &
//   node compiler/src/cli.ts compare my-app --server http://127.0.0.1:3000 / /about --runs 200
//
// The reference runs in a process of its own, so its memory is the app's alone.
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export type Reference = { html: Record<string, string>; status: Record<string, number>; ms: Record<string, number>; rssMb: number };

/** The worker: loads the reference bundle in this process, renders each path `runs` times, prints JSON. */
export async function reference(app: string, origin: string, paths: string[], runs: number): Promise<Reference> {
  const require = (await import('node:module')).createRequire(path.join(app, 'package.json'));
  const { renderToString } = require('react-dom/server');
  const entry = await import(pathToFileURL(path.join(app, '.lyite/ref/entry.js')).href);
  const render = entry.renderPage ?? entry.render ?? entry.default;
  // What the entry answers: a page object (`{ html, status }`), a string, or an element.
  const once = async (p: string): Promise<{ html: string; status: number }> => {
    const r = await render(p, origin);
    if (r && typeof r === 'object' && 'html' in r) return { html: r.html, status: r.status ?? 200 };
    if (r && typeof r === 'object' && 'redirect' in r) return { html: '', status: r.status };
    return { html: typeof r === 'string' ? r : renderToString(r), status: 200 };
  };
  const html: Record<string, string> = {};
  const status: Record<string, number> = {};
  const ms: Record<string, number> = {};
  for (const p of paths) {
    const first = await once(p);
    html[p] = first.html;
    status[p] = first.status;
    for (let i = 0; i < Math.min(runs, 20); i++) await once(p); // warm up
    const t0 = performance.now();
    for (let i = 0; i < runs; i++) await once(p);
    ms[p] = (performance.now() - t0) / runs;
  }
  return { html, status, ms, rssMb: process.memoryUsage().rss / 1048576 };
}

function rssOf(pid: number): number {
  return Number(execFileSync('ps', ['-o', 'rss=', '-p', String(pid)]).toString().trim()) / 1024;
}

/** The elements React writes first for the head (`<title>`, `<meta>`, `<link>`), and what follows them: lyite moves
 * the first into the document's `<head>`. */
function splitHoisted(html: string): [string, string] {
  let at = 0;
  for (;;) {
    const rest = html.slice(at);
    const end = rest.startsWith('<title>') ? rest.indexOf('</title>') + 8 : rest.startsWith('<meta ') || rest.startsWith('<link ') ? rest.indexOf('/>') + 2 : 0;
    if (end <= 0 || (rest.startsWith('<title>') && end < 8)) return [html.slice(0, at), html.slice(at)];
    at += end;
  }
}

/** The page's HTML inside the mount element, from a document lyite answered. */
function inner(doc: string, mount: string): string {
  const open = new RegExp(`<([a-z0-9]+)[^>]*\\bid=["']${mount}["'][^>]*>`).exec(doc);
  if (!open) throw new Error(`the answer has no element with id="${mount}"`);
  const start = open.index + open[0].length;
  const end = doc.indexOf(`</${open[1]}>`, start);
  return doc.slice(start, doc.lastIndexOf(`</${open[1]}>`) > end ? doc.lastIndexOf(`</${open[1]}>`) : end);
}

export async function compare(app: string, server: string, paths: string[], runs: number): Promise<number> {
  const dir = path.resolve(app);
  const settings = JSON.parse(fs.readFileSync(path.join(dir, '.lyite/app.json'), 'utf8')) as { mount: string };
  const vite = path.join(dir, 'node_modules/.bin/vite');
  const built = spawnSync(vite, ['build', '--config', '.lyite/vite.ref.ts'], { cwd: dir, encoding: 'utf8' });
  if (built.status !== 0) { console.error(built.stdout + built.stderr); return 1; }
  const worker = spawnSync(process.execPath, [new URL(import.meta.url).pathname, '--worker', dir, server, String(runs), ...paths], { encoding: 'utf8', maxBuffer: 1 << 28 });
  if (worker.status !== 0) { console.error(worker.stderr); return 1; }
  const ref = JSON.parse(worker.stdout) as Reference;

  const health = await (await fetch(`${server}/health`)).json() as { pid: number };
  let failed = 0;
  console.log(`${'path'.padEnd(24)} ${'html'.padEnd(10)} ${'node ms/render'.padEnd(15)} ${'lyite ms/render'.padEnd(16)} lyite ms/request (http, wall)`);
  for (const p of paths) {
    const res = await fetch(server + p, { redirect: 'manual' });
    const doc = await res.text();
    const [head, expectedBody] = splitHoisted(ref.html[p]);
    const redirected = res.status >= 300 && res.status < 400;
    const got = redirected ? '' : inner(doc, settings.mount);
    const inHead = head.split(/(?<=>)(?=<)/).every((el) => doc.includes(el));
    const same = got === expectedBody && inHead && res.status === ref.status[p];
    if (res.status !== ref.status[p]) console.log(`${p}: status ${res.status}, React's entry says ${ref.status[p]}`);
    if (!inHead) console.log(`${p}: the head elements React writes first are not in the document's <head>: ${head}`);
    if (!same) {
      failed++;
      let k = 0; while (k < got.length && got[k] === expectedBody[k]) k++;
      console.log(`${p}: DIFFERENT at byte ${k}\n  react: ${expectedBody.slice(Math.max(0, k - 80), k + 80)}\n  lyite: ${got.slice(Math.max(0, k - 80), k + 80)}`);
    }
    for (let i = 0; i < 20; i++) await (await fetch(server + p)).text();
    let render = 0;
    const t0 = performance.now();
    for (let i = 0; i < runs; i++) {
      const r = await fetch(server + p);
      await r.text();
      render += Number(/dur=([\d.]+)/.exec(r.headers.get('server-timing') ?? '')?.[1] ?? NaN);
    }
    const wall = (performance.now() - t0) / runs;
    console.log(`${p.padEnd(24)} ${(same ? `identical (${got.length} B, ${res.status})` : 'DIFFERENT').padEnd(10)} ${ref.ms[p].toFixed(3).padEnd(15)} ${(render / runs).toFixed(3).padEnd(16)} ${wall.toFixed(3)}`);
  }
  console.log(`memory (RSS): node reference process ${ref.rssMb.toFixed(0)} MB; lyite server ${rssOf(health.pid).toFixed(0)} MB`);
  return failed ? 1 : 0;
}

if (process.argv[2] === '--worker') {
  const [, , , dir, origin, runs, ...paths] = process.argv;
  reference(dir, origin, paths, Number(runs)).then((r) => { process.stdout.write(JSON.stringify(r)); }, (e) => { console.error(e?.stack ?? e); process.exit(1); });
}
