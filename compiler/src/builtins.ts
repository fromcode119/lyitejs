// Which of JavaScript's built-ins the lyite runtime provides, and how a member the TypeScript checker resolves into
// the standard library is named (`String.prototype.normalize`, `Intl.NumberFormat`).
//
// The list is not written by hand. `lyite-compile builtins <lyite binary>` walks the standard library's
// declarations (the globals, their static members, the methods of their prototypes, the constructors of a
// namespace such as `Intl`), asks the runtime which of them it provides (`lyite builtins`), which reads each one as
// a render reads it, and writes the answer to `builtins.json` beside this file. The runtime's own tests check that
// file against what it provides, so the two cannot drift apart.
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';
import ts from 'typescript';

export type Registry = {
  /** Every global the standard library declares, and whether the runtime has it. */
  globals: Record<string, boolean>;
  /** For each owner (`String`, `String.prototype`, `Intl`, `Intl.NumberFormat.prototype`), its members and whether
   * the runtime has each. Static members are all listed; of a prototype, its methods. */
  members: Record<string, Record<string, boolean>>;
  /** Owners the runtime could not make a value of to ask about: nothing is said about their members. */
  unprobed: string[];
  /** Each declaration that holds members in the standard library (`I:String`, `N:Intl`), by the owner it stands for. */
  containers: Record<string, string>;
};

export const REGISTRY_FILE = new URL('./builtins.json', import.meta.url);
let loaded: Registry | null = null;
export function registry(): Registry {
  loaded ??= JSON.parse(fs.readFileSync(REGISTRY_FILE, 'utf8')) as Registry;
  return loaded;
}

/** A declaration file of the language's own standard library; the host's (the DOM, a worker) is not one. */
export function isStandardLib(sf: ts.SourceFile): boolean {
  return /[\\/]typescript[\\/]lib[\\/]lib\.[^\\/]*\.d\.ts$/.test(sf.fileName) && !/[\\/]lib\.(dom|webworker|scripthost)[.]/.test(sf.fileName);
}

/** `Intl.NumberFormat` for a declaration named `NumberFormat` inside `namespace Intl`. */
function qualified(n: ts.Node, name: string): string {
  let out = name;
  for (let p = n.parent; p; p = p.parent) if (ts.isModuleDeclaration(p)) out = `${p.name.text}.${out}`;
  return out;
}

/** The declaration that holds a member: an interface, a namespace's body, or a type written out in place. */
export function holderOf(decl: ts.Declaration): ts.Node {
  if (ts.isVariableDeclaration(decl)) return decl.parent.parent.parent;
  return decl.parent;
}

/** A stable name for a declaration that holds members, the same in every program that reads the library. */
export function containerKey(holder: ts.Node): string | null {
  if ((ts.isInterfaceDeclaration(holder) || ts.isClassDeclaration(holder)) && holder.name) return 'I:' + qualified(holder, holder.name.text);
  if (ts.isModuleBlock(holder) && ts.isIdentifier(holder.parent.name)) return 'N:' + qualified(holder.parent, holder.parent.name.text);
  if (ts.isModuleDeclaration(holder) && ts.isIdentifier(holder.name)) return 'N:' + qualified(holder, holder.name.text);
  if (ts.isTypeLiteralNode(holder)) {
    const p = holder.parent;
    if (ts.isVariableDeclaration(p) && ts.isIdentifier(p.name)) return 'T:' + qualified(p, p.name.text);
    if ((ts.isPropertySignature(p) || ts.isPropertyDeclaration(p)) && ts.isIdentifier(p.name)) {
      const outer = containerKey(p.parent);
      return outer && `${outer}.${p.name.text}`;
    }
  }
  return null;
}

/** The owner a standard library member belongs to (`String.prototype` for `normalize`), when the registry knows it. */
export function ownerOf(decl: ts.Declaration): string | null {
  const key = containerKey(holderOf(decl));
  return key ? registry().containers[key] ?? null : null;
}

type Universe = { globals: string[]; members: Record<string, string[]>; containers: Record<string, string> };

