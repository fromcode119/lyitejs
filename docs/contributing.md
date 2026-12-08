---
path: /docs/contributing
description: Build lyite.js, run its checks, and add a React rule.
---

# Contributing

lyite.js is MIT or Apache-2.0, at your option. Every React rule it follows is a test you can read and run.

## Build and test

Every pull request runs the same checks:

```terminal
$ cargo fmt --check
$ cargo clippy --all-targets --locked -- -D warnings
$ cargo test --locked
$ cargo build --release --locked
```

## Add a React rule

- Render the case with React 19 `renderToString` and keep its exact output.
- Add the props and children to `tests/fixtures/react-rules`, and React's output beside them.
- Run `cargo test`: the case fails until lyite.js writes the same bytes.

## Measure JavaScript conformance

`compiler/src/test262.ts` runs the official ECMAScript suite, [Test262](https://github.com/tc39/test262), through the compiler and `lyite logic`, one process per test. [Conformance](conformance.md) is its last report: the pass rate per area and every failing test, grouped by cause. Rebuild it after a change to the executor or the translator:

```terminal
$ git clone --depth 1 https://github.com/tc39/test262 /tmp/test262
$ node compiler/src/test262.ts run /tmp/test262 --out /tmp/t262 [--only built-ins/String,language/statements/class]
$ node compiler/src/test262.ts report /tmp/t262/results.jsonl /tmp/test262 docs/conformance.md
```

## Change the documentation

The pages of the documentation are the files in `docs/`, and the changelog is `CHANGELOG.md`. A pull request that changes what lyite.js does changes them in the same pull request.

## Report a difference

A page where lyite.js and React disagree is a bug. [Open an issue](https://github.com/fromcode119/lyitejs/issues/new) with the component, the data, React's output and what lyite.js wrote.
