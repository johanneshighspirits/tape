import assert from "node:assert/strict";
import { test } from "node:test";

import {
  checkPassword,
  fingerprint,
  hashPassword,
  newPassword,
  passwordProblem,
  readPass,
  signPass,
} from "../lib/crypto.js";
import * as api from "../lib/songs.js";
import { bands } from "../lib/songs.js";
import type { Ctx, Env, Result } from "../lib/songs.js";
import { S3Storage, type Storage } from "../lib/storage.js";

/** Answers as the tests read them: fields of the JSON, the cookie, the page. */
type Answer = Result & { json: any; location: string; html: string };
const loose =
  <A extends unknown[]>(handler: (...args: A) => Promise<Result>) =>
  (...args: A) =>
    handler(...args) as Promise<Answer>;
const [upload, ready, unlock, lock, info, audio, page] = [
  loose(api.upload),
  loose(api.ready),
  loose(api.unlock),
  loose(api.lock),
  loose(api.info),
  loose(api.audio),
  loose(api.page),
] as const;

const env: Env = {
  TAPE_UPLOAD_KEY: "u".repeat(32),
  TAPE_COOKIE_SECRET: "s".repeat(40),
  PUBLIC_URL: "https://share.example",
};
const tape = { authorization: `Bearer ${env.TAPE_UPLOAD_KEY}` };

/** Storage in memory, with links that name what they allow. */
class MemoryStorage implements Storage {
  objects = new Map<string, string>();
  /** Storage reads so far (see `counting`). */
  reads = 0;
  async getJson<T>(key: string): Promise<T | null> {
    const text = this.objects.get(key);
    return text === undefined ? null : (JSON.parse(text) as T);
  }
  async putJson(key: string, value: unknown): Promise<void> {
    this.objects.set(key, JSON.stringify(value));
  }
  async size(key: string): Promise<number | null> {
    return this.objects.get(key)?.length ?? null;
  }
  async delete(key: string): Promise<void> {
    this.objects.delete(key);
  }
  async totalSize(prefix: string): Promise<number> {
    let n = 0;
    for (const [k, v] of this.objects) if (k.startsWith(prefix)) n += v.length;
    return n;
  }
  async signedUrl(key: string, method: string, seconds: number, headers: Record<string, string> = {}): Promise<string> {
    const length = headers["content-length"] ? `&length=${headers["content-length"]}` : "";
    return `https://bucket.example/${key}?method=${method}&for=${seconds}${length}`;
  }
}

/** Counts storage reads, to show which requests never touch it. */
function counting(storage: MemoryStorage): MemoryStorage {
  storage.reads = 0;
  const get = storage.getJson.bind(storage);
  storage.getJson = <T>(key: string) => (storage.reads++, get<T>(key));
  return storage;
}

function setup() {
  let now = 1_000_000;
  const ctx: Ctx & { storage: MemoryStorage } = { storage: new MemoryStorage(), env, now: () => now };
  return { ctx, later: (ms: number) => (now += ms) };
}

/** The cookies an answer sets, as a browser would send them back. */
const cookieOf = (res: Answer) =>
  [res.cookie ?? []]
    .flat()
    .map((c) => c.split(";")[0])
    .join("; ");

