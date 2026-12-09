// The app's own Vite build for the browser, with one addition: `createRoot` on an element lyite has filled hydrates it.
// The app's config is read as it is; only where the build goes changes.
import fs from 'node:fs';
import path from 'node:path';
import { loadConfigFromFile, mergeConfig } from 'vite';

const shim = path.resolve(process.cwd(), '.lyite/hydrate.ts');

export default async () => {
  const loaded = await loadConfigFromFile({ command: 'build', mode: 'production' }, undefined, process.cwd());
  return mergeConfig(loaded?.config ?? {}, {
    root: process.cwd(),
    build: { outDir: '.lyite/client', emptyOutDir: true },
    plugins: [
      {
        // The server serves the files under the base the build was made for.
        name: 'lyite-base',
        configResolved(config: { base: string }) {
          const file = path.resolve(process.cwd(), '.lyite/app.json');
          fs.writeFileSync(file, JSON.stringify({ ...JSON.parse(fs.readFileSync(file, 'utf8')), base: config.base }));
        },
      },
      {
        name: 'lyite-hydrate',
        enforce: 'pre',
        resolveId(source: string, importer?: string) {
          if (source === 'react-dom/client' && importer !== shim) return shim;
          return null;
        },
      },
    ],
  });
};
