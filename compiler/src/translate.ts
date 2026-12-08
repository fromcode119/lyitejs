// Translates React components written in TypeScript into a logic program the Lyite server runs in Rust.
//
// The program keeps the components' own logic — conditions, loops, helper functions, classes — as a small tree
// that Rust evaluates with JavaScript's rules, so ANY data renders without JavaScript on the server. Everything
// reachable from the entry components is translated: their render methods, the helpers and classes they call, the
// libraries they import, followed through the TypeScript program so path aliases and packages resolve exactly as
// the app's own build resolves them. What cannot be translated is reported with its file and line.
import fs from 'node:fs';
import path from 'node:path';
import ts from 'typescript';
import { isStandardLib, ownerOf, registry } from './builtins.ts';

export type Expr = Record<string, unknown> & { k: string };
export type Stmt = Record<string, unknown> & { k: string };
export type Program = {
  version: 1;
  entries: Record<string, string>;
  globals: Record<string, { init?: Expr; fn?: Fn; cls?: Cls; var?: boolean }>;
  /** Module namespaces (`import * as m`, `import()`, `import.meta.glob`): each export and the value it stands for. */
  modules: Record<string, Record<string, Expr>>;
  /** What evaluating a module runs, in source order, the first time `import()` loads it. */
  inits: Record<string, Expr[]>;
  /** A statically imported module's top-level statements (not its declarations, which are made when first read). */
  effects: Record<string, Expr[]>;
  /** For each entry, the modules it imports statically, in the order JavaScript evaluates them: each one's
   * `effects` run once, before the entry is first called. */
  boot: Record<string, string[]>;
  problems: string[];
  /** Files a module reads beside itself (`readFileSync(new URL('./x.json', import.meta.url))`), by their path from
   * the root to the file on disk. The build ships them with the program and leaves this out of it. */
  files?: Record<string, string>;
  /** A prelude's offer to the programs built against it: each module specifier it exposes and the namespace in
   * `modules` that stands for it. */
  exposed?: Record<string, string>;
  /** The modules whose `effects` run before anything a prelude exposes is used, in evaluation order. */
  exposedBoot?: string[];
  /** The prelude this program was built against, by its path from this program's file. The server loads both. */
  link?: string;
  /** The text of each module a function or class was written in, for `Function.prototype.toString`: a function's
   * `src` is its place here and the UTF-8 byte range of its text. The build moves each text to a file of its own
   * (`{ file }`), read only when a function is turned into text. */
  sources?: (string | { file: string })[];
};

/** What a program built against a prelude takes from it: the prelude's `exposed`, `modules` and `exposedBoot`. */
type Global = Program['globals'][string];
export type Link = Required<Pick<Program, 'exposed' | 'exposedBoot'>> & Pick<Program, 'modules'>;
type Fn = { params: Param[]; body: Stmt[]; arrow?: boolean; name?: string; args?: boolean; method?: boolean; src?: Src };
/** Where a function's or class's text is: its module in `Program.sources`, and the UTF-8 byte range in it. */
type Src = [number, number, number];
type Param = { pat: Pattern; def?: Expr; rest?: boolean };
type PatternProp = { key?: string; ck?: Expr; pat: Pattern; def?: Expr };
type Pattern = { k: 'id'; n: string } | { k: 'target'; t: Expr } | { k: 'obj'; props: PatternProp[]; rest?: string; rp?: Pattern } | { k: 'arr'; items: ({ pat: Pattern; def?: Expr } | null)[]; rest?: string; rp?: Pattern };
type Cls = { src?: Src; computed?: { key: Expr; kind: 'm' | 'g' | 's'; static: boolean; f: Fn }[]; ext?: Expr; ctor?: Fn; name?: string; fields: { n: string; v?: Expr }[]; methods: Record<string, Fn>; getters: Record<string, Fn>; statics: Record<string, Fn>; staticGetters: Record<string, Fn>; staticFields: { n: string; v?: Expr; block?: Stmt[] }[]; setters?: Record<string, Fn>; staticSetters?: Record<string, Fn>; assign?: boolean; memberDecorators?: { n: string; static: boolean; desc: boolean; ds: Expr[] }[]; decorators?: Expr[] };

