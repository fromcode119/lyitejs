// React, the way a server renders it, for the compiler: the app's own React calls make elements here, and
// resolveTree() renders them to host elements exactly as react-dom/server would, with hooks answering as on a
// server, useId ids in React's own format and Suspense boundaries kept. With `annotate` on, every component leaves
// a transparent frame in the output: which component made this part, with which props, under which context values.
/* eslint-disable @typescript-eslint/no-explicit-any */
import React from 'react';
import * as ReactDOM from 'react-dom';

export class Unsupported extends Error {}
/** A render that is waiting on something the server does not have yet; the nearest Suspense renders its fallback. */
export class Suspended extends Error {}

const REACT_ELEMENT = Symbol.for('react.transitional.element');
const REACT_PORTAL = Symbol.for('react.portal');
const REACT_CONTEXT = Symbol.for('react.context');
const REACT_PROVIDER = Symbol.for('react.provider');
const REACT_CONSUMER = Symbol.for('react.consumer');
const REACT_FORWARD_REF = Symbol.for('react.forward_ref');
const REACT_MEMO = Symbol.for('react.memo');
const REACT_LAZY = Symbol.for('react.lazy');

export interface TreeContext { id: number; overflow: string }
export interface FrameInfo {
  id: number;
  name: string;
  type: any;
  props: any;
  provided: Map<any, any>;
  treeContext: TreeContext;
  state?: Map<object, Record<string, any>>;
  reads?: Set<string>;
}

/** Transparent in React's output: renders its children unchanged. */
export function LyiteFrame(p: { children?: any }): any { return p.children ?? null; }
const PENDING = new Promise(() => undefined);
/** Stands for a Suspense boundary React's server left to the client: `<!--$!--><template></template>fallback<!--/$-->`. */
export function ClientRendered(): never { throw PENDING; }

/** Copies of the plain objects reachable (a few levels deep) from some values: the mutable state a render carries. */
export function snapshotState(roots: any[], depth = 3): Map<object, Record<string, any>> {
  const out = new Map<object, Record<string, any>>();
  const walk = (v: any, d: number) => {
    if (v === null || typeof v !== 'object' || out.has(v) || d < 0) return;
    const proto = Object.getPrototypeOf(v);
    if (Object.isFrozen(v) || (proto !== Object.prototype && proto !== null)) {
      if (proto !== Object.prototype && proto !== null && !Array.isArray(v)) for (const k of Object.keys(v)) walk(v[k], d - 1);
      return;
    }
    out.set(v, { ...v });
    for (const k of Object.keys(v)) walk(v[k], d - 1);
  };
  for (const r of roots) walk(r, depth);
  return out;
}
export function restoreState(state: Map<object, Record<string, any>>): void {
  for (const [obj, snap] of state) {
    for (const k of Object.keys(obj)) if (!(k in snap)) delete (obj as any)[k];
    Object.assign(obj, snap);
  }
}

// ---- emotion's write-once styles ---------------------------------------------------------------------------
// emotion (a CSS-in-JS library) writes a component's <style> only where its class is used FIRST on the page, so
// where a style lands depends on everything rendered before it. With `everyStyle` on, its cache forgets what it
// wrote and every use carries its <style>; onceStyles() then keeps the first of each, where emotion would put it.
const FORGETFUL = new Proxy({}, { get: () => undefined, set: () => true, has: () => false });
const forgetful = new WeakMap<object, any>();
function everyStyleCache(value: any): any {
  if (!value || typeof value !== 'object' || !value.inserted || !value.registered || typeof value.insert !== 'function' || !value.sheet) return value;
  let p = forgetful.get(value);
  if (!p) { p = new Proxy(value, { get: (t, k) => (k === 'inserted' ? FORGETFUL : Reflect.get(t, k)) }); forgetful.set(value, p); }
  return p;
}
const isWriteOnceStyle = (type: any, props: any) => type === 'style' && props && typeof props['data-emotion'] === 'string';
/** A resolved React tree with every write-once <style> after the first identical one removed, in document order. */
export function onceStyles(node: any, seen = new Set<string>()): any {
  if (Array.isArray(node)) return node.map((x) => onceStyles(x, seen)).filter((x) => x !== null);
  if (node == null || typeof node !== 'object' || node.$$typeof !== REACT_ELEMENT) return node;
  if (isWriteOnceStyle(node.type, node.props)) {
    const k = `${node.props['data-emotion']}\u0000${node.props.dangerouslySetInnerHTML?.__html ?? ''}`;
    if (seen.has(k)) return null;
    seen.add(k);
    return node;
  }
  const c = node.props?.children;
  if (c === undefined) return node;
  const kids = onceStyles(Array.isArray(c) ? c : [c], seen);
  return React.cloneElement(node, undefined, ...kids);
}

