//! The translator's reading of a file: its language, its line numbers, and which programs are refused as not
//! valid JavaScript. The programs are the ones the TypeScript translator's conformance test uses.

use lyite::translator::source::{is_declaration_file, parse, Language, LineIndex};
use oxc_allocator::Allocator;
use std::path::Path;

fn errors(file: &str, text: &str) -> Vec<(u32, String)> {
    let allocator = Allocator::default();
    let parsed = parse(&allocator, Path::new(file), text);
    parsed
        .errors
        .iter()
        .map(|e| (parsed.lines.line(e.at), e.message.clone()))
        .collect()
}

#[test]
fn a_language_is_told_by_the_extension() {
    for (name, language) in [
        ("a.ts", Language::TypeScript),
        ("a.mts", Language::TypeScript),
        ("a.cts", Language::TypeScript),
        ("a.tsx", Language::Tsx),
        ("a.js", Language::JavaScript),
        ("a.mjs", Language::JavaScript),
        ("a.cjs", Language::JavaScript),
        ("a.jsx", Language::JavaScript),
        ("a.json", Language::Json),
        ("a.css", Language::Asset),
        ("a", Language::Asset),
    ] {
        assert_eq!(Language::of(Path::new(name)), language, "{name}");
    }
    assert!(Language::of(Path::new("a.tsx")).is_code());
    assert!(!Language::of(Path::new("a.json")).is_code());
    assert!(is_declaration_file(Path::new("x.d.ts")));
    assert!(is_declaration_file(Path::new("x.d.cts")));
    assert!(!is_declaration_file(Path::new("x.ts")));
}

#[test]
fn lines_count_every_break_javascript_has() {
    let index = LineIndex::new("a\nb\r\nc\rd\u{2028}e\u{2029}f");
    let at = |s: &str, needle: &str| s.find(needle).unwrap() as u32;
    let text = "a\nb\r\nc\rd\u{2028}e\u{2029}f";
    let lines: Vec<u32> = ["a", "b", "c", "d", "e", "f"]
        .iter()
        .map(|n| index.line(at(text, n)))
        .collect();
    assert_eq!(lines, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn typescript_and_jsx_parse_and_a_type_error_is_not_an_error() {
    assert!(errors(
        "a.tsx",
        "type P = { n: number }; export const A = ({ n }: P) => <b>{n as number}</b>;"
    )
    .is_empty());
    assert!(errors(
        "a.ts",
        "const n: number = 'not a number' as unknown as string; export function page() { return String(n).length; }"
    )
    .is_empty());
    // A `.js` file may hold JSX, as TypeScript reads it with `allowJs`.
    assert!(errors("a.js", "export const A = () => <i>x</i>;").is_empty());
    assert!(errors("a.cjs", "module.exports = function () { return 1; };").is_empty());
    assert!(errors(
        "a.ts",
        "class C { constructor(private readonly x: number, public y = 1) {} @dec() m(): void {} }"
    )
    .is_empty());
}

#[test]
fn a_program_that_is_not_valid_javascript_is_refused() {
    for (file, text) in [
        ("redeclared.mjs", "let a = 1; let a = 2; export const page = () => a;"),
        ("syntax.mjs", "export const page = () => { var = 1; };"),
        ("break.mjs", "export const page = () => { break; };"),
        ("cover-initializer.mjs", "export const page = () => ({ a = 1 });"),
        ("label.mjs", "export const page = () => { a: a: 1; };"),
        ("mixed-nullish.mjs", "export const page = (a, b, c) => a || b ?? c;"),
        (
            "static-await.mjs",
            "class C { static { function await() {} } } export const page = () => C;",
        ),
        (
            "heritage-private.mjs",
            "class C extends class { x = this.#f; } { #f; } export const page = () => C;",
        ),
        (
            "async-await-name.mjs",
            "export const page = async function () { var await; };",
        ),
    ] {
        let found = errors(file, text);
        assert!(!found.is_empty(), "{file} is refused");
        assert_eq!(found[0].0, 1, "{file}: {found:?}");
    }
}

#[test]
fn valid_programs_the_typescript_checker_objects_to_are_accepted() {
    // A static method named `constructor` that is a generator or an accessor, `await` naming a function inside
    // a static block, a labelled `var`, and a private method read from a static method of its class.
    let text = [
        "class A { static *constructor() {} static get constructor() { return 1; } }",
        "class B { static { (function await(await) {}); (() => { function await() {} }); } }",
        "L: var labelled = 1;",
        "class D { static async constructor() {} }",
        "class C { #f() { return 42; } static g(o) { return o.#f(); } }",
        "export function page() { return [typeof A, typeof B, C.g(new C())].join(); }",
    ]
    .join("\n");
    assert_eq!(errors("app.mjs", &text), vec![]);
}

#[test]
fn the_error_is_on_the_line_it_is_written() {
    let found = errors(
        "a.mjs",
        "export const a = 1;\nexport const b = 2;\nlet c = 1;\nlet c = 2;\n",
    );
    // Pointed at where the first of the two is declared.
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, 3);
}

#[test]
fn a_js_file_with_type_annotations_is_read_as_typescript_reads_it() {
    // A library may ship Flow-typed sources; TypeScript reads annotations in `.js` without complaint.
    assert_eq!(
        errors(
            "a.js",
            "// @flow\nexport default function memoize(fn: string, n?: number) { return fn; }"
        ),
        vec![]
    );
    // Code that is not valid either way is still refused.
    assert!(!errors("a.js", "// @flow\nexport const a = ;").is_empty());
}
