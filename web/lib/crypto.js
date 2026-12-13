// Passwords, IDs and signed cookies for shared songs.
//
// A song's password is chosen in Tape (one per band, say), or made here if
// none is given, and stored only as a scrypt hash. A correct password earns
// a cookie that unlocks that one song for a while: an HMAC over the song ID,
// an expiry and the password's hash, made with the server's secret, so a
// new password locks out every device that knew the old one.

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
export function normalize(password) {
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

/** A pass for song `id` with password hash `hash`, valid until `expires` (ms since 1970). */
export function signPass(secret, id, hash, expires) {
  return `${expires}.${mac(secret, `${id}.${expires}.${hash}`)}`;
}

export function checkPass(secret, id, hash, pass, now = Date.now()) {
  const [expires, sig] = String(pass ?? "").split(".");
  if (!hash || !expires || !sig || !(Number(expires) > now)) return false;
  return sameSecret(sig, mac(secret, `${id}.${expires}.${hash}`));
}
