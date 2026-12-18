// Where songs live: a private S3-compatible bucket (Cloudflare R2, AWS S3,
// Backblaze B2, ...), or a local folder for development. Per song:
//
//   songs/<id>/meta.json   title, password hash, upload state
//   songs/<id>/mix-<n>.mp3 each mix (audio.mp3: the one mix of a song
//                          shared before every mix was kept)
//
// Nothing in the bucket is public. The audio is only ever handed out as a
// signed link that expires, after the password check.

import { createHmac } from "node:crypto";
import { mkdir, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { AwsClient } from "aws4fetch";

/** What the API needs from storage; S3Storage and LocalStorage both do it. */
export interface Storage {
  getJson<T>(key: string): Promise<T | null>;
  putJson(key: string, value: unknown): Promise<void>;
  /** The object's size in bytes, or null if it isn't there. */
  size(key: string): Promise<number | null>;
  delete(key: string): Promise<void>;
  /** Bytes stored under `prefix`, all objects together. */
  totalSize(prefix: string): Promise<number>;
  /** A link that lets its holder do `method` on `key` for `seconds`, with `headers` signed in. */
  signedUrl(key: string, method: string, seconds: number, headers?: Record<string, string>): Promise<string>;
}

type Env = Record<string, string | undefined>;

/** The storage the environment describes; see `.env.example`. */
export function storageFromEnv(env: Env = process.env): Storage {
  const { S3_BUCKET: bucket, S3_ENDPOINT: endpoint, S3_ACCESS_KEY_ID: accessKeyId } = env;
  const secretAccessKey = env.S3_SECRET_ACCESS_KEY;
  if (bucket) {
    if (!endpoint) throw new Error("S3_ENDPOINT is not set");
    if (!accessKeyId) throw new Error("S3_ACCESS_KEY_ID is not set");
    if (!secretAccessKey) throw new Error("S3_SECRET_ACCESS_KEY is not set");
    return new S3Storage({ endpoint, region: env.S3_REGION || "auto", bucket, accessKeyId, secretAccessKey });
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

export interface S3Settings {
  endpoint: string;
  region: string;
  bucket: string;
  accessKeyId: string;
  secretAccessKey: string;
}

export class S3Storage implements Storage {
  private base: string;
  private aws: AwsClient;

  constructor({ endpoint, region, bucket, accessKeyId, secretAccessKey }: S3Settings) {
    this.base = `${endpoint.replace(/\/+$/, "")}/${bucket}`;
    this.aws = new AwsClient({ accessKeyId, secretAccessKey, service: "s3", region });
  }

  private url(key: string): string {
    return `${this.base}/${key.split("/").map(encodeURIComponent).join("/")}`;
  }

  async getJson<T>(key: string): Promise<T | null> {
    const res = await this.aws.fetch(this.url(key));
    if (res.status === 404) return null;
    if (!res.ok) throw new Error(`storage read ${res.status}`);
    return (await res.json()) as T;
  }

  async putJson(key: string, value: unknown): Promise<void> {
    const res = await this.aws.fetch(this.url(key), {
      method: "PUT",
      body: JSON.stringify(value),
      headers: { "content-type": "application/json" },
    });
    if (!res.ok) throw new Error(`storage write ${res.status}`);
  }

  /** The object's size in bytes, or null if it isn't there. */
  async size(key: string): Promise<number | null> {
    const res = await this.aws.fetch(this.url(key), { method: "HEAD" });
    if (res.status === 404) return null;
    if (!res.ok) throw new Error(`storage head ${res.status}`);
    return Number(res.headers.get("content-length") ?? 0);
  }

  async delete(key: string): Promise<void> {
    const res = await this.aws.fetch(this.url(key), { method: "DELETE" });
    if (!res.ok && res.status !== 404) throw new Error(`storage delete ${res.status}`);
  }

  /** Bytes stored under `prefix`, all objects together (one listing per 1000). */
  async totalSize(prefix: string): Promise<number> {
    let total = 0;
    let token: string | undefined;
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
  async signedUrl(key: string, method: string, seconds: number, headers: Record<string, string> = {}): Promise<string> {
    const url = new URL(this.url(key));
    url.searchParams.set("X-Amz-Expires", String(seconds));
    const signed = await this.aws.sign(url.toString(), { method, headers, aws: { signQuery: true, allHeaders: true } });
    return signed.url;
  }
}

/** Node's file errors carry a code, such as ENOENT for a missing file. */
const missing = (e: unknown) => (e as NodeJS.ErrnoException).code === "ENOENT";

/** Development only: files in a folder, served by `dev.ts` with signed links. */
export class LocalStorage implements Storage {
  readonly dir: string;
  private baseUrl: string;
  private secret: string;

  constructor(dir: string, baseUrl: string, secret = "dev") {
    this.dir = resolve(dir);
    this.baseUrl = baseUrl.replace(/\/+$/, "");
    this.secret = secret;
  }

  /** The file for `key`, never outside the folder. */
  path(key: string): string {
    const p = resolve(join(this.dir, key));
    if (!p.startsWith(this.dir + "/")) throw new Error("bad key");
    return p;
  }

  async getJson<T>(key: string): Promise<T | null> {
    try {
      return JSON.parse(await readFile(this.path(key), "utf8")) as T;
    } catch (e) {
      if (missing(e)) return null;
      throw e;
    }
  }

  async putJson(key: string, value: unknown): Promise<void> {
    await mkdir(dirname(this.path(key)), { recursive: true });
    await writeFile(this.path(key), JSON.stringify(value));
  }

  async size(key: string): Promise<number | null> {
    try {
      return (await stat(this.path(key))).size;
    } catch (e) {
      if (missing(e)) return null;
      throw e;
    }
  }

  async delete(key: string): Promise<void> {
    await rm(this.path(key), { force: true });
  }

  async totalSize(prefix: string): Promise<number> {
    const files = await readdir(this.path(prefix), { recursive: true, withFileTypes: true }).catch(() => []);
    let total = 0;
    for (const f of files) if (f.isFile()) total += (await stat(join(f.parentPath, f.name))).size;
    return total;
  }

  private sig(key: string, method: string, expires: number, length: string): string {
    return createHmac("sha256", this.secret).update(`${method} ${key} ${expires} ${length}`).digest("base64url");
  }

  async signedUrl(key: string, method: string, seconds: number, headers: Record<string, string> = {}): Promise<string> {
    const expires = Date.now() + seconds * 1000;
    const length = headers["content-length"] ?? "";
    const sig = this.sig(key, method, expires, length);
    const q = new URLSearchParams({ key, method, expires: String(expires), length, sig });
    return `${this.baseUrl}/_dev/blob?${q}`;
  }

  /** For `dev.ts`: whether a `/_dev/blob` request carries a valid signature (and length). */
  checkSigned(query: Record<string, string>, method: string, contentLength: string | undefined): boolean {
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
