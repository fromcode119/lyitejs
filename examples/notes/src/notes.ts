export type Note = { id: string; title: string; body: string; tags: string[] };

export const notes: Note[] = [
  { id: "hydration", title: "How hydration works", body: "The server writes the page, the browser bundle attaches to it instead of drawing it again.", tags: ["react", "ssr"] },
  { id: "routes", title: "Routes come from the app", body: "The same <Routes> that run in the browser decide what the server renders for a URL.", tags: ["router"] },
  { id: "assets", title: "Assets are the build's", body: "Hashed files from the app's own Vite build are served as they are, kept by the browser for a year.", tags: ["vite", "cache"] },
];
