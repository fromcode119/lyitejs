// The example app compiled, run by the Rust executor and server, and compared byte for byte with React.
// Needs the release binary: `cargo build --release` (or LYITE_BIN pointing at one).
/* eslint-disable @typescript-eslint/no-explicit-any */
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import { loadHost } from '../src/host.ts';
import { Session } from '../src/session.ts';
import { Compiler } from '../src/compile.ts';
import { Referee } from '../src/referee.ts';
import { Publisher } from '../src/publish.ts';

const here = import.meta.dirname;
const HOST = path.join(here, '..', 'example', 'host.ts');
const LYITE = process.env.LYITE_BIN ?? path.join(here, '..', '..', 'target', 'release', 'lyite');
const DATA = JSON.parse(fs.readFileSync(path.join(here, '..', 'example', 'data.json'), 'utf8'));
const copy = (x: any) => JSON.parse(JSON.stringify(x));
const page = (dir: string, data?: any) => {
  const args = ['page', dir];
  if (data !== undefined) { const f = path.join(dir, '..', `data-${process.pid}.json`); fs.writeFileSync(f, JSON.stringify(data)); args.push(f); }
  return execFileSync(LYITE, args, { encoding: 'utf8' });
};

test('a compiled page is React, byte for byte, for its data and for data it never saw', async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'lyite-compile-'));
  const session = new Session(await loadHost(HOST), 'lyite');
  await session.boot();
  const first = new Compiler(session);
  await first.compile(DATA, path.join(tmp, 'page'));
  const other = first.variant(DATA);
  assert.notDeepEqual(other, DATA);
  const c = await new Compiler(session).compile(DATA, path.join(tmp, 'page'), [other]);
  assert.ok(c.slots > 0, 'texts from the data are slots');
  assert.equal(c.computed.length, 2, 'each card counts its text, so each is a computed part');
  const referee = new Referee(HOST);
  try {
    assert.equal(page(path.join(tmp, 'page')), await referee.render(DATA));
    assert.equal(page(path.join(tmp, 'page'), other), await referee.render(other));
  } finally { referee.close(); }
  for (const f of ['program.json', 'computed.json', 'data.json', 'assumptions.json', 'meta.json']) assert.ok(fs.existsSync(path.join(tmp, 'page', f)), f);
  fs.rmSync(tmp, { recursive: true });
});

test('publishing keeps the program when only shown texts change, compiles when the shape changes, and the server follows', async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'lyite-publish-'));
  const pages = path.join(tmp, 'pages');
  fs.mkdirSync(pages);
  const port = 20000 + (process.pid % 20000);
  const server = spawn(LYITE, ['serve', path.join(tmp, 'none'), '--pages', pages, '--listen', `127.0.0.1:${port}`], { stdio: 'ignore' });
  const base = `http://127.0.0.1:${port}`;
  for (let i = 0; i < 100; i++) { try { await fetch(`${base}/health`); break; } catch { await new Promise((r) => setTimeout(r, 30)); } }
  const publisher = await Publisher.start({ host: HOST, pages, lyite: LYITE, server: base });
  const referee = new Referee(HOST);
  try {
    const one = await publisher.publish('notes', DATA);
    assert.equal(one.compiled, true);
    let res = await fetch(`${base}/page/notes`);
    assert.equal(res.status, 200);
    assert.equal(await res.text(), await referee.render(DATA));

    // A shown text changes: same program, new data, live after one reload.
    const retitled = copy(DATA); retitled.page.title = 'Notes <from> the "orchard"';
    const two = await publisher.publish('notes', retitled);
    assert.equal(two.compiled, false);
    assert.equal(await (await fetch(`${base}/page/notes`)).text(), await referee.render(retitled));

    // A post more: the list's length is held fixed, so the page is compiled again.
    const longer = copy(retitled);
    longer.posts.push({ slug: 'late-plums', kind: 'short', title: 'Late plums', summary: 'Sweet & few.', image: '/img/plums.webp', minutes: 2 });
    const three = await publisher.publish('notes', longer);
    assert.equal(three.compiled, true);
    assert.equal(await (await fetch(`${base}/page/notes`)).text(), await referee.render(longer));

    // Data posted with the request: a computed part with no output for it is named, not guessed.
    const unseen = copy(longer); unseen.posts[0].summary = 'Something nobody published.';
    res = await fetch(`${base}/page/notes`, { method: 'POST', body: JSON.stringify(unseen) });
    assert.equal(res.status, 409);
    const missing = (await res.json()).missing;
    assert.equal(missing.page, 'notes');
    // The caller computes it (here: by publishing that data) and asks again.
    await publisher.publish('notes', unseen);
    res = await fetch(`${base}/page/notes`, { method: 'POST', body: JSON.stringify(unseen) });
    assert.equal(res.status, 200);
    assert.equal(await res.text(), await referee.render(unseen));

    // Only the newest versions are kept.
    assert.ok(fs.readdirSync(path.join(pages, '.versions', 'notes')).length <= 3);
  } finally {
    referee.close(); publisher.close(); server.kill();
    fs.rmSync(tmp, { recursive: true });
  }
});
