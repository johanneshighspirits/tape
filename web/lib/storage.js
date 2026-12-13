// Where songs live: a private S3-compatible bucket (Cloudflare R2, AWS S3,
// Backblaze B2, ...), or a local folder for development. Per song:
//
//   songs/<id>/meta.json   title, password hash, upload state
//   songs/<id>/audio.mp3   the mix
//
// Nothing in the bucket is public. The audio is only ever handed out as a
// signed link that expires, after the password check.

import { createHmac } from "node:crypto";
import { mkdir, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { AwsClient } from "aws4fetch";

/** The storage the environment describes; see `.env.example`. */
export function storageFromEnv(env = process.env) {
  if (env.S3_BUCKET) {
    for (const name of ["S3_ENDPOINT", "S3_ACCESS_KEY_ID", "S3_SECRET_ACCESS_KEY"]) {
      if (!env[name]) throw new Error(`${name} is not set`);
    }
    return new S3Storage({
      endpoint: env.S3_ENDPOINT,
      region: env.S3_REGION || "auto",
      bucket: env.S3_BUCKET,
      accessKeyId: env.S3_ACCESS_KEY_ID,
      secretAccessKey: env.S3_SECRET_ACCESS_KEY,
    });
  }
  if (env.LOCAL_STORAGE_DIR && !env.VERCEL) {
    return new LocalStorage(
      env.LOCAL_STORAGE_DIR,
      env.LOCAL_BASE_URL || "http://localhost:3000",
      env.TAPE_COOKIE_SECRET,
    );
  }
  throw new Error("No storage: set the S3_* variables (see .env.example)");
}

export class S3Storage {
  constructor({ endpoint, region, bucket, accessKeyId, secretAccessKey }) {
    this.base = `${endpoint.replace(/\/+$/, "")}/${bucket}`;
    this.aws = new AwsClient({ accessKeyId, secretAccessKey, service: "s3", region });
  }

  url(key) {
    return `${this.base}/${key.split("/").map(encodeURIComponent).join("/")}`;
  }

  async getJson(key) {
    const res = await this.aws.fetch(this.url(key));
    if (res.status === 404) return null;
    if (!res.ok) throw new Error(`storage read ${res.status}`);
    return res.json();
  }

  async putJson(key, value) {
    const res = await this.aws.fetch(this.url(key), {
      method: "PUT",
      body: JSON.stringify(value),
      headers: { "content-type": "application/json" },
    });
    if (!res.ok) throw new Error(`storage write ${res.status}`);
  }

  /** The object's size in bytes, or null if it isn't there. */
  async size(key) {
    const res = await this.aws.fetch(this.url(key), { method: "HEAD" });
    if (res.status === 404) return null;
    if (!res.ok) throw new Error(`storage head ${res.status}`);
    return Number(res.headers.get("content-length") ?? 0);
  }

  async delete(key) {
    const res = await this.aws.fetch(this.url(key), { method: "DELETE" });
    if (!res.ok && res.status !== 404) throw new Error(`storage delete ${res.status}`);
  }

  /** Bytes stored under `prefix`, all objects together (one listing per 1000). */
  async totalSize(prefix) {
    let total = 0;
    let token;
    do {
      const url = new URL(this.base);
      url.searchParams.set("list-type", "2");
      url.searchParams.set("prefix", prefix);
      if (token) url.searchParams.set("continuation-token", token);
      const res = await this.aws.fetch(url.toString());
      if (!res.ok) throw new Error(`storage list ${res.status}`);
      const xml = await res.text();
      for (const m of xml.matchAll(/<Size>(\d+)<\/Size>/g)) total += Number(m[1]);
      token = /<IsTruncated>true<\/IsTruncated>/.test(xml)
        ? xml.match(/<NextContinuationToken>([^<]+)</)?.[1]
        : undefined;
    } while (token);
    return total;
  }

  /**
   * A link that lets its holder do `method` on `key` for `seconds`. `headers`
   * are signed into it: a PUT must send exactly those (type and length).
   */
  async signedUrl(key, method, seconds, headers = {}) {
    const url = new URL(this.url(key));
    url.searchParams.set("X-Amz-Expires", String(seconds));
    const signed = await this.aws.sign(url.toString(), { method, headers, aws: { signQuery: true, allHeaders: true } });
    return signed.url;
  }
}

/** Development only: files in a folder, served by `dev.js` with signed links. */
export class LocalStorage {
  constructor(dir, baseUrl, secret = "dev") {
    this.dir = resolve(dir);
    this.baseUrl = baseUrl.replace(/\/+$/, "");
    this.secret = secret;
  }

  path(key) {
    const p = resolve(join(this.dir, key));
    if (!p.startsWith(this.dir + "/")) throw new Error("bad key");
    return p;
  }

  async getJson(key) {
    try {
      return JSON.parse(await readFile(this.path(key), "utf8"));
    } catch (e) {
      if (e.code === "ENOENT") return null;
      throw e;
    }
  }

  async putJson(key, value) {
    await mkdir(dirname(this.path(key)), { recursive: true });
    await writeFile(this.path(key), JSON.stringify(value));
  }

  async size(key) {
    try {
      return (await stat(this.path(key))).size;
    } catch (e) {
      if (e.code === "ENOENT") return null;
      throw e;
    }
  }

  async delete(key) {
    await rm(this.path(key), { force: true });
  }

  async totalSize(prefix) {
    const files = await readdir(this.path(prefix), { recursive: true, withFileTypes: true }).catch(() => []);
    let total = 0;
    for (const f of files) if (f.isFile()) total += (await stat(join(f.parentPath ?? f.path, f.name))).size;
    return total;
  }

  sig(key, method, expires, length) {
    return createHmac("sha256", this.secret).update(`${method} ${key} ${expires} ${length}`).digest("base64url");
  }

  async signedUrl(key, method, seconds, headers = {}) {
    const expires = Date.now() + seconds * 1000;
    const length = headers["content-length"] ?? "";
    const sig = this.sig(key, method, expires, length);
    const q = new URLSearchParams({ key, method, expires: String(expires), length, sig });
    return `${this.baseUrl}/_dev/blob?${q}`;
  }

  /** For `dev.js`: whether a `/_dev/blob` request carries a valid signature (and length). */
  checkSigned(query, method, contentLength) {
    const { key, expires, length = "", sig } = query;
    return (
      query.method === method &&
      Number(expires) > Date.now() &&
      typeof key === "string" &&
      (length === "" || length === String(contentLength)) &&
      sig === this.sig(key, method, Number(expires), length)
    );
  }
}
