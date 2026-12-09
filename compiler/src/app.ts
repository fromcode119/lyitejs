// `lyite-compile app <app dir>`: finds what an ordinary React app already says about itself and writes what the
// build needs under `<app>/.lyite/`. It reads three things and asks for none of them:
//
//   index.html            the client entry (`<script type="module" src>`), and the element it mounts into
//   the client entry      the `render(<Tree />)` call: the tree is what the server renders too, with the
//                         browser router swapped for the server one at the request's URL
//   lyite.json            optional; only for an app that keeps its server render somewhere else
//
// An app that already has a server entry (Vite's own SSR guide: `export function render(url)`) is used as it is.
// What it writes: `entry.tsx` (the server entry when the app has none), `build.json` (the build file the
// translation reads), `app.json` (what the server needs: the mount id and the entry), and the Vite configs and the
// hydration shim copied from `vite/`.
import fs from 'node:fs';
import path from 'node:path';
import ts from 'typescript';

export type AppFile = {
  /** The id of the element the client mounts into. */
  mount: string;
  /** The server bundle's export that renders a page, called with the request's URL. */
  entry: string;
  /** Where the server entry came from, for the log. */
  source: 'app' | 'generated';
  /** Whether the client build is told to hydrate what the server wrote. */
  hydrate: boolean;
  /** What the entry answers: the page's HTML, or an object `{ html, status, redirect }`. */
  result: 'html' | 'page';
  /** The version of React the app has installed, which decides how the server writes `useId` ids. */
  react?: string;
  /** The Vite `base` the browser build was made with; written by the browser build. */
  base?: string;
};

export type Config = { server?: string; export?: string; mount?: string };

const HERE = path.dirname(new URL(import.meta.url).pathname);
const SERVER_ENTRIES = ['entry-server', 'entry.server', 'server-entry', 'server'];
const EXTENSIONS = ['.tsx', '.ts', '.jsx', '.js'];

function fail(what: string): never {
  throw new Error(what);
}

function readConfig(dir: string): Config {
  const file = path.join(dir, 'lyite.json');
  if (!fs.existsSync(file)) return {};
  try {
    const c = JSON.parse(fs.readFileSync(file, 'utf8')) as Config;
    for (const k of ['server', 'export', 'mount'] as const) if (c[k] !== undefined && typeof c[k] !== 'string') fail(`${file}: "${k}" must be a string`);
    return c;
  } catch (e) {
    if (e instanceof SyntaxError) fail(`${file}: ${e.message}`);
    throw e;
  }
}

