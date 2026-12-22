// The share API. Each handler takes a plain request ({ method, headers,
// body, id }) and a context ({ storage, env, now }), and returns a Result:
// `vercel` adapts that to Vercel's functions, `dev.ts` to a local server, the
// tests call it directly.
//
// Tape (holding the upload key):
//   POST /api/upload            { title, size, id?, password?, seconds?, peaks? }
//                               -> { id, link, band, putUrl, password? }
//     (password: the one Tape's user chose; without it a new song gets one
//     made here, which the answer carries. band: the band page's link, for
//     every song with this password; seconds and peaks: the mix's length
//     and lo-res waveform, 0–255 a bar, kept once the MP3 is ready)
//     then PUTs the MP3 to putUrl, then
//   POST /api/songs/:id/ready   -> { ok, mixes }: how many mixes the song has now
//   POST /api/mixes             { ids } -> { mixes: { id: count } } (0: no such song here)
//   POST /api/songs/:id/delete  -> { ok }: the song and every mix of it gone
//                                  (404 if it wasn't there)
// A listener:
//   GET  /s/:id                 -> the player page, named after the song
//                                  (the name is no secret; the mix is)
//   POST /api/songs/:id/unlock  { password } -> sets the song's pass cookie
//                                  (and its band's: the password is the same)
//   GET  /api/songs/:id/info    -> { title, ready, updated, size, version, band, seconds, peaks,
//                                    mixes: [{ version, updated, size, seconds, peaks }] } (newest first;
//                                  needs the pass)
//   GET  /api/songs/:id/audio?v=N -> 302 to a signed link to mix N (the latest without v) that
//                                  expires (needs the pass)
//   POST /api/songs/:id/lock    -> forgets the pass on this device (and band passes)
// A band (every song shared with one password):
//   GET  /b/:id                 -> the band page: its songs, after the password
//   POST /api/bands/:id/unlock  { password } -> sets the band's pass cookie,
//                                  which opens each of its songs too
//   GET  /api/bands/:id/songs   -> { songs: [{ id, title, updated, seconds,
//                                    mixes: [{ version, updated, seconds }] }] } (needs the pass)
//
// Every mix of a song is kept, so listeners can hear how it grew. When the
// bucket is full, a song's new mix makes room by dropping its oldest ones.
//   POST /api/bands/:id/lock    -> forgets the band's pass on this device

import type { IncomingHttpHeaders, IncomingMessage, ServerResponse } from "node:http";

