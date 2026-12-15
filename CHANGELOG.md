# Changelog

What changed in each version of lyite.js, newest first.

## Unreleased

- A program that walks through a long text piece by piece takes a time that grows with the text, not with its square.
  Where a match of a regular expression is in a text that is not all ASCII is counted from the last place asked for,
  not from the start of the text each time; and `text += piece` adds to a long text in place when nothing else holds
  it, instead of copying it. A function that rewrites the tags of a 350 KB page took 320 ms and takes 4 ms.
- Assigning to a variable of a module that has its value writes it where it is, without looking its name up twice.
  The first page of a large app in a new process, whose style library keeps its place in module variables, took
  264 ms and takes 165 ms.

## 0.3.1 · 15 December 2026

- A server of a large app holds 5 to 6 MB less at rest (28.4 MB became 22.6 MB), in the same time for a page.
  `Function.prototype.toString` reads the function's own text from the program's files, not its whole module; the
  table used to work out `\p{...}` is not kept; a server that rests lets go of the regular expressions it compiled,
  to be compiled again if they are searched with again; code is read into pages of its own, which go back whole when
  it is let go; and past 1 MB of functions read again after a rest, the next rest lets go of those too.
- `Date.parse`, `new Date(text)` and `parseFloat` take only the digits 0 to 9, as JavaScript does.
- What a program adds to a value a `WeakMap` holds is kept when that value was there at the end of the first render.
  Before, the next collection emptied it, and each render that read it failed with a `TypeError`.
- A program is read into its nodes without a copy of each object on the way, a function that has not run holds only
  its place in the program file, and a server that rests lets go of functions that ran since it last rested, to be
  read again if they are called again. A server made by `lyite parent` holds 0.2 MB less at rest for a small app,
  0.6 MB less for a middle one and 1.1 MB less for a large one, and renders in the same time.
- `process.env` is an empty object, as in Node, when the host gives no environment. Before, a server made by
  `lyite parent` without `--program-env` set it to `null`, so a program that read `process.env.NAME` failed with a
  `TypeError` there, while the same program ran under `lyite serve`.
- A server that runs a program keeps at most `--max-shared-bytes` of the JSON text of its stored values, not only
  the 16 most recent: storing one more forgets the one a render used longest ago, sparing those the latest render
  that named stored values asked for. A server that rendered a site in 16 languages and kept every dictionary holds
  10.2 MB; with a limit of 256 KiB it holds 6.3 MB, and a language asked for again is stored again (`409`).
- A program added to a loaded one (`lyite parent`) may declare parts the loaded one declares the same way, as when
  both translated one library file: the loaded parts are used. Before, such a program was loaded whole.
- A server made by `lyite parent` draws `Math.random()` from its own state, read from the system when it starts:
  before, every server made from one parent drew the same numbers.
- `lyite parent` loads a program once and makes servers from it (`fork`), each started by an order on its standard
  input with the arguments `lyite serve` takes, as its own user. A server of a program built on that prelude adds
  only its own program to what the parent loaded, and shares the rest: a small app's server holds 3.8 MB of its
  own, against 5.6 MB started alone. A server made this way allocates only on pages of its own, keeps no spare
  scope in the code it shares, and only reads the objects, property shapes, functions and names the parent made
  (its new names and shapes are kept apart), so the pages it shares with the parent stay shared while it renders.
- What a world holds after its first render is read without being counted: its objects, the shapes of their
  properties, and its functions and classes. A read of them writes none of their memory.
- A thread that renders cuts blocks of up to 64 KiB from its own region, not only those up to 256 bytes, and a
  server's threads share one arena of the system's allocator. A small app's server started alone holds 5.4 MB,
  0.2 MB less, and renders in the same time.
- A program can be added to one already loaded when it is built on it (`Logic::add`, `World::grow`); a program
  that declares what the loaded one declares is refused.
- Property names and the names in a program are kept for the life of the process and are no longer counted, so
  reading them writes nothing.
- A value kept with `PUT /shared/<name>`, and a request's arguments, take no spare room: each object and array
  read from JSON is cut to the size it ended at. A server of a large app with large dictionaries holds about
  0.4 MB less.