export class Resolver {
  provided = new Map<any, any>();
  /** React's server tree context (ReactFizzTreeContext): the position useId derives its id from. */
  treeContext: TreeContext = { id: 1, overflow: '' };
  private localIdCounter = 0;
  private didUseId = false;
  annotate = false;
  everyStyle = false;
  frameIds = 0;
  /** The components being rendered right now, innermost last: whoever is on top made the current read. */
  readonly frameStack: FrameInfo[] = [];
  /** Frames whose render-scoped state (plain objects reachable from the context values in force) is recorded. */
  snapshotIds = new Set<number>();

  element(type: any, props: Record<string, any>): any {
    const { key, ...rest } = props;
    return { $$typeof: REACT_ELEMENT, type, key: key == null ? null : String(key), ref: rest.ref ?? null, props: rest, _owner: null, _store: { validated: 1 } };
  }
  readContext(ctx: any): any { return this.provided.has(ctx) ? this.provided.get(ctx) : ctx._currentValue; }
  pushTreeContext(base: TreeContext, total: number, index: number): TreeContext {
    let baseId = base.id;
    let baseLength = 32 - Math.clz32(baseId) - 1;
    baseId &= ~(1 << baseLength);
    const slot = index + 1;
    const length = 32 - Math.clz32(total) + baseLength;
    if (length > 30) {
      const overflowBits = baseLength - (baseLength % 5);
      const overflow = (baseId & ((1 << overflowBits) - 1)).toString(32);
      baseId >>= overflowBits;
      baseLength -= overflowBits;
      return { id: (1 << (32 - Math.clz32(total) + baseLength)) | (slot << baseLength) | baseId, overflow: overflow + base.overflow };
    }
    return { id: (1 << length) | (slot << baseLength) | baseId, overflow: base.overflow };
  }
  useId(): string {
    const ctx = this.treeContext;
    const treeId = (ctx.id & ~(1 << (32 - Math.clz32(ctx.id) - 1))).toString(32) + ctx.overflow;
    const local = this.localIdCounter++;
    this.didUseId = true;
    return `:R${treeId}${local > 0 ? `H${local.toString(32)}` : ''}:`;
  }
  /** A function component as React's renderWithHooks runs it: an id-using component is its own tree level. */
  private renderFunction(fn: () => any): any {
    const prevCounter = this.localIdCounter, prevUsed = this.didUseId;
    this.localIdCounter = 0; this.didUseId = false;
    let out: any, used: boolean;
    try { out = fn(); used = this.didUseId; } finally { this.localIdCounter = prevCounter; this.didUseId = prevUsed; }
    if (!used) return this.resolveTree(out);
    const prev = this.treeContext;
    this.treeContext = this.pushTreeContext(prev, 1, 0);
    try { return this.resolveTree(out); } finally { this.treeContext = prev; }
  }
  private resolveArray(list: any[]): any[] {
    const prev = this.treeContext;
    try { return list.map((x, i) => { this.treeContext = this.pushTreeContext(prev, list.length, i); return this.resolveTree(x); }); }
    finally { this.treeContext = prev; }
  }
  resolveTree(node: any): any {
    if (node == null || typeof node !== 'object') return node;
    if (Array.isArray(node)) return this.resolveArray(node);
    if (node.$$typeof !== REACT_ELEMENT) {
      if (node.$$typeof === REACT_PORTAL) throw new Unsupported('portal');
      if (typeof node[Symbol.iterator] === 'function') return this.resolveArray([...node]);
      return node;
    }
    const type = node.type;
    const kids = (c: any) => { const r = this.resolveTree(c); return Array.isArray(r) ? r : r === undefined ? [] : [r]; };
    if (typeof type === 'string') { const { children, ...rest } = node.props; return React.createElement(type, { ...rest, key: node.key }, ...kids(children)); }
    if (type === React.Fragment || type === React.StrictMode || type === React.Profiler) return React.createElement(React.Fragment, { key: node.key }, ...kids(node.props.children));
    if (type === React.Suspense) {
      try { return React.createElement(React.Suspense, { key: node.key }, ...kids(node.props.children)); }
      catch (e) { if (!(e instanceof Suspended)) throw e; return React.createElement(React.Suspense, { key: node.key, fallback: this.resolveTree(node.props.fallback) }, React.createElement(ClientRendered)); }
    }
    const tt = type?.$$typeof;
    if (tt === REACT_CONSUMER) {
      if (typeof node.props.children !== 'function') throw new Unsupported('Consumer without a function child');
      return this.resolveTree(node.props.children(this.readContext(type._context)));
    }
    if (tt === REACT_CONTEXT || tt === REACT_PROVIDER) {
      const ctx = tt === REACT_CONTEXT ? type : type._context;
      const had = this.provided.has(ctx); const prev = this.provided.get(ctx);
      this.provided.set(ctx, this.everyStyle ? everyStyleCache(node.props.value) : node.props.value);
      try { return React.createElement(React.Fragment, { key: node.key }, ...kids(node.props.children)); }
      finally { if (had) this.provided.set(ctx, prev); else this.provided.delete(ctx); }
    }
    if (tt === REACT_FORWARD_REF) { const { ref, ...props } = node.props; return this.framed(type.render, node, () => this.renderFunction(() => type.render(props, ref ?? null))); }
    if (tt === REACT_MEMO) return this.resolveTree({ ...node, type: type.type });
    if (tt === REACT_LAZY) {
      let inner: any;
      try { inner = type._init(type._payload); } catch (e) { if (e && typeof (e as any).then === 'function') throw new Suspended(); throw e; }
      return this.resolveTree({ ...node, type: inner });
    }
    if (typeof type !== 'function') throw new Unsupported(`element type ${String(type)}`);
    if (type.prototype && type.prototype.isReactComponent) return this.framed(type, node, () => this.resolveTree(this.renderClass(type, node.props)));
    return this.framed(type, node, () => this.renderFunction(() => type(node.props, undefined)));
  }
  private framed(type: any, node: any, render: () => any): any {
    if (!this.annotate) return render();
    const info: FrameInfo = { id: ++this.frameIds, name: type?.displayName || type?.name || 'anonymous', type, props: node.props, provided: new Map(this.provided), treeContext: this.treeContext };
    if (this.snapshotIds.has(info.id)) info.state = snapshotState([...this.provided.values()]);
    this.frameStack.push(info);
    let out: any;
    try { out = render(); } finally { this.frameStack.pop(); }
    return React.createElement(LyiteFrame, { key: node.key, f: info }, out);
  }
  /** What react-dom/server does with a class: construct, derive state, componentWillMount with setState queued, render. */
  renderClass(type: any, rawProps: any): any {
    let props = rawProps;
    if (type.defaultProps) { props = { ...rawProps }; for (const k in type.defaultProps) if (props[k] === undefined) props[k] = type.defaultProps[k]; }
    const ctxType = type.contextType;
    const context = ctxType ? this.readContext(ctxType) : {};
    const queue: any[] = [];
    const updater = { isMounted: () => false, enqueueSetState: (_i: any, p: any) => queue.push(p), enqueueReplaceState: (_i: any, p: any) => { queue.length = 0; queue.push(p); }, enqueueForceUpdate: () => undefined };
    const inst = Reflect.construct(type, [props, context]);
    inst.props = props; inst.context = context; inst.updater = updater;
    let state = inst.state === undefined ? null : inst.state;
    if (typeof type.getDerivedStateFromProps === 'function') { const partial = type.getDerivedStateFromProps(props, state); if (partial != null) state = { ...state, ...partial }; }
    inst.state = state;
    const cwm = typeof type.getDerivedStateFromProps !== 'function' && typeof inst.getSnapshotBeforeUpdate !== 'function' && (inst.UNSAFE_componentWillMount ?? inst.componentWillMount);
    if (typeof cwm === 'function') {
      cwm.call(inst);
      for (const p of queue) { const partial = typeof p === 'function' ? p.call(inst, inst.state, props, context) : p; if (partial != null) inst.state = { ...inst.state, ...partial }; }
    }
    return inst.render();
  }
}

