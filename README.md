# Lyite

React-compatible server rendering in Rust. Zero JavaScript on the server.

Lyite renders your pages from templates and writes the same HTML, byte for byte, that React's
`renderToString` writes. React in the browser hydrates it as if Node had rendered it, but the server is a
small native process instead of a JavaScript runtime.

| | Node + React `renderToString` | Lyite |
|---|---|---|
| Memory per site process | tens of MB | about 3 MB |
| Render of a typical page | milliseconds | microseconds |
| JavaScript on the server | yes | none |

## How it works

You keep your React components for the browser. For each component that renders on the server you write a
template that produces the same markup. A parity test renders both with the same data and requires
identical bytes, so a difference is caught before it reaches a browser.

```rust
let renderer = lyite::Renderer::builder()
    .templates_dir("templates")?
    .locale("en")
    .build();
let html = renderer.render("page.html", &data)?;
```

Lyite matches what React writes:

- text and attribute escaping (`&amp; &lt; &gt; &quot; &#x27;`);
- numbers printed the way JavaScript prints them (`3`, `0.1`, `1e+21`);
- `null` and missing values print nothing;
- template indentation and line breaks are not markup.

Where React separates adjacent text pieces with `<!-- -->`, the template writes the same marker.
`tests/fixtures/card` shows a component, its template, and React's own output side by side.

## Filters

| Filter | Does |
|---|---|
| `localized` | picks the current language from a value stored per language |
| `fill(name=…)` | replaces `{{name}}` placeholders in a translated sentence |
| `uri_component` | `encodeURIComponent` |
| `fixed(n)` | `toFixed(n)` |

Add your own through `RendererBuilder::environment()`.

## Command line

```bash
lyite render <templates dir> <template> <data.json> [locale]
lyite bench <templates dir> <template> <data.json> <runs>
```

## License

MIT or Apache-2.0, at your option.
