# Tejp share

Password-protected listening links for songs mixed in Tejp. In a song, `e s`
mixes L–R to an MP3, uploads it here and shows a link to send to the band,
behind a password you choose in Tejp (keep one per band, so they only
remember one). The page plays the mix on any phone or computer, lock-screen
controls included. Sharing the song again puts the new mix behind the same
link, and keeps the earlier ones.

Every song shared with the same password makes up a band, with a band page
(`/b/<id>`, shown in Tejp) that lists all its songs, newest first. Send the
band page once: after its password it opens every song, new ones included,
without asking again. A song's player links back to it ("all songs"), and a
song's password opens it too. On the band page, ▶ plays a song's latest
mix; a song shared more than once lists every mix, to hear how it grew. A
song's page lists its mixes too, and switching goes on from the same place.
Both pages work from the keyboard (the keys are listed at the bottom).

Each Tejp user runs their own copy: a free Vercel project plus a private
storage bucket of their choice.

## How songs are protected

- The bucket is private. Nothing in it has a public address.
- Each song has a random 128-bit ID, so its link can't be guessed, and a
  password: the one chosen in Tejp (6 characters or more; case, spaces and
  dashes don't matter), or 12 random characters if Tejp sends none. Only a
  scrypt hash of it is stored.
- A correct password sets a signed, HttpOnly cookie that only that song's API
  sees, for 30 days ("forget password" on the page clears it). Giving a song
  a new password signs out every device that used the old one.
- A band's ID is derived from the password with scrypt and a salt from the
  server's secret: unguessable, and it gives nothing away about the
  password. The band page needs the password too. Its cookie (also signed,
  HttpOnly, 30 days) opens only songs whose current password is the band's;
  a song shared anew with another password leaves the band. "forget
  password" on a song's page also forgets band passes.
- The MP3 is only handed out after that check, as a signed bucket link that
  expires after 6 hours. Uploads use signed links that expire after 15
  minutes and take only an MP3 of the size Tejp announced; only Tejp has the
  upload key.
- The song's name is not secret: the page shows it in its title, heading
  and link preview before the password, so tabs and chats show which song
  is which. Everything else needs the password.
- Pages are `noindex` and send no referrer.

Anyone with the password can of course save what they hear. The password
stops everyone else.

## What it can cost

Little or nothing, and the server keeps it that way:

- **Storage is capped.** One mix may be at most `TAPE_MAX_MIX_MB` (100 MB,
  about 40 minutes at 320 kbps) and all songs together at most
  `TAPE_MAX_STORAGE_GB` (9 GB, under R2's free 10 GB). Past that Tejp is told
  the server is full; nothing more is stored. Every mix of a song is kept
  while there is room; when there isn't, a song's new mix makes room by
  dropping that song's oldest mixes.
- **Listening is free on R2**: no charge for data going out. The phone
  fetches the MP3 straight from the bucket, not through Vercel.
- **Strangers reach nothing.** Requests without a valid pass are turned away
  before the bucket is read and without hashing; only opening a song's page
  (for its name) or trying a password reads the bucket once, and a password
  try costs about 50 ms of hashing.

What is left, and how to keep it at zero:

- **Vercel**: stay on the **Hobby** plan. It is never billed: past its
  monthly limits the site pauses instead. (On Pro, set a limit under
  Settings → Billing → Spend Management.)
- **Password tries**: add a rate limit in Vercel's firewall (step 5 below):
  30 requests a minute per IP to `/api/` and `/s/`. A listener uses about
  three a song; a script guessing passwords or calling the functions in a
  loop gets 429s, which Vercel doesn't count as usage. Each try also costs
  the server a slow password check, so choose passwords longer than the
  6-character minimum.
- **R2 requests**: 1 million writes and 10 million reads a month are free;
  a share uses a handful, a play a few reads. Someone with a password
  could fetch the MP3 over and over with a script while the link is valid;
  past the free reads that costs $0.36 a million. R2 has no spending cap,
  so look at R2 → Metrics now and then, and delete songs nobody needs:
  `e s` then `d` in Tejp (or by hand: R2 → the bucket → `songs/<id>/`, the
  ID being the end of the link).

Prices as of 2026: check Cloudflare's and Vercel's pricing pages.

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
4. **Deploy**, then connect Tejp on the studio Mac:
   ```bash
   tejp --share-server https://<your-project>.vercel.app
   ```
   It asks for the upload key (`TAPE_UPLOAD_KEY`). `tejp --share-server off`
   forgets it.
5. **Firewall** (free on Hobby, which allows one rate limit rule): the
   project → **Firewall** → **Configure** → **+ New Rule**. Name it, then:
   - **If** `Request Path` `Starts with` `/api/`, **OR** `Request Path`
     `Starts with` `/s/`
   - **Then** `Rate Limit`: `Fixed Window`, `60s`, `30` requests, counted by
     `IP`, action `Too Many Requests (429)`
   - **Save Rule** → **Review Changes** → **Publish**. No redeploy needed.

   Static pages (the band page, the player script) aren't counted. The count
   is per Vercel region, so the real limit can be a little higher. See
   [What it can cost](#what-it-can-cost).
6. Optional: `TAPE_MAX_MIX_MB` and `TAPE_MAX_STORAGE_GB` change the storage
   limits (100 MB a mix, 9 GB in all).

## Develop

Written in TypeScript (Node 22 or later).

```bash
npm install
npm test            # the API's tests
npm run typecheck   # strict type checks, server and page
npm run dev         # http://localhost:3000, songs in .dev-storage/
```

`npm run dev` builds the player script and runs the same handlers and pages
without Vercel or a bucket, printing a development upload key. Point Tejp at
it with `tejp --share-server http://localhost:3000`.

On Vercel, `npm run build` (set in `vercel.json`) compiles the player script
to `public/player.js`, and Vercel compiles the functions in `api/` itself.

## Layout

```
api/              Vercel functions, one per route (thin wrappers); page.ts
                  fills the song's name into public/player.html for /s/<id>
lib/songs.ts      the API: upload, ready, unlock, lock, info, audio, page
lib/crypto.ts     passwords, IDs, signed cookies
lib/storage.ts    S3-compatible storage, or a folder for development
src/player.ts     the player page's script (built to public/player.js)
src/band.ts       the band page's script (built to public/band.js)
public/           the landing page, the player page (/s/<id>) and the
                  band page (/b/<id>)
dev.ts            local server for development
test/             the API's tests
```
