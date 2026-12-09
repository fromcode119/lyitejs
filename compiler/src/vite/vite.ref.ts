// The app's own Vite build for the server as Node runs it: dependencies stay imports, so Node loads the app's own
// React. This is the reference `lyite-compile compare` renders with `renderToString`.
import fs from 'node:fs';
import path from 'node:path';
import { loadConfigFromFile, mergeConfig } from 'vite';

const { entry } = JSON.parse(fs.readFileSync(path.resolve(process.cwd(), '.lyite/ssr.json'), 'utf8')) as { entry: string };

export default async () => {
  const loaded = await loadConfigFromFile({ command: 'build', mode: 'production', isSsrBuild: true }, undefined, process.cwd());
  return mergeConfig(loaded?.config ?? {}, {
    root: process.cwd(),
    build: { ssr: entry, outDir: '.lyite/ref', emptyOutDir: true, minify: false, copyPublicDir: false, rollupOptions: { output: { entryFileNames: 'entry.js', format: 'es' } } },
  });
};
