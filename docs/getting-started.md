---
path: /docs/getting-started
description: Install lyite.js, write a template and prove it writes the same bytes as React.
---

# Getting started

Install the package, write one template for one component, and prove it writes the same bytes as React before it reaches a browser.

## Install

One name, like Next.js: the package, the library (`use lyite::Renderer`) and the command line tool are all `lyite`.

```terminal
$ cargo add lyite
```

## Write a template

For each component that renders on the server, write a template that produces the same markup. For a `Price` component that returns `<a className="price" href={"/p/" + id}>{amount} {currency}</a>`, the template is:

```price.html
<a class="price" href="/p/{{ id }}">
  {{ text(amount, " ", currency) }}
</a>
```

> **Line breaks are not markup.** Indentation and line breaks in a template are dropped, so you can lay it out for reading and it still writes React's compact HTML.

## Render it from Rust

Build a renderer once, then render any page with your data.

```main.rs
let renderer = lyite::Renderer::builder()
    .templates_dir("templates")?
    .build();
let html = renderer.render("page.html", &data)?;
```

## Prove it matches React

Render the component with React 19 `renderToString` and save the output as `expected.html`. `lyite parity` renders the template with the same data and compares the bytes: it exits 1 and prints the first difference when they are not identical.

```terminal
$ lyite parity templates price.html data.json expected.html
```

> **Keep it as a test.** The repository does the same for every React rule it follows: the [fixtures](../tests/fixtures/react-rules) hold the props, children and React's exact output, and every case is a test.
