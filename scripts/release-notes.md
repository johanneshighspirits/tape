## What's new in 0.3.1

- **Works with the updated share server**, which now limits storage so it stays within the free tier (100 MB a mix, 9 GB in all) and refuses strangers before they cost anything. Tape 0.3.0 can't share to it: update.
- When the server refuses an upload, Tape shows why (too large, server full, password too short).
- Tape's config file, which holds the upload key, is now readable by your user only.
- The listening page: stop keeps the position (stop again goes back to the start), and the timeline can be tapped or dragged to locate.

## What's new in 0.3.0

- **Share a song as a listening link.** `e s` mixes L–R to a 320 kbps MP3, uploads it and shows a link (also as a QR code, and copied) for the band to listen on any phone, with lock-screen controls. Sharing the song again puts the new mix behind the same link.
- **Your own password.** Tape asks for the password before mixing, filled in with the song's own or the last one used, so a band can have one password for all its songs. Nobody without it can play or download the MP3.
- **Your own server.** Songs go to a small Vercel app (in `web/` in the repository) with a private S3-compatible bucket you choose, such as Cloudflare R2. Set it up once (see `web/README.md`), then connect Tape with `tape --share-server https://<your-project>.vercel.app`.

An 8-track tape recorder for the terminal, for macOS: one file, `tape`, for
Apple Silicon and Intel Macs (2008 or later) on OS X 10.10 Yosemite or newer.

## Install

In Terminal:

```bash
curl -fsSL https://github.com/johanneshighspirits/tape/releases/latest/download/tape-macos.tar.gz | tar -xz -C /tmp tape && sudo install -d /usr/local/bin && sudo install -m 755 /tmp/tape /usr/local/bin/tape
```

Then run `tape`.

Downloaded in a browser instead? Unpack `tape-macos.tar.gz` and follow
`INSTALL.txt` inside. The binary is not notarized by Apple, so macOS may
refuse to open it; clear that once with:

```bash
xattr -d com.apple.quarantine /usr/local/bin/tape
```

`tape-macos.tar.gz.sha256` holds the checksum: `shasum -a 256 -c tape-macos.tar.gz.sha256`.
