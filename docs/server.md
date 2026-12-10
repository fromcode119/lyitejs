---
path: /docs/server
description: Run lyite serve: templates, compiled pages and translated apps, one small process per site.
---

# Server

Run one process per site under its own user, on a port or a Unix socket. A process with a small set of templates stays near 3 MB.

## Start it

`--watch` reloads the templates when a file changes, for development.

```terminal
$ lyite serve templates --listen unix:/run/site.sock
```

## Endpoints

- `POST /render` with `{"template": "page.html", "data": {...}}` returns the HTML, with a `Server-Timing` header.
- `GET /health` returns `{"status":"ok","templates":N,"pid":P}`; a caller that started the process can check `pid` to know it reached that process and not an older one on the same socket path.
- `PUT /shared/<name>` stores a JSON value, and a render's `"shared": {"key": "<name>"}` places it under `key` beside `data`.

## Shared values

A large value that rarely changes (a dictionary) is sent once with `PUT /shared/<name>` instead of with every render. A name that is not stored answers 409, so the client stores it and renders again. The values are kept compactly (keys and short strings that are the same text are one copy, across values too), and a template reads them where they are, so a render copies nothing of them. At most 32 values and `--max-shared-bytes` (8 MiB) of their JSON text are kept; storing past that forgets the value used longest ago, which the next render that names it answers 409 for.

## Limits and timeouts

- Bodies over `--max-body` (8 MB by default) are refused with 413.
- A client has `--timeout` seconds (10 by default) to send its whole request, then it is answered 408 and dropped, so a slow sender cannot hold the server.
- Past `--max-connections` (256) open connections, new ones get 503 at once.
- Chunked bodies are refused with 411; send `Content-Length`.

## Compiled pages

With `--pages <dir>`, [compiled pages](compiled-pages.md) are served from that directory, one folder (or link to one) per name:

- `GET /page/<name>` renders with the data the page was published with; `POST /page/<name>` with the data in the body.
- A computed part with no output for that data answers 409 with `{"missing": {"page", "part", "key", "values"}}`. The caller computes it (by publishing that data, or itself) and stores it with `PUT /page/<name>/computed/<part>` `{"key", "tree"}`, then asks again. Besides the outputs the page was published with, which are never replaced, `--max-results` (64) stored outputs are kept per computed part.
- `POST /page/<name>/reload` loads the page's current version; the publisher calls it.
- Changing a page (storing an output, reloading) needs `Authorization: Bearer <token>` with the token in `--write-token-file`. Without that flag pages are read-only.
- An embedder adds its own answer shape (a document head, its JSON) with `ServeOptions::finish`, which receives the page and its HTML.

## Translated apps

With `--program <program.json>`, a [translated app](translated-apps.md) is served at `POST /logic/<entry>` with `{"args": [...], "now": <ms since 1970>}`. The answer is what the entry returns: an element's HTML, a string as it is, anything else as JSON. A render that throws is 500, with what it threw on standard error.

A large part of the arguments that rarely changes, such as a dictionary of translations or a site's configuration, is sent once with `PUT /shared/<name>`. On a server that runs a program the value is made into the program's own values once and kept, the 16 most recent by name. A render then names it in `"shared": [{"arg": 0, "key": "translations", "name": "<name>"}]`, which places it at `key` of argument `arg` before the entry is called, instead of sending and reading it again. A name not kept answers 409, so the client keeps it and renders again. Every render that names a value gets the same object, as a module-level value would be.

- Its modules are evaluated by the first request and keep their state, as in a Node process; `--program-env <env.json>` is what it reads as `process.env`.
- One thread runs the program, so requests render one at a time: one that waits longer than `--timeout` for its turn, or finds 64 already waiting, is answered 503 and not rendered.
- A render that runs longer than `--timeout` holds that thread, so the process exits, for whoever started it to start it again.
- After two seconds with nothing to render, the server frees what its renders left behind and gives that memory back to the system, so an idle process is as small as what the app keeps.
- `/health` lists the program's entries.