test("passwords are strong, forgiving to type, and only kept as hashes", async () => {
  const pw = newPassword();
  assert.match(pw, /^[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$/);
  assert.notEqual(newPassword(), pw);
  const hash = await hashPassword(pw);
  assert.ok(!hash.includes(pw.replace(/-/g, "")));
  assert.ok(await checkPassword(pw, hash));
  assert.ok(await checkPassword(` ${pw.toUpperCase().replace(/-/g, " ")} `, hash), "case, spaces, dashes");
  assert.ok(!(await checkPassword("aaaa-bbbb-cccc", hash)));
});

test("a pass opens one song until it expires", () => {
  const pass = signPass("secret", "song-a", "hash1", 2000);
  const fp = fingerprint("secret", "hash1");
  assert.equal(readPass("secret", "song-a", pass, 1000), fp);
  assert.notEqual(fingerprint("secret", "hash2"), fp, "another password");
  assert.ok(!pass.includes("hash1"), "the hash isn't in the cookie");
  assert.equal(readPass("secret", "song-b", pass, 1000), null, "another song");
  assert.equal(readPass("secret", "song-a", pass, 2001), null, "expired");
  assert.equal(readPass("other", "song-a", pass, 1000), null, "another server");
  const [, f, sig] = pass.split(".");
  assert.equal(readPass("secret", "song-a", `9999999.${f}.${sig}`, 1000), null, "longer expiry");
});

test("only Tejp, with the upload key, can upload", async () => {
  const { ctx } = setup();
  assert.equal((await upload({ method: "POST", headers: {}, body: { title: "x", size: 3 } }, ctx)).status, 401);
  const wrong = { authorization: `Bearer ${"x".repeat(32)}` };
  assert.equal((await upload({ method: "POST", headers: wrong, body: { title: "x", size: 3 } }, ctx)).status, 401);
  assert.equal((await upload({ method: "GET", headers: tape }, ctx)).status, 405);
});

test("share, listen with the password, and nothing without it", async () => {
  const { ctx, later } = setup();
  const up = await upload({ method: "POST", headers: tape, body: { title: "Blue Song", size: 13 } }, ctx);
  assert.equal(up.status, 200);
  const { id, link, putUrl, password } = up.json;
  assert.equal(link, `https://share.example/s/${id}`);
  assert.match(putUrl, /mix-1\.mp3\?method=PUT/);
  assert.ok(password);

  // Not ready until the MP3 is there.
  assert.equal((await ready({ method: "POST", headers: tape, id }, ctx)).status, 409);
  ctx.storage.objects.set(`songs/${id}/mix-1.mp3`, "ID3 mp3 bytes");
  assert.equal((await ready({ method: "POST", headers: {}, id }, ctx)).status, 401, "ready needs the key");
  assert.equal((await ready({ method: "POST", headers: tape, id }, ctx)).status, 200);

  // Locked without the password; the stored meta holds no password.
  assert.equal((await info({ method: "GET", headers: {}, id }, ctx)).status, 401);
  assert.equal((await audio({ method: "GET", headers: {}, id }, ctx)).status, 401);
  assert.ok(!ctx.storage.objects.get(`songs/${id}/meta.json`)!.includes(password));
  const wrong = await unlock({ method: "POST", headers: {}, body: { password: "aaaa-bbbb-cccc" }, id }, ctx);
  assert.equal(wrong.status, 401);
  assert.equal(wrong.cookie, undefined);
  const unknown = await unlock({ method: "POST", headers: {}, body: { password }, id: "A".repeat(22) }, ctx);
  assert.equal(unknown.status, 401, "unknown songs answer like a wrong password");

  // The password gives a cookie for this song's API only.
  const ok = await unlock({ method: "POST", headers: {}, body: JSON.stringify({ password }), id }, ctx);
  assert.equal(ok.status, 200);
  assert.match(String(ok.cookie), new RegExp(`Path=/api/songs/${id}; Max-Age=\\d+; HttpOnly; SameSite=Lax; Secure`));
  const headers = { cookie: `other=1; ${cookieOf(ok)}` };
  const about = await info({ method: "GET", headers, id }, ctx);
  assert.deepEqual([about.status, about.json.title, about.json.ready, about.json.version], [200, "Blue Song", true, 1]);
  const play = await audio({ method: "GET", headers, id }, ctx);
  assert.equal(play.status, 302);
  assert.match(play.location, /mix-1\.mp3\?method=GET/);

  // The cookie doesn't open another song, and expires.
  const other = (await upload({ method: "POST", headers: tape, body: { title: "B", size: 3 } }, ctx)).json.id;
  assert.equal((await info({ method: "GET", headers, id: other }, ctx)).status, 401);
  later(31 * 24 * 3600 * 1000);
  assert.equal((await info({ method: "GET", headers, id }, ctx)).status, 401, "expired after 30 days");

  // Forgetting clears the cookie.
  assert.match(String((await lock({ method: "POST", headers, id }, ctx)).cookie), /^tape_pass=; .*Max-Age=0/);
});

test("a new mix keeps the link and the password", async () => {
  const { ctx } = setup();
  const first = (await upload({ method: "POST", headers: tape, body: { title: "Song", size: 5 } }, ctx)).json;
  ctx.storage.objects.set(`songs/${first.id}/mix-1.mp3`, "mix 1");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);

  const again = await upload(
    { method: "POST", headers: tape, body: { title: "Song (mix 2)", size: 6, id: first.id } },
    ctx,
  );
  assert.equal(again.json.id, first.id);
  assert.equal(again.json.link, first.link);
  assert.equal(again.json.password, undefined, "the password stays as it was");
  ctx.storage.objects.set(`songs/${first.id}/mix-2.mp3`, "mix 2!");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  const ok = await unlock({ method: "POST", headers: {}, body: { password: first.password }, id: first.id }, ctx);
  const about = await info({ method: "GET", headers: { cookie: cookieOf(ok) }, id: first.id }, ctx);
  assert.deepEqual([about.json.title, about.json.version], ["Song (mix 2)", 2]);

  const gone = await upload({ method: "POST", headers: tape, body: { title: "x", size: 3, id: "B".repeat(22) } }, ctx);
  assert.equal(gone.status, 404, "an unknown id isn't made up");
});

