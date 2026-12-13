import assert from "node:assert/strict";
import { test } from "node:test";

import { checkPass, checkPassword, hashPassword, newPassword, signPass } from "../lib/crypto.js";
import { audio, info, lock, ready, unlock, upload } from "../lib/songs.js";
import { S3Storage } from "../lib/storage.js";

const env = { TAPE_UPLOAD_KEY: "u".repeat(32), TAPE_COOKIE_SECRET: "s".repeat(40), PUBLIC_URL: "https://share.example" };
const tape = { authorization: `Bearer ${env.TAPE_UPLOAD_KEY}` };

/** Storage in memory, with links that name what they allow. */
class MemoryStorage {
  objects = new Map();
  async getJson(key) {
    return this.objects.has(key) ? JSON.parse(this.objects.get(key)) : null;
  }
  async putJson(key, value) {
    this.objects.set(key, JSON.stringify(value));
  }
  async size(key) {
    return this.objects.has(key) ? this.objects.get(key).length : null;
  }
  async signedUrl(key, method, seconds) {
    return `https://bucket.example/${key}?method=${method}&for=${seconds}`;
  }
}

function setup() {
  let now = 1_000_000;
  const ctx = { storage: new MemoryStorage(), env, now: () => now };
  return { ctx, later: (ms) => (now += ms) };
}

const cookieOf = (res) => res.cookie.split(";")[0];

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
  const pass = signPass("secret", "song-a", 2000);
  assert.ok(checkPass("secret", "song-a", pass, 1000));
  assert.ok(!checkPass("secret", "song-b", pass, 1000), "another song");
  assert.ok(!checkPass("secret", "song-a", pass, 2001), "expired");
  assert.ok(!checkPass("other", "song-a", pass, 1000), "another server");
  assert.ok(!checkPass("secret", "song-a", `9999999.${pass.split(".")[1]}`, 1000), "longer expiry");
});

test("only Tape, with the upload key, can upload", async () => {
  const { ctx } = setup();
  assert.equal((await upload({ method: "POST", headers: {}, body: { title: "x" } }, ctx)).status, 401);
  const wrong = { authorization: `Bearer ${"x".repeat(32)}` };
  assert.equal((await upload({ method: "POST", headers: wrong, body: { title: "x" } }, ctx)).status, 401);
  assert.equal((await upload({ method: "GET", headers: tape }, ctx)).status, 405);
});

test("share, listen with the password, and nothing without it", async () => {
  const { ctx, later } = setup();
  const up = await upload({ method: "POST", headers: tape, body: { title: "Blue Song" } }, ctx);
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
  assert.ok(!ctx.storage.objects.get(`songs/${id}/meta.json`).includes(password));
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
  const other = (await upload({ method: "POST", headers: tape, body: { title: "B" } }, ctx)).json.id;
  assert.equal((await info({ method: "GET", headers, id: other }, ctx)).status, 401);
  later(31 * 24 * 3600 * 1000);
  assert.equal((await info({ method: "GET", headers, id }, ctx)).status, 401, "expired after 30 days");

  // Forgetting clears the cookie.
  assert.match((await lock({ method: "POST", headers, id }, ctx)).cookie, /^tape_pass=; .*Max-Age=0/);
});

test("a new mix keeps the link and the password", async () => {
  const { ctx } = setup();
  const first = (await upload({ method: "POST", headers: tape, body: { title: "Song" } }, ctx)).json;
  ctx.storage.objects.set(`songs/${first.id}/audio.mp3`, "mix 1");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);

  const again = await upload({ method: "POST", headers: tape, body: { title: "Song (mix 2)", id: first.id } }, ctx);
  assert.equal(again.json.id, first.id);
  assert.equal(again.json.link, first.link);
  assert.equal(again.json.password, undefined, "the password stays as it was");
  ctx.storage.objects.set(`songs/${first.id}/audio.mp3`, "mix 2!");
  await ready({ method: "POST", headers: tape, id: first.id }, ctx);
  const ok = await unlock({ method: "POST", headers: {}, body: { password: first.password }, id: first.id }, ctx);
  const about = await info({ method: "GET", headers: { cookie: cookieOf(ok) }, id: first.id }, ctx);
  assert.deepEqual([about.json.title, about.json.version], ["Song (mix 2)", 2]);

  const gone = await upload({ method: "POST", headers: tape, body: { title: "x", id: "B".repeat(22) } }, ctx);
  assert.equal(gone.status, 404, "an unknown id isn't made up");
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
});
