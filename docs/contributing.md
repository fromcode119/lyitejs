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

## Change the documentation

The pages of the documentation are the files in `docs/`, and the changelog is `CHANGELOG.md`. A pull request that changes what lyite.js does changes them in the same pull request.

## Report a difference

A page where lyite.js and React disagree is a bug. [Open an issue](https://github.com/fromcode119/lyitejs/issues/new) with the component, the data, React's output and what lyite.js wrote.