test("a mix's length and waveform show once it is ready, and go with a mix without them", async () => {
  const { ctx } = setup();
  const peaks = [0, 12, 255, 80];
  const first = (await upload({ method: "POST", headers: tape, body: { title: "Wave", size: 5, seconds: 135.5, peaks } }, ctx))
    .json;
  const ok = await unlock({ method: "POST", headers: {}, body: { password: first.password }, id: first.id }, ctx);
  const about = async () => (await info({ method: "GET", headers: { cookie: cookieOf(ok) }, id: first.id }, ctx)).json;
  ctx.storage.objects.set(`songs/${first.id}/mix-1.mp3`, "mix 1");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  assert.deepEqual([(await about()).seconds, (await about()).peaks], [135.5, peaks]);

  // The next mix's waveform waits for its MP3; nonsense is left out.
  const next = { title: "Wave", size: 6, id: first.id, seconds: -1, peaks: [1, 300] };
  await upload({ method: "POST", headers: tape, body: next }, ctx);
  assert.deepEqual((await about()).peaks, peaks, "the old mix keeps its waveform until the new one is ready");
  ctx.storage.objects.set(`songs/${first.id}/mix-2.mp3`, "mix 2!");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  assert.deepEqual([(await about()).seconds, (await about()).peaks], [null, null]);
});

test("a password of your own, kept for every mix, and changing it locks old devices out", async () => {
  const { ctx } = setup();
  const say = (body: Record<string, unknown>) => upload({ method: "POST", headers: tape, body: { size: 3, ...body } }, ctx);
  assert.equal((await say({ title: "x", password: "ab c-d" })).status, 400, "too short");
  assert.equal((await say({ title: "x", password: 123456 })).status, 400, "not text");
  assert.equal(passwordProblem("Räksmörgås"), null, "any letters count");

  const first = await say({ title: "Song", password: "Garage Band 74" });
  assert.equal(first.status, 200);
  assert.equal(first.json.password, undefined, "Tejp knows it already");
  const { id } = first.json;
  ctx.storage.objects.set(`songs/${id}/mix-1.mp3`, "mix");
  await ready({ method: "POST", headers: tape, id }, ctx);
  assert.ok(!ctx.storage.objects.get(`songs/${id}/meta.json`)!.toLowerCase().includes("garage"));

  const ok = await unlock({ method: "POST", headers: {}, body: { password: "garageband74" }, id }, ctx);
  assert.equal(ok.status, 200, "case and spaces don't matter");
  const headers = { cookie: cookieOf(ok) };

  // The same password again: devices stay unlocked.
  await say({ title: "Song (mix 2)", id, password: "GARAGE BAND 74" });
  assert.equal((await info({ method: "GET", headers, id }, ctx)).status, 200);

  // A new password: the old one and its devices are out.
  await say({ title: "Song (mix 3)", id, password: "new secret" });
  assert.equal((await info({ method: "GET", headers, id }, ctx)).status, 401);
  assert.equal(
    (await unlock({ method: "POST", headers: {}, body: { password: "garage band 74" }, id }, ctx)).status,
    401,
  );
  assert.equal((await unlock({ method: "POST", headers: {}, body: { password: "newsecret" }, id }, ctx)).status, 200);
});

