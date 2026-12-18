// The band page: /b/<id>. Asks for the band's password, then lists every
// song shared with it, newest first. Each song's play button plays its
// latest mix right here; opening the song lists every mix in a tree under
// it, oldest at the bottom, so you can hear how it grew. A terminal listing:
// a cursor line, moved with the arrow keys (or a tap), and keys for all of it. The band's pass cookie (set by the
// server) also opens each song's player, so the password is typed once.
//
// Compiled to public/band.js (npm run build), loaded as a classic script.

/** One mix of a song, as the band's song list has it. */
interface BandMix {
  version: number;
  /** When it arrived (ms since 1970). */
  updated: number;
  seconds: number | null;
}

/** One song, as /api/bands/<id>/songs lists it. */
interface BandSong {
  id: string;
  title: string;
  /** When its latest mix arrived (ms since 1970). */
  updated: number;
  /** Its length, if Tejp sent it. */
  seconds: number | null;
  /** Every mix, newest first. */
  mixes: BandMix[];
}

/** The page's element with this id (the page always has them). */
function el<T extends HTMLElement = HTMLElement>(elementId: string): T {
  const found = document.getElementById(elementId);
  if (!found) throw new Error(`#${elementId} is missing`);
  return found as T;
}
const band = (location.pathname.match(/^\/b\/([A-Za-z0-9_-]{22})\/?$/) || [])[1];
const bandApi = (path: string) => `/api/bands/${band}/${path}`;
const form = el<HTMLFormElement>("unlock");
const input = el<HTMLInputElement>("password");
const list = el<HTMLUListElement>("songs");

function view(which: "unlock" | "note" | "songs"): void {
  form.hidden = which !== "unlock";
  el("note").hidden = which !== "note";
  list.hidden = which !== "songs";
  el("keys").hidden = which !== "songs";
  el("lock").hidden = which === "unlock";
}

function say(text: string): void {
  el("note").textContent = text;
  view("note");
}

/** "today", "yesterday" or a date, for when a mix arrived. */
function when(ms: number): string {
  const day = (t: number) => new Date(t).toDateString();
  if (day(ms) === day(Date.now())) return "today";
  if (day(ms) === day(Date.now() - 86_400_000)) return "yesterday";
  const d = new Date(ms);
  const sameYear = d.getFullYear() === new Date().getFullYear();
  return d.toLocaleDateString(undefined, { day: "numeric", month: "short", ...(sameYear ? {} : { year: "numeric" }) });
}

/** The time of day, for telling mixes of one day apart. */
const clockTime = (ms: number) => new Date(ms).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

/** 3:42 */
const mmss = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

function make<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (className) e.className = className;
  if (text) e.textContent = text;
  return e;
}

// One player for the page: which song and mix it has.
const player = new Audio();
player.preload = "none";
let loaded: { song: BandSong; version: number } | null = null;
let songs: BandSong[] = [];

/** A song's parts on the page, to show what plays. */
interface SongView {
  song: BandSong;
  item: HTMLLIElement;
  line: HTMLElement;
  info: HTMLElement;
  progress: HTMLElement;
  bar: HTMLElement;
  time: HTMLElement;
  count: HTMLElement;
  mixes: Map<number, HTMLElement>;
}
const views = new Map<string, SongView>();

/** Play mix `version` of `song`, or pause / go on if it is the one loaded. */
function playMix(song: BandSong, version: number): void {
  if (loaded && loaded.song.id === song.id && loaded.version === version) {
    if (player.paused) player.play().catch(() => {});
    else player.pause();
    return;
  }
  loaded = { song, version };
  player.src = `/api/songs/${song.id}/audio?v=${version}`;
  player.play().catch(() => {});
  showPlaying();
}

const latestOf = (song: BandSong) => song.mixes[0]?.version ?? 0;
const playing = () => !player.paused && !player.ended;

/** Every line's ▶ / ❚❚ and colour as the player is now. */
function showPlaying(): void {
  for (const [id, v] of views) {
    const here = loaded?.song.id === id;
    // The song's line stands for its latest mix.
    const latest = here && loaded?.version === latestOf(v.song);
    mark(v.line, latest ? (playing() ? "playing" : "paused") : null);
    v.progress.hidden = !here;
    if (here) placeProgress(v);
    for (const [version, line] of v.mixes) {
      mark(line, here && loaded?.version === version ? (playing() ? "playing" : "paused") : null);
    }
  }
  progress();
  hintKeys();
}

function mark(line: HTMLElement, state: "playing" | "paused" | null): void {
  line.classList.toggle("playing", state === "playing");
  line.classList.toggle("paused", state === "paused");
  const glyph = line.querySelector(".glyph");
  if (glyph) glyph.textContent = state === "playing" ? "❚❚" : "▶";
}