/** React as the app sees it while the compiler runs it: elements are made, never rendered; hooks answer as on a server. */
export function reactFor(r: Resolver): Record<string, any> {
  const noop = () => undefined;
  const createElement = (type: any, p: any, ...children: any[]) => {
    const props: any = {};
    let key: any;
    if (p != null) for (const k in p) { if (k === 'key') key = p[k]; else if (k !== '__self' && k !== '__source') props[k] = p[k]; }
    if (children.length) props.children = children.length === 1 ? children[0] : children;
    return r.element(type, key === undefined ? props : { ...props, key });
  };
  const R: any = { ...(React as object) };
  Object.assign(R, {
    createElement,
    useContext: (ctx: any) => r.readContext(ctx),
    use: (ctx: any) => { if (ctx && typeof ctx.then === 'function') { if (ctx.status === 'fulfilled') return ctx.value; throw new Suspended(); } return r.readContext(ctx); },
    useState: (init: any) => [typeof init === 'function' ? init() : init, noop],
    useReducer: (_r: any, init: any, initFn?: any) => [initFn ? initFn(init) : init, noop],
    useMemo: (fn: any) => fn(),
    useCallback: (fn: any) => fn,
    useRef: (v: any) => ({ current: v }),
    useEffect: noop, useLayoutEffect: noop, useInsertionEffect: noop, useImperativeHandle: noop, useDebugValue: noop,
    useTransition: () => [false, noop],
    useDeferredValue: (v: any) => v,
    useOptimistic: (v: any) => [v, noop],
    useActionState: (_a: any, init: any) => [init, noop, false],
    useSyncExternalStore: (_s: any, get: any, getServer?: any) => { if (!getServer) throw new Unsupported('useSyncExternalStore without getServerSnapshot'); return getServer(); },
    useId: () => r.useId(),
  });
  R.default = R;
  return R;
}
export function jsxRuntimeFor(r: Resolver): Record<string, any> {
  const jsx = (type: any, props: any, key?: any) => { const p = props ?? {}; return r.element(type, key === undefined ? { ...p } : { ...p, key }); };
  return { jsx, jsxs: jsx, jsxDEV: jsx, Fragment: React.Fragment };
}
export const reactDom = { ...(ReactDOM as object), default: ReactDOM };