test("a mix over the size limit, or more than was announced, never stays", async () => {
  const { ctx } = setup();
  ctx.env = { ...env, TAPE_MAX_MIX_MB: "1", TAPE_MAX_STORAGE_GB: "1" };
  const say = (body: Record<string, unknown>) => upload({ method: "POST", headers: tape, body }, ctx);
  assert.equal((await say({ title: "x" })).status, 400, "the size is required");
  assert.equal((await say({ title: "x", size: 1024 * 1024 + 1 })).status, 413);

  const up = await say({ title: "x", size: 4 });
  assert.match(up.json.putUrl, /length=4$/, "the upload link is for that size only");
  const { id } = up.json;
  ctx.storage.objects.set(`songs/${id}/mix-1.mp3`, "much more than four bytes");
  assert.equal((await ready({ method: "POST", headers: tape, id }, ctx)).status, 413);
  assert.ok(!ctx.storage.objects.has(`songs/${id}/mix-1.mp3`), "deleted");
});

test("a full bucket takes no more songs, but a new mix makes room by dropping old ones", async () => {
  const { ctx } = setup();
  ctx.env = { ...env, TAPE_MAX_STORAGE_GB: String(1000 / 1024 ** 3) }; // 1000 bytes, the song details included
  const say = (body: Record<string, unknown>) => upload({ method: "POST", headers: tape, body }, ctx);
  const first = (await say({ title: "a", size: 300 })).json;
  ctx.storage.objects.set(`songs/${first.id}/mix-1.mp3`, "x".repeat(300));
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  await say({ title: "a", size: 300, id: first.id });
  ctx.storage.objects.set(`songs/${first.id}/mix-2.mp3`, "y".repeat(300));
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  const full = await say({ title: "b", size: 600 });
  assert.equal(full.status, 507);
  assert.match(full.json.error, /full/);

  // Mix 3 fits once mix 1 goes, which waits until mix 3 is there.
  assert.equal((await say({ title: "a", size: 300, id: first.id })).status, 200);
  assert.ok(ctx.storage.objects.has(`songs/${first.id}/mix-1.mp3`), "kept while mix 3 uploads");
  ctx.storage.objects.set(`songs/${first.id}/mix-3.mp3`, "z".repeat(300));
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  assert.ok(!ctx.storage.objects.has(`songs/${first.id}/mix-1.mp3`), "mix 1 made room");
  const ok = await unlock({ method: "POST", headers: {}, body: { password: first.password }, id: first.id }, ctx);
  const about = await info({ method: "GET", headers: { cookie: cookieOf(ok) }, id: first.id }, ctx);
  assert.deepEqual(about.json.mixes.map((m: { version: number }) => m.version), [3, 2]);
});