- A server that has had nothing to render for two seconds frees what its renders left behind and gives the pages
  back to the system. A busy server still lets its heap grow by half between collections; one that stops kept
  that for as long as it stayed idle. An idle server of a large app holds 2-4 MB less, a small one 0.3-1.7 MB
  less. Rendering takes the same time.
- A property takes 16 bytes, not 32: the getter and setter of an accessor property are kept in a box of their own,
  so every other property is the size of its value. A server holds about 3 MB less for a large app and 0.4 MB
  less for a small one, and a page renders the same bytes in the same time.
- A compiled pattern over 128 KB whose prefilter takes more than 64 KB of it searches without one. A case-insensitive
  alternation of many words (`/\.(pdf|zip|...)$/i`) begins with every casing of every word, and the automaton that finds
  them all took 190 KB for 30 file extensions, held for the life of the process; the pattern's own DFA now reads the
  text instead. Every other pattern keeps its prefilter. A server holds about 0.2 MB less for a small app and for a
  large one, and a page takes the same number of instructions.
- A module's top-level statements, and what `import()` runs to evaluate a module, are read from the program when
  they run and let go after, instead of being kept for the life of the process. A world runs each list once. A
  server holds about 0.2 MB less for a small app and 0.3-0.4 MB less for a large one. Another world of the same
  program reads them again.
- A module value's initialiser is let go once it has run: a world makes each module value once, and the
  expression (often large literal tables) stayed in memory for the life of the process. A large app's server
  holds about 1.2 MB less. Another world of the same program reads the initialiser from the program again, which
  adds a few milliseconds to that world's first render. A world's cache of the data literals it made now holds
  the literal's data, so the address it is found by is never taken by another literal.
- The register machine reserves its register stack from the system instead of allocating it. A page of it is memory
  only once a call reaches it, and a render uses a few hundred of its quarter million registers: the 10.5 MB it
  allocated untouched no longer count against `--max-memory`. A thread gives its stack back when it ends; before,
  it was never freed. Where the system cannot reserve memory, the stack is allocated as before.
- `Intl.Locale.prototype.maximize` and the locale canonicalisation that uses it find a language in the packed
  likely-subtags table by halving its sorted text, instead of building a map of its 7,000 lines on first use. That
  map stayed for the life of the process: a server whose app calls it holds about 1 MB less.
- A shape takes 48 bytes, not 72. A shape that leads to one other holds it in place, and a list or map is boxed
  only for a shape that leads to several.
- A long-lived world seals what its first render left reachable: module values, kept values, their scopes and
  strings. A sealed value is no longer counted, so later renders take and let go of it without writing its memory.
  This is the first step toward a program image that processes share read-only. A sealed value is never freed;
  the collector still empties one nothing reaches. Objects and scopes keep their owner counts in 8 bytes, not 16.
- The register machine keeps each property name's read cache in a box of its own. Before, every constant of every
  function was the size of that cache: 96 bytes instead of 32. A large app's server holds about 1 MB less, and a
  small one about 0.3 MB less.
- An object takes 88 bytes, not 112. A regular expression's state and a proxy's target and handler are kept in a
  box, as are the keys of an object whose keys are its own; these are rare. The flags that mark an object frozen,
  sealed or inheriting nothing share a word with its place in the heap.
- A server gives back the memory a render no longer holds: after a collection, the whole pages of its small-block
  region that only free blocks cover go back to the system, and new blocks are cut from them again. A translated
  app's server no longer stays at the most its first render held.
- `fetch` over https: the server's certificate chain and name are checked against the system's trusted certificates
  (rustls); `--fetch-ca <file.pem>` adds a private authority.
- A class made the ES5 way (a function whose prototype inherits `React.Component`, calling `Component.call(this, props,
  context)`) renders as a class component, as React decides it; `Date.parse` reads `MM/DD/YYYY` (and with a time) as
  UTC, the local zone here; the 404 of a `*` route is found in a nested `<Routes>` too.

