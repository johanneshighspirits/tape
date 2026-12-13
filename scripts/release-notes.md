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
