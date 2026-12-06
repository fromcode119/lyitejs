// The publisher, kept booted beside a Lyite server. Publishing a page's data:
//   1. If the data keeps everything the current program holds fixed (and every computed part already has an
//      output for it), the program is kept and only the data is new. Otherwise the page is compiled again.
//   2. The new version is rendered by the Lyite executor and by React (the referee) and the two are compared byte
//      for byte. A difference on a kept program means compiling again; a difference after compiling refuses the
//      publish, and the page stays as it was.
//   3. `<pages>/<name>` is pointed at the new version in one step, and the Lyite server is told to reload it.
/* eslint-disable @typescript-eslint/no-explicit-any */
import fs from 'node:fs';
import path from 'node:path';
import http from 'node:http';
import { timingSafeEqual } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { loadHost } from './host.ts';
import { Session } from './session.ts';
import { Compiler, keepsAssumptions, lookup } from './compile.ts';
import { Referee } from './referee.ts';

export interface PublisherOptions {
  /** The host module (see host.ts). */
  host: string;
  /** The pages directory the Lyite server serves (`lyite serve --pages`). */
  pages: string;
  /** The `lyite` binary. */
  lyite: string;
  /** The Lyite server to tell, `http://host:port`; none to only write the pages. */
  server?: string;
  /** Versions kept per page, the current one included. */
  keep?: number;
  /** The token both sides share: `/publish` requires it as `Authorization: Bearer <token>`, and it is sent to the
   *  Lyite server (started with the same token) to reload a page. */
  token: string;
}

export interface Published { name: string; version: string; compiled: boolean; ms: number; bytes: number }

export class Refused extends Error {}

const NAME = /^[A-Za-z0-9_-][A-Za-z0-9_.-]{0,199}$/;

function firstDifference(a: string, b: string): string {
  let k = 0;
  while (k < a.length && a[k] === b[k]) k++;
  return `at ${k}: lyite …${JSON.stringify(a.slice(Math.max(0, k - 60), k + 60))} react …${JSON.stringify(b.slice(Math.max(0, k - 60), k + 60))}`;
}

export class Publisher {
  private queue: Promise<unknown> = Promise.resolve();
  /** Pages to publish again when what they show changes with the clock. */
  private readonly timers = new Map<string, NodeJS.Timeout>();

  readonly options: PublisherOptions;
  private readonly session: Session;
  private readonly referee: Referee;

  private constructor(options: PublisherOptions, session: Session, referee: Referee) {
    this.options = options; this.session = session; this.referee = referee;
  }

  /** Boots the app once for compiling and once, in its own process, with React for checking. */
  static async start(options: PublisherOptions): Promise<Publisher> {
    const session = new Session(await loadHost(options.host), 'lyite');
    await session.boot();
    fs.mkdirSync(options.pages, { recursive: true });
    return new Publisher(options, session, new Referee(options.host));
  }

  close(): void {
    for (const t of this.timers.values()) clearTimeout(t);
    this.timers.clear();
    this.referee.close();
  }

  /** Publishes one page; publishes run one at a time. */
  publish(name: string, data: any): Promise<Published> {
    const run = this.queue.then(() => this.publishNow(name, data));
    this.queue = run.catch(() => undefined);
    return run;
  }

  private versions(name: string): string { return path.join(this.options.pages, '.versions', name); }

  private current(name: string): string | null {
    try { return fs.realpathSync(path.join(this.options.pages, name)); } catch { return null; }
  }

  private render(dir: string): string {
    return execFileSync(this.options.lyite, ['page', dir], { encoding: 'utf8', maxBuffer: 1 << 28 });
  }

  /** Every computed part of the program in `dir` has an output stored for this data. */
  private computedCovered(dir: string, data: any): boolean {
    const computed: { deps: (string | number)[][]; entries: { values: any[] }[] }[] = JSON.parse(fs.readFileSync(path.join(dir, 'computed.json'), 'utf8'));
    // A part that reads the clock holds until the moment the host gave when it was published.
    const clock = path.join(dir, 'clock.json');
    const until: number | null = fs.existsSync(clock) ? JSON.parse(fs.readFileSync(clock, 'utf8')).until : null;
    const clockHolds = fs.existsSync(clock) && (until === null || until > Date.now());
    return computed.every((c: any) => {
      if (c.pure === false && !clockHolds) return false;
      const key = JSON.stringify(c.deps.map((p) => lookup(data, p) ?? null));
      return c.entries.some((e) => JSON.stringify(e.values) === key);
    });
  }

