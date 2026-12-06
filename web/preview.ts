import { createReadStream } from "node:fs";
import { stat } from "node:fs/promises";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { homedir } from "node:os";
import { extname, relative, resolve, sep } from "node:path";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: {
    root: { type: "string" },
    host: { type: "string", default: "127.0.0.1" },
    port: { type: "string", default: "8080" },
  },
});
if (!values.root) throw new Error("A directory containing the built ToanWood UI is required.");
const root = resolve(values.root);
const port = Number(values.port);
if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error("Invalid preview port.");
const host = values.host;
const contentTypes: Readonly<Record<string, string>> = {
  ".html": "text/html; charset=utf-8", ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8", ".wasm": "application/wasm", ".png": "image/png",
  ".json": "application/json",
};

function fail(response: ServerResponse, status: number) {
  response.writeHead(status, { "Content-Type": "text/plain; charset=utf-8" });
  response.end(status === 404 ? "File not found." : "Invalid preview request.");
}

async function serve(request: IncomingMessage, response: ServerResponse) {
  if (request.method !== "GET" && request.method !== "HEAD") return fail(response, 405);
  const url = new URL(request.url ?? "/", "http://localhost");
  const pathname = decodeURIComponent(url.pathname);
  let file = resolve(root, "." + (pathname === "/" ? "/index.html" : pathname));
  const destination = relative(root, file);
  if (destination === ".." || destination.startsWith(".." + sep)) return fail(response, 404);
  let info = await stat(file).catch(() => null);
  if (!info && pathname === "/starter-tones/catalog.json") {
    file = resolve(process.env.XDG_DATA_HOME || resolve(homedir(), ".local/share"), "toanwood/starter-catalog.json");
    info = await stat(file).catch(() => null);
  }
  if (!info?.isFile()) return fail(response, 404);
  response.writeHead(200, {
    "Content-Type": contentTypes[extname(file)] ?? "application/octet-stream",
    "Content-Length": info.size,
    "Cache-Control": "no-store",
    "X-Content-Type-Options": "nosniff",
  });
  if (request.method === "HEAD") {
    response.end();
  } else {
    createReadStream(file).on("error", error => response.destroy(error)).pipe(response);
  }
}

const server = createServer((request, response) => {
  void serve(request, response).catch(() => fail(response, 400));
});
server.listen(port, host, () => {
  const address = server.address();
  const localHost = host === "0.0.0.0" ? "127.0.0.1" : host;
  if (address && typeof address !== "string") {
    console.log(`ToanWood is available at http://${localHost}:${address.port}/`);
  }
});
