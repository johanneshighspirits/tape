import { readFile } from "node:fs/promises";

import { type Env, origin, page, type Req, vercel } from "../lib/songs.js";

// The player page, to fill in with the song's name: bundled next to this
// function (vercel.json), or else fetched once from the site itself.
let template: Promise<string> | undefined;
async function playerHtml(req: Req, env: Env): Promise<string> {
  template ??= readFile(new URL("../public/player.html", import.meta.url), "utf8").catch(async () => {
    const res = await fetch(`${origin(req, env)}/player`);
    if (!res.ok) throw new Error(`player page ${res.status}`);
    return res.text();
  });
  try {
    return await template;
  } catch (e) {
    template = undefined; // try again next time
    throw e;
  }
}

export default vercel(async (req, ctx) => page(req, ctx, await playerHtml(req, ctx.env)));