  private async publishNow(name: string, data: any): Promise<Published> {
    if (!NAME.test(name)) throw new Refused('a page name is letters, digits, "-", "_" and "."');
    const t0 = performance.now();
    const all = this.versions(name);
    fs.mkdirSync(all, { recursive: true });
    const numbers = fs.readdirSync(all).map((v) => Number(v.slice(1))).filter((n) => Number.isInteger(n));
    const version = `v${Math.max(0, ...numbers) + 1}`;
    const dir = path.join(all, version);
    const expected = await this.referee.render(data);
    const now = this.current(name);
    let compiled = false;
    let html: string | null = null;
    if (now && keepsAssumptions(now, data) && this.computedCovered(now, data)) {
      fs.mkdirSync(dir);
      for (const f of ['program.json', 'computed.json', 'assumptions.json']) fs.copyFileSync(path.join(now, f), path.join(dir, f));
      fs.writeFileSync(path.join(dir, 'data.json'), JSON.stringify(data));
      const rendered = this.session.render(data);
      if (this.session.host.meta) fs.writeFileSync(path.join(dir, 'meta.json'), JSON.stringify(this.session.host.meta(data, rendered) ?? null));
      html = this.render(dir);
      if (html !== expected) { fs.rmSync(dir, { recursive: true }); html = null; }
    }
    if (html === null) {
      compiled = true;
      try { await new Compiler(this.session).compile(data, dir); }
      catch (e: any) { fs.rmSync(dir, { recursive: true, force: true }); throw new Refused(`the page could not be compiled: ${e?.message ?? e}`); }
      html = this.render(dir);
      if (html !== expected) {
        const why = firstDifference(html, expected);
        fs.rmSync(dir, { recursive: true });
        throw new Refused(`the compiled page differs from React ${why}`);
      }
    }
    // One step: a new link renamed over the old one.
    const link = path.join(this.options.pages, name);
    const tmp = `${link}.${process.pid}.tmp`;
    fs.rmSync(tmp, { force: true });
    fs.symlinkSync(path.join('.versions', name, version), tmp);
    fs.renameSync(tmp, link);
    if (this.options.server) await this.reload(name);
    this.prune(name, version);
    this.schedule(name, data, dir);
    return { name, version, compiled, ms: Math.round(performance.now() - t0), bytes: Buffer.byteLength(html) };
  }

  /** Computes the outputs the current version of a page is missing for this data and stores them in the Lyite
   *  server, so the page can be served for it without publishing it. Data that changes what the page holds fixed
   *  needs a publish instead. */
  compute(name: string, data: any): Promise<{ stored: number }> {
    const run = this.queue.then(() => this.computeNow(name, data));
    this.queue = run.catch(() => undefined);
    return run;
  }

  private async computeNow(name: string, data: any): Promise<{ stored: number }> {
    if (!NAME.test(name)) throw new Refused('a page name is letters, digits, "-", "_" and "."');
    const now = this.current(name);
    if (!now) throw new Refused(`no page ${name}`);
    if (!keepsAssumptions(now, data)) throw new Refused('this data changes what the page holds fixed; publish it instead');
    if (!this.options.server) throw new Refused('there is no Lyite server to store the outputs in');
    const published = JSON.parse(fs.readFileSync(path.join(now, 'data.json'), 'utf8'));
    const tmp = fs.mkdtempSync(path.join(this.versions(name), '.compute-'));
    try {
      await new Compiler(this.session).compile(published, tmp, [data]);
      if (fs.readFileSync(path.join(tmp, 'program.json'), 'utf8') !== fs.readFileSync(path.join(now, 'program.json'), 'utf8')) {
        throw new Refused('the page has changed since it was published; publish it again');
      }
      const computed: { deps: (string | number)[][]; entries: { values: any[]; tree: any }[] }[] = JSON.parse(fs.readFileSync(path.join(tmp, 'computed.json'), 'utf8'));
      let stored = 0;
      for (const [part, c] of computed.entries()) {
        const key = JSON.stringify(c.deps.map((p) => lookup(data, p) ?? null));
        const entry = c.entries.find((e) => JSON.stringify(e.values) === key);
        if (!entry) continue;
        const res = await fetch(`${this.options.server}/page/${encodeURIComponent(name)}/computed/${part}`, {
          method: 'PUT',
          headers: { authorization: `Bearer ${this.options.token}` },
          body: JSON.stringify({ key, tree: entry.tree }),
        });
        if (res.status === 204) stored++;
        else if (res.status !== 409) throw new Error(`the Lyite server did not store part ${part}: ${res.status} ${await res.text()}`);
      }
      return { stored };
    } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
  }

