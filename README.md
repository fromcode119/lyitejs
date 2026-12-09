# Lyite

React-compatible server rendering in Rust. Zero JavaScript on the server.

Lyite serves your React app with the HTML already in the page, from a small native process instead of a
JavaScript runtime. What it writes is the same HTML, byte for byte, that React's `renderToString` writes, so React in
the browser hydrates it as if Node had rendered it.

## Your React app

A Vite + React app, with React Router or without, is served by lyite as it is: no code changes, no templates, no
Node on the server.

```bash
git clone https://github.com/fromcode119/lyitejs && cd lyitejs
cargo build --release
(cd compiler && npm install)                  # the translator, until it is rewritten in Rust; needs Node 22.18+

cd examples/notes && npm install              # an ordinary Vite + React Router app
../../target/release/lyite serve .            # builds it, then serves http://127.0.0.1:3000
```

Open `http://127.0.0.1:3000/notes/routes`: the HTML in the first response is the page, the app's own bundle
attaches to it (hydrates), and links navigate in the browser as before. Your own app is the same two commands
from its directory: `npm install`, then `lyite serve .`.

- `lyite serve <app>` builds when the app changed, then serves each page inside your own `index.html`, plus the files
  of your Vite build. `lyite dev <app>` does the same and builds again when you save a file.
- It reads your `index.html`, your client entry (`root.render(<App />)`) and your routes; there is nothing to
  configure. The server renders what the client entry renders, with `BrowserRouter` at the request's URL.
- It builds with your Vite config, so aliases, CSS, CSS modules, images and `import.meta.env` work as in your own
  build.
- A page that cannot be rendered on the server is answered with your plain `index.html`, and the browser renders it
  as it would without lyite; the reason is on the server's standard error.

How it picks the routes, what it needs and what it does not do yet: [Your React app](docs/react-apps.md). To check
your app against React itself, byte for byte, and measure it:
`node compiler/src/cli.ts compare <app> --server http://127.0.0.1:3000 / /about`.

## Install

```bash
cargo add lyite
```

One name, like Next.js: the package, the library (`use lyite::Renderer`) and the command line tool are all `lyite`.

## How it works

You keep your React components for the browser. For each component that renders on the server you write a
template that produces the same markup. A parity test renders both with the same data and requires
identical bytes, so a difference is caught before it reaches a browser.

```rust
let renderer = lyite::Renderer::builder()
    .templates_dir("templates")?
    .build();
let html = renderer.render("page.html", &data)?;
```

Lyite matches what React writes, rule for rule from `react-dom/server`:

- text and attribute escaping (`&amp; &lt; &gt; &quot; &#x27;`);
- numbers printed the way JavaScript prints them (`3`, `0.1`, `1e+21`);
- `null` and missing values print nothing;
- template indentation and line breaks are not markup.

## Compiled pages: no templates at all

Writing templates is optional. `compiler/` compiles your React app's pages at publish time into programs the
Rust server runs directly:

1. The compiler runs your page through your own server code twice: once with the real data, once with every
   text of the data replaced by a marker.
2. What is the same in both renders is fixed HTML. A marker that arrives intact is a *slot*, filled from the
   data at request time. A component whose output is computed from its data (a count, a format) becomes a
   *computed part*: its output is stored for each set of values it reads.
3. Values the page decides with instead of showing (ids, a mode, a list's length) are held fixed. Publishing
   data that changes one of them compiles the page again.

```bash
cd compiler && npm install
node src/cli.ts compile example/host.ts example/data.json out --check ../target/release/lyite
#   compiled in 2 ms: 13 data slots, 2 computed part(s), 20 values held fixed
#   real data: identical to React (1292 bytes)
#   other data: identical to React (1485 bytes)
```

Your app takes part through a small *host* module (`compiler/src/host.ts`, example in `compiler/example`): it
loads the app with the React it is given and renders a page for some data. The app calls `renderToString`
exactly as it does in production, inside whatever providers and request scope it sets up.

The publisher keeps both your app and a React reference booted. On every publish it compiles when needed,
compares Lyite's HTML with React's byte for byte, refuses a publish that differs, and only then points the
page at the new version and tells the server to reload it:

```bash
openssl rand -hex 24 > token          # shared by the publisher and the server; keep it private
lyite serve none --pages pages --listen 127.0.0.1:7070 --write-token-file token
node compiler/src/cli.ts publish compiler/example/host.ts --pages pages --lyite target/release/lyite \
  --token-file token --server http://127.0.0.1:7070 --port 7071
curl -X POST -H "Authorization: Bearer $(cat token)" -H 'Content-Type: application/json' \
  --data @compiler/example/data.json http://127.0.0.1:7071/publish/notes
curl http://127.0.0.1:7070/page/notes
```

`/publish` answers only a request with the token, a JSON body and no `Origin` header (a browser always sends
one), so a web page cannot publish through a visitor's browser. `/compute/<name>` takes the same request and,
instead of publishing, computes the outputs the current version is missing for that data and stores them in the
server: the answer to a 409 from `/page/<name>` when the data comes with the request.

A page that reads the clock (a sale that ends, a "new" badge) is served as of its publish when the host says
until when that holds (`validUntil`); the publisher publishes it again at that moment. Without `validUntil`,
those parts are not stored and the server answers 409 for them.

## Translated apps: your components run in Rust

A compiled page stores what it cannot know in advance. A translated app does not have to: `lyite-compile build`
translates your components, the helpers and classes they call and the libraries they import into a logic program
that Rust runs with JavaScript's rules, so any data renders with no JavaScript engine on the server. Imports
resolve exactly as your own build resolves them, path aliases included.

Describe the app in a build file; every path is relative to the file:

```json
{
  "tsconfig": "tsconfig.json",
  "projects": [{ "dir": "packages/ui", "tsconfig": "packages/ui/tsconfig.json" }],
  "entries": [{ "file": "src/page.tsx", "export": "Page" }],
  "out": "dist/program.json"
}
```

`projects` is for an app made of several packages with path aliases of their own. Each entry is called by its
export name; `"as"` gives it another one, for two files that export the same name.

```bash
node compiler/src/cli.ts build lyite.build.json
#   dist/program.json: 945 declarations, 129 modules, entries Page; 8500 ms
echo '{"args":[{"title":"Hello"}],"env":{},"now":0}' > call.json
lyite logic dist/program.json Page call.json                # the HTML React would render
lyite logic dist/program.json Page call.json expected.html  # or: identical / the first difference
```

Code that cannot be translated is listed with its file and line, and fails the build (`--allow-problems` writes
the program anyway; a render that reaches such code then fails, even inside a `try`, instead of reading `undefined`).
A JavaScript built-in the runtime does not implement is one of them, named exactly
(`src/price.tsx:5 Intl.NumberFormat is not implemented in lyite`): see [Translated apps](docs/translated-apps.md).

The input can be the app's source or what its bundler built (`react/jsx-runtime` calls, class expressions, a
module reading a file beside itself through `import.meta.url`): a server that holds only built files translates
those. Files such a module reads are shipped in `program.data/files/`, and only they can be read.