import {
  bandIdFor,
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
import { type Storage, storageFromEnv } from "./storage.js";

/** Settings from the environment (see `.env.example`). */
export type Env = Record<string, string | undefined>;

/** A request, as every handler sees it. */
export interface Req {
  method?: string;
  headers?: IncomingHttpHeaders;
  body?: unknown;
  /** The song or band ID from the route, if the route has one. */
  id?: string;
  /** What a band route asks for: unlock, songs or lock. */
  action?: string;
  /** The `v` in the query: which mix. */
  version?: string;
}

/** What a handler answers: a status with JSON, HTML or a redirect, maybe a cookie. */
export interface Result {
  status: number;
  json?: unknown;
  html?: string;
  location?: string;
  cookie?: string | string[];
}

export interface Ctx {
  storage: Storage;
  env: Env;
  now: () => number;
}

/** A song's details, kept in the bucket as `songs/<id>/meta.json`. */
export interface Meta {
  title?: string;
  /** The password's scrypt hash. */
  hash?: string;
  created: number;
  ready: boolean;
  version: number;
  /** The MP3's size once it is there. */
  size?: number;
  updated?: number;
  /** The size Tape announced for the upload under way. */
  expect?: number;
  /** The band it belongs to: the one its password names (see `bandIdFor`). */
  band?: string;
  /** The mix's length and lo-res waveform (0–255 a bar), from Tejp. */
  seconds?: number;
  peaks?: number[];
  /** The same for the upload under way: they take over once it is ready. */
  expectWave?: { seconds?: number; peaks?: number[] };
  /** Every mix, oldest first (the last is the one above). Missing in songs
   * shared before mixes were kept: their one mix is `audio.mp3`. */
  mixes?: Mix[];
  /** Mixes to delete once the upload under way is ready, to make room. */
  expectDrop?: number[];
}

/** One mix of a song. */
export interface Mix {
  version: number;
  updated: number;
  size: number;
  seconds?: number;
  peaks?: number[];
  /** Where its MP3 is in the bucket. */
  file: string;
}

/** A song's mixes, oldest first (one made up for a song from before mixes were kept). */
function mixesOf(id: string, meta: Meta): Mix[] {
  if (meta.mixes) return meta.mixes;
  if (!meta.ready || !meta.size) return [];
  const { version, size, seconds, peaks } = meta;
  return [{ version, updated: meta.updated ?? meta.created, size, seconds, peaks, file: audioKey(id) }];
}

/** The most bars a waveform may have. */
const PEAKS_MAX = 1000;

/** The length and waveform Tejp sent, if they make sense. */
function wave(seconds: unknown, peaks: unknown): { seconds?: number; peaks?: number[] } {
  const ok = (n: unknown): n is number => typeof n === "number" && Number.isFinite(n);
  return {
    seconds: ok(seconds) && seconds > 0 && seconds < 24 * 3600 ? seconds : undefined,
    peaks:
      Array.isArray(peaks) &&
      peaks.length > 0 &&
      peaks.length <= PEAKS_MAX &&
      peaks.every((p) => Number.isInteger(p) && p >= 0 && p <= 255)
        ? peaks
        : undefined,
  };
}

/**
 * A band, kept as `bands/<id>.json`: the hash its songs share (so the band's
 * pass opens them) and its songs, newest last. A song counts only while its
 * own details still name the band, so a song shared anew with another
 * password leaves.
 */
export interface Band {
  hash: string;
  created: number;
  songs: string[];
}

/** How long a correct password unlocks a song on a device. */
export const PASS_DAYS = 30;
/** How long Tape may take to upload, and how long a play link works. */
const PUT_SECONDS = 15 * 60;
const AUDIO_SECONDS = 6 * 60 * 60;
const TITLE_MAX = 120;
/** Limits that keep the bucket's bill at nothing: one mix, and all songs together. */
const MiB = 1024 * 1024;
const GiB = 1024 * MiB;
function limits(env: Env) {
  const num = (v: string | undefined, d: number) => (Number(v) > 0 ? Number(v) : d);
  return {
    mix: num(env.TAPE_MAX_MIX_MB, 100) * MiB,
    total: num(env.TAPE_MAX_STORAGE_GB, 9) * GiB,
  };
}

const metaKey = (id: string) => `songs/${id}/meta.json`;
const audioKey = (id: string) => `songs/${id}/audio.mp3`;
const mixKey = (id: string, version: number) => `songs/${id}/mix-${version}.mp3`;
const bandKey = (id: string) => `bands/${id}.json`;
/** A band's pass cookie: one per band, as a device may know several. */
const BAND_COOKIE = "tape_band_";
/** What a band's pass is signed for (never a song ID, so the two can't be swapped). */
const bandPassId = (id: string) => `band.${id}`;

const fail = (status: number, error: string): Result => ({ status, json: { error } });

function config(env: Env) {
  const uploadKey = env.TAPE_UPLOAD_KEY ?? "";
  const secret = env.TAPE_COOKIE_SECRET ?? "";
  if (uploadKey.length < 24 || secret.length < 32) {
    throw new Error("Set TAPE_UPLOAD_KEY (24+ characters) and TAPE_COOKIE_SECRET (32+ characters)");
  }
  return { uploadKey, secret };
}

function header(req: Req, name: string): string | undefined {
  const v = req.headers?.[name] ?? req.headers?.[name.toLowerCase()];
  return Array.isArray(v) ? v[0] : v;
}

function isTejp(req: Req, env: Env): boolean {
  const auth = header(req, "authorization") ?? "";
  const key = auth.startsWith("Bearer ") ? auth.slice(7) : "";
  return key !== "" && sameSecret(key, config(env).uploadKey);
}

function cookie(req: Req, name: string): string | undefined {
  for (const part of String(header(req, "cookie") ?? "").split(";")) {
    const [k, ...v] = part.trim().split("=");
    if (k === name) return decodeURIComponent(v.join("="));
  }
  return undefined;
}

/** The site's address, for links: PUBLIC_URL, or the request's own host. */
export function origin(req: Req, env: Env): string {
  if (env.PUBLIC_URL) return env.PUBLIC_URL.replace(/\/+$/, "");
  const proto = header(req, "x-forwarded-proto") ?? "https";
  return `${proto}://${header(req, "x-forwarded-host") ?? header(req, "host")}`;
}

function secure(req: Req, env: Env): boolean {
  return origin(req, env).startsWith("https://");
}

/** The band passes the request carries: [band ID, cookie value]. */
function bandCookies(req: Req): [string, string][] {
  const found: [string, string][] = [];
  for (const part of String(header(req, "cookie") ?? "").split(";")) {
    const [k, ...v] = part.trim().split("=");
    const band = k.startsWith(BAND_COOKIE) ? k.slice(BAND_COOKIE.length) : "";
    if (validId(band)) found.push([band, decodeURIComponent(v.join("="))]);
  }
  return found;
}

/**
 * The song's details if the request carries a pass for it (the song's own,
 * or its band's), else null. A missing or forged pass is turned away before
 * storage is touched, so strangers can't run up storage requests.
 */
async function songWithPass(req: Req, ctx: Ctx): Promise<(Meta & { hash: string }) | null> {
  const { secret } = config(ctx.env);
  if (!validId(req.id)) return null;
  const now = ctx.now();
  const own = readPass(secret, req.id, cookie(req, "tape_pass"), now);
  const bands = bandCookies(req).flatMap(([band, value]) => {
    const fp = readPass(secret, bandPassId(band), value, now);
    return fp ? [{ band, fp }] : [];
  });
  if (!own && bands.length === 0) return null;
  const meta = await ctx.storage.getJson<Meta>(metaKey(req.id));
  if (!meta?.hash) return null;
  const want = fingerprint(secret, meta.hash);
  const ok = (own && sameSecret(own, want)) || bands.some((b) => b.band === meta.band && sameSecret(b.fp, want));
  return ok ? { ...meta, hash: meta.hash } : null;
}

/** The request's JSON body, or an empty object. */
function body(req: Req): Record<string, unknown> {
  if (typeof req.body === "string") {
    try {
      return JSON.parse(req.body);
    } catch {
      return {};
    }
  }
  return (req.body as Record<string, unknown> | undefined) ?? {};
}

/** POST /api/upload: start a song, or a new mix for one (same link). */
export async function upload(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!isTejp(req, ctx.env)) return fail(401, "wrong upload key");
  const { title, size, id: wanted, password: chosen, seconds, peaks } = body(req);
  const name =
    String(title ?? "")
      .trim()
      .slice(0, TITLE_MAX) || "Untitled";
  if (chosen !== undefined) {
    const problem = typeof chosen === "string" ? passwordProblem(chosen) : "the password must be text";
    if (problem) return fail(400, problem);
  }
  const max = limits(ctx.env);
  if (typeof size !== "number" || !Number.isSafeInteger(size) || size <= 0) {
    return fail(400, "the mix's size is missing");
  }
  if (size > max.mix) return fail(413, `the mix is over ${max.mix / MiB} MB, the share server's limit`);

  let meta = validId(wanted) ? await ctx.storage.getJson<Meta>(metaKey(wanted)) : null;
  if (wanted !== undefined && !meta) return fail(404, "no such song: share it anew");
  const id = meta && validId(wanted) ? wanted : newId();
  meta ??= { created: ctx.now(), ready: false, version: 0 };
  // Room for it? One listing of the bucket. If not, this song's oldest
  // mixes go once the new one is there (the latest too, if it must).
  let used = await ctx.storage.totalSize("songs/");
  const drop: number[] = [];
  for (const mix of mixesOf(id, meta)) {
    if (used + size <= max.total) break;
    used -= mix.size;
    drop.push(mix.version);
  }
  if (used + size > max.total) {
    const gb = (n: number) => (n / GiB).toFixed(1);
    return fail(507, `the share server is full (${gb(used)} of ${gb(max.total)} GB): delete old songs from the bucket`);
  }
  if (drop.length) meta.expectDrop = drop;
  else delete meta.expectDrop;
  // The password in effect: the one chosen, one made here for a new song,
  // or (none given) the song's own, which keeps its band.
  let made: string | undefined;
  if (typeof chosen !== "string" && !meta.hash) made = newPassword();
  const password = typeof chosen === "string" ? chosen : made;
  if (password !== undefined) await joinBand(ctx, id, meta, password);
  meta.title = name;
  meta.expect = size;
  meta.expectWave = wave(seconds, peaks);
  await ctx.storage.putJson(metaKey(id), meta);
  // The link only takes an MP3 of exactly this size.
  const putUrl = await ctx.storage.signedUrl(mixKey(id, (meta.version ?? 0) + 1), "PUT", PUT_SECONDS, {
    "content-type": "audio/mpeg",
    "content-length": String(size),
  });
  const json: { id: string; link: string; band?: string; putUrl: string; password?: string } = {
    id,
    link: `${origin(req, ctx.env)}/s/${id}`,
    band: meta.band && `${origin(req, ctx.env)}/b/${meta.band}`,
    putUrl,
  };
  if (made) json.password = made;
  return { status: 200, json };
}

