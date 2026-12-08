// Serves the static export the way the desktop app does: `/drafts` is `drafts.html`.
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { extname, join, normalize } from "node:path";

const TYPES = {
  ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css",
  ".svg": "image/svg+xml", ".json": "application/json", ".txt": "text/plain",
  ".woff2": "font/woff2", ".png": "image/png", ".ico": "image/x-icon",
};

export function serve(folder, port) {
  const server = createServer(async (request, response) => {
    const path = normalize(decodeURIComponent(new URL(request.url, "http://localhost").pathname));
    const tries = path.endsWith("/") ? [join(path, "index.html")] : [path, `${path}.html`];
    for (const candidate of tries) {
      try {
        const body = await readFile(join(folder, candidate));
        response.writeHead(200, { "content-type": TYPES[extname(candidate)] ?? "application/octet-stream" });
        return response.end(body);
      } catch {}
    }
    response.writeHead(404).end();
  });
  return new Promise((resolve) => server.listen(port, "127.0.0.1", () => resolve(server)));
}

if (import.meta.url === `file://${process.argv[1]}`) {
  await serve(process.argv[2] ?? "out", Number(process.argv[3] ?? 1431));
}
