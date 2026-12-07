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
// `projects` is for an app made of several packages with their own path aliases. Each entry is called by the
// name of its export; `as` calls it by another name. Code that cannot be translated is listed with its file and
// line, and fails the build unless it is allowed.
import fs from 'node:fs';
import path from 'node:path';
import { translate, type Program } from './translate.ts';

export type BuildFile = {
  tsconfig: string;
  projects?: { dir: string; tsconfig: string }[];
  root?: string;
  entries: { file: string; export: string; as?: string }[];
  out: string;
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
  if (!Array.isArray(b.entries) || !b.entries.length) fail(file, '"entries" must list at least one entry');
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
  };
}

export function build(b: BuildFile): Built {
  const t0 = performance.now();
  const program = translate({
    tsconfig: b.tsconfig,
    projects: b.projects,
    root: b.root,
    entries: b.entries.map((e) => ({ file: e.file, name: e.export, as: e.as })),
  });
  fs.mkdirSync(path.dirname(b.out), { recursive: true });
  const files = dataFiles(b.out);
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
  fs.writeFileSync(b.out, JSON.stringify(written, files.replacer));
  return { program, out: b.out, ms: performance.now() - t0 };
}

/** Data this large is written to a file of its own beside the program, so a server holds it only once read. */
const DATA_FILE_BYTES = 16 * 1024;

/**
 * Writes each large data literal (`{ k: 'lit', j }`) to `<program>.data/<n>.json` and leaves the program pointing
 * at it: the server keeps nothing of it in memory until a render reads it, and most data, such as every language
 * of a dictionary, is never read.
 */
function dataFiles(out: string): { dir: string; replacer: (key: string, value: unknown) => unknown } {
  const dir = path.join(path.dirname(out), path.basename(out, path.extname(out)) + '.data');
  let n = 0;
  return {
    dir,
    replacer(_key, value) {
      const lit = value as { k?: unknown; j?: unknown } | null;
      if (lit === null || typeof lit !== 'object' || lit.k !== 'lit' || typeof lit.j !== 'string' || lit.j.length < DATA_FILE_BYTES) return value;
      if (n === 0) fs.mkdirSync(dir, { recursive: true });
      const file = `${n++}.json`;
      fs.writeFileSync(path.join(dir, file), lit.j);
      return { k: 'lit', file: path.basename(dir) + '/' + file };
    },
  };
}
