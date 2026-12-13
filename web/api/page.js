import { readFile } from "node:fs/promises";

import { origin, page, vercel } from "../lib/songs.js";

// The player page, to fill in with the song's name: bundled next to this
// function (vercel.json), or else fetched once from the site itself.
let template;
async function playerHtml(req, env) {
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
