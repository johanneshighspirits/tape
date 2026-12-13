// Passwords, IDs and signed cookies for shared songs.
//
// A song's password is chosen in Tape (one per band, say), or made here if
// none is given, and stored only as a scrypt hash. A correct password earns
// a cookie that unlocks that one song for a while: an expiry, a fingerprint
// of the password's hash and an HMAC over both and the song ID, made with the
// server's secret. A forged cookie is refused before storage is read, and a
// new password (a new fingerprint) locks out every device that knew the old one.

import { createHmac, randomBytes, scrypt as scryptCb, timingSafeEqual } from "node:crypto";
import { promisify } from "node:util";

const scrypt = promisify(scryptCb);

/** scrypt cost: about 50 ms a try, which also slows guessing. */
const SCRYPT = { N: 1 << 14, r: 8, p: 1, maxmem: 64 * 1024 * 1024 };
const KEY_LEN = 32;

/** An unguessable song ID: 128 random bits, URL-safe. */
export function newId() {
  return randomBytes(16).toString("base64url");
}

/** Song IDs as `newId` makes them (also keeps storage keys safe). */
export function validId(id) {
  return typeof id === "string" && /^[A-Za-z0-9_-]{22}$/.test(id);
}

// No 0/O, 1/l/I: easy to read out loud or type from a message.
const ALPHABET = "abcdefghijkmnpqrstuvwxyz23456789";

/** A password like `k7fp-q2mx-9tha`: 12 characters, 60 bits. */
export function newPassword() {
  const bytes = randomBytes(12);
  const chars = [...bytes].map((b) => ALPHABET[b % ALPHABET.length]).join("");
  return `${chars.slice(0, 4)}-${chars.slice(4, 8)}-${chars.slice(8, 12)}`;
}

/** Spaces, case and dashes don't matter when typing the password. */
function normalize(password) {
  return String(password).normalize("NFC").toLowerCase().replace(/[\s-]/gu, "");
}

/** The shortest password a song may have (after `normalize`). */
export const PASSWORD_MIN = 6;
export const PASSWORD_MAX = 128;

/** Why `password` won't do, or null if it will. */
export function passwordProblem(password) {
  const n = [...normalize(password)].length;
  if (n < PASSWORD_MIN) return `the password needs at least ${PASSWORD_MIN} characters`;
  if (n > PASSWORD_MAX) return `the password may have at most ${PASSWORD_MAX} characters`;
  return null;
}

export async function hashPassword(password) {
  const salt = randomBytes(16);
  const hash = await scrypt(normalize(password), salt, KEY_LEN, SCRYPT);
  return `scrypt$${salt.toString("base64url")}$${hash.toString("base64url")}`;
}

/** A hash no password matches, made once: checked for unknown songs, so they take as long. */
let noSong;
export function noSongHash() {
  noSong ??= hashPassword(randomBytes(16).toString("hex"));
  return noSong;
}

export async function checkPassword(password, stored) {
  const [kind, salt, hash] = String(stored).split("$");
  if (kind !== "scrypt" || !salt || !hash) return false;
  const want = Buffer.from(hash, "base64url");
  const got = await scrypt(normalize(password), Buffer.from(salt, "base64url"), want.length, SCRYPT);
  return timingSafeEqual(got, want);
}

/** Same-length secrets compared without stopping early. */
export function sameSecret(a, b) {
  const x = Buffer.from(String(a));
  const y = Buffer.from(String(b));
  return x.length === y.length && timingSafeEqual(x, y);
}

function mac(secret, text) {
  return createHmac("sha256", secret).update(text).digest("base64url");
}

/** Names a password hash without revealing anything about it. */
export function fingerprint(secret, hash) {
  return mac(secret, `fp.${hash}`).slice(0, 16);
}

/** A pass for song `id` whose password has hash `hash`, valid until `expires` (ms since 1970). */
export function signPass(secret, id, hash, expires) {
  const fp = fingerprint(secret, hash);
  return `${expires}.${fp}.${mac(secret, `${id}.${expires}.${fp}`)}`;
}

/**
 * The fingerprint a genuine, unexpired pass for song `id` names, or null.
 * Needs no storage: compare it with the song's `fingerprint` afterwards.
 */
export function readPass(secret, id, pass, now = Date.now()) {
  const [expires, fp, sig, extra] = String(pass ?? "").split(".");
  if (extra !== undefined || !expires || !fp || !sig || !(Number(expires) > now)) return null;
  return sameSecret(sig, mac(secret, `${id}.${expires}.${fp}`)) ? fp : null;
}