test("Tejp deletes a song: every mix, its details and its place in the band", async () => {
  const { ctx } = setup();
  const say = (body: Record<string, unknown>) =>
    upload({ method: "POST", headers: tape, body: { password: "garage band 74", ...body } }, ctx);
  const first = (await say({ title: "Gone", size: 5 })).json;
  ctx.storage.objects.set(`songs/${first.id}/mix-1.mp3`, "mix 1");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  await say({ title: "Gone", size: 6, id: first.id });
  ctx.storage.objects.set(`songs/${first.id}/mix-2.mp3`, "mix 2!");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  const other = (await say({ title: "Stays", size: 3 })).json;
  ctx.storage.objects.set(`songs/${other.id}/mix-1.mp3`, "mp3");
  await ready({ method: "POST", headers: tape, id: other.id }, ctx);
  // Half an upload of mix 3, never finished.
  await say({ title: "Gone", size: 3, id: first.id });
  ctx.storage.objects.set(`songs/${first.id}/mix-3.mp3`, "mp3");

  const del = (headers: Record<string, string>, id = first.id) =>
    api.remove({ method: "POST", headers, id }, ctx) as Promise<Answer>;
  assert.equal((await del({})).status, 401, "only with the upload key");
  assert.equal((await api.remove({ method: "GET", headers: tape, id: first.id }, ctx)).status, 405);
  assert.equal((await del(tape)).status, 200);
  assert.deepEqual(
    [...ctx.storage.objects.keys()].filter((k) => k.includes(first.id)),
    [],
    "nothing of it is left",
  );
  const band = JSON.parse(ctx.storage.objects.get(`bands/${first.band.split("/").pop()}.json`)!);
  assert.deepEqual(band.songs, [other.id], "the band keeps its other songs");
  assert.equal((await del(tape)).status, 404, "gone already");
  assert.equal((await del(tape, "nonsense")).status, 404);
});

test("every mix is kept and can be played, newest first", async () => {
  const { ctx, later } = setup();
  const first = (await upload({ method: "POST", headers: tape, body: { title: "Grow", size: 5, seconds: 60 } }, ctx)).json;
  ctx.storage.objects.set(`songs/${first.id}/mix-1.mp3`, "mix 1");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  later(3600_000);
  await upload({ method: "POST", headers: tape, body: { title: "Grow", size: 6, id: first.id, seconds: 75 } }, ctx);
  ctx.storage.objects.set(`songs/${first.id}/mix-2.mp3`, "mix 2!");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  const ok = await unlock({ method: "POST", headers: {}, body: { password: first.password }, id: first.id }, ctx);
  const headers = { cookie: cookieOf(ok) };
  const about = (await info({ method: "GET", headers, id: first.id }, ctx)).json;
  assert.deepEqual(
    about.mixes.map((m: { version: number; seconds: number }) => [m.version, m.seconds]),
    [
      [2, 75],
      [1, 60],
    ],
  );
  assert.ok(about.mixes[0].updated > about.mixes[1].updated);
  const play = (v?: string) => audio({ method: "GET", headers, id: first.id, version: v }, ctx);
  assert.match((await play("1")).location, /mix-1\.mp3/);
  assert.match((await play()).location, /mix-2\.mp3/, "the latest without v");
  assert.match((await play("9")).location, /mix-2\.mp3/, "an unknown mix plays the latest");
});

test("a song shared before mixes were kept plays its one mix, and keeps it as mix 1", async () => {
  const { ctx } = setup();
  const first = (await upload({ method: "POST", headers: tape, body: { title: "Old", size: 3 } }, ctx)).json;
  // As the server used to keep it: audio.mp3, and no list of mixes.
  const key = `songs/${first.id}/meta.json`;
  const meta = JSON.parse(ctx.storage.objects.get(key)!);
  Object.assign(meta, { ready: true, size: 3, version: 1, updated: 5 });
  delete meta.expect;
  ctx.storage.objects.set(key, JSON.stringify(meta));
  ctx.storage.objects.set(`songs/${first.id}/audio.mp3`, "old");
  const ok = await unlock({ method: "POST", headers: {}, body: { password: first.password }, id: first.id }, ctx);
  const headers = { cookie: cookieOf(ok) };
  assert.match((await audio({ method: "GET", headers, id: first.id }, ctx)).location, /audio\.mp3/);

  await upload({ method: "POST", headers: tape, body: { title: "Old", size: 3, id: first.id } }, ctx);
  ctx.storage.objects.set(`songs/${first.id}/mix-2.mp3`, "new");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  const about = (await info({ method: "GET", headers, id: first.id }, ctx)).json;
  assert.deepEqual(about.mixes.map((m: { version: number }) => m.version), [2, 1]);
  assert.match((await audio({ method: "GET", headers, id: first.id, version: "1" }, ctx)).location, /audio\.mp3/);
});

