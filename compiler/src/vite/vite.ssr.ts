// The app's own Vite build for the server: one file with the app and everything it imports. React stays an import,
// since the server runs it natively. The app's config is read as it is; only the entry and where the build goes change.
import fs from 'node:fs';
import path from 'node:path';
import { loadConfigFromFile, mergeConfig } from 'vite';

const { entry, router } = JSON.parse(fs.readFileSync(path.resolve(process.cwd(), '.lyite/ssr.json'), 'utf8')) as { entry: string; router: string[] };
const shim = path.resolve(process.cwd(), '.lyite/router.ts');

export default async () => {
  const loaded = await loadConfigFromFile({ command: 'build', mode: 'production', isSsrBuild: true }, undefined, process.cwd());
  return mergeConfig(loaded?.config ?? {}, {
    root: process.cwd(),
    build: {
      ssr: entry,
      outDir: '.lyite/server',
      emptyOutDir: true,
      minify: false,
      copyPublicDir: false,
      rollupOptions: { external: [/^react(-dom)?(\/.*)?$/], output: { entryFileNames: 'entry.js', format: 'es' } },
    },
    ssr: { noExternal: true },
    plugins: [
      {
        // The router the app imports is the server's: see compiler/src/app.ts `routerShim`.
        name: 'lyite-router',
        enforce: 'pre',
        resolveId(source: string, importer?: string) {
          return router.includes(source) && importer !== shim ? shim : null;
        },
      },
    ],
  });
};
