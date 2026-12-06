// One booted app: the host loaded once with either Lyite's resolver ('lyite', for compiling) or React itself
// ('react', the reference), and every `renderToString` the app makes captured.
/* eslint-disable @typescript-eslint/no-explicit-any */
import React from 'react';
import { renderToString as reactRenderToString } from 'react-dom/server';
import * as ReactDOMServer from 'react-dom/server';
import { Resolver, reactFor, jsxRuntimeFor, reactDom, onceStyles } from './resolve.ts';
import type { Host, ReactModules } from './host.ts';

/** The same sequence of "random" numbers before every render, so two renders of the same data agree. A part that
 *  uses randomness is still found: the compiler watches for the calls themselves. */
export function seedRandom(): void {
  let s = 42;
  Math.random = () => { s = (s * 1664525 + 1013904223) % 4294967296; return s / 4294967296; };
}

export class Session {
  readonly resolver = new Resolver();
  /** Every tree the app handed to renderToString during the last render (resolved, in 'lyite' mode) and the HTML
   *  each call returned. */
  trees: any[] = [];
  htmls: string[] = [];
  private hook: null | (() => void) = null;

  readonly host: Host;
  readonly mode: 'lyite' | 'react';

  constructor(host: Host, mode: 'lyite' | 'react') {
    this.host = host;
    this.mode = mode;
    this.resolver.everyStyle = mode === 'lyite';
  }

  modules(): ReactModules {
    const self = this;
    const server = { ...(ReactDOMServer as object) } as any;
    if (this.mode === 'react') {
      server.renderToString = (el: any, options?: any) => { const html = reactRenderToString(el, options); self.htmls.push(html); return html; };
      return { 'react-dom/server': server };
    }
    const r = this.resolver;
    server.renderToString = (el: any) => {
      if (self.hook) { const h = self.hook; self.hook = null; h(); return ''; }
      const tree = r.resolveTree(el);
      self.trees.push(tree);
      const html = reactRenderToString(React.createElement(React.Fragment, null, onceStyles(tree)));
      self.htmls.push(html);
      return html;
    };
    const jsx = jsxRuntimeFor(r);
    return { 'react': reactFor(r), 'react/jsx-runtime': jsx, 'react/jsx-dev-runtime': jsx, 'react-dom': reactDom, 'react-dom/server': server };
  }

  async boot(): Promise<void> {
    await this.host.boot(this.modules());
  }

  render(data: any): any {
    this.trees = []; this.htmls = [];
    seedRandom();
    return this.host.render(data);
  }

  /** Renders like a warm server: once, then lets the lazy parts that render started resolve. */
  async warm(data: any): Promise<void> {
    this.render(data);
    for (let i = 0; i < 3; i++) await new Promise((r) => setImmediate(r));
  }

  /** Runs fn where the app's renderToString would run for this data: inside everything the app sets up around it. */
  within(data: any, fn: () => void): void {
    this.hook = fn;
    try { this.host.render(data); }
    finally { if (this.hook) { this.hook = null; throw new Error('the app made no renderToString call'); } }
  }

  /** The one HTML the last render produced. */
  html(): string {
    if (this.htmls.length !== 1) throw new Error(`expected one renderToString call, got ${this.htmls.length}`);
    return this.htmls[0];
  }
}
