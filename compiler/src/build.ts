// `lyite-compile build`: translates an app into the logic program the server runs, as a build file describes it.
//
// The build file is JSON; every path in it is relative to the file itself:
//
//   {
//     "tsconfig": "tsconfig.json",
//     "projects": [{ "dir": "packages/ui", "tsconfig": "packages/ui/tsconfig.json" }],
//     "entries": [{ "file": "src/page.tsx", "export": "Page" }],
//     "out": "dist/program.json"
//   }
//
// A prelude, translated once, offers modules to the programs built against it:
//
//   { ..., "expose": [{ "specifier": "@acme/ui", "from": "src/page.tsx" }] }   // the prelude
//   { ..., "link": "prelude/program.json" }                                    // a program built against it
//
// An import of an exposed module then takes the prelude's value instead of being translated again. The server
// loads the prelude with the program; keep it at the same place relative to the program.
//
// `projects` is for an app made of several packages with their own path aliases. Each entry is called by the
// name of its export; `as` calls it by another name. Code that cannot be translated is listed with its file and
// line, and fails the build unless it is allowed.
import fs from 'node:fs';
import path from 'node:path';
import { translate, type Link, type Program } from './translate.ts';

export type BuildFile = {
  tsconfig: string;
  projects?: { dir: string; tsconfig: string }[];
  root?: string;
  entries: { file: string; export: string; as?: string }[];
  out: string;
  expose?: { specifier: string; from: string }[];
  link?: string;
};

export type Built = { program: Program; out: string; ms: number };

function fail(file: string, what: string): never {
  throw new Error(`${file}: ${what}`);
}

