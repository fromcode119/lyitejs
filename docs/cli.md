---
path: /docs/cli
description: The lyite command: render, parity, bench, serve, the compiled page commands and logic.
---

# Command line

One command line tool, `lyite`, with eight commands: four for templates, three for compiled pages and one for translated apps.

## Commands

```terminal
$ lyite render <templates> <template> <data.json>
$ lyite parity <templates> <template> <data.json> <expected.html>   # exit 1 and the first difference
$ lyite bench  <templates> <template> <data.json> <runs>
$ lyite serve  <templates> [--listen host:port|unix:/path] [--max-connections n] [--timeout seconds] [--watch] [--max-body bytes] [--socket-mode octal] [--pages dir] [--max-results n] [--program program.json]
$ lyite page        <page dir> [data.json]                    # a compiled page's HTML
$ lyite page-parity <page dir> <data.json> <expected.html>
$ lyite page-bench  <page dir> <runs>
$ lyite logic  <program.json> <entry> <call.json> [expected.html]   # a translated app's HTML, or the comparison
```

## What each one does

| Command | Does |
|---|---|
| `render` | renders one template with a data file and prints the HTML |
| `parity` | renders and compares with the expected HTML; exits 1 and prints the first difference |
| `bench` | renders the same page the given number of times and reports the timing |
| `serve` | runs the HTTP server; see [Server](server.md) |
| `page` | prints a [compiled page](compiled-pages.md)'s HTML, with the data it was published with or with a data file |
| `page-parity` | renders a compiled page with a data file and compares with the expected HTML |
| `page-bench` | renders a compiled page the given number of times and reports the timing |
| `logic` | renders an entry of a [translated app](translated-apps.md) with a call file, or compares it with the expected HTML |

## The compiler

Compiling pages and translating apps happens before the server runs, in the compiler in `compiler/` (Node 22.18 or newer):

```terminal
$ node compiler/src/cli.ts build   <build.json> [--allow-problems]
$ node compiler/src/cli.ts compile <host module> <data.json> <out dir> [--check <lyite binary>]
$ node compiler/src/cli.ts publish <host module> --pages <dir> --lyite <binary> --token-file <path> [--server http://host:port] [--port n]
```
