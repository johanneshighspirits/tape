// The share API. Each handler takes a plain request ({ method, headers,
// body, id }) and a context ({ storage, env, now }), and returns
// { status, json?, location?, cookie? }: `handle` adapts that to Vercel's
// functions, `dev.js` to a local server, the tests call it directly.
//
// Tape (holding the upload key):
//   POST /api/upload            { title, size, id?, password? } -> { id, link, putUrl, password? }
//     (password: the one Tape's user chose; without it a new song gets one
//     made here, which the answer carries)
//     then PUTs the MP3 to putUrl, then
//   POST /api/songs/:id/ready   -> { ok }
// A listener:
//   GET  /s/:id                 -> the player page, named after the song
//                                  (the name is no secret; the mix is)
//   POST /api/songs/:id/unlock  { password } -> sets the song's pass cookie
//   GET  /api/songs/:id/info    -> { title, ready, updated, size } (needs the pass)
//   GET  /api/songs/:id/audio   -> 302 to a signed link that expires (needs the pass)
//   POST /api/songs/:id/lock    -> forgets the pass on this device

import {
  checkPassword,
  fingerprint,
  hashPassword,
  newId,
  newPassword,
  noSongHash,
  passwordProblem,
  readPass,
  sameSecret,
  signPass,
  validId,
} from "./crypto.js";
import { storageFromEnv } from "./storage.js";

/** How long a correct password unlocks a song on a device. */
export const PASS_DAYS = 30;
/** How long Tape may take to upload, and how long a play link works. */
const PUT_SECONDS = 15 * 60;
const AUDIO_SECONDS = 6 * 60 * 60;
const TITLE_MAX = 120;
/** Limits that keep the bucket's bill at nothing: one mix, and all songs together. */
const MiB = 1024 * 1024;
const GiB = 1024 * MiB;
function limits(env) {
  const num = (v, d) => (Number(v) > 0 ? Number(v) : d);
  return {
    mix: num(env.TAPE_MAX_MIX_MB, 100) * MiB,
    total: num(env.TAPE_MAX_STORAGE_GB, 9) * GiB,
  };
}

const metaKey = (id) => `songs/${id}/meta.json`;
const audioKey = (id) => `songs/${id}/audio.mp3`;

const fail = (status, error) => ({ status, json: { error } });

function config(env) {
  const uploadKey = env.TAPE_UPLOAD_KEY ?? "";
  const secret = env.TAPE_COOKIE_SECRET ?? "";
  if (uploadKey.length < 24 || secret.length < 32) {
    throw new Error("Set TAPE_UPLOAD_KEY (24+ characters) and TAPE_COOKIE_SECRET (32+ characters)");
  }
  return { uploadKey, secret };
}

function header(req, name) {
  const v = req.headers?.[name] ?? req.headers?.[name.toLowerCase()];
  return Array.isArray(v) ? v[0] : v;
}

function isTape(req, env) {
  const auth = header(req, "authorization") ?? "";
  const key = auth.startsWith("Bearer ") ? auth.slice(7) : "";
  return key !== "" && sameSecret(key, config(env).uploadKey);
}

function cookie(req, name) {
  for (const part of String(header(req, "cookie") ?? "").split(";")) {
    const [k, ...v] = part.trim().split("=");
    if (k === name) return decodeURIComponent(v.join("="));
  }
  return undefined;
}

/** The site's address, for links: PUBLIC_URL, or the request's own host. */
export function origin(req, env) {
  if (env.PUBLIC_URL) return env.PUBLIC_URL.replace(/\/+$/, "");
  const proto = header(req, "x-forwarded-proto") ?? "https";
  return `${proto}://${header(req, "x-forwarded-host") ?? header(req, "host")}`;
}

function secure(req, env) {
  return origin(req, env).startsWith("https://");
}

/**
 * The song's details if the request carries a pass for it, else null. A
 * missing or forged pass is turned away before storage is touched, so
 * strangers can't run up storage requests.
 */
async function songWithPass(req, ctx) {
  const { secret } = config(ctx.env);
  const fp = validId(req.id) ? readPass(secret, req.id, cookie(req, "tape_pass"), ctx.now()) : null;
  if (!fp) return null;
  const meta = await ctx.storage.getJson(metaKey(req.id));
  return meta?.hash && sameSecret(fp, fingerprint(secret, meta.hash)) ? meta : null;
}

