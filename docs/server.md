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

A large part of the arguments that rarely changes, such as a dictionary of translations or a site's configuration, is sent once with `PUT /shared/<name>`. On a server that runs a program the value is made into the program's own values once and kept: at most 16, and at most `--max-shared-bytes` (8 MiB) of their JSON text, past which storing one more forgets the value a render used longest ago. The values the latest render that named stored values asked for are spared (up to the 16), so a render whose values together pass the limit still gets them all once they are stored again. A site in many languages has a dictionary for each, which takes about its text again in objects: a small limit keeps only the ones in use, and a language asked for again is stored again. A render then names it in `"shared": [{"arg": 0, "key": "translations", "name": "<name>"}]`, which places it at `key` of argument `arg` before the entry is called, instead of sending and reading it again. A name not kept answers 409, so the client keeps it and renders again. Every render that names a value gets the same object, as a module-level value would be.

- Its modules are evaluated by the first request and keep their state, as in a Node process; `--program-env <env.json>` is what it reads as `process.env`.
- One thread runs the program, so requests render one at a time: one that waits longer than `--timeout` for its turn, or finds 64 already waiting, is answered 503 and not rendered.
- A render that runs longer than `--timeout` holds that thread, so the process exits, for whoever started it to start it again.
- After two seconds with nothing to render, the server frees what its renders left behind and gives that memory back to the system, so an idle process is as small as what the app keeps.
- `/health` lists the program's entries.

## Many servers from one parent

Servers of programs built on one prelude can be made from one process that loads the prelude once, instead of each
loading it again. The servers share the memory of what the parent loaded and ran; each holds only its own program
and what its renders keep. On Linux:

```terminal
$ lyite parent --program prelude.json [--program-env env.json] [--add program.json]... [--warm request]... [--read-all] [--as uid:gid --server-users uid:gid,...]
```

- `--add <program.json>` adds a program built on the prelude (libraries, components many servers' programs are
  made of): the parent reads it whole, and a server whose program declares one of its parts the same way shares it.
- `--warm <file>` is a request the parent answers once before any server is made, so what a first render makes is
  made once, in the parent: the first line is `POST /logic/<entry>` or `PUT /shared/<name>`, the rest is the body.
- `--read-all` reads the whole shared program before any server is made. It helps when the servers use most of it;
  when each uses a little, the parent holds more than the servers save.
- `--as uid:gid --server-users uid:gid,...` confines a parent started as root before it reads anything: it becomes
  `--as`, keeps only the right to become one of the server users (at most 64), and a system-call filter refuses any
  other user, root included. Its servers give that right up too. A parent started as root runs an added program
  (`--add` with `--warm`) only confined: the code it runs is code its servers run anyway, as their own users.

The parent takes one JSON order a line on its standard input and answers each on its standard output, after a first
line `{"ready": true, "pid": <pid>}`:

- `{"op": "start", "id": "a", "args": ["serve", "<dir>", "--program", "<program.json>", ...]}` makes a server from
  the parent and starts it with the arguments `lyite serve` takes. A program not built on the parent's is loaded by
  the server on its own. Optional: `"uid"` and `"gid"` (required, and never 0, when the parent runs as root),
  `"max_tasks"` (a process limit the server cannot raise: a positive number; anything else refuses the order), `"cwd"`, and `"env"` (an object of strings: the only
  variables the server sees). Answer: `{"id": "a", "ok": true, "pid": <pid>}`.
- `{"op": "stop", "id": "a"}` stops it. Answer: `{"id": "a", "ok": true, "stopped": true}`.
- `{"op": "group", "id": "g", "as": "uid:gid", "servers": ["uid:gid", ...], "add": [...], "warm": [...]}`, to a parent
  started as root and not confined, makes the parent of a group of servers from this one. It is confined as `--as`
  and `--server-users` confine before it reads anything of its own, then adds the programs of `add` and answers the
  requests of `warm`. Its servers share what it added and ran, and what this parent loaded. Answer:
  `{"id": "g", "ok": true, "pid": <pid>}` once it is ready. A `start` or `stop` with `"group": "g"` is the group's,
  and makes a server as one of its users only; this parent makes no server as one of them. `{"op": "stop", "id":
  "g"}` ends the group and everything its users run. Servers of different programs that use the same libraries
  share them this way, each group holding only code all its servers run.
- When a server ends, the parent says `{"id": "a", "exited": <code>}` (a signal is 128 plus its number). What a server
  writes goes to the parent's standard error, each line after `[a] `.
- A server takes its user, groups, limit and directory before it reads its arguments or its program. It does not
  get the parent's other open pipes, and it ends with the parent. When the parent's standard input closes, it
  stops every server and ends.
- The parent answers no request itself and runs no server's program, so a program a server runs cannot reach the
  parent or another server. They share one memory layout, as processes started from one zygote do.

