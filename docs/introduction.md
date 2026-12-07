---
path: /docs
description: What lyite.js is, and why it renders React's HTML from Rust.
---

# Introduction

lyite.js renders your pages from templates and writes the same HTML, byte for byte, that React's `renderToString` writes. React in the browser hydrates it as if Node had rendered it, but the server is a small native process instead of a JavaScript runtime.

## Why it exists

| | Node + React `renderToString` | lyite.js |
|---|---|---|
| Memory per site process | tens of MB | about 3 MB |
| Render of a typical page | milliseconds | microseconds |
| JavaScript on the server | yes | none |

You keep your React components for the browser. Only the server side changes, in one of three ways:

- Templates: a template per component, checked against React's own output.
- [Compiled pages](compiled-pages.md): no templates; your pages are compiled at publish time and Rust fills in the data.
- [Translated apps](translated-apps.md): your components, their helpers and libraries are translated into a program Rust runs, so any data renders with no JavaScript engine.

## What it matches

lyite.js follows what React writes, rule for rule from `react-dom/server`:

- text and attribute escaping (`&amp; &lt; &gt; &quot; &#x27;`);
- numbers printed the way JavaScript prints them (`3`, `0.1`, `1e+21`);
- `null` and missing values print nothing;
- template indentation and line breaks are not markup.

## Where to go next

- [Getting started](getting-started.md): install it, write a template and prove it matches React.
- [React helpers](react-helpers.md): the template functions that write what React writes.
- [Compiled pages](compiled-pages.md): pages compiled at publish time, with no templates.
- [Translated apps](translated-apps.md): your React components running in Rust.
- [Server](server.md): run one small process per site.
- [Command line](cli.md): every `lyite` command.
