// `react-dom/client` for a page lyite has filled: `createRoot` on the element the server wrote into hydrates it, so an
// app that calls createRoot hydrates without a change. An element lyite did not fill is rendered into, as before.
import type { ReactNode } from 'react';
import { createRoot as create, hydrateRoot } from 'react-dom/client';

export { hydrateRoot };

export function createRoot(container: Element | DocumentFragment, options?: Parameters<typeof create>[1]) {
  if (!(container instanceof Element) || !container.hasAttribute('data-lyite')) return create(container, options);
  let root: ReturnType<typeof hydrateRoot> | undefined;
  return {
    render(children: ReactNode) {
      if (root) root.render(children);
      else root = hydrateRoot(container, children, options as never);
    },
    unmount() {
      root?.unmount();
    },
  };
}

export default { createRoot, hydrateRoot };
