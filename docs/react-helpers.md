---
path: /docs/react-helpers
description: The template functions that write what React writes for props, text, JSON and form elements.
---

# React helpers

The template functions that write what React writes: attributes from a props object, text children, safe JSON and form elements.

## Attributes and text

| In a template | Writes |
|---|---|
| `<a{{ attrs(props) }}>` | the attributes React writes for a props object: `className` → `class`, boolean and `data-`/`aria-` rules, `style` objects, blocked `javascript:` URLs, event handlers dropped |
| `style="{{ css(style) }}"` | only the declarations of a `style` object (`attrs` already includes them) |
| `{{ text(price, " ", currency) }}` | text children, escaped, with React's `<!-- -->` between neighbours |
| `{{ data \| json_script }}` | JSON that is safe inside `<script type="application/json">` |

## Form elements

| In a template | Writes |
|---|---|
| `<input{{ attrs(props, tag="input") }}/>` | React's element rules: `checked`/`value`/`defaultValue` on inputs, form fields on `button` and `form`, `value` dropped from `select` and `textarea` |
| `<option{{ attrs(props, tag="option", select=select_value(sel), label=text) }}>` | marks the option `selected` the way React does from the enclosing select's `value` or `defaultValue` |
| `<textarea{{ attrs(p, tag="textarea") }}>{{ textarea_content(p) }}</textarea>` | the textarea's value as content, with React's extra leading line break |

## Where the rules come from

`tests/fixtures/react-rules` holds the props and children that were rendered with React 19 and the exact output React gave; every case is a test. See them in the [repository](../tests/fixtures/react-rules).
