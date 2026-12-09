// A small JSON API for the example: GET /posts and GET /posts/:id, open to any origin.
import fs from "node:fs";
import http from "node:http";

const posts = JSON.parse(fs.readFileSync(new URL("./posts.json", import.meta.url), "utf8")) as { id: number }[];

http
  .createServer((req, res) => {
    res.setHeader("Access-Control-Allow-Origin", "*");
    res.setHeader("Content-Type", "application/json");
    const id = /^\/posts\/(\d+)$/.exec(req.url ?? "")?.[1];
    if (req.url === "/posts") return void res.end(JSON.stringify(posts));
    const post = id ? posts.find((p) => p.id === Number(id)) : undefined;
    if (post) return void res.end(JSON.stringify(post));
    res.statusCode = 404;
    res.end(JSON.stringify({ error: "not found" }));
  })
  .listen(4000, "127.0.0.1", () => console.log("api on http://127.0.0.1:4000"));