// A JSON module's value: its text, which the server parses only if a render reads it.
const data = (text: string): Expr => { const v = JSON.parse(text); return v !== null && typeof v === 'object' ? { k: 'lit', j: JSON.stringify(v) } : { k: 'lit', v }; };
// Library functions the server runs natively, with the same results: pure, hot in every render, and stable across the
// library's versions. Emotion hashes every style it serializes.
const INTRINSICS: Record<string, Record<string, string>> = { '@emotion/hash': { default: '@emotion/hash' } };
const REACT_MODULES = new Set(['react', 'react/jsx-runtime', 'react-dom', 'react-dom/server', 'react-dom/client']);
// Browser objects are absent on the server; `process` carries the environment the host gives the render.
const HOST = new Set(['window', 'document', 'navigator', 'location', 'localStorage', 'sessionStorage', 'history', 'process', 'self', 'requestAnimationFrame', 'cancelAnimationFrame', 'setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'queueMicrotask', 'fetch', 'performance', 'crypto', 'matchMedia', 'getComputedStyle', 'HTMLElement', 'Element', 'Node', 'Event', 'CustomEvent', 'IntersectionObserver', 'ResizeObserver', 'MutationObserver', 'structuredClone', 'atob', 'btoa', 'TextEncoder', 'TextDecoder', 'Buffer', 'require', 'module', 'exports', '__dirname', '__filename']);
/** Whether a function reads its own `arguments`: in its parameters or body, or an arrow inside it, not a nested function. */
function readsArguments(f: ts.FunctionLikeDeclaration): boolean {
  const visit = (n: ts.Node): boolean => {
    if (ts.isIdentifier(n) && n.text === 'arguments') return true;
    if (n !== f && (ts.isFunctionDeclaration(n) || ts.isFunctionExpression(n) || ts.isMethodDeclaration(n) || ts.isAccessor(n) || ts.isConstructorDeclaration(n) || ts.isClassStaticBlockDeclaration(n))) return false;
    if (ts.isPropertyAccessExpression(n)) return visit(n.expression);
    return !!ts.forEachChild(n, (c) => (visit(c) ? true : undefined));
  };
  return visit(f);
}

/**
 * The TypeScript checker's findings that are ECMAScript early errors: TypeScript's own list of the grammar and binder
 * errors it reports in plain JavaScript files (`plainJSErrors` in its program), less the four on that list that are
 * not early errors: assigning to a private method (2803) throws only when it runs, a condition that compares objects
 * by reference (2839) is a warning about valid code, a JSX element may repeat an attribute (17001; the last one
 * wins), and a decorator rule (18036) belongs to TypeScript's experimental decorators.
 */
const EARLY_ERRORS = new Set([1005, 1009, 1013, 1014, 1029, 1030, 1031, 1042, 1044, 1048, 1049, 1053, 1054, 1089, 1090, 1091, 1097, 1100, 1101, 1102, 1104, 1105, 1106, 1107, 1111, 1113, 1114, 1115, 1116, 1123, 1155, 1156, 1162, 1171, 1172, 1174, 1182, 1184, 1186, 1188, 1189, 1190, 1191, 1193, 1197, 1200, 1210, 1211, 1214, 1215, 1248, 1255, 1258, 1262, 1308, 1312, 1325, 1341, 1344, 1358, 1359, 1368, 1450, 1451, 1473, 1474, 2451, 2462, 2480, 2492, 2501, 2528, 2566, 2633, 2752, 2753, 2852, 5076, 17000, 17012, 18006, 18007, 18012, 18013, 18016, 18038, 18041]);

const NODE_BUILTINS = new Set(['fs', 'path', 'url', 'module', 'crypto', 'os', 'util', 'stream', 'events', 'http', 'https', 'zlib', 'child_process', 'worker_threads', 'buffer', 'assert', 'net', 'tls', 'vm', 'perf_hooks', 'async_hooks', 'process', 'readline', 'querystring', 'string_decoder', 'timers', 'dns']);
/** The variable a derived class's constructor holds its `this` in (the runtime names it too). */
const DERIVED_THIS = 'this%';
/** `this` read as that variable, up to the functions that have a `this` of their own. */
const thisAsVariable = <T,>(v: T): T => {
  if (Array.isArray(v)) return v.map(thisAsVariable) as T;
  if (!v || typeof v !== 'object') return v;
  const o = v as Record<string, unknown>;
  if (o.k === 'this') return { k: 'var', n: DERIVED_THIS } as T;
  if (o.k === 'class' || (Array.isArray(o.params) && Array.isArray(o.body) && !o.arrow)) return v;
  return Object.fromEntries(Object.entries(o).map(([k, x]) => [k, thisAsVariable(x)])) as T;
};
const GLOBALS = new Set(['Proxy', 'Array', 'Function', 'Object', 'String', 'Number', 'Boolean', 'Math', 'JSON', 'Date', 'RegExp', 'Map', 'Set', 'Symbol', 'Error', 'TypeError', 'RangeError', 'ReferenceError', 'SyntaxError', 'EvalError', 'URIError', 'AggregateError', 'Promise', 'Iterator', 'Reflect', 'Intl', 'URL', 'URLSearchParams', 'encodeURIComponent', 'decodeURIComponent', 'encodeURI', 'decodeURI', 'parseInt', 'parseFloat', 'isNaN', 'isFinite', 'undefined', 'NaN', 'Infinity', 'globalThis', 'console', 'WeakMap', 'WeakSet', 'BigInt']);

/**
 * `tsconfig` governs the whole program. An app made of several packages, each with its own path aliases (two
 * packages may both say `@lib/*`), lists them in `projects`: a file inside a project's directory resolves its
 * imports with that project's options, as the package's own build would.
 */
/**
 * `encode`, when given, turns each declaration into what the program holds of it as soon as it is translated (`build`
 * keeps its JSON text, written out at the end), so that the translation does not hold every declaration's tree.
 */
/**
 * `expose` makes this program a prelude: each module specifier, resolved from the file named with it, is offered
 * to programs built against it. `link` builds against a prelude: an import of a specifier it exposes takes the
 * prelude's value and is not translated again; TypeScript never opens those modules, so a small app built against
 * a large prelude is translated in a fraction of the time and memory.
 */
export function translate(options: { tsconfig: string; projects?: { dir: string; tsconfig: string }[]; root?: string; entries: { file: string; name: string; as?: string }[]; expose?: { specifier: string; from: string }[]; link?: Link; encode?: (g: Global) => unknown }): Program {
  const link = options.link;
  const linked = (spec: string | null): spec is string => spec !== null && link !== undefined && Object.hasOwn(link.exposed, spec);
  const parse = (file: string) => ts.getParsedCommandLineOfConfigFile(file, {}, { ...ts.sys, onUnRecoverableConfigFileDiagnostic: (d) => { throw new Error(ts.flattenDiagnosticMessageText(d.messageText, '\n')); } })!;
  const config = parse(options.tsconfig);
  const projects = (options.projects ?? []).map((p) => ({ dir: path.resolve(p.dir) + path.sep, config: parse(p.tsconfig) })).sort((a, b) => b.dir.length - a.dir.length);
  const optionsFor = (file: string): ts.CompilerOptions => (projects.find((p) => file.startsWith(p.dir))?.config ?? config).options;
  const exposeFiles = (options.expose ?? []).map((x) => {
    const r = ts.resolveModuleName(x.specifier, path.resolve(x.from), { ...optionsFor(path.resolve(x.from)), allowJs: true, resolveJsonModule: true }, ts.sys).resolvedModule;
    if (!r || /\.d\.[mc]?ts$/.test(r.resolvedFileName)) throw new Error(`cannot expose ${x.specifier}: it does not resolve to code from ${x.from}`);
    return { specifier: x.specifier, file: r.resolvedFileName };
  });
  const rootNames = [...new Set([...config.fileNames, ...projects.flatMap((p) => p.config.fileNames), ...options.entries.map((e) => path.resolve(e.file)), ...exposeFiles.map((x) => x.file)])];
  const host = ts.createCompilerHost({ ...config.options, noEmit: true, allowJs: true });
  // What the prelude exposes is not resolved: the prelude already holds it.
  // Nor is a library's type declaration: the library is translated from the JavaScript it ships (see
  // `libraryExport`), and its types, often megabytes of them (an icon set declares every icon), are never read.
  // React's are: its names are known by where they are declared.
  host.resolveModuleNames = (names, containingFile) => names.map((name) => {
    if (linked(name)) return undefined;
    const r = ts.resolveModuleName(name, containingFile, { ...optionsFor(containingFile), allowJs: true, resolveJsonModule: true }, ts.sys).resolvedModule;
    return r && r.isExternalLibraryImport && /\.d\.[mc]?ts$/.test(r.resolvedFileName) && !REACT_MODULES.has(name) && !/[\\/]node_modules[\\/]@types[\\/]react/.test(r.resolvedFileName) ? undefined : r;
  });
  const program = ts.createProgram({ rootNames, options: { ...config.options, noEmit: true, allowJs: true, resolveJsonModule: true }, host });
  const checkers = new Map<string, ts.TypeChecker>();
  const programs: ts.Program[] = [program];
  const chk = (n: ts.Node): ts.TypeChecker => {
    const f = n.getSourceFile().fileName;
    let c = checkers.get(f);
    if (!c) { const p = programs.find((x) => x.getSourceFile(f) === n.getSourceFile())!; c = p.getTypeChecker(); checkers.set(f, c); }
    return c;
  };
  const checker = program.getTypeChecker();
  // A library that ships only type declarations is translated from the JavaScript it actually runs: the file its
  // package.json exports for `import`, resolved for the specifier the app imported it by.
  // A library's files are read as programs of their own (`libraryFiles`, `libraryFile`), and a program is let go as
  // soon as no declaration of it waits in the queue (`drain`): an icon set's thousand files are not all held while
  // the rest of the app is translated. A file needed again is read again, on its own; with no module resolution and
  // no lib, a library file means the same read alone as read with others. What the end of the translation needs of
  // every library file (`visitLib`, `reportEarlyErrors`) is kept when it is read.
  type LibraryProgram = { p: ts.Program; files: string[]; pending: number };
  // Every library file read, in the order first read, and what `visitLib` reads off it.
  const libraryKnown = new Map<string, { module: boolean; imports: string[]; acts: boolean }>();
  const libraryLive = new Map<string, { sf: ts.SourceFile; lib: LibraryProgram }>();
  const libraryAdd = (p: ts.Program, files: string[]): void => {
    const lib: LibraryProgram = { p, files, pending: 0 };
    programs.push(p);
    for (const f of files) {
      const sf = p.getSourceFile(f)!;
      libraryLive.set(f, { sf, lib });
      if (!libraryKnown.has(f)) libraryKnown.set(f, {
        module: ts.isExternalModule(sf),
        imports: sf.statements.flatMap((st) => (ts.isImportDeclaration(st) || ts.isExportDeclaration(st)) && st.moduleSpecifier && ts.isStringLiteral(st.moduleSpecifier) ? [st.moduleSpecifier.text] : []),
        // Most library files only declare: those need no checker and no translation at the end.
        acts: sf.statements.some((st) => !(ts.isImportDeclaration(st) || ts.isExportDeclaration(st) || ts.isExportAssignment(st) || ts.isFunctionDeclaration(st) || ts.isClassDeclaration(st) || ts.isVariableStatement(st) || ts.isEmptyStatement(st) || (ts.isExpressionStatement(st) && ts.isStringLiteral(st.expression)))),
      });
    }
  };
  const libraryRelease = (lib: LibraryProgram): void => {
    for (const f of lib.files) {
      const live = libraryLive.get(f);
      if (live?.lib !== lib) continue;
      if (translatedFiles.has(f)) releasedErrors.set(f, earlyErrors(live.sf, lib.p));
      libraryLive.delete(f);
      checkers.delete(f);
    }
    programs.splice(programs.indexOf(lib.p), 1);
  };
  // The file's tree: the app's, or a library file's, read again if it was let go.
  const sourceOf = (file: string): ts.SourceFile | undefined => program.getSourceFile(file) ?? (libraryKnown.has(file) ? libraryFile(file) : undefined);
  // The file a library import resolves to, without reading it: always JavaScript a package ships, never its type
  // declarations, found as Node and bundlers find it. A relative path is tried as written, then with the extensions
  // and index files a bundler tries. A package is looked up in the `node_modules` directories above the importer
  // (not where TypeScript found its types: `@types/stylis` is not `stylis`), and its file taken from `exports`
  // (patterns included), a subpath's own package.json, `module` or `main`.
  // The file an `exports` or `imports` entry names: the ES module build first (`module`, as bundlers read it), as an
  // `import` entry is often a wrapper that re-exports a CommonJS file. A list is tried in order; `types` is never code.
  const pickCondition = (e: any): string | undefined => typeof e === 'string' ? e : Array.isArray(e) ? e.map(pickCondition).find(Boolean) : e && (pickCondition(e.module) ?? pickCondition(e.import) ?? pickCondition(e.default) ?? pickCondition(e.require) ?? pickCondition(e.node));
  const libraryEntryFile = (specifier: string, fromFile: string): string | null => {
    if (specifier.startsWith('.') || path.isAbsolute(specifier)) {
      const found = codeFile(path.resolve(path.dirname(fromFile), specifier));
      if (found) return found;
      const resolved = ts.resolveModuleName(specifier, fromFile, { ...optionsFor(fromFile), moduleResolution: ts.ModuleResolutionKind.Bundler, allowJs: true }, ts.sys).resolvedModule;
      return resolved ? jsBeside(resolved.resolvedFileName) : null;
    }
    // `#name`: the package's own subpath imports (`"imports"` in the package.json above the importer), read with
    // the conditions of `exports`, where `default` comes before `node`: the runtime has no Node built-ins.
    if (specifier.startsWith('#')) {
      let dir = path.dirname(fromFile);
      while (dir !== path.dirname(dir) && !fs.existsSync(path.join(dir, 'package.json'))) dir = path.dirname(dir);
      const own = fs.existsSync(path.join(dir, 'package.json')) ? JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8')).imports : undefined;
      if (!own) return null;
      let target: string | undefined;
      if (Object.hasOwn(own, specifier)) target = pickCondition(own[specifier]);
      else {
        const match = Object.keys(own).filter((k) => k.includes('*') && specifier.startsWith(k.slice(0, k.indexOf('*'))) && specifier.endsWith(k.slice(k.indexOf('*') + 1))).sort((a, b) => b.length - a.length)[0];
        if (match) target = pickCondition(own[match])?.split('*').join(specifier.slice(match.indexOf('*'), specifier.length - (match.length - match.indexOf('*') - 1)));
      }
      if (!target) return null;
      return target.startsWith('.') ? codeFile(path.resolve(dir, target)) ?? (fs.existsSync(path.resolve(dir, target)) ? jsBeside(path.resolve(dir, target)) : null) : libraryEntryFile(target, path.join(dir, 'package.json'));
    }
    const parts = specifier.split('/');
    const name = parts.slice(0, specifier.startsWith('@') ? 2 : 1).join('/');
    const dir = packageDir(name, fromFile) ?? typesFreePackageDir(specifier, fromFile);
    if (!dir) return null;
    const pkg = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
    const sub = '.' + parts.slice(specifier.startsWith('@') ? 2 : 1).map((x) => '/' + x).join('');
    // A subpath of a package without `exports` that has a package.json of its own: its ES module build.
    const stub = !pkg.exports && sub !== '.' ? path.join(dir, sub, 'package.json') : '';
    if (stub && fs.existsSync(stub)) {
      const st = JSON.parse(fs.readFileSync(stub, 'utf8'));
      const file = st.module ?? st.main;
      if (file) return codeFile(path.resolve(path.dirname(stub), file));
    }
    const pick = pickCondition;
    let exp: string | undefined;
    if (pkg.exports) {
      const conditionsOnly = typeof pkg.exports === 'string' || Array.isArray(pkg.exports) || !Object.keys(pkg.exports).some((k) => k.startsWith('.'));
      if (conditionsOnly) exp = sub === '.' ? pick(pkg.exports) : undefined;
      else if (Object.hasOwn(pkg.exports, sub)) exp = pick(pkg.exports[sub]);
      else {
        // `"./*": "./dist/*/index.js"`: the longest pattern whose parts around the `*` match.
        const match = Object.keys(pkg.exports).filter((k) => k.includes('*') && sub.startsWith(k.slice(0, k.indexOf('*'))) && sub.endsWith(k.slice(k.indexOf('*') + 1))).sort((a, b) => b.length - a.length)[0];
        if (match) {
          const star = sub.slice(match.indexOf('*'), sub.length - (match.length - match.indexOf('*') - 1));
          exp = pick(pkg.exports[match])?.split('*').join(star);
        }
      }
    } else exp = sub === '.' ? (pkg.module ?? pkg.main ?? 'index.js') : sub;
    if (!exp) return null;
    // A package whose built files are not there (an unbuilt workspace package) has no code to read.
    const at = path.resolve(dir, exp);
    return codeFile(at) ?? (fs.existsSync(at) ? jsBeside(at) : null);
  };
  // The package's directory in the nearest `node_modules` above `fromFile` that has it.
  const packageDir = (name: string, fromFile: string): string | null => {
    for (let d = path.dirname(fromFile); ; d = path.dirname(d)) {
      const candidate = path.join(d, 'node_modules', name);
      if (fs.existsSync(path.join(candidate, 'package.json'))) return candidate;
      if (d === path.dirname(d)) return null;
    }
  };
  // Where TypeScript resolves a package that no `node_modules` above the importer holds (a path alias): the
  // directory of the nearest package.json above the file it resolves to, unless that is a package of types only.
  const typesFreePackageDir = (specifier: string, fromFile: string): string | null => {
    const resolved = ts.resolveModuleName(specifier, fromFile, { ...optionsFor(fromFile), moduleResolution: ts.ModuleResolutionKind.Bundler, allowJs: true }, ts.sys).resolvedModule;
    if (!resolved || /[\\/]node_modules[\\/]@types[\\/]/.test(resolved.resolvedFileName)) return null;
    let dir = path.dirname(resolved.resolvedFileName);
    while (dir !== path.dirname(dir) && !fs.existsSync(path.join(dir, 'package.json'))) dir = path.dirname(dir);
    return fs.existsSync(path.join(dir, 'package.json')) ? dir : null;
  };
  // A file of code at `p`, as a bundler finds one: the path itself, then with an extension, then its index file.
  // A type declaration is never one.
  const codeFile = (p: string): string | null => {
    const isFile = (f: string) => !/\.d\.[mc]?ts$/.test(f) && fs.statSync(f, { throwIfNoEntry: false })?.isFile();
    for (const f of [p, ...['.js', '.mjs', '.cjs', '.jsx', '.json'].map((x) => p + x), ...['index.js', 'index.mjs', 'index.cjs'].map((x) => path.join(p, x))]) if (isFile(f)) return f;
    return null;
  };
  // The JavaScript a type declaration describes, beside it (`Stack.d.ts` for `Stack.js`); the declaration itself
  // when there is none, which the translation then refuses as such.
  const jsBeside = (file: string): string => {
    const m = /^(.*)\.d\.([mc]?)ts$/.exec(file);
    if (!m) return file;
    for (const ext of m[2] ? [m[2] + 'js'] : ['js', 'mjs', 'jsx', 'cjs']) if (fs.existsSync(`${m[1]}.${ext}`)) return `${m[1]}.${ext}`;
    return file;
  };
  const libraryEntry = (specifier: string, fromFile: string): ts.SourceFile | null => {
    const file = libraryEntryFile(specifier, fromFile);
    return file ? libraryFile(file) : null;
  };
  // Library files read as one program. A file that is not a module (a script, whose declarations are global) is
  // left to a program of its own, so that no file sees another's names.
  const libraryFiles = (files: string[]): void => {
    const todo = [...new Set(files)].filter((f) => !libraryKnown.has(f) && /\.(m|c)?jsx?$/.test(f));
    if (todo.length < 2) return;
    const options = { allowJs: true, noEmit: true, noResolve: true, noLib: true, types: [], target: ts.ScriptTarget.Latest };
    const host = ts.createCompilerHost(options);
    let p = ts.createProgram({ rootNames: todo, options, host });
    const modules = todo.filter((f) => { const sf = p.getSourceFile(f); return sf !== undefined && ts.isExternalModule(sf); });
    if (modules.length < 2) return;
    if (modules.length !== todo.length) p = ts.createProgram({ rootNames: modules, options, host, oldProgram: p });
    libraryAdd(p, modules);
  };
  const libraryFile = (file: string): ts.SourceFile => {
    if (!libraryLive.has(file)) libraryAdd(ts.createProgram({ rootNames: [file], options: { allowJs: true, noEmit: true, noResolve: true, noLib: true, types: [], target: ts.ScriptTarget.Latest } }), [file]);
    return libraryLive.get(file)!.sf;
  };
  // One export of a library file, followed through `export { x } from`, `import x; export { x }` and
  // `export * from` to the declaration that makes it.
  const libraryExport = (specifier: string, fromFile: string, name: string, at: ts.Node, depth = 0): Expr => {
    // React and the host's modules are what they are everywhere, however a library reaches them.
    if (REACT_MODULES.has(specifier)) return { k: 'react', n: name };
    if (isNodeBuiltin(specifier)) return { k: 'host', n: `${specifier}#${name}` };
    if (linked(specifier)) return link!.modules[link!.exposed[specifier]]?.[name] ?? problem(at, `${specifier} as the prelude exposes it has no export ${name}`);
    const lib = libraryEntry(specifier, fromFile);
    if (!lib || depth > 32) return problem(at, `library ${specifier} has no runtime export ${name}`);
    if (lib.isDeclarationFile) return problem(at, `only a type declaration is available (${path.relative(root, lib.fileName)}); the library must ship its source`);
    // A CommonJS module, as Node imports one: its `module.exports` is the default export, and a name is read from it.
    if (isCommonJs(lib)) return name === 'default' ? cjsExports(lib) : { k: 'get', o: cjsExports(lib), p: { k: 'lit', v: name } };
    const c = chk(lib);
    const libSym = c.getSymbolAtLocation(lib);
    const exp = libSym && c.getExportsOfModule(libSym).find((x) => x.name === name);
    const d = exp?.declarations?.[0];
    if (d && ts.isExportSpecifier(d)) {
      const from = d.parent.parent.moduleSpecifier;
      if (from && ts.isStringLiteral(from)) return libraryExport(from.text, lib.fileName, (d.propertyName ?? d.name).text, at, depth + 1);
      const local = c.getExportSpecifierLocalTargetSymbol(d)?.declarations?.[0];
      if (local && (ts.isImportSpecifier(local) || ts.isImportClause(local))) {
        const imp = ts.isImportSpecifier(local) ? local.parent.parent.parent : local.parent;
        return libraryExport((imp.moduleSpecifier as ts.StringLiteral).text, lib.fileName, ts.isImportSpecifier(local) ? (local.propertyName ?? local.name).text : 'default', at, depth + 1);
      }
      // `import * as m from './m.js'; export { m }`: the namespace of that module.
      if (local && ts.isNamespaceImport(local)) return libraryModule((local.parent.parent.moduleSpecifier as ts.StringLiteral).text, lib.fileName, at);
      if (local) return declRef(local, at);
    }
    // `export * as m from './m.js'`.
    if (d && ts.isNamespaceExport(d)) return libraryModule((d.parent.moduleSpecifier as ts.StringLiteral).text, lib.fileName, at);
    if (d) return declRef(exp!.valueDeclaration ?? d, at);
    // `export * from './x.js'`: the first module that has the name.
    for (const st of lib.statements) {
      if (ts.isExportDeclaration(st) && !st.exportClause && st.moduleSpecifier && ts.isStringLiteral(st.moduleSpecifier) && name !== 'default') {
        const before = out.problems.length;
        const r = libraryExport(st.moduleSpecifier.text, lib.fileName, name, at, depth + 1);
        if (out.problems.length === before) return r;
        out.problems.length = before;
      }
    }
    return problem(at, `library ${specifier} has no runtime export ${name}`);
  };
  // ---- a library module as a whole: its namespace, or a CommonJS module's exports ---------------------------------
  // What `import * as m from 'lib'` or `require('lib')` gives: an ES module's namespace, each export followed to
  // the code that makes it, or a CommonJS module's `module.exports`; React and the host's modules as everywhere.
  const libraryModule = (specifier: string, fromFile: string, at: ts.Node): Expr => {
    if (REACT_MODULES.has(specifier)) return { k: 'react', n: '*' };
    if (isNodeBuiltin(specifier)) return { k: 'host', n: specifier };
    if (linked(specifier)) return { k: 'ns', id: link!.exposed[specifier] };
    const file = libraryEntryFile(specifier, fromFile);
    if (!file) return problem(at, `library ${specifier} cannot be found from ${path.relative(root, fromFile)}`);
    if (file.endsWith('.json')) return data(fs.readFileSync(file, 'utf8'));
    // A stylesheet or other asset: nothing to read on the server.
    if (!/\.(m|c)?[jt]sx?$/.test(file)) return { k: 'obj', props: [] };
    const sf = libraryFile(file);
    if (sf.isDeclarationFile) return problem(at, `only a type declaration is available (${path.relative(root, file)}); the library must ship its source`);
    return isCommonJs(sf) ? cjsExports(sf) : libraryNamespace(sf, at);
  };
  // An ES module of a library as a namespace: every name it exports, its own and those it re-exports.
  const libraryNamespace = (sf: ts.SourceFile, at: ts.Node): Expr => {
    const id = path.relative(root, sf.fileName);
    if (out.modules[id]) return { k: 'ns', id };
    out.modules[id] = {};
    // The modules it re-exports from are read together: a package of a thousand icons is one program, not a
    // thousand, each with a checker of its own.
    libraryFiles(sf.statements.flatMap((st) => (ts.isExportDeclaration(st) && st.moduleSpecifier && ts.isStringLiteral(st.moduleSpecifier) ? [libraryEntryFile(st.moduleSpecifier.text, sf.fileName)] : [])).filter((f): f is string => f !== null));
    const exports: Record<string, Expr> = {};
    for (const name of libraryExportNames(sf, new Set())) exports[name] = libraryExport(sf.fileName, sf.fileName, name, at);
    out.modules[id] = exports;
    return { k: 'ns', id };
  };
  const libraryExportNames = (sf: ts.SourceFile, seen: Set<string>): string[] => {
    if (seen.has(sf.fileName)) return [];
    seen.add(sf.fileName);
    const names = new Set<string>();
    const exported = (st: ts.Statement) => ts.canHaveModifiers(st) && !!ts.getModifiers(st)?.some((m) => m.kind === ts.SyntaxKind.ExportKeyword);
    const isDefault = (st: ts.Statement) => ts.canHaveModifiers(st) && !!ts.getModifiers(st)?.some((m) => m.kind === ts.SyntaxKind.DefaultKeyword);
    for (const st of sf.statements) {
      if (ts.isExportAssignment(st)) names.add('default');
      else if (ts.isExportDeclaration(st) && !st.isTypeOnly) {
        if (st.exportClause && ts.isNamedExports(st.exportClause)) for (const e of st.exportClause.elements) { if (!e.isTypeOnly) names.add(e.name.text); }
        else if (st.exportClause && ts.isNamespaceExport(st.exportClause)) names.add(st.exportClause.name.text);
        else if (st.moduleSpecifier && ts.isStringLiteral(st.moduleSpecifier)) {
          const target = libraryEntryFile(st.moduleSpecifier.text, sf.fileName);
          if (target && /\.(m|c)?jsx?$/.test(target)) for (const n of libraryExportNames(libraryFile(target), seen)) if (n !== 'default') names.add(n);
        }
      } else if (exported(st)) {
        if (isDefault(st)) names.add('default');
        else if ((ts.isFunctionDeclaration(st) || ts.isClassDeclaration(st)) && st.name) names.add(st.name.text);
        else if (ts.isVariableStatement(st)) for (const d of st.declarationList.declarations) for (const n of declaredNames(d.name)) names.add(n);
      }
    }
    return [...names];
  };

  // ---- CommonJS modules ----------------------------------------------------------------------------------------
  // A library file with no `import` or `export` that uses `module`, `exports` or `require` is CommonJS: its code
  // runs once, the first time something reads it, as the body of a function given `exports`, `require` and `module`
  // (and `exports` as `this`), and what it leaves in `module.exports` is its value.
  const isCommonJs = (sf: ts.SourceFile): boolean => {
    if (sf.isDeclarationFile || !/\.(c?js|jsx)$/.test(sf.fileName)) return false;
    if (sf.statements.some((st) => ts.isImportDeclaration(st) || ts.isExportDeclaration(st) || ts.isExportAssignment(st) || (ts.canHaveModifiers(st) && !!ts.getModifiers(st)?.some((m) => m.kind === ts.SyntaxKind.ExportKeyword)))) return false;
    return sf.fileName.endsWith('.cjs') || /\b(module|exports|require)\b/.test(sf.text);
  };
  const cjsExports = (sf: ts.SourceFile): Expr => {
    const id = `${path.relative(root, sf.fileName)}#module.exports`;
    if (out.globals[id]) return { k: 'ref', id };
    out.globals[id] = {};
    chk(sf);
    translatedFiles.add(sf.fileName);
    const scope = new Set<string>(['exports', 'require', 'module', 'arguments']);
    const vars = nestedVars(sf.statements).filter((n) => !scope.has(n));
    for (const n of vars) scope.add(n);
    const body: Stmt[] = [...vars.map((n): Stmt => ({ k: 'let', pat: { k: 'id', n }, v: { k: 'undef' } })), ...block(sf.statements, [scope], scope)];
    const code: Fn = { params: ['exports', 'require', 'module'].map((n) => ({ pat: { k: 'id', n } })), body };
    const module: Expr = { k: 'var', n: 'module' };
    const exportsOf: Expr = { k: 'get', o: module, p: { k: 'lit', v: 'exports' } };
    out.globals[id] = { init: { k: 'call', f: { k: 'fn', fn: { params: [{ pat: { k: 'id', n: 'module' } }], arrow: true, body: [
      { k: 'expr', v: { k: 'call', f: { k: 'get', o: { k: 'fn', fn: code }, p: { k: 'lit', v: 'call' } }, a: [exportsOf, exportsOf, requireFor(sf), module] } },
      { k: 'ret', v: exportsOf },
    ] } }, a: [{ k: 'obj', props: [{ k: 'prop', key: { k: 'lit', v: 'exports' }, v: { k: 'obj', props: [] } }] }] } };
    encoded(id);
    return { k: 'ref', id };
  };
  // The `require` a module is given: each module it names with a literal (`require('./x')`, a bundle's
  // `__require("react")`) is known here and read when the call is made; any other name throws, as Node's does
  // for a module that is not there.
  const requireFor = (sf: ts.SourceFile): Expr => {
    const specs = new Map<string, ts.Node>();
    const visit = (n: ts.Node): void => {
      if (ts.isCallExpression(n) && ts.isIdentifier(n.expression) && /require$/i.test(n.expression.text) && n.arguments.length === 1 && ts.isStringLiteralLike(n.arguments[0]) && !specs.has(n.arguments[0].text)) specs.set(n.arguments[0].text, n);
      ts.forEachChild(n, visit);
    };
    visit(sf);
    const id: Expr = { k: 'var', n: 'id' };
    const missing: Stmt = { k: 'throw', v: { k: 'new', f: { k: 'global', n: 'Error' }, a: [{ k: 'bin', op: '+', a: { k: 'bin', op: '+', a: { k: 'lit', v: "Cannot find module '" }, b: id }, b: { k: 'lit', v: "'" } }] } };
    const cases = [...specs].map(([spec, at]) => ({ test: { k: 'lit', v: spec }, body: [{ k: 'ret', v: libraryModule(spec, sf.fileName, at) }] }));
    return { k: 'fn', fn: { params: [{ pat: { k: 'id', n: 'id' } }], body: [{ k: 'switch', v: id, cases: [...cases, { test: null, body: [missing] }] }] } };
  };

  const isNodeBuiltin = (m: string) => m.startsWith('node:') || NODE_BUILTINS.has(m.split('/')[0]);
  // A declaration once translated, as the caller keeps it.
  const encoded = (id: string): void => { if (options.encode) out.globals[id] = options.encode(out.globals[id]) as Global; };
  const out: Program = { version: 1, entries: {}, globals: {}, modules: {}, inits: {}, effects: {}, boot: {}, problems: [] };
  // The modules functions were written in, by their place in `out.sources`, and for each one that is not ASCII the
  // UTF-8 byte offset of every BYTE_MARK-th UTF-16 position, from which any other is counted (TypeScript counts the
  // one, the runtime the other). A surrogate pair is four bytes, and both its halves are at the offset of the first.
  const sourceIndex = new Map<string, { n: number; marks?: Uint32Array }>();
  const BYTE_MARK = 64;
  const byteLength = (text: string, from: number, to: number, b: number): number => {
    // A position inside a pair counts from the pair's first half, which is at the same offset.
    if (from > 0 && (text.charCodeAt(from) & 0xfc00) === 0xdc00 && (text.charCodeAt(from - 1) & 0xfc00) === 0xd800) from--;
    for (let i = from; i < to; i++) {
      const c = text.charCodeAt(i);
      if (c >= 0xd800 && c < 0xdc00 && i + 1 < text.length && (text.charCodeAt(i + 1) & 0xfc00) === 0xdc00) {
        if (i + 1 === to) return b;
        b += 4;
        i++;
      } else b += c < 0x80 ? 1 : c < 0x800 ? 2 : 3;
    }
    return b;
  };
  const srcOf = (n: ts.Node): Src | undefined => {
    const sf = n.getSourceFile?.();
    if (!sf || n.pos < 0 || n.end > sf.text.length) return undefined;
    const text = sf.text;
    let entry = sourceIndex.get(sf.fileName);
    if (!entry) {
      // A lone surrogate cannot be written in the program's JSON; U+FFFD has the same length in both counts.
      entry = { n: (out.sources ??= []).push(text.replace(/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g, '\ufffd')) - 1 };
      if (/[^\x00-\x7f]/.test(text)) {
        const marks = new Uint32Array(Math.floor(text.length / BYTE_MARK) + 1);
        for (let k = 1; k < marks.length; k++) marks[k] = byteLength(text, (k - 1) * BYTE_MARK, k * BYTE_MARK, marks[k - 1]);
        entry.marks = marks;
      }
      sourceIndex.set(sf.fileName, entry);
    }
    // The text starts after `export` and `default`, which belong to the statement, and after `static` and TypeScript's
    // modifiers, which belong to the class member: what JavaScript gives as the function's text.
    let start = n.getStart(sf);
    const strip = new Set([ts.SyntaxKind.ExportKeyword, ts.SyntaxKind.DefaultKeyword, ts.SyntaxKind.StaticKeyword, ts.SyntaxKind.PublicKeyword, ts.SyntaxKind.PrivateKeyword, ts.SyntaxKind.ProtectedKeyword, ts.SyntaxKind.ReadonlyKeyword, ts.SyntaxKind.OverrideKeyword, ts.SyntaxKind.DeclareKeyword, ts.SyntaxKind.AbstractKeyword, ts.SyntaxKind.Decorator]);
    for (const m of (n as { modifiers?: ts.NodeArray<ts.ModifierLike> }).modifiers ?? []) if (strip.has(m.kind)) start = ts.skipTrivia(sf.text, m.end);
    const marks = entry.marks;
    const at = (i: number) => (marks ? byteLength(text, Math.floor(i / BYTE_MARK) * BYTE_MARK, i, marks[Math.floor(i / BYTE_MARK)]) : i);
    return [entry.n, at(start), at(n.end)];
  };
  const queue: { id: string; decl: ts.Node; lib?: LibraryProgram }[] = [];
  // Translating what is queued, a library program is let go once nothing of it is left to translate.
  const drain = () => {
    while (queue.length) {
      const { id, decl, lib } = queue.shift()!;
      top(id, decl);
      if (lib && --lib.pending === 0 && programs.includes(lib.p)) libraryRelease(lib);
    }
  };
  const queued = new Set<string>();
  const root = path.resolve(options.root ?? path.dirname(path.resolve(options.tsconfig)));
  // What a module that reads files relative to itself can read: only the files it names. A string literal in
  // that module of the form `./a/b.json` that is a file in its own directory or below it, not code, not a source
  // map, and with no part starting with a dot (`.env`, `.git`). Nothing else beside it is shipped.
  const shipped = new Set<string>();
  const shipFilesBeside = (sf: ts.SourceFile) => {
    if (shipped.has(sf.fileName)) return;
    shipped.add(sf.fileName);
    const dir = path.dirname(sf.fileName);
    out.files ??= {};
    const visit = (n: ts.Node) => {
      if ((ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) && n.text.startsWith('./')) {
        const parts = n.text.slice(2).split('/');
        const named = parts.length > 0 && parts.every((p) => p !== '' && !p.startsWith('.') && !p.includes('\\') && !p.includes(':'));
        const abs = path.join(dir, ...parts);
        // A link is followed only when what it leads to is still inside the module's directory.
        const real = fs.statSync(abs, { throwIfNoEntry: false })?.isFile() ? fs.realpathSync(abs) : '';
        const rel = real && path.relative(fs.realpathSync(dir), real);
        const inside = Boolean(rel) && !rel.split(path.sep).includes('..') && !path.isAbsolute(rel);
        if (named && inside && !/\.(m|c)?[jt]sx?$|\.map$/.test(abs) && !parts.includes('node_modules')) {
          out.files![path.relative(root, abs).split(path.sep).join('/')] = abs;
        }
      }
      ts.forEachChild(n, visit);
    };
    visit(sf);
  };

  // ---- early errors -------------------------------------------------------------------------------------------
  // A program that is not valid JavaScript is refused, as an engine refuses it before running a line of it: every
  // syntax error TypeScript's parser finds in a file the translation read, and of its checker's findings, only those
  // that are ECMAScript early errors (EARLY_ERRORS). A type error is not one: a valid program with one still runs.
  // A library's file is parsed on its own, without types, so only its syntax is checked.
  const translatedFiles = new Set<string>();
  // Those of a library file that was let go, found before it was.
  const releasedErrors = new Map<string, string[]>();
  const reportEarlyErrors = () => {
    for (const f of translatedFiles) {
      const sf = program.getSourceFile(f) ?? libraryLive.get(f)?.sf;
      out.problems.push(...(sf ? earlyErrors(sf, sf === program.getSourceFile(f) ? program : libraryLive.get(f)!.lib.p) : releasedErrors.get(f) ?? earlyErrors(libraryFile(f), libraryLive.get(f)!.lib.p)));
    }
  };
  const earlyErrors = (sf: ts.SourceFile, p: ts.Program): string[] => {
    if (sf.isDeclarationFile) return [];
    const own = p === program && !/[\\/]node_modules[\\/]/.test(sf.fileName);
    const found = [...p.getSyntacticDiagnostics(sf).filter((d) => !checkerIsWrong(d, sf)), ...(own ? p.getSemanticDiagnostics(sf).filter((d) => isEarlyError(d, sf)) : [])];
    return found.filter((d) => d.category === ts.DiagnosticCategory.Error).map((d) => {
      const at = d.start ?? 0;
      const line = sf.getLineAndCharacterOfPosition(at).line + 1;
      const text = sf.text.slice(at, at + Math.max(d.length ?? 0, 1)).slice(0, 80).replace(/\s+/g, ' ');
      return `${path.relative(root, sf.fileName)}:${line} invalid JavaScript, TS${d.code} ${ts.flattenDiagnosticMessageText(d.messageText, ' ').replace(/: /g, ' - ')}: ${text}`;
    });
  };
  const isEarlyError = (d: ts.Diagnostic, sf: ts.SourceFile): boolean =>
    EARLY_ERRORS.has(d.code)
    // A file that is not a module shares its top level with the other scripts of the TypeScript program; a bundle
    // makes each file a module of its own, so a name declared in two of them is not declared twice.
    && !(d.code === 2451 && !ts.isExternalModule(sf))
    && !checkerIsWrong(d, sf);
  // Where TypeScript reports valid JavaScript as invalid, found by Test262's valid programs: a static method named
  // `constructor` may be a generator, async or an accessor (only the instance constructor may not); `await` names a
  // binding in a function inside a class static block; a private name read from a static method of the class that
  // declares it (`static g() { return this.#f(); }`) is declared there; a `var` statement may be labelled; and an
  // identifier may use letters newer than TypeScript's Unicode tables.
  const checkerIsWrong = (d: ts.Diagnostic, sf: ts.SourceFile): boolean => {
    if (d.code === 1127) return /^[\p{ID_Start}\p{ID_Continue}\u200c\u200d]/u.test(String.fromCodePoint(sf.text.codePointAt(d.start ?? 0) ?? 0));
    const at = nodeAt(sf, d.start ?? 0);
    if (!at) return false;
    const up = (test: (n: ts.Node) => boolean, from: ts.Node = at): ts.Node | undefined => { for (let n: ts.Node | undefined = from; n; n = n.parent) if (test(n)) return n; return undefined; };
    if (d.code === 1344) {
      const labelled = up((n) => ts.isLabeledStatement(n));
      return !!labelled && ts.isLabeledStatement(labelled) && ts.isVariableStatement(labelled.statement) && isVar(labelled.statement.declarationList);
    }
    if (d.code === 1341 || d.code === 1368 || (d.code === 1089 && at.getText(sf) === 'static')) {
      const member = up((n) => ts.isClassElement(n));
      return !!member && !!ts.getCombinedModifierFlags(member as ts.Declaration) && (ts.getCombinedModifierFlags(member as ts.Declaration) & ts.ModifierFlags.Static) !== 0;
    }
    if (d.code === 1359 && at.getText(sf) === 'await') {
      // Only a plain function between the name and a static block makes `await` a name again there. A function
      // declaration's own name belongs to the scope around it; a function expression's to the function.
      const from = ts.isFunctionDeclaration(at.parent) && at.parent.name === at ? at.parent.parent : at;
      const boundary = up((n) => ts.isClassStaticBlockDeclaration(n) || (ts.isFunctionLike(n) && !ts.isArrowFunction(n)), from);
      const plain = !!boundary && !ts.isClassStaticBlockDeclaration(boundary) && !(ts.getCombinedModifierFlags(boundary as ts.Declaration) & ts.ModifierFlags.Async);
      return plain && !!up((n) => ts.isClassStaticBlockDeclaration(n));
    }
    // A class's own private names are not in scope in its `extends` clause.
    if (d.code === 1111 && ts.isPrivateIdentifier(at)) {
      for (let n: ts.Node = at; n.parent; n = n.parent) {
        const c = n.parent;
        if (ts.isClassLike(c) && !ts.isHeritageClause(n) && c.members.some((m) => !!m.name && ts.isPrivateIdentifier(m.name) && m.name.text === at.text)) return true;
      }
      return false;
    }
    return false;
  };
  // The innermost node that holds a position.
  const nodeAt = (sf: ts.SourceFile, pos: number): ts.Node | undefined => {
    let found: ts.Node | undefined;
    const visit = (n: ts.Node): void => { if (n.getStart(sf) <= pos && pos < n.getEnd()) { found = n; ts.forEachChild(n, visit); } };
    ts.forEachChild(sf, visit);
    return found;
  };

  const where = (n: ts.Node) => { const sf = n.getSourceFile(); const p = sf.getLineAndCharacterOfPosition(n.getStart(sf)); return `${path.relative(root, sf.fileName)}:${p.line + 1}`; };
  // Reaching what could not be translated fails the render (`--allow-problems` writes the program anyway), so it
  // never passes for `undefined`.
  const problem = (n: ts.Node, what: string): Expr => {
    const text = `${where(n)} ${what}: ${n.getText().slice(0, 80).replace(/\s+/g, ' ')}`;
    out.problems.push(text);
    return { k: 'untranslated', what: text };
  };

  // A regular expression literal with an early error (an invalid pattern or flags) is an invalid program, as
  // JavaScript has it: reported here, at translation. The pattern's grammar is JavaScript's own, as Node reads it.
  const regexLiteral = (n: ts.RegularExpressionLiteral): Expr => {
    const m = /^\/(.*)\/([^/]*)$/s.exec(n.text)!;
    try {
      new RegExp(m[1], m[2]);
    } catch (e) {
      return problem(n, `invalid regular expression: ${(e as Error).message}`);
    }
    return { k: 'regex', src: m[1], flags: m[2] };
  };

  // ---- built-ins the runtime does not have ----------------------------------------------------------------------
  // A use of a JavaScript built-in that lyite does not implement is a problem named here, at translation, not a
  // render that fails, or worse goes on with `undefined`, when it reaches it. `builtins.json` says what the runtime
  // has. A member is known by what the checker resolves it to (`str.normalize()` on a string, not a method of the
  // same name on a class of the app); a library translated from its JavaScript has no types, so only what it reads
  // from a global by name (`Intl.NumberFormat`) is known there.
  const builtins = registry();
  // Whether the code only asks if the built-in is there (`typeof Intl.Segmenter`, `if (Object.hasOwn)`), or assigns
  // it (a polyfill), instead of using it.
  const probing = (n: ts.Node): boolean => {
    let at = n;
    while (ts.isParenthesizedExpression(at.parent) || ts.isNonNullExpression(at.parent) || ts.isAsExpression(at.parent)) at = at.parent;
    const p = at.parent;
    if (ts.isTypeOfExpression(p) || ts.isDeleteExpression(p)) return true;
    // Kept in a variable to be tested later, as a polyfill does (`var getSymbols = Object.getOwnPropertySymbols`).
    if (ts.isVariableDeclaration(p) && p.initializer === at) return true;
    if (ts.isPrefixUnaryExpression(p) && p.operator === ts.SyntaxKind.ExclamationToken) return true;
    if (ts.isBinaryExpression(p)) {
      const op = p.operatorToken.kind;
      if ([ts.SyntaxKind.EqualsEqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsEqualsToken, ts.SyntaxKind.EqualsEqualsToken, ts.SyntaxKind.ExclamationEqualsToken, ts.SyntaxKind.InKeyword].includes(op)) return true;
      if (p.left === at && [ts.SyntaxKind.AmpersandAmpersandToken, ts.SyntaxKind.BarBarToken, ts.SyntaxKind.QuestionQuestionToken, ts.SyntaxKind.EqualsToken, ts.SyntaxKind.BarBarEqualsToken, ts.SyntaxKind.QuestionQuestionEqualsToken].includes(op)) return true;
    }
    return (ts.isConditionalExpression(p) && p.condition === at) || ((ts.isIfStatement(p) || ts.isWhileStatement(p) || ts.isDoStatement(p)) && p.expression === at);
  };
  // `String.raw` is translated where it tags a template.
  const TRANSLATED = new Set(['String.raw']);
  // The node a problem is reported at: the whole call or `new`, when the built-in is what it calls.
  const used = (n: ts.Expression): ts.Node => ((ts.isCallExpression(n.parent) || ts.isNewExpression(n.parent)) && n.parent.expression === n ? n.parent : n);
  // `Intl.NumberFormat` for code that reads a global by name and then its members, in code with or without types.
  const globalPath = (n: ts.Expression): string | null => {
    if (ts.isIdentifier(n)) {
      const d = chk(n).getSymbolAtLocation(n)?.declarations?.[0];
      return (!d || isStandardLib(d.getSourceFile())) && Object.hasOwn(builtins.globals, n.text) ? n.text : null;
    }
    if (ts.isPropertyAccessExpression(n) && ts.isIdentifier(n.name)) { const base = globalPath(n.expression); return base && `${base}.${n.name.text}`; }
    return null;
  };
  // Whether the runtime lacks a global or a member of one, named by its path (`BigInt`, `Intl.NumberFormat`).
  const missingPath = (p: string): boolean => {
    const dot = p.lastIndexOf('.');
    return dot < 0 ? builtins.globals[p] === false : builtins.members[p.slice(0, dot)]?.[p.slice(dot + 1)] === false;
  };
  // The built-in member `n` reads that the runtime does not have (`String.prototype.normalize`), if it is one.
  const missingMember = (n: ts.PropertyAccessExpression | ts.ElementAccessExpression): string | null => {
    const name = ts.isPropertyAccessExpression(n) ? (ts.isIdentifier(n.name) ? n.name.text : null) : ts.isStringLiteralLike(n.argumentExpression) ? n.argumentExpression.text : null;
    if (name === null || probing(n)) return null;
    const c = chk(n);
    const sym = ts.isPropertyAccessExpression(n) ? c.getSymbolAtLocation(n.name) : c.getPropertyOfType(c.getApparentType(c.getTypeAtLocation(n.expression)), name);
    let owner: string | null = null;
    if (sym) {
      // A member of the standard library itself: a class of the app, the DOM or a type a library declares is not one.
      for (const d of sym.declarations ?? []) {
        const o = isStandardLib(d.getSourceFile()) ? ownerOf(d) : null;
        if (o && builtins.members[o]?.[name] === false) { owner = o; break; }
      }
    } else owner = globalPath(n.expression);
    const full = owner && `${owner}.${name}`;
    if (!full || builtins.members[owner!]?.[name] !== false || TRANSLATED.has(full)) return null;
    // A method of an instance of a built-in that is itself missing (`new Intl.NumberFormat().format`): the
    // constructor is what is named.
    return owner!.endsWith('.prototype') && missingPath(owner!.slice(0, -'.prototype'.length)) ? null : full;
  };

  // A declaration's global id, queued for translation the first time it is referenced.
  const idOf = (decl: ts.Node): string => {
    const sf = decl.getSourceFile();
    translatedFiles.add(sf.fileName);
    const name = (decl as any).name?.getText?.() ?? 'default';
    const id = `${path.relative(root, sf.fileName)}#${name}@${decl.getStart(sf)}`;
    if (!queued.has(id)) {
      queued.add(id);
      const lib = libraryLive.get(sf.fileName)?.lib;
      if (lib) lib.pending++;
      queue.push({ id, decl, lib });
    }
    return id;
  };

  const moduleOf = (decl: ts.Node): string | null => {
    // Where an imported name comes from, when it is one of React's own modules.
    let n: ts.Node | undefined = decl;
    while (n && !ts.isImportDeclaration(n)) n = n.parent;
    return n && ts.isImportDeclaration(n) ? (n.moduleSpecifier as ts.StringLiteral).text : null;
  };

  // Reading a name declared nowhere, as JavaScript does: a ReferenceError a `try` can catch (`require` in an ES module).
  const notDefined = (name: string): Expr => ({ k: 'call', f: { k: 'fn', fn: { params: [], body: [{ k: 'throw', v: { k: 'new', f: { k: 'global', n: 'ReferenceError' }, a: [{ k: 'lit', v: `${name} is not defined` }] } }], arrow: true } }, a: [] });
  // What an identifier refers to: a local of the function being translated, a module-level declaration, React,
  // or a JavaScript global.
  const resolveIdent = (node: ts.Identifier, locals: Set<string>[], symbol?: ts.Symbol): Expr => {
    const name = node.text;
    if (locals.some((s) => s.has(name))) return { k: 'var', n: name };
    let sym = symbol ?? chk(node).getSymbolAtLocation(node);
    const symbolIsStandard = (x: ts.Symbol) => !!x.declarations?.length && x.declarations.every((d) => isStandardLib(d.getSourceFile()));
    // A global of the standard library the runtime does not have (`BigInt`, `Uint8Array`).
    if (builtins.globals[name] === false && !locals.some((s) => s.has(name)) && (!sym || symbolIsStandard(sym)) && !probing(node)) return problem(used(node), `${name} is not implemented in lyite`);
    if (!sym) {
      if (GLOBALS.has(name)) return { k: 'global', n: name };
      if (HOST.has(name)) return { k: 'host', n: name };
      // A name declared nowhere: `typeof` of it is "undefined", and reading it throws, as in JavaScript.
      if (ts.isTypeOfExpression(node.parent)) return { k: 'host', n: name };
      return notDefined(name);
    }
    const importDecl = sym.declarations?.[0];
    if (importDecl && (ts.isImportSpecifier(importDecl) || ts.isImportClause(importDecl) || ts.isNamespaceImport(importDecl))) {
      const mod = moduleOf(importDecl);
      // A module the prelude exposes: its value there.
      if (linked(mod)) {
        const ns = link!.exposed[mod];
        if (ts.isNamespaceImport(importDecl)) return { k: 'ns', id: ns };
        const imported = ts.isImportSpecifier(importDecl) ? (importDecl.propertyName ?? importDecl.name).text : 'default';
        return link!.modules[ns]?.[imported] ?? problem(node, `${mod} as the prelude exposes it has no export ${imported}`);
      }
      if (mod && REACT_MODULES.has(mod)) {
        const imported = ts.isImportSpecifier(importDecl) ? (importDecl.propertyName ?? importDecl.name).text : ts.isNamespaceImport(importDecl) ? '*' : 'default';
        return { k: 'react', n: imported };
      }
    }
    if (importDecl && ts.isNamespaceImport(importDecl)) {
      const spec = (importDecl.parent.parent.moduleSpecifier as ts.StringLiteral).text;
      const file = moduleFile(spec, node.getSourceFile().fileName);
      if (file) return nsOf(file, node);
      // A package whose types TypeScript read: the namespace of the JavaScript it ships.
      return libraryModule(spec, node.getSourceFile().fileName, node);
    }
    if (importDecl && (ts.isImportSpecifier(importDecl) || ts.isImportClause(importDecl))) {
      const real = (sym.flags & ts.SymbolFlags.Alias) ? chk(node).getAliasedSymbol(sym) : sym;
      const realDecl = real.valueDeclaration ?? real.declarations?.[0];
      const imp = importDecl.parent.parent.parent ?? importDecl.parent.parent;
      const mod = moduleOf(importDecl);
      const name = ts.isImportSpecifier(importDecl) ? (importDecl.propertyName ?? importDecl.name).text : 'default';
      // The server's own modules (`node:fs`, `path`) are not there: like a browser global, the name is absent.
      // `createRequire(import.meta.url)`, as a server bundle's banner makes `require`: the modules this file names.
      if (mod && /^(node:)?module$/.test(mod) && name === 'createRequire') return { k: 'fn', fn: { params: [], body: [{ k: 'ret', v: requireFor(node.getSourceFile()) }], arrow: true } };
      if (mod && isNodeBuiltin(mod)) return { k: 'host', n: `${mod}#${name}` };
      // A stylesheet imported for its text (`import css from './x.css'`, Vite's `?raw`).
      if (mod && name === 'default' && /\.css(\?raw)?$/.test(mod)) {
        const file = moduleFile(mod.replace(/\?raw$/, ''), node.getSourceFile().fileName);
        if (file) return { k: 'lit', v: fs.readFileSync(file, 'utf8') };
      }
      if (mod && INTRINSICS[mod]?.[name]) return { k: 'global', n: INTRINSICS[mod][name] };
      if ((!realDecl || realDecl.getSourceFile().isDeclarationFile || isCommonJs(realDecl.getSourceFile())) && mod && !REACT_MODULES.has(mod)) return libraryExport(mod, node.getSourceFile().fileName, name, node);
      void imp;
    }
    // `const React = require('react')` in JavaScript: TypeScript reads it as an import, but it is a variable
    // whose value the call makes.
    if (importDecl && ts.isVariableDeclaration(importDecl) && moduleVariable(importDecl) && !importDecl.getSourceFile().isDeclarationFile && (sym.flags & ts.SymbolFlags.Alias)) return declRef(importDecl, node);
    if (sym.flags & ts.SymbolFlags.Alias) sym = chk(node).getAliasedSymbol(sym);
    const decl = sym.valueDeclaration ?? sym.declarations?.[0];
    if (!decl) return GLOBALS.has(name) ? { k: 'global', n: name } : notDefined(name);
    if (decl.getSourceFile().isDeclarationFile) {
      const mod = decl.getSourceFile().fileName;
      if (GLOBALS.has(name) && /typescript\/lib\/lib\./.test(mod)) return { k: 'global', n: name };
      if (HOST.has(name) && /(typescript\/lib\/lib\.|@types\/node\/)/.test(mod)) return { k: 'host', n: name };
      if (/typescript\/lib\/lib\.(dom|webworker|scripthost)/.test(mod)) return { k: 'host', n: name };
      if (/typescript\/lib\/lib\./.test(mod)) return { k: 'global', n: name };
      if (/\/(react|react-dom|@types\/react)\//.test(mod)) return { k: 'react', n: name };
      return problem(node, `only a type declaration is available (${path.relative(root, mod)}); the library must ship its source`);
    }
    return declRef(decl, node);
  };
  const declRef = (decl: ts.Node, node: ts.Node): Expr => {
    // An overloaded function: its signatures come first, the one with a body is the code.
    if (ts.isFunctionDeclaration(decl) && !decl.body && decl.name && !decl.getSourceFile().isDeclarationFile) {
      const body = chk(decl).getSymbolAtLocation(decl.name)?.declarations?.find((d) => ts.isFunctionDeclaration(d) && d.body);
      if (body) decl = body;
    }
    // A declaration with no code behind it (`declare function f(): void`, anything in a `.d.ts`) is never run as if it
    // were the code: an empty function or `undefined` in its place would render silently wrong.
    if (isAmbient(decl)) return problem(node, `only a type declaration is available (${path.relative(root, decl.getSourceFile().fileName)}); the library must ship its source`);
    if (ts.isFunctionDeclaration(decl) || ts.isClassDeclaration(decl) || moduleVariable(decl) || ts.isEnumDeclaration(decl) || ts.isExportAssignment(decl) || (ts.isBindingElement(decl) && moduleVariable(bindingRoot(decl))))
      return { k: 'ref', id: idOf(decl) };
    // A JSON module imported by its default export is its value.
    if (ts.isSourceFile(decl) && decl.fileName.endsWith('.json')) return data(fs.readFileSync(decl.fileName, 'utf8'));
    if (ts.isSourceFile(decl)) return nsOf(decl.fileName, node);
    if (ts.isNamespaceImport(decl)) return problem(node, 'namespace import');
    return problem(node, `unsupported reference to ${ts.SyntaxKind[decl.kind]}`);
  };

  const isAmbient = (decl: ts.Node): boolean =>
    decl.getSourceFile().isDeclarationFile || (ts.isFunctionDeclaration(decl) && !decl.body) || (!ts.isSourceFile(decl) && (ts.getCombinedModifierFlags(decl as ts.Declaration) & ts.ModifierFlags.Ambient) !== 0);
  const moduleVariable = (decl: ts.Node): boolean =>
    ts.isVariableDeclaration(decl) && ts.isVariableStatement(decl.parent.parent) && ts.isSourceFile(decl.parent.parent.parent);
  // The declaration a name in a destructuring pattern belongs to (`const { a: { b } } = v` for `b`).
  const bindingRoot = (n: ts.BindingElement): ts.Node => {
    let at: ts.Node = n;
    while (ts.isBindingElement(at) || ts.isObjectBindingPattern(at) || ts.isArrayBindingPattern(at)) at = at.parent;
    return at;
  };
  // The names a destructuring pattern declares, as the binding elements that declare them, in source order.
  const bindingNames = (n: ts.BindingName): ts.BindingElement[] =>
    ts.isIdentifier(n) ? [] : n.elements.flatMap((e) => ts.isOmittedExpression(e) ? [] : ts.isIdentifier(e.name) ? [e] : bindingNames(e.name));

  // ---- modules -----------------------------------------------------------------------------------------------
  // A module's namespace: every export, each standing for the declaration it resolves to (through re-exports).
  const nsOf = (file: string, at: ts.Node): Expr => {
    const id = path.relative(root, file);
    if (out.modules[id]) return { k: 'ns', id };
    out.modules[id] = {};
    if (file.endsWith('.json')) {
      out.modules[id] = { default: data(fs.readFileSync(file, 'utf8')) };
      return { k: 'ns', id };
    }
    // Stylesheets and other assets: imported for their effect on the page, with nothing to read on the server.
    if (!/\.(m|c)?[jt]sx?$/.test(file)) return { k: 'ns', id };
    const sf = sourceOf(file);
    if (!sf) {
      // A module of a library that only another file of the library imports (`import * as c from './constructs.js'`):
      // read as libraries are, from the JavaScript it ships.
      if (fs.existsSync(file) && !/\.d\.[mc]?ts$/.test(file)) {
        delete out.modules[id];
        const lib = libraryFile(file);
        return isCommonJs(lib) ? cjsExports(lib) : libraryNamespace(lib, at);
      }
      return problem(at, `module ${id} is not in the TypeScript program`);
    }
    translatedFiles.add(sf.fileName);
    const c = chk(sf);
    const sym = c.getSymbolAtLocation(sf);
    const exports: Record<string, Expr> = {};
    for (const e of sym ? c.getExportsOfModule(sym) : []) {
      let s = e;
      if (s.flags & ts.SymbolFlags.Alias) s = c.getAliasedSymbol(s);
      const d = s.valueDeclaration ?? s.declarations?.[0];
      if (!d) continue;
      // Types have no value at run time.
      if (ts.isInterfaceDeclaration(d) || ts.isTypeAliasDeclaration(d)) continue;
      if (d.getSourceFile().isDeclarationFile) continue;
      exports[e.name] = ts.isSourceFile(d) ? nsOf(d.fileName, at) : ts.isExportSpecifier(d) || ts.isNamespaceImport(d) || ts.isNamespaceExport(d) ? problem(d, 'export of a namespace') : declRef(d, d);
    }
    out.modules[id] = exports;
    return { k: 'ns', id };
  };
  // Evaluating a module: its classes and variables are created, and its top-level statements run, in order.
  const initOf = (file: string, at: ts.Node): void => {
    const id = path.relative(root, file);
    if (out.inits[id] || !/\.(m|c)?[jt]sx?$/.test(file)) return;
    out.inits[id] = [];
    const sf = sourceOf(file);
    if (!sf) return;
    const list: Expr[] = [];
    // The modules it imports statically are evaluated first, once each, as JavaScript does: a chunk that decorates
    // its classes at its top level is evaluated even when only another dynamically imported chunk imports it.
    for (const dep of staticImportsOf(file)) {
      if (!program.getSourceFile(dep) && !libraryKnown.has(dep)) continue;
      initOf(dep, at);
      list.push({ k: 'import', a: [], ns: nsOf(dep, at) });
    }
    for (const st of sf.statements) {
      if (ts.isClassDeclaration(st) && st.name) list.push({ k: 'ref', id: idOf(st) });
      else if (ts.isEnumDeclaration(st)) list.push({ k: 'ref', id: idOf(st) });
      else if (ts.isVariableStatement(st) && !st.modifiers?.some((m) => m.kind === ts.SyntaxKind.DeclareKeyword)) for (const d of st.declarationList.declarations) { if (ts.isIdentifier(d.name)) list.push({ k: 'ref', id: idOf(d) }); else list.push({ k: 'ref', id: idOf(d) }, ...bindingNames(d.name).map((e): Expr => ({ k: 'ref', id: idOf(e) }))); }
      else if (ts.isExportAssignment(st)) list.push({ k: 'ref', id: idOf(st) });
      else { const e = effect(st); if (e) list.push(e); }
    }
    out.inits[id] = list;
    void at;
  };
  // A top-level statement that does something when the module is evaluated, as an expression: a statement is
  // run as the body of a function called on the spot. Declarations, imports and types are not effects.
  const effect = (st: ts.Statement): Expr | null => {
    // A directive (`'use client'`) does nothing when the module runs.
    if (ts.isExpressionStatement(st) && ts.isStringLiteral(st.expression)) return null;
    if (ts.isExpressionStatement(st)) return expr(st.expression, []);
    if (ts.isImportDeclaration(st) || ts.isImportEqualsDeclaration(st) || ts.isExportDeclaration(st) || ts.isExportAssignment(st)) return null;
    // A class that registers itself (`static readonly registered = Registry.provide(Self)`) is made when its module runs.
    if (ts.isClassDeclaration(st) && st.name && registersItself(st)) return { k: 'ref', id: idOf(st) };
    if (ts.isFunctionDeclaration(st) || ts.isClassDeclaration(st) || ts.isVariableStatement(st) || ts.isEnumDeclaration(st)) return null;
    if (ts.isInterfaceDeclaration(st) || ts.isTypeAliasDeclaration(st) || ts.isModuleDeclaration(st) || ts.isEmptyStatement(st)) return null;
    if (ts.isIfStatement(st) || ts.isIterationStatement(st, false) || ts.isBlock(st) || ts.isTryStatement(st) || ts.isSwitchStatement(st) || ts.isLabeledStatement(st) || ts.isThrowStatement(st)) {
      const own = new Set<string>();
      return { k: 'call', f: { k: 'fn', fn: { params: [], body: stmt(st, [own], own), arrow: true } }, a: [] };
    }
    return problem(st, 'top-level statement');
  };
  // A call that hands the class itself to something, as a registration does: `Registry.provide(Self)`.
  const handsOver = (n: ts.Node, name: string): boolean =>
    ((ts.isCallExpression(n) || ts.isNewExpression(n)) && !!n.arguments?.some((a) => (ts.isIdentifier(a) && a.text === name) || a.kind === ts.SyntaxKind.ThisKeyword))
    || (!ts.isFunctionLike(n) && !!ts.forEachChild(n, (c) => handsOver(c, name) || undefined));
  // A class that acts when its module runs: one with a static block, which is written for exactly that
  // (`static { Translations.register(); }`), or one whose static field hands the class to a call, as a registration
  // does. A static field that only makes a value (`static readonly log = new Logger()`) does not make its class: it
  // waits until something reads it.
  const registersItself = (c: ts.ClassDeclaration): boolean => {
    const name = c.name!.text;
    return c.members.some((m) => ts.isClassStaticBlockDeclaration(m)
      || (ts.isPropertyDeclaration(m) && !!m.modifiers?.some((x) => x.kind === ts.SyntaxKind.StaticKeyword) && !!m.initializer && handsOver(m.initializer, name)));
  };
  // A statically imported module's effects, made once.
  const effectsOf = (file: string): void => {
    const id = path.relative(root, file);
    if (out.effects[id]) return;
    out.effects[id] = [];
    const sf = sourceOf(file);
    if (!sf) return;
    // Its checker binds the file, so every node in it knows its parents (a library file is parsed on its own).
    chk(sf);
    translatedFiles.add(sf.fileName);
    out.effects[id] = sf.statements.map(effect).filter((e): e is Expr => e !== null);
  };
  // The modules a file imports, as its compiled JavaScript does: TypeScript drops an import used only for types,
  // as a bundler does, so that module is not evaluated for it.
  const importsOf = (file: string): string[] => {
    const js = ts.transpileModule(fs.readFileSync(file, 'utf8'), { fileName: file, compilerOptions: { ...optionsFor(file), module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ESNext, jsx: ts.JsxEmit.Preserve, isolatedModules: true, verbatimModuleSyntax: false, noEmit: false, declaration: false, sourceMap: false, inlineSourceMap: false } }).outputText;
    const sf = ts.createSourceFile(file + '.js', js, ts.ScriptTarget.ESNext, false, ts.ScriptKind.JS);
    const list: string[] = [];
    for (const st of sf.statements) {
      const spec = (ts.isImportDeclaration(st) || ts.isExportDeclaration(st)) && st.moduleSpecifier && ts.isStringLiteral(st.moduleSpecifier) ? st.moduleSpecifier.text : null;
      if (spec) list.push(spec);
    }
    return list;
  };
  // Every module an entry's file imports statically, dependencies first, the file itself last: the order
  // JavaScript evaluates them. Libraries (a package's own files), React and the host's modules are left out.
  const bootOrder = (entryFile: string): string[] => {
    const seen = new Set<string>();
    const order: string[] = [];
    const visit = (file: string) => {
      if (seen.has(file)) return;
      seen.add(file);
      for (const target of staticImportsOf(file)) visit(target);
      order.push(file);
    };
    visit(entryFile);
    return order;
  };
  // The program's own code modules a file imports statically, in import order. Libraries (a package's own files),
  // React and the host's modules are left out: libraries run their top level at boot.
  const staticImportsOf = (file: string): string[] => {
    const list: string[] = [];
    for (const spec of importsOf(file)) {
      if (isNodeBuiltin(spec) || REACT_MODULES.has(spec) || linked(spec)) continue;
      const target = moduleFile(spec, file);
      if (!target || /[\\/]node_modules[\\/]/.test(target) || /\.d\.[mc]?ts$/.test(target) || !/\.(m|c)?[jt]sx?$/.test(target)) continue;
      list.push(target);
    }
    return list;
  };
  const moduleFile = (specifier: string, fromFile: string): string | null => {
    const r = ts.resolveModuleName(specifier, fromFile, { ...optionsFor(fromFile), allowJs: true, resolveJsonModule: true }, ts.sys).resolvedModule;
    if (r && !/\.d\.[mc]?ts$/.test(r.resolvedFileName)) return r.resolvedFileName;
    // Assets (styles, images): TypeScript resolves only code, so the importer's path aliases are applied here.
    if (specifier.startsWith('.')) { const f = path.resolve(path.dirname(fromFile), specifier); return fs.existsSync(f) ? f : null; }
    const o = optionsFor(fromFile);
    const base = o.baseUrl ?? (o as any).pathsBasePath ?? path.dirname(fromFile);
    for (const [pat, targets] of Object.entries(o.paths ?? {})) {
      const star = pat.indexOf('*');
      const rest = star < 0 ? (specifier === pat ? '' : null) : specifier.startsWith(pat.slice(0, star)) && specifier.endsWith(pat.slice(star + 1)) ? specifier.slice(star, specifier.length - (pat.length - star - 1)) : null;
      if (rest === null) continue;
      for (const t of targets) { const f = path.resolve(base, t.replace('*', rest)); if (fs.existsSync(f) && fs.statSync(f).isFile()) return f; }
    }
    return null;
  };
  // `import.meta.glob(patterns, { eager })`, expanded here as a bundler does: an object from each matching file's
  // path, relative to the importer, to its namespace (eager) or to a function that imports it.
  const glob = (n: ts.CallExpression): Expr => {
    const [pat, opts] = n.arguments;
    const list = ts.isArrayLiteralExpression(pat) ? pat.elements.map((e) => (e as ts.StringLiteral).text) : ts.isStringLiteral(pat) ? [pat.text] : null;
    if (!list || list.some((x) => typeof x !== 'string')) return problem(n, 'import.meta.glob with patterns that are not literals');
    let eager = false;
    if (opts) {
      if (!ts.isObjectLiteralExpression(opts)) return problem(n, 'import.meta.glob options that are not a literal');
      for (const p of opts.properties) {
        const key = p.name?.getText();
        if (key === 'eager' && ts.isPropertyAssignment(p)) eager = p.initializer.kind === ts.SyntaxKind.TrueKeyword;
        else if (key !== 'eager') return problem(p, `import.meta.glob option ${key}`);
      }
    }
    const dir = path.dirname(n.getSourceFile().fileName);
    const expand = (p: string): string[] => { const m = /\{([^{}]*)\}/.exec(p); return m ? m[1].split(',').flatMap((alt) => expand(p.slice(0, m.index) + alt + p.slice(m.index + m[0].length))) : [p]; };
    const include = new Set<string>();
    for (const p of list.filter((x) => !x.startsWith('!')).flatMap(expand)) for (const f of fs.globSync(p, { cwd: dir })) include.add(path.resolve(dir, f));
    for (const p of list.filter((x) => x.startsWith('!')).flatMap((x) => expand(x.slice(1)))) for (const f of fs.globSync(p, { cwd: dir })) include.delete(path.resolve(dir, f));
    const files = [...include].sort();
    return { k: 'obj', props: files.map((f) => {
      let key = path.relative(dir, f).split(path.sep).join('/');
      if (!key.startsWith('.')) key = './' + key;
      initOf(f, n);
      const ns = nsOf(f, n);
      const v: Expr = eager ? ns : { k: 'fn', fn: { params: [], body: [{ k: 'ret', v: { k: 'import', a: [], ns } }], arrow: true } };
      return { k: 'prop', key: { k: 'lit', v: key }, v };
    }) };
  };

  // ---- expressions -------------------------------------------------------------------------------------------
  const expr = (n: ts.Expression, L: Set<string>[]): Expr => {
    if (ts.isParenthesizedExpression(n) || ts.isAsExpression(n) || ts.isNonNullExpression(n) || ts.isTypeAssertionExpression(n) || ts.isSatisfiesExpression(n) || ts.isExpressionWithTypeArguments(n)) return expr((n as any).expression, L);
    // `import.meta.url`: the module's place under the root, as a file URL. What the module reads beside itself
    // through it is shipped with the program.
    if (ts.isPropertyAccessExpression(n) && ts.isMetaProperty(n.expression) && n.expression.keywordToken === ts.SyntaxKind.ImportKeyword && n.name.text === 'url') {
      const file = n.getSourceFile().fileName;
      shipFilesBeside(n.getSourceFile());
      return { k: 'lit', v: 'file:///' + path.relative(root, file).split(path.sep).map(encodeURIComponent).join('/') };
    }
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) return stringLit(n.text, n);
    if (ts.isNumericLiteral(n)) return { k: 'lit', v: Number(n.text) };
    // `0x1Fn`, `1_000n`: the digits in base 10, which the runtime reads as a BigInt.
    if (ts.isBigIntLiteral(n)) return { k: 'bigint', v: BigInt(n.text.replace(/_/g, '').slice(0, -1)).toString() };
    if (n.kind === ts.SyntaxKind.TrueKeyword) return { k: 'lit', v: true };
    if (n.kind === ts.SyntaxKind.FalseKeyword) return { k: 'lit', v: false };
    if (n.kind === ts.SyntaxKind.NullKeyword) return { k: 'lit', v: null };
    if (n.kind === ts.SyntaxKind.ThisKeyword) return { k: 'this' };
    if (n.kind === ts.SyntaxKind.SuperKeyword) return { k: 'super' };
    // `yield` is a reserved word in strict code, which a module is: never a name.
    if (ts.isIdentifier(n) && n.text === 'yield') return problem(n, 'yield used as a name in strict code');
    if (ts.isIdentifier(n)) return n.text === 'undefined' ? { k: 'undef' } : resolveIdent(n, L);
    if (ts.isRegularExpressionLiteral(n)) return regexLiteral(n);
    if (ts.isTemplateExpression(n)) return { k: 'tpl', parts: [templateText(n.head), ...n.templateSpans.flatMap((s) => [expr(s.expression, L), templateText(s.literal)])] };
    if (ts.isPropertyAccessExpression(n) || ts.isElementAccessExpression(n)) {
      const missing = missingMember(n);
      if (missing) return problem(used(n), `${missing} is not implemented in lyite`);
    }
    if (ts.isPropertyAccessExpression(n)) {
      if (ts.isPrivateIdentifier(n.name)) return { k: 'get', o: expr(n.expression, L), p: { k: 'lit', v: n.name.text }, opt: false };
      return { k: 'get', o: expr(n.expression, L), p: { k: 'lit', v: n.name.text }, opt: !!n.questionDotToken, chain: isOptionalChain(n) };
    }
    if (ts.isElementAccessExpression(n)) return { k: 'get', o: expr(n.expression, L), p: expr(n.argumentExpression, L), opt: !!n.questionDotToken, chain: isOptionalChain(n) };
    if (ts.isCallExpression(n) && n.expression.kind === ts.SyntaxKind.ImportKeyword) {
      const spec = n.arguments[0];
      if (spec && (ts.isStringLiteral(spec) || ts.isNoSubstitutionTemplateLiteral(spec))) {
        const file = moduleFile(spec.text, n.getSourceFile().fileName);
        if (file) { initOf(file, n); return { k: 'import', a: [], ns: nsOf(file, n) }; }
      }
      return { k: 'import', a: args(n.arguments, L) };
    }
    if (ts.isCallExpression(n) && ts.isPropertyAccessExpression(n.expression) && ts.isMetaProperty(n.expression.expression) && n.expression.name.text === 'glob') return glob(n);
    if (ts.isCallExpression(n)) {
      if (n.expression.kind === ts.SyntaxKind.SuperKeyword) return { k: 'super-call', a: args(n.arguments, L) };
      return { k: 'call', f: expr(n.expression, L), a: args(n.arguments, L), opt: !!n.questionDotToken, chain: isOptionalChain(n) };
    }
    if (ts.isNewExpression(n)) return { k: 'new', f: expr(n.expression, L), a: args(n.arguments ?? ts.factory.createNodeArray(), L) };
    if (ts.isConditionalExpression(n)) return { k: 'cond', c: expr(n.condition, L), t: expr(n.whenTrue, L), e: expr(n.whenFalse, L) };
    if (ts.isPrefixUnaryExpression(n)) {
      const op = ts.tokenToString(n.operator)!;
      if (op === '++' || op === '--') return { k: 'update', op, prefix: true, t: target(n.operand, L) };
      return { k: 'un', op, a: expr(n.operand, L) };
    }
    if (ts.isPostfixUnaryExpression(n)) return { k: 'update', op: ts.tokenToString(n.operator)!, prefix: false, t: target(n.operand, L) };
    if (ts.isTypeOfExpression(n)) return { k: 'un', op: 'typeof', a: expr(n.expression, L) };
    if (ts.isVoidExpression(n)) return { k: 'seq', items: [expr(n.expression, L), { k: 'undef' }] };
    if (ts.isDeleteExpression(n)) return { k: 'delete', t: target(n.expression, L) };
    if (ts.isBinaryExpression(n)) {
      const op = n.operatorToken.kind;
      if (op === ts.SyntaxKind.EqualsToken) return { k: 'assign', op: '=', t: target(n.left, L), v: expr(n.right, L) };
      const text = ts.tokenToString(op)!;
      if (/^(\+|-|\*|\/|%|\*\*|&&|\|\||\?\?|<<|>>|>>>|&|\||\^)=$/.test(text)) return { k: 'assign', op: text, t: target(n.left, L), v: expr(n.right, L) };
      if (op === ts.SyntaxKind.CommaToken) return { k: 'seq', items: [expr(n.left, L), expr(n.right, L)] };
      const run = operatorRun(n);
      if (run) return { k: 'chain', op: text, items: run.map((x) => expr(x, L)) };
      if (text === '&&' || text === '||' || text === '??') return { k: 'logic', op: text, a: expr(n.left, L), b: expr(n.right, L) };
      return { k: 'bin', op: text, a: expr(n.left, L), b: expr(n.right, L) };
    }
    if (ts.isArrayLiteralExpression(n)) return { k: 'arr', items: n.elements.map((e) => ts.isSpreadElement(e) ? { k: 'spread', v: expr(e.expression, L) } : ts.isOmittedExpression(e) ? { k: 'undef' } : expr(e, L)) };
    if (ts.isObjectLiteralExpression(n)) return { k: 'obj', props: n.properties.map((p) => objProp(p, L)) };
    // A function expression's own name is a binding inside the function only: `var f = function g() { return g; }`.
    if (ts.isFunctionExpression(n) && n.name && readsOwnName(n)) {
      const name = n.name.text;
      return { k: 'call', f: { k: 'fn', fn: { params: [], body: [{ k: 'let', pat: { k: 'id', n: name }, v: { k: 'fn', fn: { ...fn(n, [...L, new Set([name])], false), name } } }, { k: 'ret', v: { k: 'var', n: name } }], arrow: true } }, a: [] };
    }
    if (ts.isArrowFunction(n) || ts.isFunctionExpression(n)) return named({ k: 'fn', fn: fn(n, L, ts.isArrowFunction(n)) }, n.name?.text);
    // `String.raw` (or a name for it) applied to a template: the text as written, with the values in it.
    if (ts.isTaggedTemplateExpression(n) && isStringRaw(n.tag)) {
      const t = n.template;
      // The raw text as the language reads it: each line break is `\n`.
      const raw = (p: ts.TemplateLiteralLikeNode) => (p.rawText ?? p.text).replace(/\r\n?/g, '\n');
      if (ts.isNoSubstitutionTemplateLiteral(t)) return { k: 'lit', v: raw(t) };
      return { k: 'tpl', parts: [raw(t.head), ...t.templateSpans.flatMap((s) => [expr(s.expression, L), raw(s.literal)])] };
    }
    if (ts.isTaggedTemplateExpression(n)) return taggedTemplate(n, L);
    if (ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n) || ts.isJsxFragment(n)) return jsx(n, L);
    if (ts.isSpreadElement(n)) return { k: 'spread', v: expr(n.expression, L) };
    if (ts.isClassExpression(n)) {
      if (!n.name) return { k: 'class', cls: cls(n, L) };
      // A class expression's own name is a binding inside the class only: `const A = class B { m() { return B; } }`.
      const name = n.name.text;
      return { k: 'call', f: { k: 'fn', fn: { params: [], body: [{ k: 'let', pat: { k: 'id', n: name }, v: { k: 'class', cls: { ...cls(n, [...L, new Set([name])]), selfName: name, name } } }, { k: 'ret', v: { k: 'var', n: name } }], arrow: true } }, a: [] };
    }
    // Asynchronous code is translated as it is; the server refuses it only if a render actually reaches it.
    if (ts.isAwaitExpression(n)) return { k: 'await', v: expr(n.expression, L) };
    // `yield` stops the generator's body where it is; `yield*` hands every step to another iterator.
    if (ts.isYieldExpression(n)) {
      const misplaced = yieldMisplaced(n);
      if (misplaced) return problem(n, misplaced);
      // `yield` then `*` on the next line: no line break may come between them.
      if (!n.expression && ts.isBinaryExpression(n.parent) && n.parent.left === n && n.parent.operatorToken.kind === ts.SyntaxKind.AsteriskToken) return problem(n, 'yield* split across lines');
      // The parser ends a statement at a bare `yield` it cannot continue: `yield` then `*` on the next line, or
      // `yield:` as a label. Neither is a program.
      if (!n.expression && ts.isExpressionStatement(n.parent) && /^\s*[*:]/.test(n.getSourceFile().text.slice(n.end))) return problem(n, 'yield followed by what cannot follow it');
    }
    if (ts.isYieldExpression(n)) return { k: 'yield', ...(n.expression ? { v: expr(n.expression, L) } : {}), ...(n.asteriskToken ? { d: true } : {}) };
    if (ts.isCallExpression(n) && n.expression.kind === ts.SyntaxKind.ImportKeyword) return { k: 'import', a: args(n.arguments, L) };
    return problem(n, `unsupported expression ${ts.SyntaxKind[n.kind]}`);
  };
  // Why a `yield` cannot stand where it is written, or null: only the body of a generator may hold one.
  const yieldMisplaced = (n: ts.YieldExpression): string | null => {
    for (let p: ts.Node = n; p.parent; p = p.parent) {
      const parent = p.parent;
      if (ts.isPropertyDeclaration(parent) || ts.isClassStaticBlockDeclaration(parent)) return 'yield in a class field or static block';
      if (ts.isFunctionLike(parent)) {
        if (!(parent as ts.FunctionLikeDeclaration).asteriskToken) return 'yield outside a generator';
        if (ts.isParameter(p)) return 'yield in the parameters of a generator';
        return null;
      }
    }
    return 'yield outside a generator';
  };
  // Whether a named function expression refers to itself by its name.
  const readsOwnName = (n: ts.FunctionExpression): boolean => {
    const name = n.name!.text;
    let found = false;
    const walk = (x: ts.Node): void => { if (found) return; if (ts.isIdentifier(x) && x.text === name && x !== n.name && chk(x).getSymbolAtLocation(x)?.valueDeclaration === n) { found = true; return; } ts.forEachChild(x, walk); };
    if (n.body) walk(n.body);
    return found;
  };
  // `String.raw`, or a module constant that is it (`const css = String.raw`).
  const isStringRaw = (tag: ts.Expression, depth = 0): boolean => {
    if (ts.isPropertyAccessExpression(tag)) return ts.isIdentifier(tag.expression) && tag.expression.text === 'String' && tag.name.text === 'raw';
    if (!ts.isIdentifier(tag) || depth > 4) return false;
    const d = chk(tag).getSymbolAtLocation(tag)?.valueDeclaration;
    return !!d && ts.isVariableDeclaration(d) && !!d.initializer && !!(d.parent.flags & ts.NodeFlags.Const) && isStringRaw(d.initializer, depth + 1);
  };
  // ---- strings the runtime cannot hold -------------------------------------------------------------------------
  // A JavaScript string is UTF-16 and may hold half of a surrogate pair on its own (`'\uD800'`); a lyite string is
  // Unicode text and cannot. Such a literal is named here, where it is written, instead of the program failing to load.
  const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/;
  const stringLit = (text: string, at: ts.Node): Expr => (LONE_SURROGATE.test(text) ? problem(at, 'a string with a lone UTF-16 surrogate, which lyite strings cannot hold') : { k: 'lit', v: text });
  // A piece of a template's text: a string in the `tpl` parts, or the problem in its place.
  const templateText = (p: ts.TemplateLiteralLikeNode): string | Expr => (LONE_SURROGATE.test(p.text) ? stringLit(p.text, p) : p.text);

  // ---- long runs of one operator ------------------------------------------------------------------------------
  // `a || b || c || …` parses as `((a || b) || c) || …`, one level deeper per operand; a program's loader reads
  // nesting only so deep, and a parser's generated code can chain a hundred conditions. A run longer than
  // LONG_RUN operands is written flat, as `chain`, evaluated left to right exactly as the nested form is.
  const LONG_RUN = 16;
  const operatorRun = (n: ts.BinaryExpression): ts.Expression[] | null => {
    const kind = n.operatorToken.kind;
    const operands: ts.Expression[] = [n.right];
    let at: ts.Expression = n.left;
    while (ts.isBinaryExpression(at) && at.operatorToken.kind === kind) { operands.push(at.right); at = at.left; }
    operands.push(at);
    return operands.length > LONG_RUN ? operands.reverse() : null;
  };

  // ---- tagged templates ----------------------------------------------------------------------------------------
  // `tag\`a${x}b\`` calls the tag with the template's strings, then the values. The strings are one array per place
  // in the source, made the first time that place runs and the same array every time after (GetTemplateObject): the
  // cooked texts, frozen, with the raw texts as a frozen, non-enumerable `raw`. A text with an escape that is not
  // valid cooks to `undefined`, as a tag may be given one (`String.raw\`\unicode\``).
  const taggedTemplate = (n: ts.TaggedTemplateExpression, L: Set<string>[]): Expr => {
    const t = n.template;
    const pieces = ts.isNoSubstitutionTemplateLiteral(t) ? [t] : [t.head, ...t.templateSpans.map((s) => s.literal)];
    const values = ts.isNoSubstitutionTemplateLiteral(t) ? [] : t.templateSpans.map((s) => expr(s.expression, L));
    return { k: 'call', f: expr(n.tag, L), a: [templateObject(n, pieces), ...values] };
  };
  const templateObject = (n: ts.TaggedTemplateExpression, pieces: ts.TemplateLiteralLikeNode[]): Expr => {
    const sf = n.getSourceFile();
    const id = `${path.relative(root, sf.fileName)}#\`@${n.template.getStart(sf)}`;
    if (!out.globals[id]) {
      const invalid = (p: ts.TemplateLiteralLikeNode) => ((p as any).templateFlags ?? 0) & ts.TokenFlags.ContainsInvalidEscape;
      const cooked: Expr[] = pieces.map((p) => (invalid(p) ? { k: 'undef' } : stringLit(p.text, p)));
      // The raw text as written, with each line break made `\n`, as the language reads it.
      const raw: Expr[] = pieces.map((p) => stringLit((p.rawText ?? p.text).replace(/\r\n?/g, '\n'), p));
      const object = (name: string, a: Expr[]): Expr => ({ k: 'call', f: { k: 'get', o: { k: 'global', n: 'Object' }, p: { k: 'lit', v: name } }, a });
      const strings = object('defineProperty', [{ k: 'arr', items: cooked }, { k: 'lit', v: 'raw' }, { k: 'obj', props: [{ k: 'prop', key: { k: 'lit', v: 'value' }, v: object('freeze', [{ k: 'arr', items: raw }]) }] }]);
      out.globals[id] = { init: object('freeze', [strings]) };
      encoded(id);
    }
    return { k: 'ref', id };
  };
  const isOptionalChain = (n: ts.Node) => !!(n.flags & ts.NodeFlags.OptionalChain);
  const args = (list: ts.NodeArray<ts.Expression>, L: Set<string>[]) => list.map((a) => ts.isSpreadElement(a) ? { k: 'spread', v: expr(a.expression, L) } : expr(a, L));
  const target = (n: ts.Expression, L: Set<string>[]): Expr => {
    if (ts.isParenthesizedExpression(n) || ts.isNonNullExpression(n) || ts.isAsExpression(n)) return target((n as any).expression, L);
    if (ts.isIdentifier(n) && n.text === 'yield') return problem(n, 'yield used as a name in strict code');
    if (ts.isIdentifier(n)) return L.some((s) => s.has(n.text)) ? { k: 'var', n: n.text } : resolveIdent(n, L);
    if (ts.isPropertyAccessExpression(n) || ts.isElementAccessExpression(n)) return expr(n, L);
    if (ts.isArrayLiteralExpression(n) || ts.isObjectLiteralExpression(n)) return { k: 'pattern', pat: assignPattern(n, L) };
    return problem(n, 'unsupported assignment target');
  };
  // The left side of a destructuring assignment: each leaf is any assignable place, not a new name.
  const assignPattern = (n: ts.Expression, L: Set<string>[]): Pattern => {
    if (ts.isParenthesizedExpression(n)) return assignPattern(n.expression, L);
    const withDefault = (e: ts.Expression) => ts.isBinaryExpression(e) && e.operatorToken.kind === ts.SyntaxKind.EqualsToken ? { pat: assignPattern(e.left, L), def: expr(e.right, L) } : { pat: assignPattern(e, L) };
    if (ts.isArrayLiteralExpression(n)) {
      const items: ({ pat: Pattern; def?: Expr } | null)[] = []; let rest: Pattern | undefined;
      for (const e of n.elements) {
        if (ts.isSpreadElement(e) && (e !== n.elements[n.elements.length - 1] || n.elements.hasTrailingComma)) problem(e, 'rest element that is not last');
        if (ts.isSpreadElement(e) && ts.isBinaryExpression(e.expression) && e.expression.operatorToken.kind === ts.SyntaxKind.EqualsToken) problem(e, 'rest element with an initializer');
        if (ts.isOmittedExpression(e)) items.push(null);
        else if (ts.isSpreadElement(e)) rest = assignPattern(e.expression, L);
        else items.push(withDefault(e));
      }
      return { k: 'arr', items, ...restOf(rest) };
    }
    if (ts.isObjectLiteralExpression(n)) {
      const props: PatternProp[] = []; let rest: Pattern | undefined;
      for (const p of n.properties) {
        if (ts.isSpreadAssignment(p)) rest = assignPattern(p.expression, L);
        else if (ts.isShorthandPropertyAssignment(p)) props.push({ key: p.name.text, pat: assignPattern(p.name, L), def: p.objectAssignmentInitializer ? expr(p.objectAssignmentInitializer, L) : undefined });
        else if (ts.isPropertyAssignment(p)) props.push({ ...patternKey(p.name, L), ...withDefault(p.initializer) });
        else problem(p, 'destructuring member');
      }
      return { k: 'obj', props, ...restOf(rest) };
    }
    if (ts.isIdentifier(n) && L.some((s) => s.has(n.text))) return { k: 'id', n: n.text };
    return { k: 'target', t: target(n, L) };
  };
  // ---- destructuring: computed names and rest patterns ---------------------------------------------------------
  // The name a property of a pattern reads: written out (`{ a: x }`, `{ 'a-b': x }`, `{ 1: x }`), or computed
  // (`{ [k]: x }`), which is evaluated when the pattern binds.
  const patternKey = (name: ts.PropertyName, L: Set<string>[]): { key: string } | { ck: Expr } => {
    if (ts.isComputedPropertyName(name)) return { ck: expr(name.expression, L) };
    if (ts.isNumericLiteral(name)) return { key: String(Number(name.text)) };
    if (ts.isIdentifier(name) || ts.isStringLiteral(name) || ts.isNoSubstitutionTemplateLiteral(name) || ts.isPrivateIdentifier(name)) return { key: name.text };
    if (ts.isBigIntLiteral(name)) return { key: BigInt(name.text.slice(0, -1)).toString() };
    problem(name, 'destructuring member');
    return { key: '' };
  };
  // A `...rest` of a pattern: a plain name stays a name; anything else (`...[a, b]`, `...o.p`) is a pattern of its own.
  const restOf = (rest: Pattern | undefined): { rest?: string; rp?: Pattern } =>
    !rest ? {} : rest.k === 'id' ? { rest: rest.n } : { rp: rest };

  const propName = (name: ts.PropertyName, L: Set<string>[]): Expr => {
    if (ts.isIdentifier(name) || ts.isPrivateIdentifier(name)) return { k: 'lit', v: name.text };
    if (ts.isStringLiteral(name)) return stringLit(name.text, name);
    if (ts.isNumericLiteral(name)) return { k: 'lit', v: name.text };
    if (ts.isComputedPropertyName(name)) return expr(name.expression, L);
    return problem(name, 'property name');
  };
  const objProp = (p: ts.ObjectLiteralElementLike, L: Set<string>[]): Expr => {
    if (ts.isPropertyAssignment(p)) return { k: 'prop', key: propName(p.name, L), v: expr(p.initializer, L) };
    if (ts.isShorthandPropertyAssignment(p)) return { k: 'prop', key: { k: 'lit', v: p.name.text }, v: resolveOrLocal(p.name, L) };
    if (ts.isSpreadAssignment(p)) return { k: 'spread', v: expr(p.expression, L) };
    // A method or accessor is no constructor: it has no `prototype`, and `new` refuses it.
    if (ts.isMethodDeclaration(p)) return { k: 'prop', key: propName(p.name, L), v: { k: 'fn', fn: { ...fn(p, L, false), method: true } } };
    if (ts.isGetAccessorDeclaration(p)) return { k: 'getter', key: propName(p.name, L), fn: { ...fn(p, L, false), method: true } };
    if (ts.isSetAccessorDeclaration(p)) return { k: 'setter', key: propName(p.name, L), fn: { ...fn(p, L, false), method: true } };
    return problem(p, 'object member');
  };
  const resolveOrLocal = (id: ts.Identifier, L: Set<string>[]): Expr => {
    if (L.some((s) => s.has(id.text))) return { k: 'var', n: id.text };
    // `{ name }`: the checker's symbol at `name` is the property; the value is the symbol it refers to.
    return resolveIdent(id, L, chk(id).getShorthandAssignmentValueSymbol(id.parent));
  };

  // ---- JSX ---------------------------------------------------------------------------------------------------
  const jsx = (n: ts.JsxElement | ts.JsxSelfClosingElement | ts.JsxFragment, L: Set<string>[]): Expr => {
    if (ts.isJsxFragment(n)) return { k: 'el', type: { k: 'react', n: 'Fragment' }, props: [], children: children(n.children, L) };
    const open = ts.isJsxElement(n) ? n.openingElement : n;
    const tagText = open.tagName.getText();
    const type: Expr = /^[a-z]/.test(tagText) && !tagText.includes('.') ? { k: 'lit', v: tagText } : expr(open.tagName as ts.Expression, L);
    const props: Expr[] = open.attributes.properties.map((a) => {
      if (ts.isJsxSpreadAttribute(a)) return { k: 'spread', v: expr(a.expression, L) };
      const name = a.name.getText();
      const v: Expr = !a.initializer ? { k: 'lit', v: true } : ts.isStringLiteral(a.initializer) ? { k: 'lit', v: decodeEntities(a.initializer.text) } : ts.isJsxExpression(a.initializer) ? (a.initializer.expression ? expr(a.initializer.expression, L) : { k: 'undef' }) : expr(a.initializer as any, L);
      return { k: 'prop', key: { k: 'lit', v: name }, v };
    });
    return { k: 'el', type, props, children: ts.isJsxElement(n) ? children(n.children, L) : [] };
  };
  const children = (list: ts.NodeArray<ts.JsxChild>, L: Set<string>[]): Expr[] => {
    const out: Expr[] = [];
    for (const c of list) {
      if (ts.isJsxText(c)) { const t = jsxText(c.text); if (t) out.push({ k: 'lit', v: t }); }
      else if (ts.isJsxExpression(c)) { if (c.expression) out.push(c.dotDotDotToken ? { k: 'spread', v: expr(c.expression, L) } : expr(c.expression, L)); }
      else out.push(jsx(c as any, L));
    }
    return out;
  };

  // ---- statements and functions ------------------------------------------------------------------------------
  const pattern = (n: ts.BindingName | ts.ObjectLiteralExpression | ts.ArrayLiteralExpression, L: Set<string>[], declare: Set<string> | null): Pattern => {
    if (ts.isIdentifier(n)) { declare?.add(n.text); return { k: 'id', n: n.text }; }
    if (ts.isObjectBindingPattern(n)) {
      const props: PatternProp[] = []; let rest: Pattern | undefined;
      for (const e of n.elements) {
        if (e.dotDotDotToken) { rest = pattern(e.name, L, declare); continue; }
        const key = e.propertyName ? patternKey(e.propertyName, L) : { key: (e.name as ts.Identifier).text };
        props.push({ ...key, pat: pattern(e.name, L, declare), def: e.initializer ? expr(e.initializer, L) : undefined });
      }
      return { k: 'obj', props, ...restOf(rest) };
    }
    if (ts.isArrayBindingPattern(n)) {
      const items: ({ pat: Pattern; def?: Expr } | null)[] = []; let rest: Pattern | undefined;
      for (const e of n.elements) {
        if (ts.isOmittedExpression(e)) { items.push(null); continue; }
        if (e.dotDotDotToken && (e !== n.elements[n.elements.length - 1] || n.elements.hasTrailingComma)) problem(e, 'rest element that is not last');
        if (e.dotDotDotToken && e.initializer) problem(e, 'rest element with an initializer');
        if (e.dotDotDotToken) { rest = pattern(e.name, L, declare); continue; }
        items.push({ pat: pattern(e.name, L, declare), def: e.initializer ? expr(e.initializer, L) : undefined });
      }
      return { k: 'arr', items, ...restOf(rest) };
    }
    problem(n, 'assignment pattern');
    return { k: 'id', n: '_' };
  };
  const fn = (n: ts.FunctionLikeDeclaration, outer: Set<string>[], arrow: boolean): Fn => {
    const f = fnOf(n, outer, arrow);
    const src = srcOf(n);
    return src ? { ...f, src } : f;
  };
  const fnOf = (n: ts.FunctionLikeDeclaration, outer: Set<string>[], arrow: boolean): Fn => {
    const scope = new Set<string>(['arguments']);
    const L = [...outer, scope];
    // Every parameter is the function's own from the start: a default may read one written before or after it, which
    // is a ReferenceError until that parameter has its value (its temporal dead zone), as in JavaScript.
    for (const p of n.parameters) for (const name of declaredNames(p.name)) if (name !== 'this') scope.add(name);
    const params: Param[] = n.parameters.filter((p) => !(ts.isIdentifier(p.name) && p.name.text === 'this')).map((p) => ({ pat: pattern(p.name, L, scope), def: p.initializer ? expr(p.initializer, L) : undefined, rest: !!p.dotDotDotToken }));
    const isAsync = !!n.modifiers?.some((m) => m.kind === ts.SyntaxKind.AsyncKeyword);
    if (isAsync || n.asteriskToken) {
      const f = fnOf({ ...n, modifiers: undefined, asteriskToken: undefined } as any, outer, arrow);
      return { ...f, ...(isAsync ? { async: true } : {}), ...(n.asteriskToken ? { gen: true } : {}) } as Fn;
    }
    if (!n.body) return { params, body: [] };
    // Only a function that reads `arguments` gets them: making the list costs every other call.
    const args = !arrow && readsArguments(n) ? { args: true } : {};
    if (ts.isBlock(n.body)) {
      // A `var` inside a block, a loop or a `catch` belongs to the whole function: declared at its top, and
      // assigned where it is written. One at the top of the body is a declaration of the function's scope already.
      // A default that reads a name the body declares reads the one outside: the body's declarations are in a scope
      // of their own, below the parameters', as JavaScript gives a function whose parameters have expressions.
      const own = separateBody(n) ? new Set<string>() : scope;
      const inner = own === scope ? L : [...L, own];
      const vars = [...new Set([...nestedVars(n.body.statements), ...readBefore(n.body.statements)])].filter((name) => !scope.has(name) && !own.has(name));
      for (const name of vars) own.add(name);
      const top: Stmt[] = vars.map((name) => ({ k: 'let', pat: { k: 'id', n: name }, v: { k: 'undef' } }));
      // `var a;` naming a parameter declares nothing new: `a` keeps the argument (`let a` there would not compile).
      const paramNames = new Set(n.parameters.flatMap((p) => declaredNames(p.name)));
      const body = [...top, ...block(n.body.statements, inner, own)].filter((st) => !(st.k === 'let' && st.pat.k === 'id' && paramNames.has(st.pat.n) && st.v.k === 'undef'));
      return { params, body: own === scope ? body : [{ k: 'block', body }], arrow, ...args };
    }
    return { params, body: [{ k: 'ret', v: expr(n.body, L) }], arrow, ...args };
  };
  // Whether a function's body must have a scope of its own: a parameter's default reads a name the body declares.
  const separateBody = (n: ts.FunctionLikeDeclaration): boolean => {
    if (!n.body || !ts.isBlock(n.body) || !n.parameters.some((p) => p.initializer)) return false;
    const read = new Set<string>();
    const walk = (x: ts.Node): void => { if (ts.isIdentifier(x)) read.add(x.text); ts.forEachChild(x, walk); };
    for (const p of n.parameters) if (p.initializer) walk(p.initializer);
    const params = new Set(n.parameters.flatMap((p) => declaredNames(p.name)));
    const declared = new Set<string>(nestedVars(n.body.statements));
    hoist(n.body.statements, declared);
    return [...declared].some((name) => read.has(name) && !params.has(name));
  };
  const hoist = (list: ts.NodeArray<ts.Statement>, scope: Set<string>) => {
    for (const s of list) {
      if (ts.isFunctionDeclaration(s) && s.name) scope.add(s.name.text);
      if (ts.isClassDeclaration(s) && s.name) scope.add(s.name.text);
      // Every name the block declares is its own from the start: a function written above a declaration may read it
      // when it is called, after the declaration ran (`function f() { return later } const later = 1`).
      if (ts.isVariableStatement(s)) for (const d of s.declarationList.declarations) for (const name of declaredNames(d.name)) scope.add(name);
    }
  };
  const declaredNames = (n: ts.BindingName): string[] =>
    ts.isIdentifier(n) ? [n.text] : n.elements.flatMap((e) => ts.isOmittedExpression(e) ? [] : declaredNames(e.name));
  const isVar = (list: ts.VariableDeclarationList) => !(list.flags & (ts.NodeFlags.Let | ts.NodeFlags.Const | ts.NodeFlags.Using | ts.NodeFlags.AwaitUsing));
  // The `var` declarations of a function that are not statements of its body itself: inside blocks, loops, a
  // `switch`, a `try`. Functions and classes inside have their own.
  const movedVars = new WeakSet<ts.VariableDeclarationList>();
  // A function's `name` where it is written: a function or arrow without one of its own takes the variable's.
  const named = (e: Expr, name: string | undefined): Expr =>
    name === undefined ? e
      : e.k === 'fn' && !(e.fn as Fn).name ? { ...e, fn: { ...(e.fn as Fn), name } }
      : e.k === 'class' && !(e.cls as Cls).name ? { ...e, cls: { ...(e.cls as Cls), name } }
      : e;
  // The `var` statements at the top of a function body whose names code above them reads (a function declared
  // earlier, a `typeof`): declared at the function's top as well, so that read finds `undefined`, as hoisting gives.
  const readBefore = (body: ts.NodeArray<ts.Statement>): string[] => {
    const first = new Map<string, number>();
    const walk = (node: ts.Node): void => {
      if (ts.isIdentifier(node)) {
        const p = node.parent;
        const declaring = (ts.isVariableDeclaration(p) || ts.isBindingElement(p) || ts.isParameter(p)) && p.name === node;
        const member = (ts.isPropertyAccessExpression(p) || ts.isPropertyAssignment(p)) && p.name === node;
        if (!declaring && !member && !first.has(node.text)) first.set(node.text, node.pos);
      }
      ts.forEachChild(node, walk);
    };
    for (const st of body) walk(st);
    // A function declared under the same name already holds it from the start; hoisting the var would hide it.
    const functions = new Set(body.flatMap((st) => (ts.isFunctionDeclaration(st) && st.name ? [st.name.text] : [])));
    const names: string[] = [];
    for (const st of body) {
      if (!ts.isVariableStatement(st) || !isVar(st.declarationList)) continue;
      const declared = st.declarationList.declarations.flatMap((d) => declaredNames(d.name));
      if (!declared.some((name) => !functions.has(name) && (first.get(name) ?? Infinity) < st.end)) continue;
      movedVars.add(st.declarationList);
      for (const name of declared) if (!functions.has(name) && !names.includes(name)) names.push(name);
    }
    return names;
  };
  const nestedVars = (body: ts.NodeArray<ts.Statement>): string[] => {
    const names: string[] = [];
    const walk = (node: ts.Node, nested: boolean): void => {
      if (ts.isFunctionLike(node) || ts.isClassLike(node)) return;
      if (ts.isVariableDeclarationList(node) && isVar(node) && nested) {
        movedVars.add(node);
        for (const d of node.declarations) for (const name of declaredNames(d.name)) if (!names.includes(name)) names.push(name);
      }
      ts.forEachChild(node, (child) => walk(child, nested || !(ts.isVariableStatement(node) && body.includes(node))));
    };
    for (const s of body) walk(s, false);
    return names;
  };
  const block = (list: ts.NodeArray<ts.Statement>, L: Set<string>[], scope?: Set<string>): Stmt[] => {
    const own = scope ?? new Set<string>();
    const inner = scope ? L : [...L, own];
    hoist(list, own);
    return list.flatMap((s) => stmt(s, inner, own));
  };
  const stmt = (s: ts.Statement, L: Set<string>[], scope: Set<string>): Stmt[] => {
    if (ts.isVariableStatement(s)) return decls(s.declarationList, L, scope);
    if (ts.isReturnStatement(s)) return [{ k: 'ret', v: s.expression ? expr(s.expression, L) : { k: 'undef' } }];
    if (ts.isExpressionStatement(s)) return [{ k: 'expr', v: expr(s.expression, L) }];
    if (ts.isIfStatement(s)) return [{ k: 'if', c: expr(s.expression, L), t: sub(s.thenStatement, L), e: s.elseStatement ? sub(s.elseStatement, L) : [] }];
    if (ts.isBlock(s)) return [{ k: 'block', body: block(s.statements, L) }];
    if (ts.isForOfStatement(s) || ts.isForInStatement(s)) {
      const scope2 = new Set<string>(); const L2 = [...L, scope2];
      const init = s.initializer;
      // A head that is not a declaration assigns each value to a place or a pattern of places.
      const pat: Pattern = !ts.isVariableDeclarationList(init) ? targets(assignPattern(init as ts.Expression, L))
        : movedVars.has(init) ? targets(pattern(init.declarations[0].name, L2, null)) : pattern(init.declarations[0].name, L2, scope2);
      const aw = ts.isForOfStatement(s) && s.awaitModifier ? { await: true } : {};
      return [{ k: ts.isForOfStatement(s) ? 'for-of' : 'for-in', pat, of: expr(s.expression, L), body: sub(s.statement, L2), ...aw }];
    }
    if (ts.isForStatement(s)) {
      const scope2 = new Set<string>(); const L2 = [...L, scope2];
      const init: Stmt[] = !s.initializer ? [] : ts.isVariableDeclarationList(s.initializer) ? decls(s.initializer, L2, scope2) : [{ k: 'expr', v: expr(s.initializer, L2) }];
      return [{ k: 'for', init, c: s.condition ? expr(s.condition, L2) : { k: 'lit', v: true }, step: s.incrementor ? expr(s.incrementor, L2) : { k: 'undef' }, body: sub(s.statement, L2) }];
    }
    if (ts.isWhileStatement(s)) return [{ k: 'while', c: expr(s.expression, L), body: sub(s.statement, L) }];
    if (ts.isDoStatement(s)) return [{ k: 'do', c: expr(s.expression, L), body: sub(s.statement, L) }];
    if (ts.isBreakStatement(s)) return [{ k: 'break', label: s.label?.text }];
    if (ts.isContinueStatement(s)) return [{ k: 'continue', label: s.label?.text }];
    if (ts.isThrowStatement(s)) return [{ k: 'throw', v: expr(s.expression!, L) }];
    if (ts.isTryStatement(s)) {
      const scope2 = new Set<string>(); const L2 = [...L, scope2];
      const param = s.catchClause?.variableDeclaration ? pattern(s.catchClause.variableDeclaration.name, L2, scope2) : undefined;
      return [{ k: 'try', body: block(s.tryBlock.statements, L), param, handler: s.catchClause ? block(s.catchClause.block.statements, L2) : undefined, fin: s.finallyBlock ? block(s.finallyBlock.statements, L) : undefined }];
    }
    if (ts.isSwitchStatement(s)) {
      const scope2 = new Set<string>(); const L2 = [...L, scope2];
      return [{ k: 'switch', v: expr(s.expression, L), cases: s.caseBlock.clauses.map((c) => ({ test: ts.isCaseClause(c) ? expr(c.expression, L2) : null, body: c.statements.flatMap((x) => stmt(x, L2, scope2)) })) }];
    }
    if (ts.isLabeledStatement(s) && s.label.text === 'yield') problem(s.label, 'yield used as a label in strict code');
    if (ts.isLabeledStatement(s)) return [{ k: 'label', label: s.label.text, body: stmt(s.statement, L, scope) }];
    if (ts.isFunctionDeclaration(s) && s.name) return [{ k: 'let', pat: { k: 'id', n: s.name.text }, v: { k: 'fn', fn: { ...fn(s, L, false), name: s.name.text } } }];
    // The class's own name is bound before its static parts run, which may use it (`static me = K.name`).
    if (ts.isClassDeclaration(s) && s.name) return [{ k: 'let', pat: { k: 'id', n: s.name.text }, v: { k: 'class', cls: { ...cls(s, L), selfName: s.name.text, name: s.name.text } } }];
    if (ts.isEmptyStatement(s) || ts.isTypeAliasDeclaration(s) || ts.isInterfaceDeclaration(s)) return [];
    problem(s, `unsupported statement ${ts.SyntaxKind[s.kind]}`);
    return [];
  };
  // A declaring pattern as an assigning one: each name it declares becomes the variable of that name.
  const targets = (p: Pattern): Pattern => {
    if (p.k === 'id') return { k: 'target', t: { k: 'var', n: p.n } };
    // A rest name becomes a place too: `{ rp }` in place of the declared `rest`.
    const rest = (q: { rest?: string; rp?: Pattern }) => (q.rest !== undefined ? { rest: undefined, rp: targets({ k: 'id', n: q.rest }) } : q.rp ? { rp: targets(q.rp) } : {});
    if (p.k === 'obj') return { ...p, props: p.props.map((x) => ({ ...x, pat: targets(x.pat) })), ...rest(p) };
    if (p.k === 'arr') return { ...p, items: p.items.map((x) => x && { ...x, pat: targets(x.pat) }), ...rest(p) };
    return p;
  };
  const sub = (s: ts.Statement, L: Set<string>[]) => ts.isBlock(s) ? block(s.statements, L) : stmt(s, [...L, new Set()], new Set());
  const decls = (list: ts.VariableDeclarationList, L: Set<string>[], scope: Set<string>): Stmt[] => movedVars.has(list)
    // A `var` declared at the top of its function: written here, as an assignment (none when it has no value).
    ? list.declarations.filter((d) => d.initializer).map((d): Stmt => ({ k: 'expr', v: { k: 'assign', op: '=', t: ts.isIdentifier(d.name) ? { k: 'var', n: d.name.text } : { k: 'pattern', pat: targets(pattern(d.name, L, null)) }, v: named(expr(d.initializer!, L), ts.isIdentifier(d.name) ? d.name.text : undefined) } }))
    : list.declarations.map((d) => {
    const pat = pattern(d.name, L, scope);
    return { k: 'let', pat, v: d.initializer ? named(expr(d.initializer, L), ts.isIdentifier(d.name) ? d.name.text : undefined) : { k: 'undef' } };
  });

  // ---- classes -----------------------------------------------------------------------------------------------
  const cls = (n: ts.ClassLikeDeclaration, L: Set<string>[]): Cls => {
    const c: Cls = { fields: [], methods: {}, getters: {}, statics: {}, staticGetters: {}, staticFields: [] };
    const heritage = n.heritageClauses?.find((h) => h.token === ts.SyntaxKind.ExtendsKeyword);
    if (heritage) c.ext = expr(heritage.types[0].expression, L);
    // TypeScript source compiled without `useDefineForClassFields` assigns its fields; JavaScript defines them.
    const file = n.getSourceFile().fileName;
    const o = optionsFor(file);
    const legacy = /\.(m|c)?tsx?$/.test(file) && !/\.d\.[mc]?ts$/.test(file) && !(o.useDefineForClassFields ?? ((o.target ?? ts.ScriptTarget.ES5) >= ts.ScriptTarget.ES2022));
    if (legacy) c.assign = true;
    const decorated = { instance: [] as NonNullable<Cls['memberDecorators']>, static: [] as NonNullable<Cls['memberDecorators']> };
    const classDecorators = ts.canHaveDecorators(n) ? ts.getDecorators(n) ?? [] : [];
    if (classDecorators.length) {
      if (!o.experimentalDecorators) problem(n, 'standard (non-experimental) decorator');
      else c.decorators = classDecorators.map((d) => expr(d.expression, L));
    }
    for (const m of n.members) {
      const isStatic = !!ts.getCombinedModifierFlags(m as ts.Declaration) && (ts.getCombinedModifierFlags(m as ts.Declaration) & ts.ModifierFlags.Static) !== 0;
      // A well-known symbol (`*[Symbol.iterator]()`) is the key the runtime reads it under.
      const ds = ts.canHaveDecorators(m) ? ts.getDecorators(m) ?? [] : [];
      const symbol = m.name && ts.isComputedPropertyName(m.name) && ts.isPropertyAccessExpression(m.name.expression) && ts.isIdentifier(m.name.expression.expression) && m.name.expression.expression.text === 'Symbol' ? `@@Symbol.${m.name.expression.name.text}` : undefined;
      // A computed name that is a literal (`['g']()`, `[0]`) is that key; any other is evaluated when the class is
      // made (`computed`).
      const literalKey = (k: ts.Expression): string | undefined => {
        const e = ts.isParenthesizedExpression(k) ? k.expression : k;
        if (ts.isStringLiteral(e) || ts.isNoSubstitutionTemplateLiteral(e)) return e.text;
        if (ts.isNumericLiteral(e)) return String(Number(e.text));
        return undefined;
      };
      const computedKey = m.name && ts.isComputedPropertyName(m.name) && !symbol && literalKey(m.name.expression) === undefined ? m.name.expression : undefined;
      const name = symbol ?? (m.name ? (ts.isIdentifier(m.name) || ts.isPrivateIdentifier(m.name) || ts.isStringLiteral(m.name) ? (m.name as any).text : ts.isNumericLiteral(m.name) ? String(Number(m.name.text)) : ts.isComputedPropertyName(m.name) ? literalKey(m.name.expression) ?? m.name.getText() : m.name.getText()) : '');
      if (computedKey && (ts.isMethodDeclaration(m) || ts.isGetAccessorDeclaration(m) || ts.isSetAccessorDeclaration(m))) {
        if (!m.body) continue;
        if (ds.length) problem(m, 'decorator on a computed member name');
        const kind = ts.isMethodDeclaration(m) ? 'm' : ts.isGetAccessorDeclaration(m) ? 'g' : 's';
        (c.computed ??= []).push({ key: expr(computedKey, L), kind, static: isStatic, f: { ...fn(m, L, false), method: true } });
        continue;
      }
      if (computedKey && ts.isPropertyDeclaration(m) && !m.modifiers?.some((x) => x.kind === ts.SyntaxKind.DeclareKeyword)) problem(m, 'class field with a computed name');
      if (ds.length) {
        if (!o.experimentalDecorators) problem(m, 'standard (non-experimental) decorator');
        else if (m.name && ts.isComputedPropertyName(m.name)) problem(m, 'decorator on a computed member name');
        else decorated[isStatic ? 'static' : 'instance'].push({ n: name, static: isStatic, desc: !ts.isPropertyDeclaration(m), ds: ds.map((d) => expr(d.expression, L)) });
      }
      if (ts.isConstructorDeclaration(m)) {
        const f = fn(m, L, false);
        // Parameter properties: `constructor(private readonly x: T)`.
        const assigns: Stmt[] = m.parameters.filter((p) => ts.getCombinedModifierFlags(p) & (ts.ModifierFlags.Public | ts.ModifierFlags.Private | ts.ModifierFlags.Protected | ts.ModifierFlags.Readonly)).map((p) => ({ k: 'expr', v: { k: 'assign', op: '=', t: { k: 'get', o: { k: 'this' }, p: { k: 'lit', v: (p.name as ts.Identifier).text } }, v: { k: 'var', n: (p.name as ts.Identifier).text } } }));
        const superAt = f.body.findIndex((s) => s.k === 'expr' && (s.v as Expr).k === 'super-call');
        f.body.splice(superAt + 1, 0, ...assigns);
        // In a derived class, `this` is what `super(...)` gives: the parent's constructor may return another object,
        // which then is `this` for the rest of the constructor. It is held in a variable `super()` assigns.
        if (n.heritageClauses?.some((h) => h.token === ts.SyntaxKind.ExtendsKeyword)) f.body = [{ k: 'let', pat: { k: 'id', n: DERIVED_THIS }, v: { k: 'this' } } as Stmt, ...thisAsVariable(f.body)];
        c.ctor = f;
      } else if (ts.isPropertyDeclaration(m)) {
        if (m.modifiers?.some((x) => x.kind === ts.SyntaxKind.DeclareKeyword)) continue;
        const v = m.initializer ? expr(m.initializer, L) : undefined;
        (isStatic ? c.staticFields : c.fields).push({ n: name, v });
      } else if (ts.isMethodDeclaration(m)) {
        if (!m.body) continue;
        (isStatic ? c.statics : c.methods)[name] = { ...fn(m, L, false), name, method: true };
      } else if (ts.isGetAccessorDeclaration(m)) {
        (isStatic ? c.staticGetters : c.getters)[name] = { ...fn(m, L, false), method: true };
      } else if (ts.isSetAccessorDeclaration(m)) {
        if (m.body) (isStatic ? (c.staticSetters ??= {}) : (c.setters ??= {}))[name] = { ...fn(m, L, false), method: true };
      } else if (ts.isIndexSignatureDeclaration(m) || ts.isSemicolonClassElement(m)) {
        // Index signatures are types.
      } else if (ts.isClassStaticBlockDeclaration(m)) {
        c.staticFields.push({ n: '', block: block(m.body.statements, L) });
      }
    }
    // As `__decorate` is emitted: instance members, then static members, each in source order.
    if (decorated.instance.length || decorated.static.length) c.memberDecorators = [...decorated.instance, ...decorated.static];
    const src = srcOf(n);
    if (src) c.src = src;
    return c;
  };

  // A module-level `var` reads as `undefined` inside its own initialiser (TypeScript's enum output,
  // `var E = ((E2) => { ... })(E || {})`), where a `let` or `const` would not be initialised yet.
  const hoistedVar = (decl: ts.VariableDeclaration): { var?: true } => (ts.isVariableDeclarationList(decl.parent) && isVar(decl.parent) ? { var: true } : {});

  // ---- module-level declarations -----------------------------------------------------------------------------
  const top = (id: string, decl: ts.Node) => {
    if (ts.isFunctionDeclaration(decl)) out.globals[id] = { fn: { ...fn(decl, [], false), name: decl.name?.text ?? 'default' } };
    else if (ts.isClassDeclaration(decl)) out.globals[id] = { cls: cls(decl, []) };
    else if (ts.isVariableDeclaration(decl)) {
      // A destructuring declaration holds the value it takes apart; each name it declares is read from that value.
      out.globals[id] = { init: decl.initializer ? named(expr(decl.initializer, []), ts.isIdentifier(decl.name) ? decl.name.text : undefined) : { k: 'undef' }, ...hoistedVar(decl) };
    } else if (ts.isBindingElement(decl)) {
      // The whole pattern is matched against the declaration's value, and this one name is kept: the value is made
      // once (the declaration is a global of its own), so a call that returns the helpers runs once, as in JavaScript.
      const root = bindingRoot(decl) as ts.VariableDeclaration;
      const scope = new Set<string>();
      const pat = pattern(root.name, [scope], scope);
      const name = (decl.name as ts.Identifier).text;
      out.globals[id] = { init: { k: 'call', f: { k: 'fn', fn: { params: [{ pat }], body: [{ k: 'ret', v: { k: 'var', n: name } }], arrow: true } }, a: [{ k: 'ref', id: idOf(root) }] } };
    } else if (ts.isExportAssignment(decl)) {
      out.globals[id] = { init: expr(decl.expression, []) };
    } else if (ts.isEnumDeclaration(decl)) {
      let next = 0;
      out.globals[id] = { init: { k: 'obj', props: decl.members.map((m) => {
        let v: Expr;
        if (m.initializer) { v = expr(m.initializer, []); if (ts.isNumericLiteral(m.initializer)) next = Number(m.initializer.text) + 1; }
        else v = { k: 'lit', v: next++ };
        return { k: 'prop', key: { k: 'lit', v: (m.name as any).text }, v };
      }) } };
    } else { problem(decl, 'unsupported module declaration'); out.globals[id] = {}; }
    encoded(id);
  };

  for (const e of options.entries) {
    const sf = program.getSourceFile(path.resolve(e.file));
    if (!sf) throw new Error(`not in the TypeScript program: ${e.file}`);
    const sym = checker.getSymbolAtLocation(sf);
    const exp = sym && checker.getExportsOfModule(sym).find((s) => s.name === e.name);
    if (!exp) throw new Error(`${e.file} does not export ${e.name}`);
    const target = exp.flags & ts.SymbolFlags.Alias ? checker.getAliasedSymbol(exp) : exp;
    // An entry is called by its export name, or by `as` when several files export the same name.
    const called = e.as ?? e.name;
    if (out.entries[called]) throw new Error(`two entries are called ${called}`);
    out.entries[called] = idOf(target.valueDeclaration ?? target.declarations![0]);
    const order = bootOrder(path.resolve(e.file));
    for (const f of order) effectsOf(f);
    // What the prelude runs first, then this program's own modules.
    out.boot[called] = [...(link?.exposedBoot ?? []), ...order.map((f) => path.relative(root, f)).filter((id) => out.effects[id]?.length)];
  }
  if (exposeFiles.length) {
    out.exposed = {};
    const boot: string[] = [];
    for (const x of exposeFiles) {
      const ns = nsOf(x.file, program.getSourceFile(x.file)!);
      if (ns.k !== 'ns') throw new Error(`cannot expose ${x.specifier}: ${x.file} is not a module of the program`);
      out.exposed[x.specifier] = ns.id as string;
      const order = bootOrder(x.file);
      for (const f of order) effectsOf(f);
      for (const id of order.map((f) => path.relative(root, f))) if (out.effects[id]?.length && !boot.includes(id)) boot.push(id);
    }
    out.exposedBoot = boot;
  }
  drain();
  // A library's modules run their top-level statements when imported, like the app's own: a style library decides
  // there whether it runs in a browser (`if (!isBrowser) { withCache = ... }`). Every library file the program
  // reached, dependencies first; translating their statements may reach more. Files the program never reached are
  // not opened: following every import of every library reads whole dependency trees.
  const libOrder: string[] = [];
  const libSeen = new Set<string>();
  const visitLib = (file: string) => {
    if (libSeen.has(file)) return;
    libSeen.add(file);
    // Only ES modules: a CommonJS file's top level runs when something requires it, which a translation does not do.
    const facts = libraryKnown.get(file);
    if (!facts?.module) return;
    // A library file is JavaScript as it ships: its imports are read off it, not off a compiled copy.
    for (const spec of facts.imports) {
      if (isNodeBuiltin(spec) || REACT_MODULES.has(spec) || linked(spec)) continue;
      const target = libraryEntryFile(spec, file);
      if (target && libraryKnown.has(target)) visitLib(target);
    }
    if (facts.acts) effectsOf(file);
    libOrder.push(path.relative(root, file));
  };
  for (let before = -1; before !== libSeen.size || queue.length;) {
    before = libSeen.size;
    for (const file of [...libraryKnown.keys()]) visitLib(file);
    drain();
  }
  reportEarlyErrors();
  const libBoot = libOrder.filter((id) => out.effects[id]?.length);
  if (libBoot.length) {
    const prelude = new Set(link?.exposedBoot ?? []);
    for (const [called, list] of Object.entries(out.boot)) out.boot[called] = [...list.filter((id) => prelude.has(id)), ...libBoot.filter((id) => !prelude.has(id)), ...list.filter((id) => !prelude.has(id))];
    if (out.exposedBoot) out.exposedBoot = [...libBoot.filter((id) => !out.exposedBoot!.includes(id)), ...out.exposedBoot];
  }
  return out;
}

// JSX text: lines are trimmed and joined with one space, exactly as the JSX transform does.
function jsxText(raw: string): string {
  const lines = raw.split(/\r\n|\n|\r/);
  let out = '';
  lines.forEach((line, i) => {
    let t = line.replace(/\t/g, ' ');
    if (i !== 0) t = t.replace(/^[ ]+/, '');
    if (i !== lines.length - 1) t = t.replace(/[ ]+$/, '');
    if (t) out += (out ? ' ' : '') + t;
  });
  return decodeEntities(out);
}
function decodeEntities(s: string): string {
  const named: Record<string, string> = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ', mdash: '—', ndash: '–', hellip: '…', copy: '©', middot: '·', rsquo: '’', lsquo: '‘', rdquo: '”', ldquo: '“', times: '×', rarr: '→', larr: '←', bull: '•' };
  return s.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (m, e: string) => e[0] === '#' ? String.fromCodePoint(e[1].toLowerCase() === 'x' ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10)) : named[e] ?? m);
}