/** Reads and checks a build file; the paths it returns are absolute. */
export function readBuildFile(file: string): BuildFile {
  let raw: unknown;
  try {
    raw = JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch (e) {
    fail(file, (e as Error).message);
  }
  const b = raw as Partial<BuildFile>;
  const dir = path.dirname(path.resolve(file));
  const at = (p: unknown, field: string): string => {
    if (typeof p !== 'string' || !p) fail(file, `"${field}" must be a path`);
    return path.resolve(dir, p);
  };
  if (b.expose !== undefined && !Array.isArray(b.expose)) fail(file, '"expose" must be a list');
  if (!Array.isArray(b.entries) || (!b.entries.length && !b.expose?.length)) fail(file, '"entries" must list at least one entry');
  if (b.projects !== undefined && !Array.isArray(b.projects)) fail(file, '"projects" must be a list');
  return {
    tsconfig: at(b.tsconfig, 'tsconfig'),
    projects: (b.projects ?? []).map((p, i) => ({ dir: at(p?.dir, `projects[${i}].dir`), tsconfig: at(p?.tsconfig, `projects[${i}].tsconfig`) })),
    root: b.root === undefined ? undefined : at(b.root, 'root'),
    entries: b.entries.map((e, i) => {
      if (typeof e?.export !== 'string' || !e.export) fail(file, `entries[${i}].export must name an export`);
      if (e.as !== undefined && (typeof e.as !== 'string' || !e.as)) fail(file, `entries[${i}].as must be a name`);
      return { file: at(e?.file, `entries[${i}].file`), export: e.export, as: e.as };
    }),
    out: at(b.out, 'out'),
    expose: b.expose?.map((x, i) => {
      if (typeof x?.specifier !== 'string' || !x.specifier) fail(file, `expose[${i}].specifier must name a module`);
      return { specifier: x.specifier, from: at(x?.from, `expose[${i}].from`) };
    }),
    link: b.link === undefined ? undefined : at(b.link, 'link'),
  };
}

export function build(b: BuildFile): Built {
  const t0 = performance.now();
  const files = dataFiles(b.out);
  const program = translate({
    tsconfig: b.tsconfig,
    projects: b.projects,
    root: b.root,
    entries: b.entries.map((e) => ({ file: e.file, name: e.export, as: e.as })),
    expose: b.expose,
    link: b.link === undefined ? undefined : readLink(b.link),
    encode: files.encode,
  });
  if (b.link !== undefined) program.link = path.relative(path.dirname(b.out), b.link).split(path.sep).join('/');
  fs.mkdirSync(path.dirname(b.out), { recursive: true });
  fs.rmSync(files.dir, { recursive: true, force: true });
  // Files the modules read beside themselves, under `<program>.data/files/` at their path from the root.
  const { files: shipped, ...rest } = program;
  const written: Program = { ...rest };
  if (shipped && Object.keys(shipped).length) {
    const filesDir = path.join(files.dir, 'files');
    for (const [rel, abs] of Object.entries(shipped)) {
      const to = path.join(filesDir, ...rel.split('/'));
      fs.mkdirSync(path.dirname(to), { recursive: true });
      fs.copyFileSync(abs, to);
    }
    (written as Program & { filesDir: string }).filesDir = path.basename(files.dir) + '/files';
  }
  // The module texts `Function.prototype.toString` reads, each in a file of its own under `<program>.data/src/`:
  // read only when a function is turned into text.
  if (written.sources?.length) {
    const srcDir = path.join(files.dir, 'src');
    fs.mkdirSync(srcDir, { recursive: true });
    written.sources = written.sources.map((text, n) => {
      if (typeof text !== 'string') return text;
      fs.writeFileSync(path.join(srcDir, `${n}.js`), text);
      return { file: `${path.basename(files.dir)}/src/${n}.js` };
    });
  }
  writeProgram(b.out, written, files);
  return { program, out: b.out, ms: performance.now() - t0 };
}

/** What a program built against a prelude needs from it: three of its fields, read without the rest (its
 * declarations are most of the file, and parsing them would hold several times the file's size). */
function readLink(file: string): Link {
  const prelude = topLevelFields(fs.readFileSync(file, 'utf8'), ['exposed', 'exposedBoot', 'modules']) as Partial<Program>;
  if (!prelude.exposed) throw new Error(`${file}: not a prelude, it exposes nothing`);
  return { exposed: prelude.exposed, exposedBoot: prelude.exposedBoot ?? [], modules: prelude.modules ?? {} };
}

/** The named fields of the JSON object `text`, each parsed on its own; the others are skipped over unparsed. */
export function topLevelFields(text: string, names: string[]): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  const wanted = new Set(names);
  let i = text.indexOf('{') + 1;
  const skipSpace = () => { while (i < text.length && /\s/.test(text[i])) i++; };
  // The end of the string that starts at `i` (its opening quote).
  const stringEnd = (at: number): number => {
    for (let k = at + 1; k < text.length; k++) {
      if (text[k] === '\\') k++;
      else if (text[k] === '"') return k + 1;
    }
    throw new Error('unterminated string');
  };
  // The end of the value that starts at `i`.
  const valueEnd = (at: number): number => {
    if (text[at] === '"') return stringEnd(at);
    if (text[at] !== '{' && text[at] !== '[') {
      let k = at;
      while (k < text.length && !/[,}\]\s]/.test(text[k])) k++;
      return k;
    }
    let depth = 0;
    for (let k = at; k < text.length; k++) {
      const c = text[k];
      if (c === '"') k = stringEnd(k) - 1;
      else if (c === '{' || c === '[') depth++;
      else if (c === '}' || c === ']') { if (--depth === 0) return k + 1; }
    }
    throw new Error('unterminated value');
  };
  for (;;) {
    skipSpace();
    if (i >= text.length || text[i] === '}') return out;
    const keyEnd = stringEnd(i);
    const key = JSON.parse(text.slice(i, keyEnd)) as string;
    i = keyEnd;
    skipSpace();
    i++; // the colon
    skipSpace();
    const end = valueEnd(i);
    if (wanted.has(key)) out[key] = JSON.parse(text.slice(i, end));
    i = end;
    skipSpace();
    if (text[i] === ',') i++;
  }
}