- `lyite serve <app>`, `lyite dev <app>` and `lyite build <app>` serve an ordinary Vite + React app: the app's own
  routes (`BrowserRouter` at the request's URL), its own `index.html` with the page written into it, the files of its
  Vite build, and hydration with no change to the app. `examples/notes` is one; see `docs/react-apps.md`.
- `lyite-compile compare` renders an app's pages with its own React and with a running `lyite serve`, and says whether
  the HTML is identical, the time per render and the memory of each.

- React apps: data routers (`createBrowserRouter`, loaders, lazy routes) render on the server; `fetch` on the server
  with `--fetch-base`, `--fetch-allow`, `--fetch-timeout` (http only, refused unless allowed); the status of a page
  (404 for a `*` route, a loader's response, redirects); `<title>`/`<meta>`/`<link>` moved into `<head>`; a Vite
  `base` other than `/`; `useId` ids in the format of the app's React (19.0, 19.1, 19.2 and later); `setTimeout`
  while a render awaits; `lyite build --allow-problems`. `Math.random` works wherever it is called, at a module's top
  level and while a page renders (xorshift128+ as in V8, seeded at random per process), and a module whose top level
  failed runs again on the next render.
- A data pattern that needs the backtracking engine but is short and has no repeated group (a router's route
  matcher) is accepted.
- The translator is ported from TypeScript to Rust, so that `lyite build` needs no Node: the parser (oxc, MIT,
  pinned) reads TypeScript, TSX and JavaScript, and the translation of a build file writes `program.json` and
  `program.data` byte for byte as the TypeScript translator did, in about a third of the time and a sixth to a
  third of the memory.

## 0.3.0 · 9 December 2026

- Functions run on the register machine by default: their own names live in registers instead of a scope made for
  each call, and each property read keeps what it found last. A component library's page renders about 7% faster.
  `LYITE_VM=0` turns it off and runs every function as compiled closures, as before.
- A string is one pointer to text that carries its hash, so every value takes two words instead of three, and a
  property lookup compares kept hashes and a per-shape summary of them instead of text: most lookups of a key an
  object does not have, along a whole prototype chain, are answered without reading a key. A component library's
  style code (dynamic `in` checks, `for…in`, merges) runs about 6% fewer instructions, and a small site uses less
  memory.
- Key hashes are seeded at random once per process, so keys taken from request data cannot be chosen to fall on
  the same slots of an object's index. Nothing is ordered by hash, so output is the same under any seed.
- `Intl.DateTimeFormat`, `Intl.PluralRules`, `Intl.RelativeTimeFormat` and `Intl.ListFormat` write what Node 22
  with ICU 78.3 and CLDR 48 writes, in every locale and time zone it knows, and `toLocaleString`,
  `toLocaleDateString` and `toLocaleTimeString` on a date go through the same formatter. Each is checked against
  the answers Node gives to hundreds of thousands of calls. `Intl.NumberFormat` takes every rounding mode and
  increment. A calendar other than Gregorian and the locale's own stops the render with its name.
- The resolved state of an `Intl` object is kept where script cannot read or overwrite it.
- A server that renders templates keeps the values stored with `PUT /shared/<name>` in a fraction of the memory and
  within a limit: each is kept as one list per object, with equal keys and short strings shared across values, and a
  template reads it where it is instead of a copy made for every render. At most 32 values and `--max-shared-bytes`
  (8 MiB) of JSON text are kept, the value used longest ago forgotten first (a client that names it gets 409 and
  stores it again). A dictionary stored in thirty versions held 154 MB and now holds under 15 MB.
- A program loaded from its file keeps a function's body in the file until the function is first called: a page
  reads and lays out only the functions it runs.

- A JavaScript built-in the runtime does not implement is named when the app is translated, with its file and
  line (`src/price.tsx:5 Intl.NumberFormat is not implemented in lyite`), and fails the build like any code that
  cannot be translated. Globals, their static members, constructors in a namespace and the methods of their
  instances are checked, by what TypeScript resolves a member to, so a method of the same name on a class of the
  app is not named. What the runtime has is in `compiler/src/builtins.json`, written from the runtime's own answer
  (`lyite builtins`, `node compiler/src/cli.ts builtins`) and checked by its tests.
- A call that reaches a member a built-in value does not have stops the render naming it
  (`String.prototype.isWellFormed is not implemented in lyite`) instead of a `TypeError` the app could catch and
  render a fallback for.
- Server rendering matches React 19 where its own server tests and real libraries found a difference: a state
  update during render renders the component again until it settles; React is one complete object however it is
  reached (`React.version`, `{ ...React }`, a CommonJS `require('react')` in a bundle); `<select multiple>` with
  an array value; custom elements' attributes; an empty `href` or `data`; the text of `<script>` and `<style>`;
  children given as an iterable object; `cloneElement` of any object. `structuredClone`, `Request` and `Headers`
  are there for code that renders on a server, and so are the UTC setters of `Date`; a date used as a number is
  its time.
- Generators run: `function*`, generator methods, `yield` anywhere an expression can stand, `yield*`, and
  `return()`/`throw()` with the body's `finally` blocks. Each body runs on a small stack of its own that it stops
  and continues on, so code that makes no generator pays nothing for them. `async` generators and `for await`
  run too, an `await` in their body letting the caller carry on as JavaScript does. A generator kept for a later
  render, stopped part way, is collected around like any other value: what its stopped body holds (the block
  it is in, a `for...of`'s iterator, the operands an expression had worked out before its `yield`) is kept
  where the collector reaches it, so one that never finishes does not keep a world from freeing its cycles.
- A generator dropped part way (`const it = gen(); it.next()` on every render, never finished) is unwound
  before the next render or collection: its stopped body is continued once with a signal no `catch` takes,
  every frame gives up what it holds, and its stack goes back to be used again. No `finally` of it runs, as
  a generator nobody continues never runs one. A world that ends does the same for the ones it still holds.
- `for...of`, array destructuring and spread read an iterator one value at a time and close it when they leave
  early, so an endless generator can be looped over until a `break`. A rest element may be a pattern
  (`[a, ...[b, c]]`) or a property (`[...o.list] = xs`).
- The `Iterator` global: `Iterator.from`, `Iterator.concat` and the helpers (`map`, `filter`, `take`, `drop`,
  `flatMap`, `reduce`, `toArray`, `forEach`, `some`, `every`, `find`), and `EvalError`, `URIError` and
  `AggregateError` reachable by name.
- `values()`, `keys()`, `entries()` and `[Symbol.iterator]()` of an array, a map, a set or a string answer an
  iterator object with `next`, inheriting from its own `%ArrayIteratorPrototype%` (and the map's, set's and
  string's) above `Iterator.prototype`, as JavaScript's do, instead of an array.

## 0.2.0 · 7 December 2026

- Translated apps: React components in TypeScript, the helpers and classes they call and the libraries they
  import are translated into a program Rust runs with JavaScript's rules, so any data renders with no
  JavaScript engine on the server. `node compiler/src/cli.ts build`, `lyite logic`.
- Serve a translated app over HTTP: `lyite serve --program`, `POST /logic/<entry>`.
- Translate what a bundler built, not only the source.
- Translate an app against a prelude: shared code is translated once, and the rest of the app in a fraction of
  the time and memory.
- A loaded program takes a third of the memory; large data the app imports is read only when a render first
  uses it.
- More of what style libraries bundle translates: module variables that destructure a value, `var` that
  belongs to its whole function, names read before the line that declares them, setters in object literals,
  function expressions that call themselves by name, `String.raw` templates, and a package's ES module build
  picked over a CommonJS wrapper.
- A library's modules run their top-level code at start, as when they are imported. `useId` numbers ids by the
  component's place in the tree, as React's server renderer does. `Function('return this')`, function `length`,
  `Math.imul`, `Object.getOwnPropertyDescriptors`, classes that extend `Error`, and `ReferenceError`.
- A built-in method read from a value and called with `call`, `apply` or `bind` uses the `this` it is given, as
  compiled object rest does with `{}.hasOwnProperty.call`. `toLocaleString` writes numbers in Bulgarian as well as
  English and takes `minimumFractionDigits` and `maximumFractionDigits`; `toFixed` keeps the sign of a negative
  number that rounds to zero.
- Dates written for a locale: `toLocaleDateString`, `toLocaleTimeString` and `toLocaleString` in Bulgarian and
  English, with the fields and styles pages use. Errors keep their type: `constructor`, `instanceof` between error
  types, and a class that extends one is written as one. Built-in functions have a `name`.
- `WeakMap` and `WeakSet` hold their keys weakly in a long-lived world: an entry goes once its key is unreachable.
- A class with a static block, or whose static field hands the class to a call (`static registered =
  Registry.provide(Self)`), is made when its module runs, even when nothing else names it. A generator is named as a problem instead of
  stopping the translation.
- A loop that reads a long string by index (`charCodeAt(i)`, `slice`, `length`) no longer converts the whole
  string at each step: a page whose style library parses its CSS this way renders about four times faster.
- Faster renders of pages styled with emotion: `@emotion/hash` runs natively with the library's
  results, built-in methods are found through an index, a variable or primitive is read without the frame other
  expressions need, and the collector runs after the server has answered. A page styled this way renders in half
  the time.
- Operators carry a code read with the program, so arithmetic and comparisons do not compare their text.
- A Proxy answers `in`, `Reflect.has`, `hasOwnProperty`, `getOwnPropertyDescriptor` and `JSON.stringify`
  through its traps, as in JS: a dictionary a bundler reads lazily through a Proxy is found and serialised.
- `Intl.getCanonicalLocales`, `Intl.DisplayNames` for language names in English, and `Intl.Locale` with
  `maximize()`, answering as ICU does from Unicode CLDR 48: three-letter language codes such as `fil` are known,
  and the likely script of a language (`ar` → Arab, `zh-TW` → Hant) is found.
- `Intl.NumberFormat` and `Number.prototype.toLocaleString` write numbers, percents, prices and compact numbers
  as ICU 78 with CLDR 48 does, in every locale it knows: currency symbols, codes and names, accounting, grouping,
  sign display, digit and rounding options, `format`, `formatToParts`, `resolvedOptions` and
  `supportedLocalesOf`. Units, scientific notation and other rounding modes stop the render with a clear error.
- A function body is made ready to run the first time it is called: each statement and expression becomes a
  small closure, so the tree is not walked again on every call. Calls write plain parameters straight into their
  slots and reuse a finished call's scope; objects built the same way share one shape, property names are
  interned, and property reads and method lookups remember where they found the key. A large styled page renders
  about 20% faster.
- A translated app's large, rarely changing arguments (a dictionary of translations, a configuration) are kept
  in the program with `PUT /shared/<name>` and placed by name with `"shared"`, so a render does not send and read
  them again.
- A component library that caches a theme per theme object kept every render's theme, so a server grew without
  bound.

## 0.1.0 · 6 December 2026

The first version on crates.io.

- One name, like Next.js: `cargo add lyite`, `use lyite::Renderer` and the `lyite` command.
- Compiled pages: React pages compiled at publish time and served by Rust, with no templates.
  `lyite serve --pages`, `lyite page`, `page-parity`, `page-bench`, and a publisher that refuses a page whose
  HTML differs from React's.
- Templates that write the same HTML as React's `renderToString`: React rules for attributes, styles, text and
  form elements, kept as tests rendered with React 19.
- `lyite render`, `parity` and `bench`.
- `lyite serve`: `POST /render`, `GET /health`, and `PUT /shared/<name>` to keep large values between renders.
- Server limits: request deadlines, body size, connection count; `--socket-mode` so a server run as one user can
  be called by another.
- `javascript:` URLs blocked the way React blocks them.
- Template directories mounted under a name prefix.
- A report of what a render used: templates and tracked reads.
- A missing template answers 404 at any include depth, and an error reports its whole chain.
- JavaScript `split`/`replace`, a per-render `once`, and `fallback(reason)` for a case templates leave to another
  renderer.
- `{% raw %}` blocks kept byte for byte.
