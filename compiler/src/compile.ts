// The Lyite compiler. Renders the page through the app's own server path twice — once with the real data and once
// with every text of the data replaced by a unique marker — and lines the two results up:
//   - what is the same in both is fixed output;
//   - a marker that arrives intact is a slot, filled from the data at request time;
//   - anything else makes the smallest enclosing component that receives data a "computed" part, whose output is
//     stored for each set of values of the data it reads.
// Texts the code only decides with (read, never shown), identifiers, numbers, yes/no and the length and keys of every
// list and object the page reads are held fixed: they are written to assumptions.json, and a change to one of them
// means compiling again.
/* eslint-disable @typescript-eslint/no-explicit-any */
import fs from 'node:fs';
import path from 'node:path';
import { restoreState, type FrameInfo } from './resolve.ts';
import { flat } from './tree.ts';
import type { Session } from './session.ts';

type Path = (string | number)[];

// A marker carries what common text transforms change (tags, entities, quotes, case, spaces), so a value the code
// sanitises, escapes, re-cases or splits never passes for one it shows as it is.
const OPEN = '⟦', TAIL = '|<i>&amp;"\' Aa</i>', CLOSE = '⟧';
const esc = (x: string) => x.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const MARK = new RegExp(`${OPEN}(\\d+)${esc(TAIL)}${CLOSE}`, 'g');
const WHOLE = new RegExp(`^${OPEN}(\\d+)${esc(TAIL)}${CLOSE}$`);
/** Identifiers, codes, URLs: what code keys, routes and transforms on. They stay as they are; prose gets a slot. */
const IDENT = /^[A-Za-z0-9_.:/#?=&%+@~,;-]*$/;

const strings = (v: any, out: string[] = []): string[] => {
  if (typeof v === 'string') out.push(v);
  else if (v && typeof v === 'object') for (const x of Object.values(v)) strings(x, out);
  return out;
};
export const lookup = (d: any, p: Path): any => p.reduce((o: any, k) => (o == null ? undefined : o[k]), d);
/** What a read of a value depends on: a list's length, an object's keys, or the value itself. */
export const fingerprint = (v: any): any => (Array.isArray(v) ? { length: v.length } : v && typeof v === 'object' ? { keys: Object.keys(v).join(',') } : v);

class Mismatch extends Error {}
class NotRebuildable extends Error {}

interface Residual {
  info: FrameInfo;
  props: { r: any; m: any };
  provided: Map<any, { r: any; m: any }>;
  deps: Path[];
  pure: boolean;
}

export interface Compiled {
  dir: string;
  ms: number;
  slots: number;
  computed: { name: string; why: string; reads: number; pure: boolean }[];
  assumptions: number;
  marked: number;
  steering: number;
  impure: string[];
}

function stripFrames(list: any[]): any[] {
  const out: any[] = [];
  for (const x of list) {
    if (x && typeof x === 'object' && x.f) out.push(...stripFrames(x.c));
    else if (x && typeof x === 'object' && x.c) out.push({ ...x, c: stripFrames(x.c) });
    else out.push(x);
  }
  return out;
}
/** Everything a part of the marked tree read, its own components included. */
function readsIn(n: any, out = new Map<string, Path>()): Map<string, Path> {
  if (!n || typeof n !== 'object') return out;
  if (Array.isArray(n)) { n.forEach((x) => readsIn(x, out)); return out; }
  if (n.f?.reads) for (const r of n.f.reads) out.set(r, JSON.parse(r));
  if (Array.isArray(n.c)) n.c.forEach((x: any) => readsIn(x, out));
  return out;
}
/** Does this value carry anything from the page's data? Values that do not are the page's environment. */
function hasMarker(v: any, seen = new Set<any>()): boolean {
  if (typeof v === 'string') return v.includes(OPEN);
  if (v === null || typeof v !== 'object' || seen.has(v)) return false;
  seen.add(v);
  if (v instanceof Map) { for (const [k, x] of v) if (hasMarker(k, seen) || hasMarker(x, seen)) return true; return false; }
  if (v instanceof Set) { for (const x of v) if (hasMarker(x, seen)) return true; return false; }
  for (const k of Reflect.ownKeys(v)) { const d = Object.getOwnPropertyDescriptor(v, k); if (d && 'value' in d && hasMarker(d.value, seen)) return true; }
  return false;
}

/** Calls that give a different answer on two renders of the same data: randomness, clocks, fresh ids. */
function withImpurityCheck<T>(fn: () => T, seen: Map<string, number>): { out: T; impure: boolean } {
  let impure = false;
  const hit = (kind: string) => { impure = true; seen.set(kind, (seen.get(kind) ?? 0) + 1); };
  const g = globalThis as any;
  const random = Math.random, RealDate = g.Date, perf = g.performance, crypto = g.crypto;
  Math.random = () => { hit('Math.random'); return random(); };
  g.Date = new Proxy(RealDate, {
    construct(t, a) { if (!a.length) hit('new Date()'); return Reflect.construct(t, a); },
    apply(t, self, a) { hit('Date()'); return Reflect.apply(t, self, a); },
    get(t, k) { if (k === 'now') hit('Date.now'); return Reflect.get(t, k); },
  });
  const watch = (obj: any, name: string, keys: string[]) => (obj ? new Proxy(obj, {
    get(t, k) { const v = Reflect.get(t, k); if (typeof k === 'string' && keys.includes(k) && typeof v === 'function') return (...a: any[]) => { hit(`${name}.${k}`); return v.apply(t, a); }; return v; },
  }) : obj);
  try { Object.defineProperty(g, 'performance', { value: watch(perf, 'performance', ['now']), configurable: true, writable: true }); } catch { /* not replaceable here */ }
  try { Object.defineProperty(g, 'crypto', { value: watch(crypto, 'crypto', ['randomUUID', 'getRandomValues']), configurable: true, writable: true }); } catch { /* not replaceable here */ }
  try { return { out: fn(), impure }; }
  finally {
    Math.random = random; g.Date = RealDate;
    try { Object.defineProperty(g, 'performance', { value: perf, configurable: true, writable: true }); } catch { /* restored as far as allowed */ }
    try { Object.defineProperty(g, 'crypto', { value: crypto, configurable: true, writable: true }); } catch { /* restored as far as allowed */ }
  }
}

/** One compile of one page. Create it, call `compile`, then `write` (or use `compilePage`). */
export class Compiler {
  private real: any;
  private marked: any;
  private readonly paths: Path[] = [];
  private steering = new Set<string>();
  private readonly dataObjects = new Set<any>();
  private readonly objectPaths = new Map<any, Path>();
  private readonly tracked = new WeakMap<object, any>();
  private readonly residuals: Residual[] = [];
  private readonly wantState = new Set<number>();
  private readonly impureCalls = new Map<string, number>();
  private slots = 0;
  private readonly why: string[] = [];

  readonly session: Session;

  constructor(session: Session) { this.session = session; }

  private get r() { return this.session.resolver; }

  // ---- data, real and marked ------------------------------------------------------------------------
  private markAll(v: any, at: Path): any {
    if (typeof v === 'string') {
      if (this.steering.has(JSON.stringify(at)) || IDENT.test(v)) return v;
      this.paths.push(at);
      return `${OPEN}${this.paths.length - 1}${TAIL}${CLOSE}`;
    }
    if (Array.isArray(v)) return v.map((x, i) => this.markAll(x, [...at, i]));
    if (v && typeof v === 'object') {
      const o: any = {};
      for (const [k, x] of Object.entries(v)) o[k] = typeof x === 'string' && this.session.host.keep?.(k, [...at, k]) ? x : this.markAll(x, [...at, k]);
      return o;
    }
    return v;
  }
  private markData(): void {
    this.paths.length = 0; this.dataObjects.clear(); this.objectPaths.clear();
    this.marked = this.track(this.markAll(this.real, []), []);
    const collect = (v: any, at: Path) => {
      if (v && typeof v === 'object' && !this.dataObjects.has(v)) {
        this.dataObjects.add(v); this.objectPaths.set(v, at);
        for (const [k, x] of Object.entries(v)) collect(x, [...at, Array.isArray(v) ? Number(k) : k]);
      }
    };
    collect(this.marked, []);
  }
  /** The marked data as the page's code sees it: every property read is recorded against the component that read it. */
  private track(v: any, at: Path): any {
    if (!v || typeof v !== 'object') return v;
    let p = this.tracked.get(v);
    if (p) return p;
    const r = this.r;
    const self = this;
    p = new Proxy(v, {
      get(t, k, recv) {
        const x = Reflect.get(t, k, recv);
        if (typeof k === 'string' && (Object.prototype.hasOwnProperty.call(t, k) || (Array.isArray(t) && k === 'length'))) {
          const f = r.frameStack[r.frameStack.length - 1];
          const where = k === 'length' && Array.isArray(t) ? at : [...at, Array.isArray(t) ? Number(k) : k];
          if (f) (f.reads ??= new Set()).add(JSON.stringify(where));
          if (x && typeof x === 'object') return self.track(x, [...at, Array.isArray(t) ? Number(k) : k]);
        }
        return x;
      },
    });
    this.tracked.set(v, p);
    return p;
  }
  /** Marked texts the page read but never showed anywhere in its output. */
  private readButNotShown(M: any[]): Set<string> {
    const shown = new Set<number>();
    for (const t of strings(stripFrames(M))) for (const x of t.matchAll(MARK)) shown.add(Number(x[1]));
    const out = new Set<string>();
    for (const [k, p] of readsIn(M)) {
      const v = lookup(this.marked, p);
      if (typeof v === 'string') { const m = WHOLE.exec(v); if (m && !shown.has(Number(m[1]))) out.add(k); }
    }
    return out;
  }
  /** Where data enters the tree: a component that receives a piece of the data, or reads one itself. */
  private entersData(f: FrameInfo): boolean {
    return Boolean(f.reads?.size) || Object.values(f.props ?? {}).some((v) => this.dataObjects.has(v));
  }

  private renderTree(d: any, frames: boolean): any[] {
    const r = this.r;
    r.annotate = frames; r.frameIds = 0; r.treeContext = { id: 1, overflow: '' };
    try {
      this.session.render(d);
      if (this.session.trees.length !== 1) throw new Error(`expected one renderToString call, got ${this.session.trees.length}`);
      return flat(this.session.trees[0], [], frames);
    } finally { r.annotate = false; }
  }

  // ---- lining up the two renders ----------------------------------------------------------------------
  private text(r: string, m: string): any {
    if (r === m) return r;
    if (!m.includes(OPEN)) throw new Mismatch(`text ${JSON.stringify(r).slice(0, 60)}`);
    const parts: (string | Path)[] = [];
    let last = 0, rebuilt = '';
    for (const x of m.matchAll(MARK)) {
      if (x.index! > last) { parts.push(m.slice(last, x.index)); rebuilt += m.slice(last, x.index); }
      const p = this.paths[Number(x[1])]; parts.push(p); rebuilt += String(lookup(this.real, p));
      last = x.index! + x[0].length;
    }
    if (last < m.length) { parts.push(m.slice(last)); rebuilt += m.slice(last); }
    if (rebuilt !== r) throw new Mismatch(`transformed text ${JSON.stringify(r).slice(0, 60)}`);
    this.slots++;
    return { $: parts };
  }
  private value(r: any, m: any): any {
    if (typeof r === 'string' && typeof m === 'string') return this.text(r, m);
    if (r === m) return r;
    if (Array.isArray(r) && Array.isArray(m)) { if (r.length !== m.length) throw new Mismatch('array length'); return r.map((x, i) => this.value(x, m[i])); }
    if (r && m && typeof r === 'object' && typeof m === 'object' && !Array.isArray(r) && !Array.isArray(m)) {
      const ks = Object.keys(r);
      if (ks.join() !== Object.keys(m).join()) throw new Mismatch('keys');
      const o: any = {};
      for (const k of ks) o[k] = this.value(r[k], m[k]);
      return { $o: o };
    }
    throw new Mismatch(`value ${String(r).slice(0, 40)}`);
  }
  private nodes(r: any[], m: any[]): any[] {
    if (r.length !== m.length) throw new Mismatch('child count');
    return r.map((x, i) => this.node(x, m[i]));
  }
  private node(r: any, m: any): any {
    if (typeof r === 'string' || typeof m === 'string') {
      if (typeof r !== 'string' || typeof m !== 'string') throw new Mismatch('text vs node');
      return this.text(r, m);
    }
    if (typeof r === 'number') { if (r !== m) throw new Mismatch('number'); return r; }
    if (r.f) {
      if (!m.f || r.f.type !== m.f.type) throw new Mismatch('component');
      try { return { c: this.nodes(r.c, m.c), frame: r.f.name }; }
      catch (e) { if (!(e instanceof Mismatch)) throw e; return this.residual(r, m, e.message); }
    }
    if (r.s) {
      if (!m.s || Boolean(r.x) !== Boolean(m.x)) throw new Mismatch('suspense');
      return { s: true, ...(r.x ? { x: true } : {}), c: this.nodes(r.c, m.c) };
    }
    if (r.t !== m.t) throw new Mismatch(`tag ${r.t}/${m.t}`);
    const rk = Object.keys(r.p), mk = Object.keys(m.p);
    if (rk.join() !== mk.join()) throw new Mismatch('attributes');
    const p: any = {};
    for (const k of rk) p[k] = this.value(r.p[k], m.p[k]);
    const out: any = { t: r.t, p, c: this.nodes(r.c, m.c) };
    if (r.v) out.v = true;
    if (r.h !== undefined || m.h !== undefined) out.h = this.text(r.h ?? '', m.h ?? '');
    if (r.l !== undefined) out.l = this.text(r.l, m.l);
    return out;
  }

  // ---- computed parts: the component rendered again with its inputs rebuilt from the data ------------------
  private rebuild(m: any, r: any, d: any, seen = new Map<any, any>()): any {
    if (m !== r && typeof m !== 'string' && !hasMarker(m)) return r;
    if (typeof m === 'string') {
      if (!m.includes(OPEN)) { if (m !== r) throw new NotRebuildable('string'); return m; }
      return m.replace(MARK, (_x, k) => String(lookup(d, this.paths[Number(k)])));
    }
    if (m === r) return m;
    if (m === null || typeof m !== 'object' || r === null || typeof r !== 'object') throw new NotRebuildable(`value ${typeof m}`);
    if (seen.has(m)) return seen.get(m);
    if (Array.isArray(m)) {
      if (!Array.isArray(r) || r.length !== m.length) throw new NotRebuildable('array');
      const out: any[] = []; seen.set(m, out);
      m.forEach((x, i) => out.push(this.rebuild(x, r[i], d, seen)));
      return out;
    }
    const proto = Object.getPrototypeOf(m);
    if (proto !== Object.prototype && proto !== null) {
      if (m.$$typeof === Symbol.for('react.transitional.element')) {
        if (m.type !== r.type) throw new NotRebuildable('element type');
        const out = { ...m }; seen.set(m, out);
        out.props = this.rebuild(m.props, r.props, d, seen);
        return out;
      }
      throw new NotRebuildable(`object ${proto?.constructor?.name}`);
    }
    if (Object.keys(m).join() !== Object.keys(r).join()) throw new NotRebuildable('keys');
    const out: any = {}; seen.set(m, out);
    for (const k of Object.keys(m)) out[k] = this.rebuild(m[k], r[k], d, seen);
    return out;
  }
  /** A computed part's output for some data, rendered inside the app's own render scope. */
  renderPart(res: Residual, d: any, impurity?: { impure: boolean }): any[] {
    const r = this.r;
    const props = this.rebuild(res.props.m, res.props.r, d);
    const provided = new Map<any, any>();
    for (const [ctx, mv] of res.provided) provided.set(ctx, this.rebuild(mv.m, mv.r, d));
    const prevP = r.provided, prevT = r.treeContext;
    let out: any[] = [];
    this.session.within(d, () => {
      r.provided = provided; r.treeContext = res.info.treeContext;
      if (res.info.state) restoreState(res.info.state);
      try {
        const go = () => flat(r.resolveTree(r.element(res.info.type, props)), []);
        if (impurity) { const x = withImpurityCheck(go, this.impureCalls); out = x.out; impurity.impure = x.impure; } else out = go();
      } finally { r.provided = prevP; r.treeContext = prevT; }
    });
    return out;
  }
  /** Which parts of the data a computed part reads: every data object it receives and every data text in its inputs. */
  private dependencies(values: any[]): Path[] {
    const out = new Map<string, Path>(); const seen = new Set<any>();
    const walk = (v: any) => {
      if (typeof v === 'string') { for (const x of v.matchAll(MARK)) { const p = this.paths[Number(x[1])]; out.set(JSON.stringify(p), p); } return; }
      if (v === null || typeof v !== 'object' || seen.has(v)) return;
      seen.add(v);
      if (this.objectPaths.has(v)) { const p = this.objectPaths.get(v)!; out.set(JSON.stringify(p), p); return; }
      if (v instanceof Map) { for (const [k, x] of v) { walk(k); walk(x); } return; }
      for (const k of Reflect.ownKeys(v)) { const d = Object.getOwnPropertyDescriptor(v, k); if (d && 'value' in d) walk(d.value); }
    };
    values.forEach(walk);
    return [...out.values()];
  }
  private residual(r: any, m: any, why: string): any {
    // Everything computed from a piece of data is recomputed together, starting where that data enters the tree.
    if (!this.entersData(m.f)) throw new Mismatch(why);
    const res: Residual = { info: r.f, props: { r: r.f.props, m: m.f.props }, provided: new Map(), deps: [], pure: true };
    for (const [ctx, rv] of r.f.provided) res.provided.set(ctx, { r: rv, m: m.f.provided.get(ctx) });
    try {
      const again = JSON.stringify(this.renderPart(res, this.real));
      if (again !== JSON.stringify(stripFrames(r.c))) { if (!r.f.state) this.wantState.add(r.f.id); throw new NotRebuildable('re-render differs'); }
    } catch (e) {
      if (e instanceof NotRebuildable) throw new Mismatch(`inside ${r.f.name}`);
      throw e;
    }
    const deps = new Map(this.dependencies([res.props.m, ...[...res.provided.values()].map((x) => x.m)]).map((p) => [JSON.stringify(p), p]));
    for (const [k, p] of readsIn(m)) deps.set(k, p);
    // A read of a whole object (an array's length) covers the reads inside it.
    const keys = [...deps.keys()];
    res.deps = [...deps.entries()].filter(([k]) => !keys.some((o) => o !== k && k.startsWith(o.slice(0, -1) + ','))).map(([, p]) => p);
    const impurity = { impure: false };
    this.renderPart(res, this.real, impurity);
    res.pure = !impurity.impure;
    this.residuals.push(res);
    this.why.push(why);
    return { r: this.residuals.length - 1 };
  }

  /** Compiles the page for this data and writes it to `dir`. `extra` data sets get their computed outputs stored too. */
  async compile(data: any, dir: string, extra: any[] = []): Promise<Compiled> {
    this.real = data;
    this.steering = new Set();
    this.r.snapshotIds = new Set();
    this.markData();
    await this.session.warm(this.real);
    const t0 = performance.now();
    let R = this.renderTree(this.real, true);
    let M = this.renderTree(this.marked, true);
    // Second pass: what the code only decided with stays as it is.
    this.steering = this.readButNotShown(M);
    this.markData();
    M = this.renderTree(this.marked, true);
    let program: any[] | null = null;
    // Parts that failed only because they did not know the render state before them: record that state, try again.
    for (let round = 0; round < 4; round++) {
      this.residuals.length = 0; this.why.length = 0; this.slots = 0;
      try { program = this.nodes(R, M); } catch (e) { if (!(e instanceof Mismatch) || !this.wantState.size) throw e; program = null; }
      if (!this.wantState.size) break;
      this.r.snapshotIds = new Set([...this.r.snapshotIds, ...this.wantState]); this.wantState.clear();
      R = this.renderTree(this.real, true);
    }
    if (!program) throw new Error('the page could not be compiled');
    const ms = performance.now() - t0;

    fs.mkdirSync(dir, { recursive: true });
    // Component boundaries carry no output: their children join the parent's list.
    const groupsOut = (list: any[]): any[] => list.flatMap((n) =>
      n && typeof n === 'object' && n.frame !== undefined ? groupsOut(n.c)
        : n && typeof n === 'object' && Array.isArray(n.c) && !n.$ ? [{ ...n, c: groupsOut(n.c) }] : [n]);
    fs.writeFileSync(path.join(dir, 'program.json'), JSON.stringify(groupsOut(program)));
    const computed = this.residuals.map((res) => ({
      name: res.info.name,
      deps: res.deps,
      pure: res.pure,
      entries: (res.pure || this.session.host.validUntil ? [this.real, ...extra] : []).map((x) => ({ values: res.deps.map((p) => lookup(x, p)), tree: this.renderPart(res, x) })),
    }));
    fs.writeFileSync(path.join(dir, 'computed.json'), JSON.stringify(computed));
    fs.writeFileSync(path.join(dir, 'data.json'), JSON.stringify(this.real));
    const rendered = this.session.render(this.real);
    if (this.session.host.meta) fs.writeFileSync(path.join(dir, 'meta.json'), JSON.stringify(this.session.host.meta(this.real, rendered) ?? null));
    const assumed = [...readsIn(M)].map(([, p]) => p).filter((p) => { const v = lookup(this.marked, p); return !(typeof v === 'string' && WHOLE.test(v)); });
    fs.writeFileSync(path.join(dir, 'assumptions.json'), JSON.stringify(assumed.map((p) => ({ path: p, value: fingerprint(lookup(this.real, p)) }))));
    return {
      dir,
      ms,
      slots: this.slots,
      computed: this.residuals.map((res, i) => ({ name: res.info.name, why: this.why[i], reads: res.deps.length, pure: res.pure })),
      assumptions: assumed.length,
      marked: this.paths.length,
      steering: this.steering.size,
      impure: [...this.impureCalls].map(([k, n]) => `${k} ×${n}`),
    };
  }

  /** A data set the compiler never saw: every slotted text different, with characters HTML must escape. */
  variant(data: any): any {
    this.real = data; this.markData();
    const slotted = new Set(this.paths.map((p) => JSON.stringify(p)));
    const walk = (v: any, at: Path): any => {
      if (typeof v === 'string') {
        if (!slotted.has(JSON.stringify(at))) return v;
        const i = [...slotted].indexOf(JSON.stringify(at));
        return `Other <text> & "ünï ${i}"`;
      }
      if (Array.isArray(v)) return v.map((x, i) => walk(x, [...at, i]));
      if (v && typeof v === 'object') { const o: any = {}; for (const [k, x] of Object.entries(v)) o[k] = walk(x, [...at, k]); return o; }
      return v;
    };
    return walk(data, []);
  }
}

/** Does this data keep everything a compiled page holds fixed? Then only its data changes, no compile needed. */
export function keepsAssumptions(dir: string, data: any): boolean {
  const file = path.join(dir, 'assumptions.json');
  if (!fs.existsSync(file)) return false;
  const held: { path: Path; value: any }[] = JSON.parse(fs.readFileSync(file, 'utf8'));
  return held.every((a) => JSON.stringify(fingerprint(lookup(data, a.path))) === JSON.stringify(a.value));
}
