// The reference: the same app with React itself, in a process of its own so nothing the compiler does to React or
// to globals can reach it. A parent sends `{id, data}` and gets back `{id, html}` — exactly what the app's
// `renderToString` returned for that data — or `{id, error}`.
/* eslint-disable @typescript-eslint/no-explicit-any */
import { fork, type ChildProcess } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { loadHost } from './host.ts';
import { Session } from './session.ts';

/** A React reference kept booted in a child process. */
export class Referee {
  private readonly child: ChildProcess;
  private next = 0;
  private readonly waiting = new Map<number, { ok: (html: string) => void; fail: (e: Error) => void }>();
  private readonly ready: Promise<void>;

  constructor(hostModule: string) {
    this.child = fork(fileURLToPath(import.meta.url), [hostModule], { stdio: ['ignore', 'inherit', 'inherit', 'ipc'], execArgv: [] });
    this.ready = new Promise((ok, fail) => {
      this.child.once('message', (m: any) => (m?.ready ? ok() : fail(new Error(m?.error ?? 'the reference did not start'))));
      this.child.once('exit', (code) => fail(new Error(`the reference stopped (${code})`)));
    });
    this.child.on('message', (m: any) => {
      const w = this.waiting.get(m?.id);
      if (!w) return;
      this.waiting.delete(m.id);
      if (typeof m.html === 'string') w.ok(m.html); else w.fail(new Error(m.error ?? 'no answer'));
    });
  }

  async render(data: any): Promise<string> {
    await this.ready;
    const id = ++this.next;
    return new Promise((ok, fail) => { this.waiting.set(id, { ok, fail }); this.child.send({ id, data }); });
  }

  close(): void { this.child.kill(); }
}

async function child(hostModule: string): Promise<void> {
  try {
    const session = new Session(await loadHost(hostModule), 'react');
    await session.boot();
    process.on('message', async (m: any) => {
      try {
        await session.warm(m.data);
        session.render(m.data);
        process.send!({ id: m.id, html: session.html() });
      } catch (e: any) { process.send!({ id: m.id, error: String(e?.stack ?? e) }); }
    });
    process.send!({ ready: true });
  } catch (e: any) { process.send!({ error: String(e?.stack ?? e) }); }
}

if (process.argv[1] === fileURLToPath(import.meta.url) && process.send) void child(process.argv[2]);
