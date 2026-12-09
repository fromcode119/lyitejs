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
- Node 22.18 or newer on the machine that builds. The server itself runs no JavaScript. The translator is written
  in TypeScript today and is being rewritten in Rust; `lyite build` is the only command that calls it.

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

## Not yet

- Apps built with something other than Vite (webpack, Create React App): lyite builds with Vite.
- `createBrowserRouter` and `RouterProvider`: refused at build with a message; use `BrowserRouter` or give the app a
  server entry.
- Data loaded on the server: `useEffect` and event handlers do not run on a server, as in any React server
  render, so a page that loads its data in an effect is served in its loading state.
- A `base` other than `/`, and the status code of a page: every page is answered 200, including the one a `*`
  route draws.
- React 19 hoists `<title>` and `<meta>` rendered in components into the head in the browser; the server writes them
  where they are, as `renderToString` does.