/** The module `index.html` loads: its first `<script type="module" src>`, as a path from the app. */
function clientEntry(dir: string, html: string): string {
  const m = /<script\b[^>]*\btype\s*=\s*["']module["'][^>]*\bsrc\s*=\s*["']([^"']+)["']/i.exec(html) ?? /<script\b[^>]*\bsrc\s*=\s*["']([^"']+)["'][^>]*\btype\s*=\s*["']module["']/i.exec(html);
  if (!m) fail('index.html loads no module script (<script type="module" src="/src/main.tsx">): lyite reads the client entry from it');
  const src = m[1];
  const file = path.join(dir, src.startsWith('/') ? src.slice(1) : src);
  if (!fs.existsSync(file)) fail(`index.html loads ${src}, which does not exist`);
  return file;
}

function find(dir: string, base: string): string | undefined {
  for (const ext of EXTENSIONS) if (fs.existsSync(path.join(dir, base + ext))) return path.join(dir, base + ext);
  return undefined;
}

/** Each way an app commonly names a server entry, in the places an app keeps it. */
function appServerEntry(dir: string): string | undefined {
  for (const where of ['src', '.']) for (const name of SERVER_ENTRIES) {
    const f = find(path.join(dir, where), name);
    if (f && /export\s+(async\s+)?(function|const)\s+render\b|export\s*\{[^}]*\brender\b/.test(fs.readFileSync(f, 'utf8'))) return f;
  }
  return undefined;
}

type Edit = { start: number; end: number; text: string };
function splice(text: string, base: number, edits: Edit[]): string {
  let out = '';
  let at = 0;
  for (const e of edits.sort((a, b) => a.start - b.start)) {
    out += text.slice(at, e.start - base) + e.text;
    at = e.end - base;
  }
  return out + text.slice(at);
}

function packageText(dir: string, name: string): string | undefined {
  try {
    return JSON.parse(fs.readFileSync(path.join(dir, 'node_modules', name, 'package.json'), 'utf8')).version as string;
  } catch {
    return undefined;
  }
}

function packageVersion(dir: string, name: string): number | undefined {
  try {
    return Number((JSON.parse(fs.readFileSync(path.join(dir, 'node_modules', name, 'package.json'), 'utf8')).version as string).split('.')[0]);
  } catch {
    return undefined;
  }
}

/** Whether a `react-router-dom` before 7, whose server router lives in `react-router-dom/server`. */
function oldRouterDom(dir: string): boolean {
  const v = packageVersion(dir, 'react-router-dom');
  return v !== undefined && v < 7;
}

/**
 * The module the server build gives an app in place of `react-router` (and `react-router-dom`): everything the package
 * exports, with three things changed.
 *   - `Routes` tells the server when the page it drew is the `*` route, or no route: that page is a 404.
 *   - `createBrowserRouter` makes the server's handler for the same routes, and `RouterProvider` draws what that
 *     handler loaded: the data router the app builds for the browser is the one the server loads data with.
 *   - `prepare(url, origin)` runs the loaders for a request before the page is drawn, and keeps the status and the
 *     redirect the routes ask for.
 */
export function routerShim(pkg: 'react-router' | 'react-router-dom', serverPkg: string): string {
  return `import * as React from 'react';
import { Routes as RealRoutes, createRoutesFromChildren, matchRoutes, useLocation, UNSAFE_RouteContext } from '${pkg}';
import { createStaticHandler, createStaticRouter, StaticRouterProvider } from '${serverPkg}';

export * from '${pkg}';

type Handler = ReturnType<typeof createStaticHandler>;
export const state: { status: number; redirect?: string; warmed?: boolean; handler?: Handler; router?: unknown; context?: unknown } = { status: 200 };

export function Routes(props: React.ComponentProps<typeof RealRoutes>) {
  const parent = React.useContext(UNSAFE_RouteContext);
  const location = useLocation();
  // The part of the path this \`Routes\` matches: what is left after the route it sits inside took its share.
  const taken = parent.matches.length ? parent.matches[parent.matches.length - 1].pathnameBase : '';
  const here = props.location ?? location;
  const pathname = (typeof here === 'string' ? here : here.pathname ?? '/').slice(taken.length) || '/';
  const found = matchRoutes(createRoutesFromChildren(props.children), { pathname });
  if (!found || found[found.length - 1].route.path === '*') state.status = 404;
  return React.createElement(RealRoutes, props);
}

export function createBrowserRouter(routes: Parameters<typeof createStaticHandler>[0], options?: { basename?: string }) {
  state.handler = createStaticHandler(routes, { basename: options?.basename });
  return { lyite: 'the server draws this router from its handler' } as never;
}

export function RouterProvider() {
  if (!state.router) return null;
  return React.createElement(StaticRouterProvider, { router: state.router as never, context: state.context as never });
}

/** Runs the loaders the routes of \`url\` ask for. The app makes its router when its module first runs, which is when the
 * page is first drawn: that first draw (\`draw\`, whose result is thrown away) is what finds the routes. */
export async function prepare(url: string, origin: string, draw: () => string) {
  if (!state.handler && !state.warmed) {
    state.warmed = true;
    try {
      draw();
    } catch {
      // The first request finds out what is wrong with the page when it is drawn for real.
    }
  }
  state.status = 200;
  state.redirect = undefined;
  state.router = undefined;
  state.context = undefined;
  if (!state.handler) return;
  const result = await state.handler.query(new Request(origin + url));
  if (result instanceof Response) {
    state.status = result.status;
    state.redirect = result.headers.get('Location') ?? undefined;
    return;
  }
  state.context = result;
  state.router = createStaticRouter(state.handler.dataRoutes, result);
  state.status = result.statusCode;
  // A page the \`*\` route drew is a page for nothing the app has: 404, as for \`<Routes>\` above.
  const matched = result.matches[result.matches.length - 1];
  if (state.status === 200 && matched && matched.route.path === '*') state.status = 404;
}
`;
}

/**
 * The server entry written from the client entry: its own statements, less the ones that mount into the page, and
 * `render(url)` returning the tree the client renders. The browser router in that tree becomes the server router at
 * the request's URL. Imports that were relative are made absolute, since the file lives under `.lyite/`.
 */
export function generateEntry(dir: string, clientFile: string): string {
  const text = fs.readFileSync(clientFile, 'utf8');
  const src = ts.createSourceFile(clientFile, text, ts.ScriptTarget.Latest, true, clientFile.endsWith('x') ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const where = (n: ts.Node) => { const { line } = src.getLineAndCharacterOfPosition(n.getStart()); return `${path.relative(dir, clientFile)}:${line + 1}`; };

  const mounts = (n: ts.Node): boolean => {
    let found = false;
    const visit = (c: ts.Node) => {
      if (ts.isCallExpression(c)) {
        const f = c.expression;
        const name = ts.isIdentifier(f) ? f.text : ts.isPropertyAccessExpression(f) ? f.name.text : '';
        if (name === 'createRoot' || name === 'hydrateRoot') found = true;
      }
      if (!found) ts.forEachChild(c, visit);
    };
    visit(n);
    return found;
  };
  /** The one argument of `<something>.render(<tree>)`. */
  const renderArg = (n: ts.Node): ts.Expression | undefined => {
    let arg: ts.Expression | undefined;
    const visit = (c: ts.Node) => {
      if (ts.isCallExpression(c) && ts.isPropertyAccessExpression(c.expression) && c.expression.name.text === 'render' && c.arguments.length === 1 && !arg) arg = c.arguments[0];
      if (!arg) ts.forEachChild(c, visit);
    };
    visit(n);
    return arg;
  };

  const top = src.statements;
  const renderAt = top.findIndex((s) => ts.isExpressionStatement(s) && renderArg(s) !== undefined);
  if (renderAt < 0) {
    const nested = top.some((s) => !ts.isImportDeclaration(s) && renderArg(s) !== undefined);
    fail(nested
      ? `${path.relative(dir, clientFile)} renders inside a function, so lyite cannot tell what to render on the server. Add a server entry that exports render(url) (set "server" in lyite.json, or name it src/entry-server.tsx).`
      : `${path.relative(dir, clientFile)} has no root.render(<App />) call: lyite renders on the server what the client entry renders. Add a server entry that exports render(url) (set "server" in lyite.json, or name it src/entry-server.tsx).`);
  }
  const arg = renderArg(top[renderAt])!;
  const body = (arg.getText(src));

  const edits: Edit[] = [];
  const importEdits: string[] = [];
  const keep: string[] = [];
  let router = false;
  for (const [i, s] of top.entries()) {
    if (i === renderAt) continue;
    if (ts.isImportDeclaration(s)) {
      const spec = (s.moduleSpecifier as ts.StringLiteral).text;
      if (spec === 'react-dom/client' || spec === 'react-dom') continue;
      let line = s.getText(src);
      if (spec.startsWith('.')) {
        const abs = path.resolve(path.dirname(clientFile), spec);
        line = line.replace(/(from\s*|import\s*)(["'])[^"']+\2/, `$1$2${abs.split(path.sep).join('/')}$2`);
      }
      const named = s.importClause?.namedBindings;
      if ((spec === 'react-router' || spec === 'react-router-dom') && named && ts.isNamedImports(named) && named.elements.some((e) => e.name.text === 'BrowserRouter' && !e.propertyName)) {
        router = true;
        const to = spec === 'react-router-dom' && oldRouterDom(dir) ? 'react-router-dom/server' : spec;
        const rest = named.elements.filter((e) => e.name.text !== 'BrowserRouter').map((e) => e.getText(src));
        importEdits.push(`import { StaticRouter } from '${to}';`);
        if (rest.length) importEdits.push(`import { ${rest.join(', ')} } from '${spec}';`);
        continue;
      }
      keep.push(line);
      continue;
    }
    // The statements that mount into the page (`const root = createRoot(document.getElementById('root'))`) do not run
    // on a server; everything else the entry sets up does.
    if (mounts(s)) continue;
    keep.push(s.getText(src));
  }

  // The tree: the browser router becomes the server router, at the request's URL.
  const argStart = arg.getStart(src);
  const visit = (n: ts.Node) => {
    if (ts.isJsxOpeningElement(n) || ts.isJsxSelfClosingElement(n)) {
      if (ts.isIdentifier(n.tagName) && n.tagName.text === 'BrowserRouter') {
        edits.push({ start: n.tagName.getStart(src), end: n.tagName.getEnd(), text: 'StaticRouter location={url}' });
      }
    }
    if (ts.isJsxClosingElement(n) && ts.isIdentifier(n.tagName) && n.tagName.text === 'BrowserRouter') edits.push({ start: n.tagName.getStart(src), end: n.tagName.getEnd(), text: 'StaticRouter' });
    ts.forEachChild(n, visit);
  };
  visit(arg);
  if (!router && /\bBrowserRouter\b/.test(body)) fail(`${where(arg)}: BrowserRouter is not imported from react-router or react-router-dom, so lyite cannot swap it for the server router`);
  const tree = splice(body, argStart, edits);
  if (/\b(createHashRouter|HashRouter)\b/.test(text)) {
    fail(`${where(top[renderAt])}: a hash router keeps the page in the part of the URL a server never receives, so there is nothing to render for a request. Add a server entry that exports render(url) (see docs/react-apps.md).`);
  }
  const shim = fs.existsSync(path.join(dir, '.lyite/router.ts'));
  return [
    ...importEdits,
    `import { renderToString } from 'react-dom/server';`,
    ...(shim ? [`import { prepare, state } from '${path.join(dir, '.lyite/router.ts').split(path.sep).join('/')}';`] : []),
    ...keep,
    '',
    `export async function renderPage(url: string, origin: string) {`,
    ...(shim ? [`  await prepare(url, origin, () => renderToString(${tree}));`, `  if (state.redirect) return { redirect: state.redirect, status: state.status };`] : []),
    `  const html = renderToString(${tree});`,
    `  return { html, status: ${shim ? 'state.status' : '200'} };`,
    `}`,
    '',
  ].join('\n');
}

export type Prepared = { dir: string; lyite: string; buildFile: string; app: AppFile };

/** Writes `<app>/.lyite/` for the app and says what it found. */
export function prepare(appDir: string): Prepared {
  const dir = path.resolve(appDir);
  const index = path.join(dir, 'index.html');
  if (!fs.existsSync(index)) fail(`${dir}: no index.html: lyite serves an app whose index.html loads its client entry`);
  const config = readConfig(dir);
  const html = fs.readFileSync(index, 'utf8');
  const client = clientEntry(dir, html);
  const lyite = path.join(dir, '.lyite');
  fs.mkdirSync(lyite, { recursive: true });
  fs.writeFileSync(path.join(lyite, '.gitignore'), '*\n');

  const mount = config.mount ?? /getElementById\(\s*['"]([^'"]+)['"]/.exec(fs.readFileSync(client, 'utf8'))?.[1] ?? 'root';
  if (!new RegExp(`\\bid\\s*=\\s*["']${mount}["']`).test(html)) fail(`index.html has no element with id="${mount}" for the app to render into (set "mount" in lyite.json if it mounts elsewhere)`);

  // The router the server build gives the app in place of its own, when the app has one.
  const router = fs.existsSync(path.join(dir, 'node_modules/react-router')) ? 'react-router' : fs.existsSync(path.join(dir, 'node_modules/react-router-dom')) ? 'react-router-dom' : undefined;
  const aliases: string[] = [];
  if (router) {
    const dom = packageVersion(dir, 'react-router-dom');
    const main = dom !== undefined && dom < 7 ? 'react-router-dom' : router;
    const serverPkg = main === 'react-router-dom' ? 'react-router-dom/server' : 'react-router';
    fs.writeFileSync(path.join(lyite, 'router.ts'), routerShim(main, serverPkg));
    aliases.push(main);
    if (main === 'react-router-dom' && fs.existsSync(path.join(dir, 'node_modules/react-router'))) aliases.push('react-router');
  } else fs.rmSync(path.join(lyite, 'router.ts'), { force: true });
  let serverFile: string;
  let source: AppFile['source'];
  let entry = config.export ?? 'render';
  if (config.server) {
    serverFile = path.resolve(dir, config.server);
    if (!fs.existsSync(serverFile)) fail(`lyite.json: "server" names ${config.server}, which does not exist`);
    source = 'app';
  } else {
    const own = appServerEntry(dir);
    if (own) { serverFile = own; source = 'app'; }
    else {
      serverFile = path.join(lyite, 'entry.tsx');
      fs.writeFileSync(serverFile, generateEntry(dir, client));
      source = 'generated';
    }
  }

  for (const f of ['vite.client.ts', 'vite.ssr.ts', 'vite.ref.ts', 'hydrate.ts']) fs.copyFileSync(path.join(HERE, '../../src/app/vite', f), path.join(lyite, f));
  const ssrSettings = { entry: path.relative(dir, serverFile).split(path.sep).join('/'), router: aliases };
  fs.writeFileSync(path.join(lyite, 'ssr.json'), JSON.stringify(ssrSettings));

  const tsconfig = path.join(lyite, 'tsconfig.json');
  fs.writeFileSync(tsconfig, JSON.stringify({ compilerOptions: { allowJs: true, checkJs: false, target: 'ESNext', module: 'ESNext', moduleResolution: 'Bundler', skipLibCheck: true, noEmit: true, jsx: 'react-jsx' }, include: ['server/*.js'] }));
  const buildFile = path.join(lyite, 'build.json');
  fs.writeFileSync(buildFile, JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'server/entry.js', export: source === 'generated' ? 'renderPage' : entry }], out: 'program.json' }, null, 2));

  const app: AppFile = { mount, entry: source === 'generated' ? 'renderPage' : entry, source, hydrate: true, result: source === 'generated' ? 'page' : 'html', react: packageText(dir, 'react') };
  fs.writeFileSync(path.join(lyite, 'app.json'), JSON.stringify(app));
  return { dir, lyite, buildFile, app };
}