/** Everything the standard library declares that a program can read: the candidates the runtime is asked about. */
export function libUniverse(): Universe {
  const file = '/__builtins__.ts';
  const options: ts.CompilerOptions = { lib: ['lib.esnext.d.ts'], noEmit: true, types: [] };
  const host = ts.createCompilerHost(options);
  const getSourceFile = host.getSourceFile;
  host.getSourceFile = (name, ...rest) => (name === file ? ts.createSourceFile(file, 'export {};', ts.ScriptTarget.Latest) : getSourceFile.call(host, name, ...rest));
  const fileExists = host.fileExists;
  host.fileExists = (name) => name === file || fileExists.call(host, name);
  const program = ts.createProgram({ rootNames: [file], options, host });
  const checker = program.getTypeChecker();
  const sf = program.getSourceFile(file)!;
  const fromLib = (s: ts.Symbol) => !!s.declarations?.some((d) => isStandardLib(d.getSourceFile()));

  const globals = checker.getSymbolsInScope(sf, ts.SymbolFlags.Value).filter(fromLib).map((s) => s.name).filter((n) => n !== file).sort();
  // What to list: each owner and the type its members are read from.
  const owners: { owner: string; type: ts.Type }[] = [];
  const containers: Record<string, string> = {};
  const claim = (owner: string, type: ts.Type) => {
    owners.push({ owner, type });
    for (const d of type.getSymbol()?.declarations ?? []) {
      if (!isStandardLib(d.getSourceFile())) continue;
      const key = containerKey(ts.isModuleDeclaration(d) && d.body ? d.body : d);
      if (key && !(key in containers)) containers[key] = owner;
    }
  };
  const named = (s: ts.Symbol) => !s.name.startsWith('__') && !s.name.startsWith('#');
  // A type's own `prototype`: `getProperty` would also find the one every function has, typed `any`.
  const ownPrototype = (t: ts.Type) => checker.getPropertiesOfType(t).find((p) => p.name === 'prototype');
  const constructorLike = (t: ts.Type) => t.getConstructSignatures().length > 0 || !!ownPrototype(t);
  const prototypeOf = (owner: string, t: ts.Type) => {
    // Its `prototype`, or, where the library declares none (`Intl.Collator`), what `new` makes.
    const proto = ownPrototype(t);
    const pt = proto ? checker.getTypeOfSymbol(proto) : t.getConstructSignatures()[0]?.getReturnType();
    if (pt && !(pt.flags & ts.TypeFlags.Any) && pt.getSymbol() && fromLib(pt.getSymbol()!)) claim(`${owner}.prototype`, pt);
  };
  for (const name of globals) {
    if (name === 'globalThis') continue;
    const sym = checker.getSymbolsInScope(sf, ts.SymbolFlags.Value).find((s) => s.name === name)!;
    const t = checker.getTypeOfSymbol(sym);
    if (!t.getSymbol() || !fromLib(t.getSymbol()!)) continue;
    if (!checker.getPropertiesOfType(t).length) continue;
    claim(name, t);
    prototypeOf(name, t);
    // The constructors a namespace holds: `Intl.NumberFormat` and its prototype.
    for (const p of checker.getPropertiesOfType(t)) {
      if (!named(p) || p.name === 'prototype' || !fromLib(p)) continue;
      const pt = checker.getTypeOfSymbol(p);
      if (constructorLike(pt) && pt.getSymbol() && fromLib(pt.getSymbol()!)) {
        claim(`${name}.${p.name}`, pt);
        prototypeOf(`${name}.${p.name}`, pt);
      }
    }
  }
  // Types a value of a built-in is often written as, which no global's prototype is: a readonly array is an array.
  for (const [type, owner] of [['ReadonlyArray', 'Array.prototype'], ['ReadonlyMap', 'Map.prototype'], ['ReadonlySet', 'Set.prototype']]) {
    const s = checker.getSymbolsInScope(sf, ts.SymbolFlags.Type).find((x) => x.name === type);
    if (s) for (const d of s.declarations ?? []) { const key = containerKey(d); if (key && !(key in containers)) containers[key] = owner; }
    if (s) owners.push({ owner, type: checker.getDeclaredTypeOfSymbol(s) });
  }

  const members: Record<string, Set<string>> = {};
  for (const { type } of owners) {
    for (const p of checker.getPropertiesOfType(type)) {
      if (!named(p) || p.name === 'prototype') continue;
      for (const d of p.declarations ?? []) {
        if (!isStandardLib(d.getSourceFile())) continue;
        const key = containerKey(holderOf(d));
        const owner = key ? containers[key] : undefined;
        if (!owner) continue;
        // Of a prototype, its methods: a data property is often legitimately `undefined` (`Error.prototype.cause`).
        if (owner.endsWith('.prototype') && !(ts.isMethodSignature(d) || ts.isMethodDeclaration(d) || checker.getTypeOfSymbol(p).getCallSignatures().length)) continue;
        (members[owner] ??= new Set()).add(p.name);
      }
    }
  }
  return { globals, members: Object.fromEntries(Object.entries(members).sort(([a], [b]) => (a < b ? -1 : 1)).map(([o, s]) => [o, [...s].sort()])), containers: Object.fromEntries(Object.entries(containers).sort(([a], [b]) => (a < b ? -1 : 1))) };
}

/** The registry, as the runtime `lyite` answers for the standard library's built-ins. */
export function generate(lyite: string): Registry {
  const u = libUniverse();
  const candidates = { ...u.members, globalThis: u.globals };
  const provided = JSON.parse(execFileSync(lyite, ['builtins', '-'], { input: JSON.stringify(candidates), encoding: 'utf8', maxBuffer: 1 << 26 })) as Record<string, string[] | null>;
  const has = (owner: string) => new Set(provided[owner] ?? []);
  const g = has('globalThis');
  const members: Registry['members'] = {};
  const unprobed: string[] = [];
  for (const [owner, list] of Object.entries(u.members)) {
    if (provided[owner] === null || provided[owner] === undefined) { unprobed.push(owner); continue; }
    const yes = has(owner);
    members[owner] = Object.fromEntries(list.map((m) => [m, yes.has(m)]));
  }
  return { globals: Object.fromEntries(u.globals.map((n) => [n, g.has(n)])), members, unprobed, containers: u.containers };
}

/** The registry as written to `builtins.json`: one owner to a line, so a change reads as a change to that owner. */
export function format(r: Registry): string {
  const obj = (o: object) => JSON.stringify(o);
  const lines = (o: Record<string, unknown>) => Object.entries(o).map(([k, v]) => `    ${JSON.stringify(k)}: ${obj(v as object)}`).join(',\n');
  return `{
  "globals": ${obj(r.globals)},
  "members": {
${lines(r.members)}
  },
  "unprobed": ${obj(r.unprobed)},
  "containers": {
${Object.entries(r.containers).map(([k, v]) => `    ${JSON.stringify(k)}: ${JSON.stringify(v)}`).join(',\n')}
  }
}
`;
}
