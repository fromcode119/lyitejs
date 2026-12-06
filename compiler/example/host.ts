// The example app as a Lyite host: loaded once with the React the compiler gives it, rendered per data.
/* eslint-disable @typescript-eslint/no-explicit-any */
import path from 'node:path';
import { requireWith, type Host } from '../src/host.ts';

export default (): Host => {
  let app: { render(data: any): string };
  return {
    boot(react) { app = requireWith(path.join(import.meta.dirname, 'app.cts'), react); },
    render(data) { return app.render(data); },
    meta(data) { return { title: data.page.title }; },
    // A post's "New" badge goes a week after its date.
    validUntil(data) {
      const ends = data.posts.map((p: any) => Date.parse(p.date) + 7 * 24 * 3600 * 1000).filter((t: number) => t > Date.now());
      return ends.length ? Math.min(...ends) : null;
    },
  };
};