A large app whose shared code changes rarely can be translated in two parts. A *prelude* holds the shared code
and names what it offers (`"expose": [{ "specifier": "@acme/ui", "from": "src/page.tsx" }]`); it is translated
once. A program built against it (`"link": "prelude/program.json"`) takes each exposed module from the prelude
instead of translating it again, and TypeScript never opens those modules: on an app whose prelude is 984
declarations, the rest translated in 0.6 s and 430 MB instead of 7 s and 3.5 GB. The server loads the prelude with
the program, from the same place relative to it; modules both reach by the same path are kept once.

Large data the app imports, such as a dictionary in every language, is written beside the program in
`program.data/`, and read only when a render first uses it. Deploy the two together. An app of 945 declarations
holds about 14 MB once loaded; after rendering its first page the process is about 30 MB.

Functions run on a register machine: a function's own names live in registers instead of a scope made for each
call. `LYITE_VM=0` turns it off and runs every function as compiled closures, with the same output.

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
lyite serve templates --listen unix:/run/site.sock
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
- With `--pages <dir>`, compiled pages are served from that directory, one folder (or link to one) per name:
  - `GET /page/<name>` renders with the data the page was published with; `POST /page/<name>` with the data in
    the body.
  - A computed part with no output for that data answers 409 with `{"missing": {"page", "part", "key", "values"}}`.
    The caller computes it (by publishing that data, or itself) and stores it with
    `PUT /page/<name>/computed/<part>` `{"key", "tree"}`, then asks again. Besides the outputs the page was
    published with, which are never replaced, `--max-results` (64) stored outputs are kept per computed part.
  - `POST /page/<name>/reload` loads the page's current version; the publisher calls it.
  - Changing a page (storing an output, reloading) needs `Authorization: Bearer <token>` with the token in
    `--write-token-file`. Without that flag pages are read-only.
  - An embedder adds its own answer shape (a document head, its JSON) with `ServeOptions::finish`, which receives
    the page and its HTML.
- With `--program <program.json>`, a translated app is served at `POST /logic/<entry>` with
  `{"args": [...], "now": <ms since 1970>}`, and the answer is what the entry returns: an element's HTML, a string
  as it is, anything else as JSON; a render that throws is 500, with what it threw on standard error. Its modules are evaluated by the first request and keep their state, as in a
  Node process; `--program-env <env.json>` is what it reads as `process.env`. One thread runs the program, so
  requests render one at a time: one that waits longer than `--timeout` for its turn, or finds 64 already
  waiting, is answered 503 and not rendered. A render that runs longer than `--timeout` holds that thread, so the
  process exits, for whoever started it to start it again. `/health` lists the program's entries.
  A large argument part that rarely changes (a dictionary of translations) is kept with `PUT /shared/<name>`,
  made into the program's values once, and a render's `"shared": [{"arg": 0, "key": "<key>", "name": "<name>"}]`
  places it at `key` of that argument; a name not kept answers 409, so the client keeps it and renders again.

Run one process per site under its own user; a process with a small set of templates stays near 3 MB.

## Limits

- A render has a work budget (`RendererBuilder::fuel`), so a template that loops without end stops with an
  error instead of holding the process.
- Only files ending in `.html .htm .svg .xml .txt .jinja .j2` are loaded as templates.

Locale-aware `Intl` number and date formatting is not part of Lyite templates, because the result depends on the
locale data your browser bundle uses. Add it as your own filter and check it with `lyite parity`. A translated app
has `Intl` as Node 22 writes it: see [Translated apps](docs/translated-apps.md#intl).

## Command line

```bash
lyite render <templates> <template> <data.json>
lyite parity <templates> <template> <data.json> <expected.html>   # exit 1 and the first difference
lyite bench  <templates> <template> <data.json> <runs>
lyite serve  <templates> [--listen host:port|unix:/path] [--max-connections n] [--timeout seconds] [--watch] [--max-body bytes] [--socket-mode octal] [--pages dir] [--max-results n] [--max-shared-bytes n] [--program program.json]
lyite page        <page dir> [data.json]                    # a compiled page's HTML
lyite page-parity <page dir> <data.json> <expected.html>
lyite page-bench  <page dir> <runs>
lyite logic  <program.json> <entry> <call.json> [expected.html]   # a translated app's HTML, or the comparison
lyite image  <program.json>...                                   # write the index each process maps
```

## License

MIT or Apache-2.0, at your option.
