// Where songs live: a private S3-compatible bucket (Cloudflare R2, AWS S3,
// Backblaze B2, ...), or a local folder for development. Per song:
//
//   songs/<id>/meta.json   title, password hash, upload state
//   songs/<id>/audio.mp3   the mix
//
// Nothing in the bucket is public. The audio is only ever handed out as a
// signed link that expires, after the password check.

import { createHmac } from "node:crypto";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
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
    return new LocalStorage(env.LOCAL_STORAGE_DIR, env.LOCAL_BASE_URL || "http://localhost:3000", env.TAPE_COOKIE_SECRET);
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

  /** A link that lets its holder do `method` on `key` for `seconds`. */
  async signedUrl(key, method, seconds) {
    const url = new URL(this.url(key));
    url.searchParams.set("X-Amz-Expires", String(seconds));
    const signed = await this.aws.sign(url.toString(), { method, aws: { signQuery: true } });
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

  sig(key, method, expires) {
    return createHmac("sha256", this.secret).update(`${method} ${key} ${expires}`).digest("base64url");
  }

  async signedUrl(key, method, seconds) {
    const expires = Date.now() + seconds * 1000;
    const q = new URLSearchParams({ key, method, expires: String(expires), sig: this.sig(key, method, expires) });
    return `${this.baseUrl}/_dev/blob?${q}`;
  }

  /** For `dev.js`: whether a `/_dev/blob` request carries a valid signature. */
  checkSigned(query, method) {
    const { key, expires, sig } = query;
    return (
      query.method === method &&
      Number(expires) > Date.now() &&
      typeof key === "string" &&
      sig === this.sig(key, method, Number(expires))
    );
  }
}