/**
 * Puts the song (details `meta`, not saved yet) in the band `password`
 * names, taking the band's hash, and out of any band it was in before.
 */
async function joinBand(ctx: Ctx, id: string, meta: Meta, password: string): Promise<void> {
  const { secret } = config(ctx.env);
  const bandId = await bandIdFor(secret, password);
  let band = await ctx.storage.getJson<Band>(bandKey(bandId));
  if (!band) {
    // A new band takes over the song's hash if the password is the song's
    // own, so every device that unlocked the song stays unlocked.
    const keep = meta.hash && (await checkPassword(password, meta.hash)) ? meta.hash : undefined;
    band = { hash: keep ?? (await hashPassword(password)), created: ctx.now(), songs: [] };
  }
  if (meta.band && meta.band !== bandId) {
    const old = await ctx.storage.getJson<Band>(bandKey(meta.band));
    if (old?.songs.includes(id)) {
      old.songs = old.songs.filter((s) => s !== id);
      await ctx.storage.putJson(bandKey(meta.band), old);
    }
  }
  meta.hash = band.hash;
  meta.band = bandId;
  if (!band.songs.includes(id)) {
    band.songs.push(id);
    await ctx.storage.putJson(bandKey(bandId), band);
  }
}

/** POST /api/songs/:id/ready: the upload is done. */
export async function ready(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!isTejp(req, ctx.env)) return fail(401, "wrong upload key");
  if (!validId(req.id)) return fail(404, "no such song");
  const id = req.id;
  const meta = await ctx.storage.getJson<Meta>(metaKey(id));
  if (!meta) return fail(404, "no such song");
  const version = (meta.version ?? 0) + 1;
  const file = mixKey(id, version);
  const size = await ctx.storage.size(file);
  if (!size) return fail(409, "the MP3 has not arrived");
  if (size !== meta.expect) {
    // Not what was announced (the bucket should have refused it): gone.
    // The mixes before it stay.
    await ctx.storage.delete(file);
    delete meta.expect;
    delete meta.expectDrop;
    await ctx.storage.putJson(metaKey(id), meta);
    return fail(413, "the MP3 isn't the size announced");
  }
  delete meta.expect;
  // This mix's length and waveform, or none (from a Tejp that sends none).
  const { seconds, peaks } = meta.expectWave ?? {};
  delete meta.expectWave;
  // Old mixes that make room for it.
  const drop = meta.expectDrop ?? [];
  delete meta.expectDrop;
  const mixes = mixesOf(id, meta).filter((m) => !drop.includes(m.version));
  for (const gone of mixesOf(id, meta).filter((m) => drop.includes(m.version))) await ctx.storage.delete(gone.file);
  const updated = ctx.now();
  mixes.push({ version, updated, size, seconds, peaks, file });
  meta.mixes = mixes;
  Object.assign(meta, { seconds, peaks, ready: true, size, updated, version });
  await ctx.storage.putJson(metaKey(id), meta);
  return { status: 200, json: { ok: true, mixes: mixes.length } };
}

