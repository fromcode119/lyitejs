// A resolved React tree as plain JSON: {t: tag, p: props, c: children}, fragments and arrays flattened,
// null and booleans dropped. `v` marks a void element, `h` raw inner HTML, `l` an option's label; `{s, c}` is a
// resolved Suspense boundary and `{s, x, c: fallback}` one left to the client. With `frames`, every component's
// frame stays in as `{f, c}`. This is the form the Rust executor reads (see src/program.rs).
/* eslint-disable @typescript-eslint/no-explicit-any */
import React from 'react';
import { LyiteFrame, ClientRendered } from './resolve.ts';

const VOID = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'keygen', 'link', 'meta', 'param', 'source', 'track', 'wbr']);

export function flat(node: unknown, out: unknown[] = [], frames = false): unknown[] {
  if (node == null || typeof node === 'boolean') return out;
  if (Array.isArray(node)) { node.forEach((n) => flat(n, out, frames)); return out; }
  if (typeof node === 'string' || typeof node === 'number') { if (node !== '') out.push(node); return out; }
  const el = node as React.ReactElement<Record<string, any>>;
  if (el.type === React.Fragment) return flat(el.props.children, out, frames);
  if (el.type === LyiteFrame) {
    if (!frames) return flat(el.props.children, out, frames);
    out.push({ f: el.props.f, c: flat(el.props.children, [], frames) });
    return out;
  }
  if (el.type === React.Suspense) {
    const only = el.props.children as React.ReactElement | undefined;
    if (only && typeof only === 'object' && only.type === ClientRendered) { out.push({ s: true, x: true, c: flat(el.props.fallback, [], frames) }); return out; }
    out.push({ s: true, c: flat(el.props.children, [], frames) });
    return out;
  }
  if (typeof el.type !== 'string') throw new Error(`not a host element: ${String((el.type as { name?: string })?.name ?? el.type)}`);
  const { children, dangerouslySetInnerHTML, ...rest } = el.props;
  const p: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(rest)) {
    if (typeof v === 'function' || v === undefined) continue;
    if (v && typeof v === 'object' && !['Object', 'Array'].includes((v as object).constructor?.name ?? 'Object')) continue;
    p[k] = v;
  }
  const o: Record<string, unknown> = { t: el.type, p, c: el.type === 'textarea' ? [] : flat(children, [], frames) };
  if (el.type === 'textarea' && children !== undefined && p.value === undefined && p.defaultValue === undefined) p.children = children;
  if (VOID.has(el.type)) o.v = true;
  if (dangerouslySetInnerHTML) o.h = (dangerouslySetInnerHTML as { __html: string }).__html;
  if (el.type === 'option') { const kids = o.c as unknown[]; if (kids.every((k) => typeof k === 'string' || typeof k === 'number')) o.l = kids.join(''); }
  out.push(o);
  return out;
}