test("strangers never reach storage or the password hashing", async () => {
  const { ctx } = setup();
  counting(ctx.storage);
  const id = "A".repeat(22);
  const forged = { cookie: `tape_pass=${9e12}.${"f".repeat(16)}.${"s".repeat(43)}` };
  for (const handler of [info, audio]) {
    assert.equal((await handler({ method: "GET", headers: {}, id }, ctx)).status, 401);
    assert.equal((await handler({ method: "GET", headers: forged, id }, ctx)).status, 401);
  }
  const t = Date.now();
  assert.equal((await unlock({ method: "POST", headers: {}, body: { password: "x" }, id: "../etc" }, ctx)).status, 401);
  assert.ok(Date.now() - t < 20, "a malformed ID isn't hashed");
  assert.equal(ctx.storage.reads, 0);
  assert.equal((await unlock({ method: "POST", headers: {}, body: { password: "x" }, id }, ctx)).status, 401);
  assert.equal(ctx.storage.reads, 1, "an unknown song: one read");
});

test("the player page is named after its song, before the password", async () => {
  const { ctx } = setup();
  counting(ctx.storage);
  const template = '<title>Tejp</title><h1 id="title"></h1>';
  const body = { title: 'Blue <Song> & "Co"', size: 3 };
  const { id } = (await upload({ method: "POST", headers: tape, body }, ctx)).json;
  const named = await page({ method: "GET", headers: {}, id }, ctx, template);
  assert.equal(named.status, 200);
  assert.match(named.html, /<title>Blue &lt;Song&gt; &amp; &quot;Co&quot; · Tejp<\/title>/);
  assert.match(named.html, /<meta property="og:title" content="Blue &lt;Song&gt; &amp; &quot;Co&quot;" \/>/);
  assert.match(named.html, /<h1 id="title">Blue &lt;Song&gt;/);
  const unknown = await page({ method: "GET", headers: {}, id: "Z".repeat(22) }, ctx, template);
  assert.deepEqual([unknown.status, unknown.html], [200, template], "unknown songs: the plain page, as if locked");
  const reads = ctx.storage.reads;
  const broken = await page({ method: "GET", headers: {}, id: "../x" }, ctx, template);
  assert.deepEqual([broken.status, broken.html], [404, template], "a malformed ID: not found, same page");
  assert.equal(ctx.storage.reads, reads, "a malformed ID reads nothing");
});

test("a body that won't parse is an empty one, never a server error", async () => {
  // Vercel parses the body when it is first read, and throws on broken JSON.
  const req = {
    method: "POST",
    headers: { "content-type": "application/json" },
    query: { id: "A".repeat(22) },
    get body(): unknown {
      throw new SyntaxError("Unexpected token o in JSON");
    },
  };
  let status = 0;
  let sent = "";
  const res = {
    writeHead: (s: number) => (status = s),
    end: (b?: string) => (sent = b ?? ""),
  };
  const errors: unknown[] = [];
  const quiet = console.error;
  console.error = (e: unknown) => errors.push(e);
  try {
    process.env.TAPE_UPLOAD_KEY = env.TAPE_UPLOAD_KEY;
    process.env.TAPE_COOKIE_SECRET = env.TAPE_COOKIE_SECRET;
    // Never touched: both are refused before storage.
    process.env.LOCAL_STORAGE_DIR = "/nonexistent/tejp-test";
    await api.vercel(api.unlock)(req as never, res as never);
    assert.deepEqual([status, JSON.parse(sent)], [401, { error: "wrong password" }]);
    await api.vercel(api.upload)(req as never, res as never);
    assert.deepEqual([status, JSON.parse(sent)], [401, { error: "wrong upload key" }]);
  } finally {
    console.error = quiet;
    delete process.env.TAPE_UPLOAD_KEY;
    delete process.env.TAPE_COOKIE_SECRET;
    delete process.env.LOCAL_STORAGE_DIR;
  }
  assert.deepEqual(errors, [], "nothing logged");
});

