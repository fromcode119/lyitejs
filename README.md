# lyite.js

React-compatible server rendering in Rust. Zero JavaScript on the server.

lyite.js renders your pages from templates and writes the same HTML, byte for byte, that React's
`renderToString` writes. React in the browser hydrates it as if Node had rendered it, but the server is a
small native process instead of a JavaScript runtime.

| | Node + React `renderToString` | lyite.js |
|---|---|---|
| Memory per site process | tens of MB | about 3 MB |
| Render of a typical page | milliseconds | microseconds |
| JavaScript on the server | yes | none |

## Install

```bash
cargo add lyitejs
```

One name everywhere: the package, the library (`use lyitejs::Renderer`) and the command line tool are all `lyitejs`.

## How it works

You keep your React components for the browser. For each component that renders on the server you write a
template that produces the same markup. A parity test renders both with the same data and requires
identical bytes, so a difference is caught before it reaches a browser.

```rust
let renderer = lyitejs::Renderer::builder()
    .templates_dir("templates")?
    .build();
let html = renderer.render("page.html", &data)?;
```

lyite.js matches what React writes, rule for rule from `react-dom/server`:

- text and attribute escaping (`&amp; &lt; &gt; &quot; &#x27;`);
- numbers printed the way JavaScript prints them (`3`, `0.1`, `1e+21`);
- `null` and missing values print nothing;
- template indentation and line breaks are not markup.

## React helpers

| In a template | Writes |
|---|---|
| `<a{{ attrs(props) }}>` | the attributes React writes for a props object: `className` → `class`, boolean and `data-`/`aria-` rules, `style` objects, blocked `javascript:` URLs, event handlers dropped |
| `style="{{ css(style) }}"` | only the declarations of a `style` object (`attrs` already includes them) |
| `{{ text(price, " ", currency) }}` | text children, escaped, with React's `<!-- -->` between neighbours |
| `{{ data \| json_script }}` | JSON that is safe inside `<script type="application/json">` |
| `<input{{ attrs(props, tag="input") }}/>` | React's element rules: `checked`/`value`/`defaultValue` on inputs, form fields on `button` and `form`, `value` dropped from `select` and `textarea` |
| `<option{{ attrs(props, tag="option", select=select_value(sel), label=text) }}>` | marks the option `selected` the way React does from the enclosing select's `value` or `defaultValue` |
| `<textarea{{ attrs(p, tag="textarea") }}>{{ textarea_content(p) }}</textarea>` | the textarea's value as content, with React's extra leading line break |

`tests/fixtures/react-rules` holds the props and children that were rendered with React 19 and the exact
output React gave; every case is a test.

## Other filters

| Filter | Does |
|---|---|
| `localized` | picks the language named by `locale` in the render data from a value stored per language |
| `fill(name=…)` | replaces `{{name}}` placeholders in a translated sentence |
| `uri_component` | `encodeURIComponent` |
| `fixed(n)` | `toFixed(n)` |

Add your own through `RendererBuilder::environment()`.

## Server

```bash
lyitejs serve templates --listen unix:/run/site.sock
```

- `POST /render` with `{"template": "page.html", "data": {...}}` returns the HTML, with a `Server-Timing` header.
- `GET /health` returns `{"status":"ok","templates":N,"pid":P}`; a caller that started the process can check `pid`
  to know it reached that process and not an older one on the same socket path.
- `PUT /shared/<name>` stores a JSON value, and a render's `"shared": {"key": "<name>"}` places it under `key`
  beside `data`. A large value that rarely changes (a dictionary) is then sent once instead of with every
  render. A name that is not stored answers 409, so the client stores it and renders again. The 32 most
  recently stored values are kept.
- Bodies over `--max-body` (8 MB by default) are refused with 413.
- A client has `--timeout` seconds (10 by default) to send its whole request, then it is answered 408 and
  dropped, so a slow sender cannot hold the server. Past `--max-connections` (256) open connections, new ones
  get 503 at once. Chunked bodies are refused with 411; send `Content-Length`.
- `--watch` reloads the templates when a file changes, for development.

Run one process per site under its own user; a process with a small set of templates stays near 3 MB.

## Limits

- A render has a work budget (`RendererBuilder::fuel`), so a template that loops without end stops with an
  error instead of holding the process.
- Only files ending in `.html .htm .svg .xml .txt .jinja .j2` are loaded as templates.

Locale-aware `Intl` number and date formatting is not part of lyite.js, because the result depends on the
locale data your browser bundle uses. Add it as your own filter and check it with `lyitejs parity`.

## Command line

```bash
lyitejs render <templates> <template> <data.json>
lyitejs parity <templates> <template> <data.json> <expected.html>   # exit 1 and the first difference
lyitejs bench  <templates> <template> <data.json> <runs>
lyitejs serve  <templates> [--listen host:port|unix:/path] [--max-connections n] [--timeout seconds] [--watch] [--max-body bytes] [--socket-mode octal]
```

## License

MIT or Apache-2.0, at your option.
