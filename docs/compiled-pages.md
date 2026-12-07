---
path: /docs/compiled-pages
description: Compile React pages at publish time and serve them from Rust, with no templates.
---

# Compiled pages

Writing templates is optional. The compiler in `compiler/` compiles your React app's pages at publish time into programs the Rust server runs directly.

## How a page is compiled

- The compiler runs your page through your own server code twice: once with the real data, once with every text of the data replaced by a marker.
- What is the same in both renders is fixed HTML. A marker that arrives intact is a **slot**, filled from the data at request time. A component whose output is computed from its data (a count, a format) becomes a **computed part**: its output is stored for each set of values it reads.
- Values the page decides with instead of showing (ids, a mode, a list's length) are held fixed. Publishing data that changes one of them compiles the page again.

## Try it

Your app takes part through a small **host** module (`compiler/src/host.ts`, example in `compiler/example`): it loads the app with the React it is given and renders a page for some data. The app calls `renderToString` exactly as it does in production, inside whatever providers and request scope it sets up.

```terminal
$ cd compiler && npm install
$ node src/cli.ts compile example/host.ts example/data.json out --check ../target/release/lyite
#   compiled in 2 ms: 13 data slots, 2 computed part(s), 20 values held fixed
#   real data: identical to React (1292 bytes)
#   other data: identical to React (1485 bytes)
```

## Publish

The publisher keeps both your app and a React reference booted. On every publish it compiles when needed, compares lyite.js's HTML with React's byte for byte, refuses a publish that differs, and only then points the page at the new version and tells the server to reload it.

```terminal
$ openssl rand -hex 24 > token          # shared by the publisher and the server; keep it private
$ lyite serve none --pages pages --listen 127.0.0.1:7070 --write-token-file token
$ node compiler/src/cli.ts publish compiler/example/host.ts --pages pages --lyite target/release/lyite \
    --token-file token --server http://127.0.0.1:7070 --port 7071
$ curl -X POST -H "Authorization: Bearer $(cat token)" -H 'Content-Type: application/json' \
    --data @compiler/example/data.json http://127.0.0.1:7071/publish/notes
$ curl http://127.0.0.1:7070/page/notes
```

## Who can publish

`/publish` answers only a request with the token, a JSON body and no `Origin` header (a browser always sends one), so a web page cannot publish through a visitor's browser. `/compute/<name>` takes the same request and, instead of publishing, computes the outputs the current version is missing for that data and stores them in the server: the answer to a 409 from `/page/<name>` when the data comes with the request.

## Pages that read the clock

A page that reads the clock (a sale that ends, a "new" badge) is served as of its publish when the host says until when that holds (`validUntil`); the publisher publishes it again at that moment. Without `validUntil`, those parts are not stored and the server answers 409 for them.

## Serving them

`lyite serve --pages <dir>` serves the compiled pages: see [Server](server.md). `lyite page`, `page-parity` and `page-bench` render, check and time one from the [command line](cli.md).
