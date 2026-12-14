---
path: /docs/cli
description: The lyite command: render, parity, bench, serve, the compiled page commands and logic.
---

# Command line

One command line tool, `lyite`, with ten commands: four for templates, three for compiled pages, one for translated apps, one that makes many servers from one process, and one that says which JavaScript built-ins the runtime has.

## Commands

```terminal
$ lyite render <templates> <template> <data.json>
$ lyite parity <templates> <template> <data.json> <expected.html>   # exit 1 and the first difference
$ lyite bench  <templates> <template> <data.json> <runs>
$ lyite build [app dir | build.json] [--allow-problems] [--max-memory <MB>]  # a React app (react-apps.md), or a build file
                                                                  # translated alone: program.json and program.data
$ lyite dev   [app dir] [--listen host:port]
$ lyite serve <app dir> [--listen host:port] [--timeout seconds]
$ lyite serve  <templates> [--listen host:port|unix:/path] [--max-connections n] [--timeout seconds] [--watch] [--max-body bytes] [--socket-mode octal] [--pages dir] [--max-results n] [--max-shared-bytes n] [--program program.json]
$ lyite parent --program prelude.json [--program-env env.json] [--add program.json]... [--warm request]... [--read-all] [--as uid:gid --server-users uid:gid,...]   # orders on standard input
$ lyite page        <page dir> [data.json]                    # a compiled page's HTML
$ lyite page-parity <page dir> <data.json> <expected.html>
$ lyite page-bench  <page dir> <runs>
$ lyite logic  <program.json> <entry> <call.json> [expected.html]   # a translated app's HTML, or the comparison
$ lyite image  <program.json>...                                   # write the index each process maps
$ lyite builtins <candidates.json|->                               # which of the built-ins asked about it has
```

## What each one does

| Command | Does |
|---|---|
| `build`, `dev`, `serve <app dir>` | build and serve an ordinary Vite + React app: see [Your React app](react-apps.md) |
| `render` | renders one template with a data file and prints the HTML |
| `parity` | renders and compares with the expected HTML; exits 1 and prints the first difference |
| `bench` | renders the same page the given number of times and reports the timing |
| `serve` | runs the HTTP server; see [Server](server.md) |
| `parent` | loads a program once and makes servers from it on order, each sharing what it loaded (Linux); see [Many servers from one parent](server.md#many-servers-from-one-parent) |
| `page` | prints a [compiled page](compiled-pages.md)'s HTML, with the data it was published with or with a data file |
| `page-parity` | renders a compiled page with a data file and compares with the expected HTML |
| `page-bench` | renders a compiled page the given number of times and reports the timing |
| `logic` | renders an entry of a [translated app](translated-apps.md) with a call file, or compares it with the expected HTML |
| `image` | writes `<file>.image` beside each program file named (a translated app's program, or a prelude: name each one): the index of where each declaration is. A process that loads the file maps it instead of making it, so processes loading the same prelude share one copy. It writes only into a directory that belongs to the user running it and that no other user can write into. A process uses an index only from such a directory, and only one made for the exact text of its file; otherwise it makes the index in memory |
| `builtins` | reads `{ "String.prototype": ["normalize", …], "globalThis": ["BigInt", …] }` and prints, for each owner, the members the runtime provides (`null` when it could not make a value to ask) |

## The compiler

Compiling pages happens before the server runs, in the compiler in `compiler/` (Node 22.18 or newer). `lyite build` translates an app without it; the compiler's `build` and `app` commands stay as the reference the Rust translator is tested against:

```terminal
$ node compiler/src/cli.ts build   <build.json> [--allow-problems]
$ node compiler/src/cli.ts compile <host module> <data.json> <out dir> [--check <lyite binary>]
$ node compiler/src/cli.ts publish <host module> --pages <dir> --lyite <binary> --token-file <path> [--server http://host:port] [--port n]
$ node compiler/src/cli.ts builtins <lyite binary> [--check]   # rewrites compiler/src/builtins.json, or checks it
```
