---
path: /docs/limits
description: What lyite.js stops, what it loads, and what it leaves to you.
---

# Limits

What a render is allowed to do, which files are templates, and what is deliberately left out.

## Work budget

A render has a work budget (`RendererBuilder::fuel`), so a template that loops without end stops with an error instead of holding the process.

## Template files

Only files ending in `.html .htm .svg .xml .txt .jinja .j2` are loaded as templates.

## Intl formatting

Locale-aware `Intl` number and date formatting is not part of lyite.js templates, because the result depends on the locale data your browser bundle uses. Add it as your own filter and check it with `lyite parity`. A translated app has `Intl` as Node 22 writes it: see [Translated apps](translated-apps.md#intl).
