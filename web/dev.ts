// A local stand-in for Vercel, for development and testing without any
// account: the same API handlers and pages, with songs kept in a folder.
//
//   npm run dev        (builds the player script, then serves)
//                      then share from Tape to http://localhost:3000
//
// Settings come from the environment or `.env.local` (see `.env.example`);
// without them it makes up development keys and prints the upload key.

import { createReadStream, existsSync, readFileSync } from "node:fs";
import { mkdir, stat, writeFile } from "node:fs/promises";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { dirname, extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  audio,
  bands,
  type Ctx,
  info,
  lock,
  page,
  mixes,
  ready,
  remove,
  type Req,
  type Result,
  send,
  unlock,
  upload,
} from "./lib/songs.js";
import { LocalStorage } from "./lib/storage.js";

const root = dirname(fileURLToPath(import.meta.url));

// .env.local: KEY=value lines.
if (existsSync(join(root, ".env.local"))) {
  for (const line of readFileSync(join(root, ".env.local"), "utf8").split("\n")) {
    const m = line.match(/^\s*([A-Z0-9_]+)\s*=\s*(.*?)\s*$/);
    if (m && process.env[m[1]] === undefined) process.env[m[1]] = m[2].replace(/^["']|["']$/g, "");
  }
}
const port = Number(process.env.PORT || 3000);
const env = {
  ...process.env,
  TAPE_UPLOAD_KEY: process.env.TAPE_UPLOAD_KEY || "dev-upload-key-0123456789abcdef",
  TAPE_COOKIE_SECRET: process.env.TAPE_COOKIE_SECRET || "dev-cookie-secret-0123456789abcdef0123",
  PUBLIC_URL: process.env.PUBLIC_URL || `http://localhost:${port}`,
};
const storage = new LocalStorage(
  process.env.LOCAL_STORAGE_DIR || join(root, ".dev-storage"),
  env.PUBLIC_URL,
  env.TAPE_COOKIE_SECRET,
);
const ctx: Ctx = { storage, env, now: () => Date.now() };

// The same security headers as vercel.json.
const vercelConfig = JSON.parse(readFileSync(join(root, "vercel.json"), "utf8")) as {
  headers: { headers: { key: string; value: string }[] }[];
};
const vercelHeaders: Record<string, string> = Object.fromEntries(
  vercelConfig.headers[0].headers.map((h) => [h.key, h.value]),
);
delete vercelHeaders["Strict-Transport-Security"];

const routes: Record<string, (req: Req, ctx: Ctx) => Promise<Result>> = { ready, unlock, lock, info, audio, delete: remove };
const types: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".mp3": "audio/mpeg",
  ".svg": "image/svg+xml",
  ".css": "text/css; charset=utf-8",
  ".png": "image/png",
  ".ico": "image/x-icon",
};

async function readBody(req: IncomingMessage, limit: number): Promise<Buffer> {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > limit) throw new Error("too large");
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

/** A file, with byte ranges (phones seek in audio with them). */
async function sendFile(
  req: IncomingMessage,
  res: ServerResponse,
  path: string,
  type: string,
  extra: Record<string, string> = {},
): Promise<void> {
  const { size } = await stat(path);
  const range = /^bytes=(\d*)-(\d*)$/.exec(req.headers.range || "");
  let start = 0,
    end = size - 1,
    status = 200;
  if (range) {
    start = range[1] ? Number(range[1]) : size - Number(range[2]);
    end = range[1] && range[2] ? Math.min(Number(range[2]), size - 1) : size - 1;
    status = 206;
  }
  res.writeHead(status, {
    ...extra,
    "content-type": type,
    "content-length": end - start + 1,
    "accept-ranges": "bytes",
    ...(status === 206 ? { "content-range": `bytes ${start}-${end}/${size}` } : {}),
  });
  if (req.method === "HEAD") {
    res.end();
    return;
  }
  createReadStream(path, { start, end }).pipe(res);
}

createServer(async (req, res) => {
  const url = new URL(req.url ?? "/", env.PUBLIC_URL);
  try {
    // The bucket: signed links only, as on S3.
    if (url.pathname === "/_dev/blob") {
      const query = Object.fromEntries(url.searchParams);
      const method = req.method === "HEAD" ? "GET" : (req.method ?? "GET");
      if (!storage.checkSigned(query, method, req.headers["content-length"]))
        return send(res, { status: 403, json: { error: "bad signature" } });
      const path = storage.path(query.key);
      if (req.method === "PUT") {
        await mkdir(dirname(path), { recursive: true });
        await writeFile(path, await readBody(req, 200 * 1024 * 1024));
        return send(res, { status: 200, json: { ok: true } });
      }
      if (!existsSync(path)) return send(res, { status: 404, json: { error: "no such object" } });
      return sendFile(req, res, path, "audio/mpeg");
    }

    if (url.pathname.startsWith("/api/")) {
      const raw = req.method === "POST" ? (await readBody(req, 64 * 1024)).toString("utf8") : "";
      const request: Req = {
        method: req.method,
        headers: req.headers,
        body: raw,
        version: url.searchParams.get("v") ?? undefined,
      };
      if (url.pathname === "/api/mixes") return send(res, await mixes(request, ctx));
      if (url.pathname === "/api/upload") return send(res, await upload(request, ctx));
      const m = url.pathname.match(/^\/api\/songs\/([^/]+)\/([a-z]+)$/);
      const route = m ? routes[m[2]] : undefined;
      if (m && route) return send(res, await route({ ...request, id: m[1] }, ctx));
      const b = url.pathname.match(/^\/api\/bands\/([^/]+)\/([a-z]+)$/);
      if (b) return send(res, await bands({ ...request, id: b[1], action: b[2] }, ctx));
      return send(res, { status: 404, json: { error: "not found" } });
    }

    // Pages: /s/<id> is the player, named after its song; the rest from
    // public/ (clean URLs).
    const s = url.pathname.match(/^\/s\/([^/]+)\/?$/);
    if (s) {
      const template = readFileSync(join(root, "public", "player.html"), "utf8");
      const result = await page({ method: req.method, headers: req.headers, id: s[1] }, ctx, template);
      res.writeHead(result.status, {
        ...vercelHeaders,
        "content-type": "text/html; charset=utf-8",
        "cache-control": "no-store",
      });
      return res.end(result.html ?? "");
    }
    // /b/<id> is the band page (as vercel.json rewrites it).
    let file = url.pathname === "/" ? "/index.html" : /^\/b\/[^/]+\/?$/.test(url.pathname) ? "/band.html" : url.pathname;
    if (!extname(file)) file += ".html";
    const path = resolve(join(root, "public", file));
    if (!path.startsWith(join(root, "public") + "/") || !existsSync(path)) {
      // As on Vercel: public/404.html for anything that isn't there.
      res.writeHead(404, { ...vercelHeaders, "content-type": "text/html; charset=utf-8" });
      return res.end(readFileSync(join(root, "public", "404.html")));
    }
    return sendFile(req, res, path, types[extname(path)] || "application/octet-stream", vercelHeaders);
  } catch (e) {
    console.error(e);
    send(res, { status: 500, json: { error: "server error" } });
  }
}).listen(port, () => {
  console.log(`Tejp share (development) on ${env.PUBLIC_URL}`);
  console.log(`Songs in ${storage.dir}`);
  if (!process.env.TAPE_UPLOAD_KEY) console.log(`Upload key: ${env.TAPE_UPLOAD_KEY}`);
});
