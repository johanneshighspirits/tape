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
import type { Ctx, Env, Result } from "../lib/songs.js";
import { S3Storage, type Storage } from "../lib/storage.js";

/** Answers as the tests read them: fields of the JSON, the cookie, the page. */
type Answer = Result & { json: any; cookie: string; location: string; html: string };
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

const cookieOf = (res: Answer) => res.cookie.split(";")[0];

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

test("only Tape, with the upload key, can upload", async () => {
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
  assert.match(putUrl, /audio\.mp3\?method=PUT/);
  assert.ok(password);

  // Not ready until the MP3 is there.
  assert.equal((await ready({ method: "POST", headers: tape, id }, ctx)).status, 409);
  ctx.storage.objects.set(`songs/${id}/audio.mp3`, "ID3 mp3 bytes");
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
  assert.match(ok.cookie, new RegExp(`Path=/api/songs/${id}; Max-Age=\\d+; HttpOnly; SameSite=Lax; Secure`));
  const headers = { cookie: `other=1; ${cookieOf(ok)}` };
  const about = await info({ method: "GET", headers, id }, ctx);
  assert.deepEqual([about.status, about.json.title, about.json.ready, about.json.version], [200, "Blue Song", true, 1]);
  const play = await audio({ method: "GET", headers, id }, ctx);
  assert.equal(play.status, 302);
  assert.match(play.location, /audio\.mp3\?method=GET/);

  // The cookie doesn't open another song, and expires.
  const other = (await upload({ method: "POST", headers: tape, body: { title: "B", size: 3 } }, ctx)).json.id;
  assert.equal((await info({ method: "GET", headers, id: other }, ctx)).status, 401);
  later(31 * 24 * 3600 * 1000);
  assert.equal((await info({ method: "GET", headers, id }, ctx)).status, 401, "expired after 30 days");

  // Forgetting clears the cookie.
  assert.match((await lock({ method: "POST", headers, id }, ctx)).cookie, /^tape_pass=; .*Max-Age=0/);
});

test("a new mix keeps the link and the password", async () => {
  const { ctx } = setup();
  const first = (await upload({ method: "POST", headers: tape, body: { title: "Song", size: 5 } }, ctx)).json;
  ctx.storage.objects.set(`songs/${first.id}/audio.mp3`, "mix 1");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);

  const again = await upload(
    { method: "POST", headers: tape, body: { title: "Song (mix 2)", size: 6, id: first.id } },
    ctx,
  );
  assert.equal(again.json.id, first.id);
  assert.equal(again.json.link, first.link);
  assert.equal(again.json.password, undefined, "the password stays as it was");
  ctx.storage.objects.set(`songs/${first.id}/audio.mp3`, "mix 2!");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  const ok = await unlock({ method: "POST", headers: {}, body: { password: first.password }, id: first.id }, ctx);
  const about = await info({ method: "GET", headers: { cookie: cookieOf(ok) }, id: first.id }, ctx);
  assert.deepEqual([about.json.title, about.json.version], ["Song (mix 2)", 2]);

  const gone = await upload({ method: "POST", headers: tape, body: { title: "x", size: 3, id: "B".repeat(22) } }, ctx);
  assert.equal(gone.status, 404, "an unknown id isn't made up");
});

test("a password of your own, kept for every mix, and changing it locks old devices out", async () => {
  const { ctx } = setup();
  const say = (body: Record<string, unknown>) => upload({ method: "POST", headers: tape, body: { size: 3, ...body } }, ctx);
  assert.equal((await say({ title: "x", password: "ab c-d" })).status, 400, "too short");
  assert.equal((await say({ title: "x", password: 123456 })).status, 400, "not text");
  assert.equal(passwordProblem("Räksmörgås"), null, "any letters count");

  const first = await say({ title: "Song", password: "Garage Band 74" });
  assert.equal(first.status, 200);
  assert.equal(first.json.password, undefined, "Tape knows it already");
  const { id } = first.json;
  ctx.storage.objects.set(`songs/${id}/audio.mp3`, "mix");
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
  ctx.storage.objects.set(`songs/${id}/audio.mp3`, "much more than four bytes");
  assert.equal((await ready({ method: "POST", headers: tape, id }, ctx)).status, 413);
  assert.ok(!ctx.storage.objects.has(`songs/${id}/audio.mp3`), "deleted");
});

test("a full bucket takes no more songs, but a new mix may replace an old one", async () => {
  const { ctx } = setup();
  ctx.env = { ...env, TAPE_MAX_STORAGE_GB: String(1000 / 1024 ** 3) }; // 1000 bytes, the song details included
  const say = (body: Record<string, unknown>) => upload({ method: "POST", headers: tape, body }, ctx);
  const first = (await say({ title: "a", size: 600 })).json;
  ctx.storage.objects.set(`songs/${first.id}/audio.mp3`, "x".repeat(600));
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  const full = await say({ title: "b", size: 600 });
  assert.equal(full.status, 507);
  assert.match(full.json.error, /full/);
  assert.equal((await say({ title: "a2", size: 300, id: first.id })).status, 200, "replacing frees the old size");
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
  const template = '<title>Tape</title><h1 id="title"></h1>';
  const body = { title: 'Blue <Song> & "Co"', size: 3 };
  const { id } = (await upload({ method: "POST", headers: tape, body }, ctx)).json;
  const named = await page({ method: "GET", headers: {}, id }, ctx, template);
  assert.equal(named.status, 200);
  assert.match(named.html, /<title>Blue &lt;Song&gt; &amp; &quot;Co&quot; · Tape<\/title>/);
  assert.match(named.html, /<meta property="og:title" content="Blue &lt;Song&gt; &amp; &quot;Co&quot;" \/>/);
  assert.match(named.html, /<h1 id="title">Blue &lt;Song&gt;/);
  const unknown = await page({ method: "GET", headers: {}, id: "Z".repeat(22) }, ctx, template);
  assert.equal(unknown.html, template, "unknown songs: the plain page");
  const reads = ctx.storage.reads;
  await page({ method: "GET", headers: {}, id: "../x" }, ctx, template);
  assert.equal(ctx.storage.reads, reads, "a malformed ID reads nothing");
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