/** The most songs `mixes` counts in one go. */
const COUNT_MAX = 200;

/** POST /api/mixes: how many mixes each of these songs has here, for Tejp's song list. */
export async function mixes(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!isTejp(req, ctx.env)) return fail(401, "wrong upload key");
  const { ids } = body(req);
  if (!Array.isArray(ids) || ids.length > COUNT_MAX) return fail(400, `ids: a list of at most ${COUNT_MAX}`);
  const counts = await Promise.all(
    [...new Set(ids)].filter(validId).map(async (id) => {
      const meta = await ctx.storage.getJson<Meta>(metaKey(id));
      return [id, meta ? mixesOf(id, meta).length : 0] as const;
    }),
  );
  return { status: 200, json: { mixes: Object.fromEntries(counts) } };
}

/** POST /api/songs/:id/delete: Tejp takes a song off the server, every mix and its place in its band. */
export async function remove(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!isTejp(req, ctx.env)) return fail(401, "wrong upload key");
  if (!validId(req.id)) return fail(404, "no such song");
  const id = req.id;
  const meta = await ctx.storage.getJson<Meta>(metaKey(id));
  if (!meta) return fail(404, "no such song");
  // Every mix, an old song's audio.mp3, and an upload that never finished.
  const files = new Set([...mixesOf(id, meta).map((m) => m.file), audioKey(id), mixKey(id, (meta.version ?? 0) + 1)]);
  for (const file of files) await ctx.storage.delete(file);
  if (meta.band) {
    const band = await ctx.storage.getJson<Band>(bandKey(meta.band));
    if (band?.songs.includes(id)) {
      band.songs = band.songs.filter((s) => s !== id);
      await ctx.storage.putJson(bandKey(meta.band), band);
    }
  }
  await ctx.storage.delete(metaKey(id));
  return { status: 200, json: { ok: true } };
}