test("missing secrets stop the server instead of running unprotected", async () => {
  const ctx = { storage: new MemoryStorage(), env: {}, now: () => 0 };
  await assert.rejects(upload({ method: "POST", headers: tape, body: {} }, ctx), /TAPE_UPLOAD_KEY/);
});

test("S3 links are signed and expire", async () => {
  const s3 = new S3Storage({
    endpoint: "https://acct.r2.cloudflarestorage.com",
    region: "auto",
    bucket: "tape",
    accessKeyId: "AKID",
    secretAccessKey: "secret",
  });
  const url = new URL(await s3.signedUrl("songs/abc/audio.mp3", "GET", 600));
  assert.equal(url.pathname, "/tape/songs/abc/audio.mp3");
  assert.equal(url.searchParams.get("X-Amz-Expires"), "600");
  assert.ok(url.searchParams.get("X-Amz-Signature"));
  const put = new URL(
    await s3.signedUrl("songs/abc/audio.mp3", "PUT", 900, { "content-type": "audio/mpeg", "content-length": "1234" }),
  );
  assert.equal(
    put.searchParams.get("X-Amz-SignedHeaders"),
    "content-length;content-type;host",
    "only that size and type",
  );
});

test("one password is one band: its link lists the band's songs and its password opens them all", async () => {
  const { ctx, later } = setup();
  const share = async (title: string, password: string, id?: string) => {
    const up = await upload({ method: "POST", headers: tape, body: { title, size: 3, password, id } }, ctx);
    const { version } = JSON.parse(ctx.storage.objects.get(`songs/${up.json.id}/meta.json`)!);
    ctx.storage.objects.set(`songs/${up.json.id}/mix-${version + 1}.mp3`, "mp3");
    later(1000);
    await ready({ method: "POST", headers: tape, id: up.json.id }, ctx);
    return up.json as { id: string; band: string };
  };
  const band = (id: string, action: string, init: { method?: string; headers?: Record<string, string>; body?: unknown } = {}) =>
    bands({ method: "GET", headers: {}, ...init, id, action }, ctx) as Promise<Answer>;

  const a = await share("Song A", "Garage Band 74");
  const b = await share("Song B", "garage band 74"); // case and spaces don't matter
  const other = await share("Other", "another band");
  assert.match(a.band, /^https:\/\/share\.example\/b\/[A-Za-z0-9_-]{22}$/);
  assert.equal(b.band, a.band, "the same password, the same band");
  assert.notEqual(other.band, a.band);
  const bandId = a.band.split("/").pop()!;
  assert.ok(!JSON.stringify([...ctx.storage.objects]).toLowerCase().includes("garage"), "no password stored");

  // Locked without the band's password; unknown bands answer the same.
  assert.equal((await band(bandId, "songs")).status, 401);
  const unlockWith = (password: string, id = bandId) => band(id, "unlock", { method: "POST", body: { password } });
  assert.equal((await unlockWith("another band")).status, 401);
  assert.equal((await unlockWith("garage band 74", "C".repeat(22))).status, 401);
  assert.equal((await band(bandId, "nonsense")).status, 404);

  const ok = await unlockWith("GARAGE-BAND-74");
  assert.equal(ok.status, 200);
  assert.match(String(ok.cookie), new RegExp(`^tape_band_${bandId}=.*; Path=/api/; Max-Age=\\d+; HttpOnly; SameSite=Lax; Secure`));
  const headers = { cookie: cookieOf(ok) };
  const list = await band(bandId, "songs", { headers });
  assert.equal(list.status, 200);
  assert.deepEqual(
    list.json.songs.map((s: { title: string }) => s.title),
    ["Song B", "Song A"],
    "the band's songs, newest first",
  );

  // The band's pass opens its songs, not another band's.
  assert.equal((await info({ method: "GET", headers, id: a.id }, ctx)).status, 200);
  assert.equal((await audio({ method: "GET", headers, id: b.id }, ctx)).status, 302);
  assert.equal((await info({ method: "GET", headers, id: other.id }, ctx)).status, 401);

  // A song shared anew with another password leaves the band.
  await share("Song A", "another band", a.id);
  assert.deepEqual(
    (await band(bandId, "songs", { headers })).json.songs.map((s: { title: string }) => s.title),
    ["Song B"],
  );
  assert.equal((await info({ method: "GET", headers, id: a.id }, ctx)).status, 401);

  // A song's password opens its band page too, and the song names its band.
  const viaSong = await unlock({ method: "POST", headers: {}, body: { password: "garage band 74" }, id: b.id }, ctx);
  const songHeaders = { cookie: cookieOf(viaSong) };
  assert.equal((await info({ method: "GET", headers: songHeaders, id: b.id }, ctx)).json.band, bandId);
  assert.equal((await band(bandId, "songs", { headers: songHeaders })).status, 200);

  // Forgetting: on the band page, or on any song's page.
  assert.match(String((await band(bandId, "lock", { method: "POST" })).cookie), new RegExp(`^tape_band_${bandId}=; .*Max-Age=0`));
  const forget = await lock({ method: "POST", headers, id: b.id }, ctx);
  assert.match(String(forget.cookie), new RegExp(`tape_band_${bandId}=; Path=/api/; Max-Age=0`));
});