/** The timeline goes under the mix that plays, or under the song while its mixes are closed. */
function placeProgress(v: SongView): void {
  const mixLine = loaded && v.item.classList.contains("open") ? v.mixes.get(loaded.version) : undefined;
  const after = mixLine ?? v.line;
  if (after.nextElementSibling !== v.progress) after.after(v.progress);
  v.progress.classList.toggle("under-mix", !!mixLine);
}

/** How wide one character of a bar is (the same for every bar). */
let barChar = 0;
function barCharWidth(bar: HTMLElement): number {
  if (!barChar) {
    const probe = make("span", "", "─".repeat(20));
    probe.style.cssText = "position:absolute;visibility:hidden;white-space:pre";
    bar.append(probe);
    barChar = probe.getBoundingClientRect().width / 20 || 8;
    probe.remove();
  }
  return barChar;
}

/** The loaded song's bar and time, in text. */
function progress(): void {
  if (!loaded) return;
  const v = views.get(loaded.song.id);
  if (!v) return;
  const mix = loaded.song.mixes.find((m) => m.version === loaded?.version);
  const len = player.duration || mix?.seconds || 0;
  const frac = len ? Math.min(1, player.currentTime / len) : 0;
  // As many characters as fit, measured once on a character of its own
  // (the bar's own contents change as it fills).
  const n = Math.max(4, Math.floor(v.bar.getBoundingClientRect().width / barCharWidth(v.bar)));
  const done = Math.round(frac * n);
  v.bar.innerHTML = `<b>${"━".repeat(done)}</b>${"─".repeat(n - done)}`;
  // Under the song line, an older mix says which it is.
  const underMix = v.progress.classList.contains("under-mix");
  const which = underMix || loaded.version === latestOf(loaded.song) ? "" : `mix ${loaded.version}  `;
  v.time.textContent = `${which}${mmss(player.currentTime)} / ${len ? mmss(len) : "–:––"}`;
}

["play", "pause", "ended", "loadedmetadata"].forEach((e) => player.addEventListener(e, showPlaying));
player.addEventListener("timeupdate", progress);
player.addEventListener("ended", () => {
  player.currentTime = 0;
  showPlaying();
});
addEventListener("resize", progress);

/** A line: cursor, then `cells`. */
function line(kind: string, ...cells: HTMLElement[]): HTMLDivElement {
  const div = make("div", `line ${kind}`);
  div.append(make("span", "cur", "›"), ...cells);
  return div;
}

/** Open or close a song's mixes. */
function openSong(id: string, open: boolean): void {
  const v = views.get(id);
  if (!v) return;
  v.item.classList.toggle("open", open);
  (v.item.querySelector("ol.tree") as HTMLElement).hidden = !open;
  v.count.textContent = `${v.song.mixes.length} ${v.song.mixes.length === 1 ? "mix" : "mixes"} ${open ? "▾" : "▸"}`;
  v.count.setAttribute("aria-expanded", String(open));
  if (loaded?.song.id === id) {
    placeProgress(v);
    progress();
  }
  hintKeys();
}

/** A song: its line, its progress (while loaded), and the tree of its mixes. */
function songItem(song: BandSong): HTMLLIElement {
  const item = make("li");
  item.dataset.id = song.id;
  const latest = latestOf(song);
  const info = make("span", "info", `${song.seconds ? mmss(song.seconds) + "  " : ""}${when(song.updated)}`);
  const count = make("button", "count");
  count.type = "button";
  const songLine = line("song", make("span", "glyph", "▶"), make("span", "name", song.title), info, count);
  songLine.dataset.play = String(latest);

  const bar = make("span", "bar");
  bar.addEventListener("click", (e) => {
    e.stopPropagation();
    const len = player.duration;
    if (!len) return;
    const r = bar.getBoundingClientRect();
    player.currentTime = Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)) * len;
  });
  const time = make("span", "info");
  const prog = line("progress", make("span", "branch"), make("span"), bar, time);
  prog.hidden = true;

  const tree = make("ol", "tree");
  tree.hidden = true;
  const mixes = new Map<number, HTMLElement>();
  for (const mix of song.mixes) {
    const name = make("span", "name", `mix ${mix.version}`);
    if (mix.version === latest) name.append(make("em", "", "LATEST"));
    const len = mix.seconds ? `${mmss(mix.seconds)}  ` : "";
    const mixLine = line(
      "mix",
      make("span", "branch"),
      make("span", "glyph", "▶"),
      name,
      make("span", "info", `${len}${when(mix.updated)} ${clockTime(mix.updated)}`),
    );
    mixLine.dataset.play = String(mix.version);
    mixes.set(mix.version, mixLine);
    const li = make("li");
    li.append(mixLine);
    tree.append(li);
  }
  const openLine = line(
    "open",
    make("span", "branch"),
    make("span", "glyph", "↗"),
    make("span", "name", "open the song's page"),
  );
  openLine.dataset.open = "";
  const li = make("li");
  li.append(openLine);
  tree.append(li);

  item.append(songLine, prog, tree);
  views.set(song.id, { song, item, line: songLine, info, progress: prog, bar, time, count, mixes });
  count.addEventListener("click", (e) => {
    e.stopPropagation();
    openSong(song.id, !item.classList.contains("open"));
    select(songLine);
  });
  return item;
}