/** POST /api/songs/:id/unlock: the password, for a pass cookie. */
export async function unlock(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "POST") return fail(405, "POST only");
  const { password } = body(req);
  // A malformed ID can't be a song: no storage read, no hashing.
  if (!validId(req.id) || typeof password !== "string" || password.length > 1024) return fail(401, "wrong password");
  const meta = await ctx.storage.getJson<Meta>(metaKey(req.id));
  // The same work and answer whether the song exists or not.
  const ok = await checkPassword(password, meta?.hash ?? (await noSongHash()));
  if (!ok || !meta?.hash) return fail(401, "wrong password");
  const expires = ctx.now() + PASS_DAYS * 24 * 3600 * 1000;
  const { secret } = config(ctx.env);
  const maxAge = PASS_DAYS * 24 * 3600;
  const cookies = [passCookie(req, ctx, signPass(secret, req.id, meta.hash, expires), maxAge)];
  // The band page ("all songs") opens too: the song's password is the band's.
  if (validId(meta.band)) {
    cookies.push(bandCookie(req, ctx, meta.band, signPass(secret, bandPassId(meta.band), meta.hash, expires), maxAge));
  }
  return { status: 200, json: { ok: true }, cookie: cookies };
}

/**
 * POST /api/songs/:id/lock: forget the password on this device: the song's
 * pass, and any band pass, which would open it again.
 */
export async function lock(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!validId(req.id)) return fail(404, "no such song");
  const bands = bandCookies(req).map(([band]) => bandCookie(req, ctx, band, "", 0));
  return { status: 200, json: { ok: true }, cookie: [passCookie(req, ctx, "", 0), ...bands] };
}

function cookieAttrs(req: Req, ctx: Ctx, path: string, maxAge: number): string {
  // Never readable by scripts.
  const attrs = [`Path=${path}`, `Max-Age=${maxAge}`, "HttpOnly", "SameSite=Lax"];
  if (secure(req, ctx.env)) attrs.push("Secure");
  return attrs.join("; ");
}

function passCookie(req: Req, ctx: Ctx, value: string, maxAge: number): string {
  // Only sent to this song's API.
  return `tape_pass=${encodeURIComponent(value)}; ${cookieAttrs(req, ctx, `/api/songs/${req.id}`, maxAge)}`;
}