test("a band's pass is checked before storage is read, and opens no song outside the band", async () => {
  const { ctx } = setup();
  const up = await upload({ method: "POST", headers: tape, body: { title: "S", size: 3, password: "garage band" } }, ctx);
  const bandId = up.json.band.split("/").pop();
  counting(ctx.storage);
  const forged = { cookie: `tape_band_${bandId}=${encodeURIComponent("9999999999999.abcdefghijklmnop.forged")}` };
  assert.equal((await bands({ method: "GET", headers: forged, id: bandId, action: "songs" }, ctx)).status, 401);
  assert.equal((await info({ method: "GET", headers: forged, id: up.json.id }, ctx)).status, 401);
  assert.equal(ctx.storage.reads, 0, "forged passes cost no storage reads");

  // A song's own pass is no band pass.
  const song = await unlock({ method: "POST", headers: {}, body: { password: "garage band" }, id: up.json.id }, ctx);
  const songPass = String([song.cookie].flat()[0]).split(";")[0].split("=")[1];
  const swapped = { cookie: `tape_band_${bandId}=${songPass}` };
  assert.equal((await bands({ method: "GET", headers: swapped, id: bandId, action: "songs" }, ctx)).status, 401);
});

test("Tejp's song list asks how many mixes its songs have", async () => {
  const { ctx } = setup();
  const [upload, ready, mixes, remove] = [loose(api.upload), loose(api.ready), loose(api.mixes), loose(api.remove)];
  const share = async (id?: string) => {
    const up = await upload({ method: "POST", headers: tape, body: { title: "Song", size: 3, id } }, ctx);
    const version = /mix-(\d+)\.mp3/.exec(up.json.putUrl)?.[1];
    ctx.storage.objects.set(`songs/${up.json.id}/mix-${version}.mp3`, "mp3");
    const done = await ready({ method: "POST", headers: tape, id: up.json.id }, ctx);
    return { id: up.json.id as string, mixes: done.json.mixes };
  };
  const first = await share();
  assert.equal(first.mixes, 1);
  assert.equal((await share(first.id)).mixes, 2, "sharing says how many there are now");
  const other = await share();
  await remove({ method: "POST", headers: tape, id: other.id }, ctx);

  const ask = (body: object, headers: Record<string, string> = tape) => mixes({ method: "POST", headers, body }, ctx);
  const answer = await ask({ ids: [first.id, other.id, "../meta", 7] });
  assert.deepEqual(answer.json, { mixes: { [first.id]: 2, [other.id]: 0 } });
  assert.equal((await ask({ ids: [first.id] }, {})).status, 401, "only with the upload key");
  assert.equal((await ask({})).status, 400);
  assert.equal((await ask({ ids: Array(201).fill(first.id) })).status, 400);
});
