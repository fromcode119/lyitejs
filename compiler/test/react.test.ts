// React's own behaviour on the server, translated and run by the Rust executor, compared byte for byte with React's
// `renderToString`: the cases where React's server tests and real libraries found the two apart.
// Needs the release binary: `cargo build --release` (or LYITE_BIN pointing at one).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

process.env.NODE_ENV = 'production';
const here = import.meta.dirname;
const LYITE = process.env.LYITE_BIN ?? path.join(here, '..', '..', 'target', 'release', 'lyite');
const cli = path.join(here, '..', 'src', 'cli.ts');

/** Translates `source` (an ES module exporting `page(arg)`) and checks lyite renders what React renders for each argument. */
const rendersAsReact = (name: string, source: string[], args: unknown[] = [0]) => rendersAs(name, source, null, args);

/** As [rendersAsReact], against `fixed` HTML instead of React's when it is given. */
async function rendersAs(name: string, source: string[], fixed: string | null, args: unknown[] = [0]): Promise<void> {
  const dir = fs.mkdtempSync(path.join(here, `.react-${name}-`));
  try {
    fs.writeFileSync(path.join(dir, 'app.mjs'), source.join('\n'));
    fs.writeFileSync(path.join(dir, 'tsconfig.json'), JSON.stringify({ compilerOptions: { allowJs: true, module: 'esnext', moduleResolution: 'bundler', target: 'es2022' }, include: ['*.mjs'] }));
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ tsconfig: 'tsconfig.json', entries: [{ file: 'app.mjs', export: 'page' }], out: 'out/program.json' }));
    const log = execFileSync(process.execPath, [cli, 'build', path.join(dir, 'build.json')], { encoding: 'utf8' });
    assert.doesNotMatch(log, /could not be translated/, log);
    const { renderToString } = await import('react-dom/server');
    const { page } = await import(pathToFileURL(path.join(dir, 'app.mjs')).href);
    for (const arg of args) {
      const expected = fixed ?? renderToString(page(arg));
      fs.writeFileSync(path.join(dir, 'expected.html'), expected);
      fs.writeFileSync(path.join(dir, 'call.json'), JSON.stringify({ args: [arg], env: {}, now: 0 }));
      const out = execFileSync(LYITE, ['logic', path.join(dir, 'out', 'program.json'), 'page', path.join(dir, 'call.json'), path.join(dir, 'expected.html')], { encoding: 'utf8' });
      assert.match(out, /^identical/, `${out}\nReact: ${expected}`);
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

test('React is one complete object however it is reached: its version, a spread of it, and a copy of its own names', () =>
  rendersAsReact('namespace', [
    "import { jsx, jsxs } from 'react/jsx-runtime';",
    "import * as React from 'react';",
    "import ReactDefault, { version } from 'react';",
    // MUI's `useId`: a copy of the namespace, so a bundler does not see the import.
    'const safeReact = { ...React };',
    // What a bundler does for a CommonJS `require("react")`: each own name of the module, read through a getter.
    'const required = {};',
    'for (const key of Object.getOwnPropertyNames(React)) if (key !== "default") Object.defineProperty(required, key, { get: () => React[key], enumerable: true });',
    'const Forwarded = required.forwardRef((props, ref) => jsx("b", { children: props.label }));',
    'function Hooks() {',
    '  const id = safeReact.useId ? safeReact.useId() : "none";',
    '  const ref = required.useRef(7);',
    '  const [n] = required.useState(2);',
    '  const snapshot = required.useSyncExternalStore(() => () => {}, () => "client", () => "server");',
    '  return jsxs("p", { id, children: [ref.current, n, snapshot] });',
    '}',
    'export function page() {',
    "  const info = [React.version.split('.')[0], version === ReactDefault.version, typeof safeReact.createElement, typeof required.Children.map, 'useState' in safeReact].join(',');",
    '  return jsxs("main", { children: [info, jsx(Hooks, {}), jsx(Forwarded, { label: "f" }), required.createElement(required.Fragment, null, "x")] });',
    '}',
  ]));

test('a state update during render renders the component again until it settles, keeping its hooks', () =>
  rendersAsReact('render-phase-update', [
    "import { jsx, jsxs } from 'react/jsx-runtime';",
    "import { useState, useReducer, useMemo, useRef, useId, useCallback } from 'react';",
    'function Counter() {',
    '  const [count, setCount] = useState(0);',
    '  if (count < 12) { setCount((c) => c + 1); setCount((c) => c + 1); setCount((c) => c + 1); }',
    '  return jsxs("span", { children: ["Count: ", count] });',
    '}',
    'function reducerA(s, a) { return a === "inc" ? s + 1 : s; }',
    'function reducerB(s, a) { return a === "inc" ? s + 10 : s; }',
    // The reducer used is the one the render passes, not the one at the time of the dispatch.
    'function Swapping() {',
    '  const [reducer, setReducer] = useState(() => reducerA);',
    '  const [count, dispatch] = useReducer(reducer, 0);',
    '  if (count < 20) { dispatch("inc"); setReducer(() => (reducer === reducerA ? reducerB : reducerA)); }',
    '  return jsx("i", { children: count });',
    '}',
    // A memoised value is computed again only when its dependencies change; a ref is the same object each time.
    'function Memo({ text: initial }) {',
    '  const [text, setText] = useState(initial);',
    '  const [count, setCount] = useState(0);',
    '  const calls = useRef(0);',
    '  const renders = useRef(0);',
    '  renders.current++;',
    '  const upper = useMemo(() => { calls.current++; return text.toUpperCase(); }, [text]);',
    '  const cb = useCallback(() => text, [text]);',
    '  const id = useId();',
    '  if (count < 3) setCount(count + 1);',
    '  if (text === "hello" && count === 2) setText("hello, world.");',
    '  return jsx("b", { id, children: [upper, calls.current, renders.current, cb()].join("|") });',
    '}',
    // A setter of another component, called while this one renders, changes nothing.
    'function Child({ set }) { set(99); return "child"; }',
    'function Parent() { const [v, set] = useState(1); return jsxs("u", { children: [v, jsx(Child, { set })] }); }',
    'export function page() {',
    '  return jsxs("div", { children: [jsx(Counter, {}), jsx(Swapping, {}), jsx(Memo, { text: "hello" }), jsx(Parent, {})] });',
    '}',
  ]));

test('a select with an array value marks every option it lists', () =>
  rendersAsReact('select-multiple', [
    "import { jsx, jsxs } from 'react/jsx-runtime';",
    'const options = () => ["a", "b", "c", 1].map((v) => jsx("option", { value: v, children: String(v).toUpperCase() }, v));',
    'export function page() {',
    '  return jsxs("form", { children: [',
    '    jsx("select", { multiple: true, defaultValue: ["a", "c"], children: options() }),',
    '    jsx("select", { multiple: true, value: ["b", "1"], onChange: () => {}, children: options() }),',
    '    jsx("select", { value: "c", onChange: () => {}, children: options() }),',
    '    jsx("select", { multiple: true, defaultValue: [], children: options() }),',
    '  ] });',
    '}',
  ]));

test('a custom element keeps its props as written', () =>
  rendersAsReact('custom-element', [
    "import { jsx, jsxs } from 'react/jsx-runtime';",
    'export function page() {',
    '  return jsxs("div", { children: [',
    '    jsx("custom-element", { htmlFor: "t", onunknown: "bar", foo: true, off: false, className: "c", style: { marginTop: 2 }, data: { a: 1 }, list: [1], fn: () => 1, n: 3, children: "x" }),',
    '    jsx("svg", { children: jsx("font-face", { accentHeight: 10 }) }),',
    '  ] });',
    '}',
  ]));

test('the text of a script and a style is written unescaped, with only a closing tag in it escaped', () =>
  rendersAsReact('raw-text', [
    "import { jsx, jsxs } from 'react/jsx-runtime';",
    'export function page() {',
    '  return jsxs("div", { children: [',
    '    jsx("style", { children: ".a > .b { color: red } </style><STYLE>" }),',
    '    jsx("style", { children: ["only & one"] }),',
    '    jsx("style", { children: ["two", "parts"] }),',
    '    jsx("style", { children: 5 }),',
    '    jsx("script", { children: "if (a < b && c > d) x(\'</script><Script>\');" }),',
    '    jsx("script", { children: ["not", "text"] }),',
    // React matches tag names as written: in another case they are ordinary elements, their text escaped.
    '    jsx("STYLE", { children: "a > b </style><img src=x>" }),',
    '    jsx("Script", { children: "a < b </script><img src=x>" }),',
    '    jsx("SVG", { children: jsx("title", { children: "t" }) }),',
    '    jsx("IMG", { src: "/a.png" }),',
    '  ] });',
    '}',
  ]));

// Inside SVG or MathML a browser parses a script's or a style's text as markup. React writes it raw there as in HTML,
// so text holding a tag places that element in the page; lyite escapes it there as any text, which the browser
// reads as the same characters. The reference is React's own output with only that text escaped.
test('inside svg and math, the text of a script or a style is escaped, so it cannot add an element', async () => {
  const text = 'a > b </style><img src=x onerror=alert(1)> </script><img src=y onerror=alert(2)>';
  const escaped = text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#x27;');
  // A browser lowercases a tag name, so `<SVG>` and `<Math>` start foreign content too, though React treats them as
  // any element.
  const parts = ['svg', 'math', 'SVG', 'Math', 'MATH'].flatMap((root) => ['style', 'script'].map((tag) => [root, tag]));
  const { renderToString } = await import('react-dom/server');
  const { createElement: h } = await import('react');
  const expected = parts.map(([root, tag]) => {
    const react = renderToString(h(root, null, h(tag, null, text)));
    const prefix = `<${root}><${tag}>`;
    assert.ok(react.startsWith(prefix), react);
    return `${prefix}${escaped}</${tag}></${root}>`;
  }).join('');
  assert.doesNotMatch(expected, /<img/);
  await rendersAs('foreign-raw-text', [
    "import { jsx } from 'react/jsx-runtime';",
    `const text = ${JSON.stringify(text)};`,
    `const parts = ${JSON.stringify(parts)};`,
    'export function page() { return parts.map(([root, tag], i) => jsx(root, { children: jsx(tag, { children: text }) }, i)); }',
  ], expected);
});

test('an empty URL: a link keeps it, an object and an image drop it', () =>
  rendersAsReact('empty-url', [
    "import { jsx, jsxs } from 'react/jsx-runtime';",
    'export function page() {',
    '  return jsxs("div", { children: [jsx("a", { href: "" }), jsx("object", { data: "" }), jsx("object", { data: "x.svg" }), jsx("img", { src: "" }), jsx("a", { href: "/x" })] });',
    '}',
  ]));

test('children an iterable object yields, by Symbol.iterator or the older "@@iterator"', () =>
  rendersAsReact('iterable-children', [
    "import { jsx, jsxs } from 'react/jsx-runtime';",
    "import { Children } from 'react';",
    'const legacy = { "@@iterator": function () { let i = 0; return { next: () => (i++ < 3 ? { value: jsx("b", { children: i }, i), done: false } : { value: undefined, done: true }) }; } };',
    'const modern = { [Symbol.iterator]() { const items = ["a", jsx("i", { children: "b" }, "b")]; let i = 0; return { next: () => (i < items.length ? { value: items[i++], done: false } : { value: undefined, done: true }) }; } };',
    'export function page() {',
    'const generated = { *[Symbol.iterator]() { yield "x"; yield jsx("u", { children: "y" }, "y"); } };',
    'function* items() { yield 1; yield jsx("s", { children: 2 }, "s"); }',
    '  return jsxs("div", { children: [jsx("p", { children: legacy }), jsx("p", { children: modern }), jsx("p", { children: generated }), jsx("p", { children: items() }), Children.count(legacy), Children.toArray(legacy).length, Children.count(items())] });',
    '}',
  ]));

test('a BigInt renders as its digits: as text, an attribute and a form value', () =>
  rendersAsReact('bigint', [
    "import { jsx, jsxs } from 'react/jsx-runtime';",
    'export function page() {',
    '  return jsxs("form", { "data-n": 7n, children: [42n, " ", -3n, jsx("input", { value: 5n, readOnly: true }), jsx("textarea", { defaultValue: 9n }),',
    '    jsx("select", { defaultValue: 2n, children: [jsx("option", { value: "1", children: "a" }, 1), jsx("option", { value: "2", children: "b" }, 2), jsx("option", { children: 3n }, 3)] }), jsx("title", { children: 11n })] });',
    '}',
  ]));

test('cloneElement clones any object, as react-i18next clones its placeholders', () =>
  rendersAsReact('clone-plain', [
    "import { jsx } from 'react/jsx-runtime';",
    "import { cloneElement } from 'react';",
    'export function page() {',
    '  const c = cloneElement({ dummy: true, props: { title: "t" } }, { key: 1, lang: "en" }, "inner");',
    '  return jsx("p", { title: c.props.title, lang: c.props.lang, children: [c.key, c.props.children].join("|") });',
    '}',
  ]));

test('structuredClone copies data as the HTML standard says, and a Request is what a router handler is given', () =>
  rendersAsReact('host-globals', [
    "import { jsx } from 'react/jsx-runtime';",
    'class Point { constructor() { this.x = 1; } get y() { return 2; } }',
    'export function page() {',
    '  const shared = { s: 1 };',
    '  const src = { a: [1, "two", null, undefined, true], shared, again: shared, map: new Map([["k", { v: 1 }]]), set: new Set([1, 2]), date: new Date(86400000), re: /a+/gi, point: new Point(), err: new RangeError("bad") };',
    '  src.self = src;',
    '  const c = structuredClone(src);',
    '  const out = [c !== src, c.self === c, c.again === c.shared, c.shared !== shared, JSON.stringify(c.a), c.map.get("k").v, c.map.get("k") !== src.map.get("k"), [...c.set].join(), c.date.getTime(), c.date !== src.date, String(c.re), c.point instanceof Point, JSON.stringify(c.point), c.err instanceof RangeError, c.err.message, Object.keys(c).join()];',
    '  for (const bad of [() => 1, Symbol("s"), { f() {} }]) { try { structuredClone(bad); out.push("cloned"); } catch (e) { out.push(e.name); } }',
    '  out.push(structuredClone(5), structuredClone("s"), structuredClone(null));',
    '  const r = new Request("http://example.com/a/../b?q=1#h", { method: "post", headers: { "X-One": "1" } });',
    '  const g = new Request(r, { method: "get" });',
    '  out.push(r.url, r.method, r.headers.get("x-one"), r.headers.has("X-ONE"), r.headers.get("nope"), r.signal.aborted, g.method, g.url, g.headers.get("x-one"), r instanceof Request, typeof Response, ({}) instanceof Response);',
    '  r.headers.append("x-one", "2"); r.headers.set("b", "3"); const seen = []; r.headers.forEach((v, k) => seen.push(k + "=" + v)); out.push(seen.join("&"));',
    '  return jsx("pre", { children: out.join("\\n") });',
    '}',
  ]));

// Only the UTC forms: the local ones follow the time zone of the Node process that renders the reference.
test('Date: the UTC getters and setters, with their optional arguments and on an invalid date, and a date as a number', () =>
  rendersAsReact('date-utc', [
    "import { jsx } from 'react/jsx-runtime';",
    'export function page() {',
    '  const out = [];',
    '  const d = new Date(Date.UTC(2026, 2, 14, 12, 30, 45, 678));',
    '  out.push(d.getUTCMilliseconds(), d.getUTCSeconds(), d.getUTCMinutes(), d.getUTCHours(), +d, d - 1, new Date(d).getTime(), Number(d));',
    '  const steps = [(x) => x.setUTCFullYear(2027), (x) => x.setUTCFullYear(2020, 1, 29), (x) => x.setUTCMonth(13), (x) => x.setUTCMonth(0, 31), (x) => x.setUTCDate(0),',
    '    (x) => x.setUTCHours(25), (x) => x.setUTCHours(1, 2, 3, 4), (x) => x.setUTCMinutes(61, 1), (x) => x.setUTCSeconds(-1, 500), (x) => x.setUTCMilliseconds(1500.9),',
    '    (x) => x.setUTCFullYear(2001, 0), (x) => x.setUTCMinutes(5, 6, 7), (x) => x.setUTCSeconds(8, 9), (x) => x.setUTCMonth(3, 2)];',
    '  for (const step of steps) { const r = step(d); out.push(r, d.toISOString()); }',
    '  const bad = new Date(NaN);',
    '  out.push(bad.setUTCMonth(1), bad.setUTCHours(1), bad.setUTCFullYear(2026), bad.toISOString());',
    '  out.push(new Date(0).setUTCFullYear(275761), new Date(0).setUTCDate(), new Date(0).getUTCMilliseconds());',
    '  return jsx("pre", { children: out.join("\\n") });',
    '}',
  ]));

test('a class made the ES5 way, with React.Component called on the instance, renders as React renders it', () =>
  rendersAsReact('es5-component', [
    "import * as React from 'react';",
    'function inherits(child, parent) { child.prototype = Object.create(parent.prototype); child.prototype.constructor = child; Object.setPrototypeOf(child, parent); }',
    'var Legacy = (function (_Component) {',
    '  inherits(Legacy, _Component);',
    '  function Legacy(props, context) {',
    '    var _this;',
    '    _this = _Component.call(this, props, context) || this;',
    '    _this.state = { n: props.start };',
    '    return _this;',
    '  }',
    '  Legacy.prototype.render = function () { return React.createElement("i", { title: this.props.label }, this.state.n); };',
    '  return Legacy;',
    '})(React.Component);',
    'export function page() { return React.createElement("div", null, React.createElement(Legacy, { label: "a", start: 3 })); }',
  ]));