function bandCookie(req: Req, ctx: Ctx, band: string, value: string, maxAge: number): string {
  // Sent to the band's API and to every song's (each checks it is its band).
  return `${BAND_COOKIE}${band}=${encodeURIComponent(value)}; ${cookieAttrs(req, ctx, "/api/", maxAge)}`;
}

/** GET /api/songs/:id/info: what the player shows. */
export async function info(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "GET") return fail(405, "GET only");
  const meta = await songWithPass(req, ctx);
  if (!meta || !req.id) return fail(401, "locked");
  const mixes = mixesOf(req.id, meta)
    .map(({ version, updated, size, seconds, peaks }) => ({
      version,
      updated,
      size,
      seconds: seconds ?? null,
      peaks: peaks ?? null,
    }))
    .reverse();
  return {
    status: 200,
    json: {
      mixes,
      title: meta.title,
      ready: meta.ready,
      updated: meta.updated ?? null,
      size: meta.size ?? 0,
      version: meta.version ?? 0,
      // For the link to the band page: whoever has the pass knows its password.
      band: meta.band ?? null,
      seconds: meta.seconds ?? null,
      peaks: meta.peaks ?? null,
    },
  };
}

/** GET /api/songs/:id/audio: a short-lived link to the MP3. */
export async function audio(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "GET") return fail(405, "GET only");
  const meta = await songWithPass(req, ctx);
  if (!meta || !req.id) return fail(401, "locked");
  const mixes = mixesOf(req.id, meta);
  const mix = mixes.find((m) => String(m.version) === req.version) ?? mixes.at(-1);
  if (!mix) return fail(404, "not uploaded yet");
  return { status: 302, location: await ctx.storage.signedUrl(mix.file, "GET", AUDIO_SECONDS) };
}

/** /api/bands/:id/:action: a band's unlock, songs and lock. */
export async function bands(req: Req, ctx: Ctx): Promise<Result> {
  switch (req.action) {
    case "unlock":
      return bandUnlock(req, ctx);
    case "songs":
      return bandSongs(req, ctx);
    case "lock":
      return bandLock(req, ctx);
    default:
      return fail(404, "not found");
  }
}

/** POST /api/bands/:id/unlock: the band's password, for its pass cookie. */
export async function bandUnlock(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "POST") return fail(405, "POST only");
  const { password } = body(req);
  if (!validId(req.id) || typeof password !== "string" || password.length > 1024) return fail(401, "wrong password");
  const band = await ctx.storage.getJson<Band>(bandKey(req.id));
  // The same work and answer whether the band exists or not.
  const ok = await checkPassword(password, band?.hash ?? (await noSongHash()));
  if (!ok || !band) return fail(401, "wrong password");
  const expires = ctx.now() + PASS_DAYS * 24 * 3600 * 1000;
  const pass = signPass(config(ctx.env).secret, bandPassId(req.id), band.hash, expires);
  return { status: 200, json: { ok: true }, cookie: bandCookie(req, ctx, req.id, pass, PASS_DAYS * 24 * 3600) };
}

/** GET /api/bands/:id/songs: the band's songs that can be played, newest first. */
export async function bandSongs(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "GET") return fail(405, "GET only");
  const { secret } = config(ctx.env);
  if (!validId(req.id)) return fail(401, "locked");
  // A forged pass is turned away before storage is read.
  const fp = readPass(secret, bandPassId(req.id), cookie(req, BAND_COOKIE + req.id), ctx.now());
  if (!fp) return fail(401, "locked");
  const band = await ctx.storage.getJson<Band>(bandKey(req.id));
  if (!band || !sameSecret(fp, fingerprint(secret, band.hash))) return fail(401, "locked");
  const metas = await Promise.all(band.songs.map((id) => ctx.storage.getJson<Meta>(metaKey(id))));
  const songs = band.songs
    .map((id, i) => ({ id, meta: metas[i] }))
    .filter(({ meta }) => meta?.ready && meta.band === req.id && meta.hash === band.hash)
    .map(({ id, meta }) => ({
      id,
      title: meta?.title ?? "Untitled",
      updated: meta?.updated ?? meta?.created ?? 0,
      seconds: meta?.seconds ?? null,
      mixes: (meta ? mixesOf(id, meta) : [])
        .map(({ version, updated, seconds }) => ({ version, updated, seconds: seconds ?? null }))
        .reverse(),
    }))
    .sort((a, b) => b.updated - a.updated);
  return { status: 200, json: { songs } };
}