  /** Publishes the page again when the host says its output changes with the clock. */
  private schedule(name: string, data: any, dir: string): void {
    clearTimeout(this.timers.get(name));
    this.timers.delete(name);
    if (!this.session.host.validUntil) return;
    const until = this.session.host.validUntil(data);
    fs.writeFileSync(path.join(dir, 'clock.json'), JSON.stringify({ until: until == null ? null : Number(until) }));
    if (until == null) return;
    const wait = Math.max(0, Number(until) - Date.now());
    // A timer holds at most about 24 days; a later moment is reached in steps.
    const step = Math.min(wait, 2 ** 31 - 1);
    const timer = setTimeout(() => {
      this.timers.delete(name);
      if (step < wait) { this.schedule(name, data, dir); return; }
      this.publish(name, data).catch((e) => console.error(`publishing ${name} again at ${new Date().toISOString()}: ${e?.message ?? e}`));
    }, step);
    timer.unref();
    this.timers.set(name, timer);
  }

  private async reload(name: string): Promise<void> {
    const res = await fetch(`${this.options.server}/page/${encodeURIComponent(name)}/reload`, { method: 'POST', headers: { authorization: `Bearer ${this.options.token}` } });
    if (res.status !== 204) throw new Error(`the Lyite server did not reload ${name}: ${res.status} ${await res.text()}`);
  }

  private prune(name: string, current: string): void {
    const keep = Math.max(1, this.options.keep ?? 3);
    const all = this.versions(name);
    const old = fs.readdirSync(all).filter((v) => /^v\d+$/.test(v) && v !== current).sort((a, b) => Number(b.slice(1)) - Number(a.slice(1)));
    for (const v of old.slice(keep - 1)) fs.rmSync(path.join(all, v), { recursive: true, force: true });
  }

  /** Is this request from a holder of the token, and not from a browser page? */
  private allowed(req: http.IncomingMessage): string | null {
    const sent = Buffer.from(String(req.headers.authorization ?? '').replace(/^Bearer /, ''));
    const token = Buffer.from(this.options.token);
    if (!this.options.token || sent.length !== token.length || !timingSafeEqual(sent, token)) return 'a publish needs the token';
    // A browser always says where a request came from; the services that publish never do.
    if (req.headers.origin !== undefined) return 'not accepted from a browser';
    if (!String(req.headers['content-type'] ?? '').startsWith('application/json')) return 'the body must be application/json';
    return null;
  }

  /** `POST /publish/<name>` with the page's data as the body and the token: 200 with what was published, 409 when
   *  refused. `POST /compute/<name>` the same way computes the outputs a page is missing for that data (see
   *  `compute`). */
  listen(port: number, host = '127.0.0.1'): http.Server {
    const server = http.createServer((req, res) => {
      const route = /^\/(publish|compute)\/([^?]*)/.exec(req.url ?? '');
      if (req.method !== 'POST' || !route) { res.writeHead(404).end('not found'); req.resume(); return; }
      const refused = this.allowed(req);
      if (refused) { res.writeHead(401).end(refused); req.resume(); return; }
      let name: string;
      try { name = decodeURIComponent(route[2]); } catch { res.writeHead(400).end('the page name is not a valid URL path'); req.resume(); return; }
      const chunks: Buffer[] = [];
      req.on('data', (c) => chunks.push(c));
      req.on('end', async () => {
        let data: any;
        try { data = JSON.parse(Buffer.concat(chunks).toString('utf8')); } catch (e: any) { res.writeHead(400).end(`body is not JSON: ${e.message}`); return; }
        try {
          const done = route[1] === 'publish' ? await this.publish(name, data) : await this.compute(name, data);
          res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(done));
        } catch (e: any) {
          res.writeHead(e instanceof Refused ? 409 : 500, { 'content-type': 'text/plain; charset=utf-8' }).end(String(e?.message ?? e));
        }
      });
    });
    server.listen(port, host);
    return server;
  }
}
