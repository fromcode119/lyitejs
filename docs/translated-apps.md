---
path: /docs/translated-apps
description: Translate React components in TypeScript into a program Rust runs, so any data renders with no JavaScript engine.
---

# Translated apps

A compiled page stores what it cannot know in advance. A translated app does not have to: your components, the helpers and classes they call and the libraries they import are translated into a program that Rust runs with JavaScript's rules, so any data renders with no JavaScript engine on the server.

## Describe the app

Imports resolve exactly as your own build resolves them, path aliases included. Describe the app in a build file; every path is relative to the file. `projects` is for an app made of several packages with path aliases of their own. Each entry is called by its export name; `"as"` gives it another one, for two files that export the same name.

```lyite.build.json
{
  "tsconfig": "tsconfig.json",
  "projects": [{ "dir": "packages/ui", "tsconfig": "packages/ui/tsconfig.json" }],
  "entries": [{ "file": "src/page.tsx", "export": "Page" }],
  "out": "dist/program.json"
}
```

## Build and render

Build the program, then render an entry with a call file, or compare it with the HTML React wrote.

```terminal
$ node compiler/src/cli.ts build lyite.build.json
#   dist/program.json: 945 declarations, 129 modules, entries Page; 8500 ms
$ echo '{"args":[{"title":"Hello"}],"env":{},"now":0}' > call.json
$ lyite logic dist/program.json Page call.json                # the HTML React would render
$ lyite logic dist/program.json Page call.json expected.html  # or: identical / the first difference
```

## Code that cannot be translated

Code that cannot be translated is listed with its file and line, and fails the build. `--allow-problems` writes the program anyway; a render that reaches such code then fails, even inside a `try`, instead of reading `undefined`.

## Built files

The input can be the app's source or what its bundler built (`react/jsx-runtime` calls, class expressions, a module reading a file beside itself through `import.meta.url`): a server that holds only built files translates those. Files such a module reads are shipped in `program.data/files/`, and only they can be read.

## A prelude for shared code

A large app whose shared code changes rarely can be translated in two parts. A **prelude** holds the shared code and names what it offers (`"expose": [{ "specifier": "@acme/ui", "from": "src/page.tsx" }]`); it is translated once. A program built against it (`"link": "prelude/program.json"`) takes each exposed module from the prelude instead of translating it again, and TypeScript never opens those modules: on an app whose prelude is 984 declarations, the rest translated in 0.6 s and 430 MB instead of 7 s and 3.5 GB. The server loads the prelude with the program, from the same place relative to it; modules both reach by the same path are kept once.

## Large data

Large data the app imports, such as a dictionary in every language, is written beside the program in `program.data/`, and read only when a render first uses it. Deploy the two together. An app of 945 declarations holds about 14 MB once loaded; after rendering its first page the process is about 30 MB.

## Serving it

`lyite serve --program <program.json>` serves the app at `POST /logic/<entry>`: see [Server](server.md).
