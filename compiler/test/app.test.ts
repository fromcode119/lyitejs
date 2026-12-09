// What lyite reads from an ordinary React app: the mount, the client entry, and the server entry written from it.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { routerShim, generateEntry, prepare } from '../src/app.ts';

function app(files: Record<string, string>): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lyite-app-'));
  for (const [name, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    fs.writeFileSync(path.join(dir, name), text);
  }
  return dir;
}

const INDEX = '<html><body><div id="root"></div><script type="module" src="/src/main.tsx"></script></body></html>';

test('the browser router becomes the server router at the request URL, and the mount code is dropped', () => {
  const dir = app({
    'index.html': INDEX,
    'src/main.tsx': `import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { BrowserRouter } from 'react-router';
import './index.css';
import App from './App';
const flag = 1;
createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <BrowserRouter basename="/x">
      <App flag={flag} />
    </BrowserRouter>
  </React.StrictMode>,
);
`,
  });
  const text = generateEntry(dir, path.join(dir, 'src/main.tsx'));
  assert.match(text, /import \{ StaticRouter \} from 'react-router';/);
  assert.doesNotMatch(text, /react-dom\/client|createRoot|getElementById/);
  assert.match(text, /<StaticRouter location=\{url\} basename="\/x">/);
  assert.match(text, /<\/StaticRouter>/);
  assert.match(text, /const flag = 1;/);
  assert.match(text, /export async function renderPage\(url: string, origin: string\)/);
  assert.match(text, /return \{ html, status: 200 \};/);
  // The entry lives under .lyite, so what was relative points at the app's own files.
  assert.ok(text.includes(`'${dir}/src/App'`), text);
});

test('react-router-dom before 7 has its server router in its server module', () => {
  const dir = app({
    'index.html': INDEX,
    'node_modules/react-router-dom/package.json': '{"version":"6.28.0"}',
    'src/main.tsx': `import { createRoot } from 'react-dom/client';
import { BrowserRouter, useLocation } from 'react-router-dom';
import App from './App';
createRoot(document.getElementById('root')!).render(<BrowserRouter><App /></BrowserRouter>);
`,
  });
  const text = generateEntry(dir, path.join(dir, 'src/main.tsx'));
  assert.match(text, /import \{ StaticRouter \} from 'react-router-dom\/server';/);
  assert.match(text, /import \{ useLocation \} from 'react-router-dom';/);
});

test('an entry that renders inside a function is refused with what to do', () => {
  const dir = app({
    'index.html': INDEX,
    'src/main.tsx': `import { createRoot } from 'react-dom/client';
async function start() { createRoot(document.getElementById('root')!).render(<div />); }
start();
`,
  });
  assert.throws(() => generateEntry(dir, path.join(dir, 'src/main.tsx')), /renders inside a function.*exports render\(url\)/s);
});

test('an app that already has a server entry is used as it is', () => {
  const dir = app({
    'index.html': '<div id="app"><!--app-html--></div><script type="module" src="/src/entry.client.tsx"></script>',
    'src/entry.client.tsx': `import { hydrateRoot } from 'react-dom/client';\nhydrateRoot(document.getElementById("app")!, <div />);\n`,
    'src/entry.server.tsx': `export function render(url: string) { return url; }\n`,
  });
  const p = prepare(dir);
  assert.equal(p.app.source, 'app');
  assert.equal(p.app.mount, 'app');
  assert.equal(JSON.parse(fs.readFileSync(path.join(dir, '.lyite/ssr.json'), 'utf8')).entry, 'src/entry.server.tsx');
});

test('index.html without the element the entry mounts into is refused by name', () => {
  const dir = app({
    'index.html': INDEX,
    'src/main.tsx': `import { createRoot } from 'react-dom/client';\ncreateRoot(document.getElementById('elsewhere')!).render(<div />);\n`,
  });
  assert.throws(() => prepare(dir), /no element with id="elsewhere"/);
});

test('the router shim hands back the status and the redirect of the data router the app builds', () => {
  const text = routerShim('react-router', 'react-router');
  assert.match(text, /createStaticHandler\(routes/);
  assert.match(text, /state\.status = result\.statusCode/);
  assert.match(text, /matched\.route\.path === '\*'\) state\.status = 404/);
  assert.match(text, /state\.redirect = result\.headers\.get\('Location'\)/);
});

test('the router shim looks at every Routes, a nested one by what is left of the path', () => {
  const text = routerShim('react-router', 'react-router');
  assert.match(text, /parent\.matches\[parent\.matches\.length - 1\]\.pathnameBase/);
  assert.match(text, /\.slice\(taken\.length\) \|\| '\/'/);
  assert.doesNotMatch(text, /state\.seen/);
});

test('a hash router cannot be rendered for a request, and the build says so', () => {
  const dir = app({
    'index.html': INDEX,
    'src/main.tsx': `import { createRoot } from 'react-dom/client';
import { HashRouter } from 'react-router';
import App from './App';
createRoot(document.getElementById('root')!).render(<HashRouter><App /></HashRouter>);
`,
  });
  assert.throws(() => generateEntry(dir, path.join(dir, 'src/main.tsx')), /hash router/);
});