// The cursor: one line lit, moved by keys or a tap.
let selected: HTMLElement | null = null;

function select(next: HTMLElement | null, scroll = false): void {
  selected?.classList.remove("sel");
  selected = next;
  hintKeys();
  if (!next) return;
  next.classList.add("sel");
  if (scroll) next.scrollIntoView({ block: "nearest" });
}

/** The key line: only what each key does now, for the line under the cursor. */
let hintsShown = "";
function hintKeys(): void {
  const hints: [string, string][] = [];
  const all = lines();
  const at = selected ? all.indexOf(selected) : -1;
  if (all.length > 1) hints.push([at <= 0 ? "↓" : at === all.length - 1 ? "↑" : "↑ ↓", "choose"]);
  const v = selected ? songOf(selected) : undefined;
  if (v && selected) {
    const isOpen = v.item.classList.contains("open");
    const here = loaded?.song.id === v.song.id;
    const kind = selected.classList.contains("song") ? "song" : selected.dataset.open !== undefined ? "open" : "mix";
    const version = Number(selected.dataset.play);
    // Space: the loaded mix pauses or goes on; otherwise this line plays.
    if (here && kind !== "mix" && loaded) {
      const older = loaded.version !== latestOf(v.song);
      hints.push([" ", playing() ? "pause" : older ? `play mix ${loaded.version}` : "play"]);
    }
    else if (kind === "song") hints.push([" ", "play the latest mix"]);
    else if (kind === "open") hints.push([" ", "the song's page"]);
    else if (kind === "mix") {
      const on = here && loaded?.version === version;
      hints.push([" ", on && playing() ? "pause" : `play mix ${version}`]);
    }
    if (kind === "song") hints.push(["enter", isOpen ? "hide the mixes" : "show the mixes"]);
    if (kind === "open") hints.push(["enter", "the song's page"]);
    if (kind === "song") hints.push(["→", isOpen ? "the song's page" : "show the mixes"]);
    else if (kind === "mix") hints.push(["→", `mix ${version}'s page`]);
    if (kind === "song" && isOpen) hints.push(["←", "hide the mixes"]);
    else if (kind !== "song") hints.push(["←", "back to the song"]);
  }
  if (loaded) {
    const t = player.currentTime;
    if (t > 0 && player.duration) hints.push(["[ ]", "−10 / +10 s"]);
    else if (player.duration) hints.push(["]", "+10 s"]);
    if (playing() || t > 0) hints.push(["s", "stop"]);
  }
  const text = JSON.stringify(hints);
  if (text === hintsShown) return;
  hintsShown = text;
  const box = el("keys");
  box.replaceChildren();
  hints.forEach(([key, what], i) => {
    if (i) box.append(" · ");
    const span = make("span");
    span.append(make("b", "", key === " " ? "space" : key), ` ${what}`);
    box.append(span);
  });
}
player.addEventListener("timeupdate", hintKeys);

/** The lines the cursor can be on, top to bottom (open trees included). */
function lines(): HTMLElement[] {
  return [...list.querySelectorAll<HTMLElement>(".line:not(.progress)")].filter((l) => l.offsetParent !== null);
}

const songOf = (l: HTMLElement) => views.get((l.closest("li[data-id]") as HTMLElement | null)?.dataset.id ?? "");

/** What enter, space or a tap does on a line: play (or pause) it, or open the song. */
function act(l: HTMLElement): void {
  const v = songOf(l);
  if (!v) return;
  if (l.dataset.open !== undefined) location.href = `/s/${v.song.id}`;
  else if (l.dataset.play) playMix(v.song, Number(l.dataset.play));
}

list.addEventListener("click", (e) => {
  const l = (e.target as HTMLElement).closest<HTMLElement>(".line:not(.progress)");
  if (!l) return;
  select(l);
  act(l);
});

