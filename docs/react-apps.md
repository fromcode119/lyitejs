---
path: /docs/react-apps
description: Serve an ordinary Vite + React app with lyite: how routes, the document and the assets are found, and what is required.
---

# Your React app

```terminal
$ cd my-app && npm install
$ lyite serve .          # builds when the app changed, then serves http://127.0.0.1:3000
$ lyite dev .            # the same, and builds again when you save a file
$ lyite build .          # only the build, into .lyite/
```

`lyite serve` answers a request for a page with your own `index.html`, with the page your app renders for that URL
written into the element it mounts into. Your Vite build's files (`/assets/...`, `public/`) are served beside it,
hashed names for a year and the rest revalidated. The browser bundle hydrates the page.

## What an app needs

Required:

- `package.json` and `index.html` with `<script type="module" src="...">` for the client entry, as `npm create vite`
  makes them. `vite` is installed in the app (`npm install`).
- The client entry calls `root.render(<Tree />)` at its top level, as the Vite templates do.
- Node on the machine that builds, for the app's own Vite build, which bundles the app. Reading `index.html` and the
  client entry, writing the Vite configs and the server entry, and translating the server bundle into the program are
  Rust, in the `lyite` binary: lyite itself needs no Node and no npm. The server runs no JavaScript.

Optional: `lyite.json`, only for an app that keeps its server render somewhere else:

```json
{ "server": "src/entry-server.tsx", "export": "render", "mount": "root" }
```

## How it works, and why

**Routes.** The routes are the app's own. The server renders what the client entry renders, with `BrowserRouter`
replaced by `StaticRouter` at the request's URL, so `<Routes>`, nested routes, `<Outlet>`, params and the `*`
route behave as in the browser. There is no second list of routes and no file convention to adopt. An app that
already has a server entry in the shape Vite's SSR guide documents (`export function render(url)` in
`src/entry-server.tsx`, `src/entry.server.tsx`, or the file named in `lyite.json`) is used as it is; it may return
an element or a string.

**The build.** lyite runs your Vite config twice, writing to `.lyite/`: the browser build (where `createRoot` on the
element lyite filled hydrates it, so an app that calls `createRoot` needs no change to hydrate) and a server build
into one file, with React left as an import. The server build is translated into the program the server runs. Because
your own bundler does both, aliases, CSS imports, CSS modules, images, JSON and `import.meta.env` resolve exactly as
they do in the browser, and the asset URLs in the server's HTML are the ones in the browser's.

**The document.** Your built `index.html` is the document. The page is written inside the element the client entry
mounts into (`getElementById('root')`), which is marked with `data-lyite` so the browser bundle hydrates it. A
placeholder comment inside that element is replaced.

**Errors.** Code the translator cannot translate is listed with its file and line and fails the build. A page that
fails to render at request time is answered with your plain `index.html` (header `X-Lyite: render-failed`), so the
visitor gets the app as a browser-only app, and the reason goes to the server's standard error.

## Check it against React

```terminal
$ lyite serve my-app &
$ node compiler/src/cli.ts compare my-app --server http://127.0.0.1:3000 / /about --runs 300
```

renders each path with the app's own React in Node (`renderToString` of the same server entry), compares the HTML
byte for byte with what lyite answered, and prints the time per render and the memory of each process.

## Data, status and the head

**Data routers.** `createBrowserRouter` and `RouterProvider` work. On the server the app's own router is the one that
loads the data: its loaders run before the page is drawn (they may be `async`, lazy routes included), the page is
written with the router's hydration data, and the browser build hydrates it with no change to the app.

**Status.** A page is answered 200, except: the page a `*` route draws (or no route at all) is 404; what a data
router answers (a loader that throws `new Response(..., { status: 404 })`, an error boundary) is its status; a
loader that returns `redirect(...)` is answered as that redirect, with a `Location` header.

**The head.** React 19 writes the `<title>`, `<meta>` and `<link>` a component renders in the page before everything
else. lyite moves them into the document's `<head>` (a `<title>` replaces the one in `index.html`), so the browser
never holds a second copy.

**`base`.** The Vite `base` of the app (`/docs/`, or `./`) is where the app is served: its files and its pages live
under that path, and anything outside it is 404.

**`fetch`.** A loader or a render that calls `fetch(url)` reaches the network from the server, and only where it is
told to. It is off until the server is started with one of:

- `--fetch-base <url>`: a path (`fetch('/api/posts')`) is read against it, and its host is allowed;
- `--fetch-allow host[:port],...`: other hosts that may be reached;
- `--fetch-timeout <seconds>`: how long one `fetch` may take (5 by default; keep it under `--timeout`).

Anything else is refused with a message that names the flag. Only `http` is supported: there is no TLS in lyite, so
an `https` address is refused with that said; point `--fetch-base` at the API's address inside your network, or
at a local proxy. `--origin <url>` is the address the app is known by (what a loader's `request.url` starts with);
it defaults to the address lyite listens on. `setTimeout` runs its callback at once when something awaits, so
a `lazy()` route or a loader that waits does not stall a render.

`lyite build` stops when part of the app's code cannot be translated (the message names the file and line). Code the
render does not reach is harmless; `lyite build --allow-problems` (or `lyite serve --allow-problems`) builds anyway,
and a render that reaches such code fails with a message, as the page parity tests do.

`useId` writes ids the way the React the app has installed does (`:R1:`, `«R1»`, `_R_1_`); lyite reads the version
at build.

## Not yet

- Apps built with something other than Vite (webpack, Create React App): lyite builds with Vite.
- `HashRouter` and `createHashRouter`: the page is in the part of the URL a server never receives, so the build
  refuses them; give the app a server entry (`render(url)`).
- `fetch` over `https`, and `fetch` bodies other than text and JSON.
- A nested `<Routes>` is not looked at for the 404 of a `*` route; the outermost `<Routes>` and the data routers are.
- `useEffect` and event handlers do not run on a server, as in any React server render, so a page that loads its
  data in an effect is served in its loading state; load it in a route loader.
- Libraries compiled to ES5 classes that call `React.Component.call(this, ...)` (for example `react-transition-group`
  as bundled by some builds) fail the render that reaches them.
