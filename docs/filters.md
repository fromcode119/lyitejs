---
path: /docs/filters
description: Filters for languages, placeholders, URLs and numbers, and how to add your own.
---

# Filters

Filters for languages, placeholders, URL encoding and fixed-point numbers. Add your own through the builder.

## Built-in filters

| Filter | Does |
|---|---|
| `localized` | picks the language named by `locale` in the render data from a value stored per language |
| `fill(name=…)` | replaces `{{name}}` placeholders in a translated sentence |
| `uri_component` | `encodeURIComponent` |
| `fixed(n)` | `toFixed(n)` |

## Your own filters

Add your own through `RendererBuilder::environment()`. Check what it writes against React's output with `lyite parity`, the same as a template.
