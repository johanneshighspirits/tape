import { readFileSync } from "node:fs";
import { join } from "node:path";

import { page, vercel } from "../lib/songs.js";

// The player page, filled in with the song's name (vercel.json bundles it).
const template = readFileSync(join(process.cwd(), "public", "player.html"), "utf8");

export default vercel((req, ctx) => page(req, ctx, template));