/** Data this large is written to a file of its own beside the program, so a server holds it only once read. */
const DATA_FILE_BYTES = 16 * 1024;

/**
 * Writes each large data literal (`{ k: 'lit', j }`) to `<program>.data/<n>.json` and leaves the program pointing
 * at it: the server keeps nothing of it in memory until a render reads it, and most data, such as every language
 * of a dictionary, is never read.
 */
type DataFiles = {
  dir: string;
  /** For `JSON.stringify`: a large data literal written to its file, in the order the program's text reaches it. */
  replacer: (key: string, value: unknown) => unknown;
  /** A declaration as its JSON text, kept from when it is translated: its large data literals are marked in it, and
   * numbered and written to their files only as the program is written, so that they are in the program's order. */
  encode: (g: unknown) => string;
  /** The text `encode` made, its data literals written to their files. */
  resolve: (text: string) => string;
};
function dataFiles(out: string): DataFiles {
  const dir = path.join(path.dirname(out), path.basename(out, path.extname(out)) + '.data');
  let n = 0;
  const write = (j: string): { k: 'lit'; file: string } => {
    if (n === 0) fs.mkdirSync(dir, { recursive: true });
    const file = `${n++}.json`;
    fs.writeFileSync(path.join(dir, file), j);
    return { k: 'lit', file: path.basename(dir) + '/' + file };
  };
  const isData = (value: unknown): value is { k: 'lit'; j: string } => {
    const lit = value as { k?: unknown; j?: unknown } | null;
    return lit !== null && typeof lit === 'object' && lit.k === 'lit' && typeof lit.j === 'string' && lit.j.length >= DATA_FILE_BYTES;
  };
  // A mark no program text holds: a string that is exactly a NUL and this build's own random name.
  const mark = `\u0000lyite-data-${crypto.randomUUID()}-`;
  const marked = new RegExp(`\\{"k":"lit","file":${JSON.stringify(mark).slice(0, -1).replace(/[\\^$.*+?()[\]{}|]/g, '\\$&')}(\\d+)"\\}`, 'g');
  const pending: (string | undefined)[] = [];
  return {
    dir,
    replacer: (_key, value) => (isData(value) ? write(value.j) : value),
    encode: (g) => JSON.stringify(g, (_key, value) => (isData(value) ? { k: 'lit', file: mark + (pending.push(value.j) - 1) } : value)),
    resolve: (text) => text.replace(marked, (_m, i: string) => {
      const j = pending[Number(i)]!;
      pending[Number(i)] = undefined;
      return JSON.stringify(write(j));
    }),
  };
}

/** The program as `JSON.stringify(program, files.replacer)` writes it, written as it is made: the declarations are
 * already JSON text (`encode`), and no text of the whole program is ever held. */
function writeProgram(out: string, program: Program, files: DataFiles): void {
  const fd = fs.openSync(out, 'w');
  let buffer = '';
  const put = (text: string) => {
    buffer += text;
    if (buffer.length >= 1 << 20) { fs.writeSync(fd, buffer); buffer = ''; }
  };
  try {
    put('{');
    let first = true;
    for (const [key, value] of Object.entries(program)) {
      if (key === 'globals') {
        put(`${first ? '' : ','}${JSON.stringify(key)}:{`);
        let one = true;
        for (const [id, text] of Object.entries(value as Record<string, unknown>)) {
          put(`${one ? '' : ','}${JSON.stringify(id)}:${files.resolve(text as string)}`);
          one = false;
        }
        put('}');
      } else {
        const text = JSON.stringify(value, files.replacer);
        if (text === undefined) continue;
        put(`${first ? '' : ','}${JSON.stringify(key)}:${text}`);
      }
      first = false;
    }
    put('}');
    fs.writeSync(fd, buffer);
  } finally {
    fs.closeSync(fd);
  }
}