function body(req) {
  if (typeof req.body === "string") {
    try {
      return JSON.parse(req.body);
    } catch {
      return {};
    }
  }
  return req.body ?? {};
}

/** POST /api/upload: start a song, or a new mix for one (same link). */
export async function upload(req, ctx) {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!isTape(req, ctx.env)) return fail(401, "wrong upload key");
  const { title, size, id: wanted, password: chosen } = body(req);
  const name =
    String(title ?? "")
      .trim()
      .slice(0, TITLE_MAX) || "Untitled";
  if (chosen !== undefined) {
    const problem = typeof chosen === "string" ? passwordProblem(chosen) : "the password must be text";
    if (problem) return fail(400, problem);
  }
  const max = limits(ctx.env);
  if (!Number.isSafeInteger(size) || size <= 0) return fail(400, "the mix's size is missing");
  if (size > max.mix) return fail(413, `the mix is over ${max.mix / MiB} MB, the share server's limit`);

  let id = wanted;
  let meta = validId(id) ? await ctx.storage.getJson(metaKey(id)) : null;
  let made;
  if (wanted !== undefined && !meta) return fail(404, "no such song: share it anew");
  if (!meta) {
    id = newId();
    meta = { created: ctx.now(), ready: false, version: 0 };
  }
  if (chosen !== undefined) {
    // A new hash only for a new password: the same one keeps every
    // device that unlocked the song unlocked.
    if (!meta.hash || !(await checkPassword(chosen, meta.hash))) meta.hash = await hashPassword(chosen);
  } else if (!meta.hash) {
    made = newPassword();
    meta.hash = await hashPassword(made);
  }
  // Room for it? One listing of the bucket (this mix's old size doesn't count).
  const used = (await ctx.storage.totalSize("songs/")) - (meta.size ?? 0);
  if (used + size > max.total) {
    const gb = (n) => (n / GiB).toFixed(1);
    return fail(507, `the share server is full (${gb(used)} of ${gb(max.total)} GB): delete old songs from the bucket`);
  }
  meta.title = name;
  meta.expect = size;
  await ctx.storage.putJson(metaKey(id), meta);
  // The link only takes an MP3 of exactly this size.
  const putUrl = await ctx.storage.signedUrl(audioKey(id), "PUT", PUT_SECONDS, {
    "content-type": "audio/mpeg",
    "content-length": String(size),
  });
  const json = { id, link: `${origin(req, ctx.env)}/s/${id}`, putUrl };
  if (made) json.password = made;
  return { status: 200, json };
}

/** POST /api/songs/:id/ready: the upload is done. */
export async function ready(req, ctx) {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!isTape(req, ctx.env)) return fail(401, "wrong upload key");
  const meta = validId(req.id) ? await ctx.storage.getJson(metaKey(req.id)) : null;
  if (!meta) return fail(404, "no such song");
  const size = await ctx.storage.size(audioKey(req.id));
  if (!size) return fail(409, "the MP3 has not arrived");
  if (size !== meta.expect) {
    // Not what was announced (the bucket should have refused it): gone.
    await ctx.storage.delete(audioKey(req.id));
    Object.assign(meta, { ready: false, size: 0 });
    await ctx.storage.putJson(metaKey(req.id), meta);
    return fail(413, "the MP3 isn't the size announced");
  }
  delete meta.expect;
  Object.assign(meta, { ready: true, size, updated: ctx.now(), version: (meta.version ?? 0) + 1 });
  await ctx.storage.putJson(metaKey(req.id), meta);
  return { status: 200, json: { ok: true } };
}

