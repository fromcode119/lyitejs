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
  const token = 'test-token-0123456789abcdef';
  fs.writeFileSync(path.join(tmp, 'token'), token);
  const server = spawn(LYITE, ['serve', path.join(tmp, 'none'), '--pages', pages, '--listen', `127.0.0.1:${port}`, '--write-token-file', path.join(tmp, 'token')], { stdio: 'ignore' });
  const base = `http://127.0.0.1:${port}`;
  for (let i = 0; i < 100; i++) { try { await fetch(`${base}/health`); break; } catch { await new Promise((r) => setTimeout(r, 30)); } }
  const publisher = await Publisher.start({ host: HOST, pages, lyite: LYITE, server: base, token });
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
    // The publisher computes what is missing and stores it in the server; the page itself stays as published.
    assert.deepEqual(await publisher.compute('notes', unseen), { stored: 1 });
    res = await fetch(`${base}/page/notes`, { method: 'POST', body: JSON.stringify(unseen) });
    assert.equal(res.status, 200);
    assert.equal(await res.text(), await referee.render(unseen));
    assert.equal(await (await fetch(`${base}/page/notes`)).text(), await referee.render(longer));
    // Data that changes what the page holds fixed is a publish, not a computation.
    const reshaped = copy(longer); reshaped.posts.pop();
    await assert.rejects(publisher.compute('notes', reshaped), /publish it instead/);
    await publisher.publish('notes', unseen);

    // Changing a page needs the token.
    assert.equal((await fetch(`${base}/page/notes/reload`, { method: 'POST' })).status, 401);
    const put = (auth?: string) => fetch(`${base}/page/notes/computed/0`, { method: 'PUT', headers: auth ? { authorization: auth } : {}, body: JSON.stringify({ key: '["x"]', tree: [{ t: 'p', p: {}, c: [], h: '<script>alert(1)</script>' }] }) });
    assert.equal((await put()).status, 401);
    assert.equal((await put('Bearer wrong-token-0123456789ab')).status, 401);
    assert.equal((await put(`Bearer ${token}`)).status, 204);

    // The publisher's own listener: the token, JSON, and no browser.
    const listener = publisher.listen(port + 1);
    try {
      const at = `http://127.0.0.1:${port + 1}/publish/notes`;
      const body = JSON.stringify(unseen);
      assert.equal((await fetch(at, { method: 'POST', headers: { 'content-type': 'application/json' }, body })).status, 401);
      assert.equal((await fetch(at, { method: 'POST', headers: { 'content-type': 'application/json', authorization: `Bearer ${token}`, origin: 'http://example.test' }, body })).status, 401);
      assert.equal((await fetch(at, { method: 'POST', headers: { 'content-type': 'text/plain', authorization: `Bearer ${token}` }, body })).status, 401);
      // A malformed escape in the name is a bad request, not a stopped publisher.
      assert.equal((await fetch(`http://127.0.0.1:${port + 1}/publish/%E0%A4%A`, { method: 'POST', headers: { 'content-type': 'application/json', authorization: `Bearer ${token}` }, body })).status, 400);
      const ok = await fetch(at, { method: 'POST', headers: { 'content-type': 'application/json', authorization: `Bearer ${token}` }, body });
      assert.equal(ok.status, 200, await ok.clone().text());
      assert.equal((await ok.json()).compiled, false);
    } finally { listener.close(); }

    // A badge that goes with the clock: stored as of the publish, and the page is published again when it goes.
    const fresh = copy(unseen);
    fresh.posts[1].date = new Date(Date.now() - 7 * 24 * 3600 * 1000 + 1500).toISOString();
    const four = await publisher.publish('notes', fresh);
    assert.equal(four.compiled, true);
    assert.match(await (await fetch(`${base}/page/notes`)).text(), /<em class="new">New<\/em>/);
    await new Promise((r) => setTimeout(r, 2500));
    const after = await (await fetch(`${base}/page/notes`)).text();
    assert.doesNotMatch(after, /class="new"/);
    assert.equal(after, await referee.render(fresh));

    // Only the newest versions are kept.
    assert.ok(fs.readdirSync(path.join(pages, '.versions', 'notes')).length <= 3);
  } finally {
    referee.close(); publisher.close(); server.kill();
    fs.rmSync(tmp, { recursive: true });
  }
});
