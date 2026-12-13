# Tape share

Password-protected listening links for songs mixed in Tape. In a song, `e s`
mixes L–R to an MP3, uploads it here and shows a link and a password to send
to the band. The page plays the mix on any phone or computer, lock-screen
controls included. Sharing the song again puts the new mix behind the same
link and password.

Each Tape user runs their own copy: a free Vercel project plus a private
storage bucket of their choice.

## How songs are protected

- The bucket is private. Nothing in it has a public address.
- Each song has a random 128-bit ID and its own password, made by the server
  (12 characters, about 60 bits), stored only as a scrypt hash.
- A correct password sets a signed, HttpOnly cookie that only that song's API
  sees, for 30 days ("forget password" on the page clears it).
- The MP3 is only handed out after that check, as a signed bucket link that
  expires after 6 hours. Uploads use signed links that expire after 15
  minutes, and only Tape has the upload key.
- Pages are `noindex` and send no referrer.

Anyone with the password can of course save what they hear. The password
stops everyone else.

## Deploy on Vercel

1. **Storage.** Make a private bucket on any S3-compatible service and an
   access key that can read and write it. Cloudflare R2 is a good fit (10 GB
   free and no fees for listening):
   R2 → Create bucket (e.g. `tape-share`), then
   R2 → Manage API tokens → Create token with "Object Read & Write" for that
   bucket. Note the Access Key ID, the Secret Access Key and the S3 endpoint
   `https://<account id>.r2.cloudflarestorage.com`.
2. **Project.** In Vercel, import this repository and set **Root Directory**
   to `web`. No build settings are needed.
3. **Environment variables** (Project → Settings → Environment Variables), as
   in [`.env.example`](.env.example):
   - `TAPE_UPLOAD_KEY`: `openssl rand -hex 24`
   - `TAPE_COOKIE_SECRET`: `openssl rand -hex 32`
   - `S3_ENDPOINT`, `S3_REGION` (`auto` for R2), `S3_BUCKET`,
     `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY`
4. **Deploy**, then connect Tape on the studio Mac:
   ```bash
   tape --share-server https://<your-project>.vercel.app
   ```
   It asks for the upload key (`TAPE_UPLOAD_KEY`). `tape --share-server off`
   forgets it.
5. Optional: Vercel → Firewall → add a rate limit rule for
   `/api/songs/*/unlock` (for example 20 requests a minute per IP) to slow
   down anyone guessing passwords.

## Develop

```bash
npm install
npm test          # the API's tests
npm run dev       # http://localhost:3000, songs in .dev-storage/
```

`npm run dev` runs the same handlers and pages without Vercel or a bucket,
and prints a development upload key. Point Tape at it with
`tape --share-server http://localhost:3000`.

## Layout

```
api/            Vercel functions, one per route (thin wrappers)
lib/songs.js    the API: upload, ready, unlock, lock, info, audio
lib/crypto.js   passwords, IDs, signed cookies
lib/storage.js  S3-compatible storage, or a folder for development
public/         the landing page and the player (/s/<id>)
dev.js          local server for development
```