/** POST /api/songs/:id/unlock: the password, for a pass cookie. */
export async function unlock(req, ctx) {
  if (req.method !== "POST") return fail(405, "POST only");
  const { password } = body(req);
  // A malformed ID can't be a song: no storage read, no hashing.
  if (!validId(req.id) || typeof password !== "string" || password.length > 1024) return fail(401, "wrong password");
  const meta = await ctx.storage.getJson(metaKey(req.id));
  // The same work and answer whether the song exists or not.
  const ok = (await checkPassword(password, meta?.hash ?? (await noSongHash()))) && meta !== null;
  if (!ok) return fail(401, "wrong password");
  const expires = ctx.now() + PASS_DAYS * 24 * 3600 * 1000;
  const pass = signPass(config(ctx.env).secret, req.id, meta.hash, expires);
  return {
    status: 200,
    json: { ok: true },
    cookie: passCookie(req, ctx, pass, PASS_DAYS * 24 * 3600),
  };
}

/** POST /api/songs/:id/lock: forget the password on this device. */
export async function lock(req, ctx) {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!validId(req.id)) return fail(404, "no such song");
  return { status: 200, json: { ok: true }, cookie: passCookie(req, ctx, "", 0) };
}

function passCookie(req, ctx, value, maxAge) {
  // Only sent to this song's API, never readable by scripts.
  const attrs = [`Path=/api/songs/${req.id}`, `Max-Age=${maxAge}`, "HttpOnly", "SameSite=Lax"];
  if (secure(req, ctx.env)) attrs.push("Secure");
  return `tape_pass=${encodeURIComponent(value)}; ${attrs.join("; ")}`;
}

/** GET /api/songs/:id/info: what the player shows. */
export async function info(req, ctx) {
  if (req.method !== "GET") return fail(405, "GET only");
  const meta = await songWithPass(req, ctx);
  if (!meta) return fail(401, "locked");
  return {
    status: 200,
    json: {
      title: meta.title,
      ready: meta.ready,
      updated: meta.updated ?? null,
      size: meta.size ?? 0,
      version: meta.version ?? 0,
    },
  };
}

/** GET /api/songs/:id/audio: a short-lived link to the MP3. */
export async function audio(req, ctx) {
  if (req.method !== "GET") return fail(405, "GET only");
  const meta = await songWithPass(req, ctx);
  if (!meta) return fail(401, "locked");
  if (!meta.ready) return fail(404, "not uploaded yet");
  return { status: 302, location: await ctx.storage.signedUrl(audioKey(req.id), "GET", AUDIO_SECONDS) };
}

const escapeHtml = (s) =>
  String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

/**
 * GET /s/:id: the player page (`template`, public/player.html) with the
 * song's name in its title, heading and link preview, so tabs and chats
 * show which song it is before the password is given.
 */
export async function page(req, ctx, template) {
  if (req.method !== "GET" && req.method !== "HEAD") return fail(405, "GET only");
  const meta = validId(req.id) ? await ctx.storage.getJson(metaKey(req.id)) : null;
  if (!meta?.title) return { status: 200, html: template };
  const name = escapeHtml(meta.title);
  const head = `<title>${name} · Tape</title>\n    <meta property="og:title" content="${name}" />`;
  const html = template
    .replace("<title>Tape</title>", head)
    .replace('<h1 id="title"></h1>', `<h1 id="title">${name}</h1>`);
  return { status: 200, html };
}

/** The context for a real request: storage and settings from the environment. */
export function contextFromEnv(env = process.env) {
  return { storage: storageFromEnv(env), env, now: () => Date.now() };
}

/** Writes a handler's result to a Node response (Vercel and `dev.js`). */
export function send(res, result) {
  const headers = { "cache-control": "no-store" };
  if (result.cookie) headers["set-cookie"] = result.cookie;
  if (result.location) headers.location = result.location;
  if (result.json !== undefined) headers["content-type"] = "application/json";
  if (result.html !== undefined) headers["content-type"] = "text/html; charset=utf-8";
  res.writeHead(result.status, headers);
  res.end(result.json !== undefined ? JSON.stringify(result.json) : result.html);
}

/** A Vercel function for `handler`; `id` comes from the `[id]` route. */
export function vercel(handler) {
  return async (req, res) => {
    try {
      const ctx = contextFromEnv();
      const id = Array.isArray(req.query?.id) ? req.query.id[0] : req.query?.id;
      send(res, await handler({ method: req.method, headers: req.headers, body: req.body, id }, ctx));
    } catch (e) {
      console.error(e);
      send(res, fail(500, "server error"));
    }
  };
}
