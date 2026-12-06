// A host is the app as its own server runs it. The compiler gives it React (Lyite's resolver, or React itself for
// the reference render) and asks it to render a page for some data; the app calls `renderToString` from the
// `react-dom/server` it was given, once per render, exactly as it does in production. Everything the app sets up
// around that call — providers, a request scope, prefetched data — stays the app's own business.
/* eslint-disable @typescript-eslint/no-explicit-any */
import Module from 'node:module';
import path from 'node:path';

/** The modules the app must use for React: `react`, `react/jsx-runtime`, `react/jsx-dev-runtime`, `react-dom`,
 *  `react-dom/server`. */
export type ReactModules = Record<string, any>;

export interface Host<D = any> {
  /** Loads the app with these modules standing in for React. Called once per process. */
  boot(react: ReactModules): Promise<void> | void;
  /** Renders the page for this data. The app calls the given `renderToString` exactly once. What it returns is
   *  handed to `meta`. */
  render(data: D): any;
  /** Written beside the page as `meta.json` (anything the host's own server needs with the HTML). */
  meta?(data: D, rendered: any): any;
  /** Texts of the data that stay as they are instead of becoming slots, beyond identifiers and URLs: the key and
   *  the path where the text sits. Return true for keys that choose which code runs (a block's type, say). */
  keep?(key: string, at: (string | number)[]): boolean;
  /** For a page that reads the clock (a sale that ends, a "new" badge): the moment its output next changes for
   *  this data, or null when it does not. With it, the parts that read the clock are stored as of the publish and
   *  the publisher publishes the page again at that moment. Without it they are not stored, and the server
   *  answers 409 for them. */
  validUntil?(data: D): Date | number | null;
}

/** A module that exports a function making the host: `export default () => host`. */
export type HostModule = { default: () => Host | Promise<Host> };

export async function loadHost(file: string): Promise<Host> {
  const mod = (await import(path.resolve(file))) as HostModule;
  return await mod.default();
}

const REACT = (req: string) => req === 'react' || req.startsWith('react/') || req === 'react-dom' || req.startsWith('react-dom/');

/** Requires a CommonJS file (a server bundle with React left external) with `react` and friends answered from
 *  `modules` for that file, and every other React path resolved from the compiler's own React, so there is one. */
export function requireWith(file: string, modules: ReactModules): any {
  const M = Module as any;
  const target = path.resolve(file);
  const load = M._load;
  const own = Module.createRequire(import.meta.url);
  M._load = function (req: string, parent: any, ...rest: any[]) {
    if (parent?.filename === target && modules[req]) return modules[req];
    if (parent?.filename === target && REACT(req)) return own(req);
    return load.call(this, req, parent, ...rest);
  };
  const require = Module.createRequire(target);
  delete require.cache[target];
  return require(target);
}