/** POST /api/bands/:id/lock: forget the band's password on this device. */
export async function bandLock(req: Req, ctx: Ctx): Promise<Result> {
  if (req.method !== "POST") return fail(405, "POST only");
  if (!validId(req.id)) return fail(404, "no such band");
  return { status: 200, json: { ok: true }, cookie: bandCookie(req, ctx, req.id, "", 0) };
}

const HTML_ESCAPES: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
const escapeHtml = (s: string) => s.replace(/[&<>"']/g, (c) => HTML_ESCAPES[c] ?? c);

/**
 * GET /s/:id: the player page (`template`, public/player.html) with the
 * song's name in its title, heading and link preview, so tabs and chats
 * show which song it is before the password is given.
 */
export async function page(req: Req, ctx: Ctx, template: string): Promise<Result> {
  if (req.method !== "GET" && req.method !== "HEAD") return fail(405, "GET only");
  // Not an ID at all: no lookup, and a 404 (the page says the link is broken).
  if (!validId(req.id)) return { status: 404, html: template };
  const meta = await ctx.storage.getJson<Meta>(metaKey(req.id));
  // An unknown song looks like a locked one, so IDs can't be tried out.
  if (!meta?.title) return { status: 200, html: template };
  const name = escapeHtml(meta.title);
  const head = `<title>${name} · Tejp</title>\n    <meta property="og:title" content="${name}" />`;
  const html = template
    .replace("<title>Tejp</title>", head)
    .replace('<h1 id="title"></h1>', `<h1 id="title">${name}</h1>`);
  return { status: 200, html };
}

/** The context for a real request: storage and settings from the environment. */
export function contextFromEnv(env: Env = process.env): Ctx {
  return { storage: storageFromEnv(env), env, now: () => Date.now() };
}

/** Writes a handler's result to a Node response (Vercel and `dev.ts`). */
export function send(res: ServerResponse, result: Result): void {
  const headers: Record<string, string | string[]> = { "cache-control": "no-store" };
  if (result.cookie) headers["set-cookie"] = result.cookie;
  if (result.location) headers.location = result.location;
  if (result.json !== undefined) headers["content-type"] = "application/json";
  if (result.html !== undefined) headers["content-type"] = "text/html; charset=utf-8";
  res.writeHead(result.status, headers);
  res.end(result.json !== undefined ? JSON.stringify(result.json) : result.html);
}

/**
 * The request's body as Vercel parses it, or undefined if it won't parse:
 * Vercel parses on first read and throws on broken JSON, which would
 * otherwise end as a 500 (and a log line) for anyone sending junk. Handlers
 * answer an empty body with their usual 400 or 401.
 */
function parsedBody(req: VercelRequest): unknown {
  try {
    return req.body;
  } catch {
    return undefined;
  }
}

/** A request as Vercel's Node runtime hands it over: parsed query and body. */
type VercelRequest = IncomingMessage & { query?: Record<string, string | string[]>; body?: unknown };

/** A Vercel function for `handler`; `id` and `action` come from the `[id]` and `[action]` routes. */
export function vercel(handler: (req: Req, ctx: Ctx) => Promise<Result>) {
  return async (req: VercelRequest, res: ServerResponse): Promise<void> => {
    try {
      const ctx = contextFromEnv();
      const param = (name: string) => {
        const q = req.query?.[name];
        return Array.isArray(q) ? q[0] : q;
      };
      const request: Req = {
        method: req.method,
        headers: req.headers,
        body: parsedBody(req),
        id: param("id"),
        action: param("action"),
        version: param("v"),
      };
      send(res, await handler(request, ctx));
    } catch (e) {
      console.error(e);
      send(res, fail(500, "server error"));
    }
  };
}