addEventListener("keydown", (e) => {
  if (list.hidden || e.metaKey || e.ctrlKey || e.altKey) return;
  const all = lines();
  const at = selected ? all.indexOf(selected) : -1;
  const v = selected ? songOf(selected) : undefined;
  const onSong = selected?.classList.contains("song");
  const seek = (by: number) => {
    if (loaded) player.currentTime = Math.max(0, Math.min(player.duration || 0, player.currentTime + by));
  };
  switch (e.key) {
    case "ArrowDown":
    case "j":
      select(all[Math.min(all.length - 1, at + 1)] ?? null, true);
      break;
    case "ArrowUp":
    case "k":
      select(all[Math.max(0, at - 1)] ?? null, true);
      break;
    case "ArrowRight":
    case "l":
      // A closed song opens; an open one, or a mix, goes to the song's page
      // (with that mix).
      if (v && onSong && !v.item.classList.contains("open")) openSong(v.song.id, true);
      else if (v && selected?.dataset.play && !onSong) location.href = `/s/${v.song.id}?v=${selected.dataset.play}`;
      else if (v) location.href = `/s/${v.song.id}`;
      break;
    case "ArrowLeft":
    case "h":
      if (v && !onSong) select(v.line, true);
      if (v) openSong(v.song.id, false);
      break;
    case " ":
      // Space on a song or its mixes: what is loaded pauses or goes on;
      // otherwise the line under the cursor plays.
      if (v && loaded?.song.id === v.song.id && (onSong || selected?.classList.contains("open"))) {
        if (player.paused) player.play().catch(() => {});
        else player.pause();
      } else if (selected) act(selected);
      break;
    case "Enter":
      // On a song: open or close its mixes. On a mix: play it.
      if (v && onSong) openSong(v.song.id, !v.item.classList.contains("open"));
      else if (selected) act(selected);
      break;
    case "o":
      if (v) location.href = `/s/${v.song.id}`;
      break;
    case "[":
      seek(-10);
      break;
    case "]":
      seek(10);
      break;
    case "s":
      player.pause();
      player.currentTime = 0;
      break;
    case "Home":
      select(all[0] ?? null, true);
      break;
    case "End":
      select(all.at(-1) ?? null, true);
      break;
    default:
      return;
  }
  e.preventDefault();
});

async function showSongs(): Promise<void> {
  if (!band) return say("This link is not complete. Ask for it again.");
  const res = await fetch(bandApi("songs"), { cache: "no-store" });
  if (res.status === 401) {
    view("unlock");
    input.focus();
    return;
  }
  if (!res.ok) return say("Something went wrong. Reload to try again.");
  ({ songs } = (await res.json()) as { songs: BandSong[] });
  if (songs.length === 0) return say("No songs here yet.");
  const opened = new Set([...views.values()].filter((v) => v.item.classList.contains("open")).map((v) => v.song.id));
  const was = selected && songOf(selected)?.song.id;
  views.clear();
  list.replaceChildren(...songs.map(songItem));
  for (const song of songs) openSong(song.id, opened.has(song.id));
  const mixCount = songs.reduce((n, s) => n + s.mixes.length, 0);
  el("count").textContent = `${songs.length} ${songs.length === 1 ? "song" : "songs"} · ${mixCount} ${mixCount === 1 ? "mix" : "mixes"}`;
  // Still playing from before (coming back to the page): the new lines show it.
  if (loaded) {
    const again = songs.find((s) => s.id === loaded?.song.id);
    if (again) loaded.song = again;
  }
  select((was && views.get(was)?.line) || views.get(songs[0].id)?.line || null);
  showPlaying();
  view("songs");
  // Now the lines show, the key line can count them.
  hintsShown = "";
  hintKeys();
}

form.addEventListener("submit", async (e) => {
  e.preventDefault();
  el("unlock-msg").textContent = "";
  const button = form.querySelector("button");
  if (button) button.disabled = true;
  try {
    const res = await fetch(bandApi("unlock"), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ password: input.value }),
    });
    if (res.ok) {
      input.value = "";
      await showSongs();
    } else {
      el("unlock-msg").textContent = res.status === 401 ? "That's not the password." : "Something went wrong. Try again.";
    }
  } catch {
    el("unlock-msg").textContent = "No connection.";
  } finally {
    if (button) button.disabled = false;
  }
});

el("lock").addEventListener("click", async () => {
  await fetch(bandApi("lock"), { method: "POST" }).catch(() => {});
  player.pause();
  player.removeAttribute("src");
  loaded = null;
  list.replaceChildren();
  view("unlock");
});

// Coming back (the back button) shows songs and mixes added meanwhile.
addEventListener("pageshow", (e) => {
  if (e.persisted) showSongs().catch(() => {});
});

showSongs().catch(() => say("No connection. Reload to try again."));
