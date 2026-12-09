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

`--max-memory <MB>` stops the build, with a message and exit code 3, when the process has allocated more than that many megabytes: a translation that grows without bound ends alone, instead of being killed by the system together with whatever shares its memory. A build that stopped has not made a program: delete what it began.

These are listed the same way:

- **A program that is not valid JavaScript.** Every syntax error in a file the translation reads, and the ECMAScript early errors TypeScript's checker finds (`let a; let a;`, `break` outside a loop, `a || b ?? c`), are named as `invalid JavaScript`, as an engine refuses them before running a line. A type error is not one: a valid program with a type error translates.
- **A declaration with no code behind it.** `declare function`, `declare const`, `declare class` and anything else that only a `.d.ts` describes is never run as if it were the code. When a package ships `X.js` beside `X.d.ts`, the JavaScript is what is translated; when it ships only the declaration, that is named.
- **A string with a lone UTF-16 surrogate** (`'\uD800'`): a lyite string is Unicode text and cannot hold half of a pair.

## Built-ins the runtime does not have

A JavaScript built-in the runtime does not implement is a problem like any other, named at translation with its file and line, instead of a render that fails, or reads `undefined` and goes on, when it reaches it:

```terminal
1 part(s) could not be translated:
  src/price.tsx:5 Intl.NumberFormat is not implemented in lyite: new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD' })
```

Globals (`BigInt`, `Uint8Array`), their static members (`Object.groupBy`, `Math.SQRT1_2`), constructors in a namespace (`Intl.NumberFormat`) and the methods of their instances (`String.prototype.isWellFormed`, `Set.prototype.union`) are all checked. A member is known by what TypeScript resolves it to, so `text.isWellFormed()` on a string is named and a method of the same name on a class of the app is not. Code that only asks whether a built-in is there (`typeof Intl.Segmenter === 'function'`, `if (Object.groupBy)`) or assigns one (a polyfill) is not named; what it then uses is.

What the runtime has is in `compiler/src/builtins.json`. It is not written by hand: `node compiler/src/cli.ts builtins <lyite binary>` lists what the language's standard library declares and asks the runtime (`lyite builtins`), which reads each member as a render reads it. The runtime's tests fail when the file no longer says what it provides.

What cannot be checked at translation:

- A value typed `any` (`(Intl as any).NumberFormat`), and the code of a library that ships JavaScript: it has no types, so only what it reads from a global by name (`Intl.NumberFormat`, `BigInt`) is checked there.
- Members of the host's objects (`URL`, `URLSearchParams`, the DOM): they are not part of the language's standard library.
- A built-in that is there but does not take every option (a locale, a style): the render names it when it reaches it.

As a safety net, a call the translation could not see that reaches a member a built-in value does not have (a string, a number, an array, a map, a date, a promise, or a global such as `Intl`) stops the render with the member's name, `String.prototype.isWellFormed is not implemented in lyite (called as text.isWellFormed)`, and no `catch` in the app takes it, so a fallback never renders a page that differs from what JavaScript renders.

## Intl

A translated app formats dates, plurals, relative times, lists and numbers, and orders text, as Node 22 with ICU 78.3 and CLDR 48 does, in every locale and time zone it knows: the same text, parts, order and resolved options.

| Built-in | What it covers |
|---|---|
| `Intl.DateTimeFormat`, `Date.prototype.toLocaleString`, `toLocaleDateString`, `toLocaleTimeString` | every option, `format`, `formatToParts`, `formatRange`, `formatRangeToParts`, `resolvedOptions`, `supportedLocalesOf`, every IANA time zone |
| `Intl.PluralRules` | cardinal and ordinal, `select`, `selectRange`, `resolvedOptions` |
| `Intl.RelativeTimeFormat` | every unit, style and `numeric` mode |
| `Intl.ListFormat` | conjunction, disjunction and unit lists in every style |
| `Intl.NumberFormat`, `Number.prototype.toLocaleString` | numbers, percents, currencies and compact numbers, every rounding mode and increment |
| `Intl.Collator`, `String.prototype.localeCompare` | every locale and its collation types (`-u-co-phonebk`, `collation: 'stroke'`), `usage`, `sensitivity`, `ignorePunctuation`, `numeric`, `caseFirst`, `resolvedOptions`, `supportedLocalesOf` |
| `String.prototype.normalize` | NFC, NFD, NFKC and NFKD |
| `Intl.getCanonicalLocales`, `Intl.Locale`, `Intl.DisplayNames` | canonical tags, `maximize()`, language names in English |

What is not there stops the render and names itself, so a page is never written differently from Node:

- A calendar other than Gregorian and the locale's own (`-u-ca-japanese`, `calendar: 'buddhist'` in `en`).
- A numbering system in `Intl.RelativeTimeFormat` other than the locale's own.
- `Intl.Segmenter`, `Intl.DurationFormat` and `Intl.supportedValuesOf`.
- In `Intl.NumberFormat`: units, scientific and engineering notation, and `formatRange`.
- In `Intl.DisplayNames`: any locale but English, and types other than `language`.

Collation reads ICU's own collation data, 3.4 MB, from `lyite-icu.dat`, which is not built into the binary: deploy it beside `lyite` or in `data/` next to the binary's directory (`<dir>/../data/lyite-icu.dat`); `LYITE_ICU_DATA` names another place. Every process on a machine maps the same file, so they share its pages. Without it, `Intl.Collator` and `localeCompare` stop the render and name the file.

## How functions run

Functions run on a register machine: the names only a function's own body can see live in registers of one stack instead of in a scope made for each call, and each property read keeps what it found the last time for objects of the same shape. What it has no instruction for, and generators and async functions, run as compiled closures. `LYITE_VM=0` in the environment turns it off, so every function runs as compiled closures; both give the same output.

## Built files

The input can be the app's source or what its bundler built (`react/jsx-runtime` calls, class expressions, a module reading a file beside itself through `import.meta.url`): a server that holds only built files translates those. Files such a module reads are shipped in `program.data/files/`, and only they can be read.

Packages are read as Node and bundlers read them: from the `node_modules` above the importer, through `exports` (patterns included), `module` or `main`, following re-exports into other packages. A package's own `#name` imports are read from its `imports`; where a condition names a Node-only file, `default` is taken first, as the runtime has no Node built-ins. A CommonJS module (`module.exports`, `require`) runs once, when first read, and its `module.exports` is its default export, as Node imports it. A `require` made by `createRequire(import.meta.url)`, as a server bundle's banner makes one, knows the modules the file names with a literal.

## A prelude for shared code

A large app whose shared code changes rarely can be translated in two parts. A **prelude** holds the shared code and names what it offers (`"expose": [{ "specifier": "@acme/ui", "from": "src/page.tsx" }]`); it is translated once. A program built against it (`"link": "prelude/program.json"`) takes each exposed module from the prelude instead of translating it again, and TypeScript never opens those modules: on an app whose prelude is 984 declarations, the rest translated in 0.6 s and 430 MB instead of 7 s and 3.5 GB. The server loads the prelude with the program, from the same place relative to it; modules both reach by the same path are kept once.

## Large data

Large data the app imports, such as a dictionary in every language, is written beside the program in `program.data/`, and read only when a render first uses it. Deploy the two together. An app of 945 declarations holds about 14 MB once loaded; after rendering its first page the process is about 30 MB.

## Serving it

`lyite serve --program <program.json>` serves the app at `POST /logic/<entry>`: see [Server](server.md).
