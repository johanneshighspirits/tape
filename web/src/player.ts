// The listening page for one song: /s/<id>. Asks for the password, then
// plays the mix. The password is checked by the server, which answers with a
// cookie only this song's API sees; the MP3 comes as a link that expires.
//
// Compiled to public/player.js (npm run build), loaded as a classic script.

/** What /api/songs/<id>/info answers. */
interface SongInfo {
  title: string;
  ready: boolean;
  version: number;
  /** The band page's ID: every song with this password. */
  band: string | null;
  /** When this mix was shared (ms since 1970). */
  updated: number | null;
  /** The MP3's bytes. */
  size: number;
  /** The mix's length, and its lo-res waveform (0–255 a bar), from Tejp. */
  seconds: number | null;
  peaks: number[] | null;
}

type View = "unlock" | "note" | "player";

/** The page's element with this id (the page always has them). */
function $<T extends HTMLElement = HTMLElement>(elementId: string): T {
  const el = document.getElementById(elementId);
  if (!el) throw new Error(`#${elementId} is missing`);
  return el as T;
}
const id = (location.pathname.match(/^\/s\/([A-Za-z0-9_-]{22})\/?$/) || [])[1];
const api = (path: string) => `/api/songs/${id}/${path}`;
const audio = $<HTMLAudioElement>("audio");
const password = $<HTMLInputElement>("password");
/** Where a finger on the timeline points (seconds), while it is down. */
let dragging: number | null = null;
/** Stopped (not just paused): stop again goes back to the start, as on Tejp. */
let stopped = true;
/** The song's waveform, if Tejp sent one. */
let peaks: number[] | null = null;
/** The song as last loaded, for its details. */
let shown: SongInfo | null = null;

function show(view: View): void {
  $("unlock").hidden = view !== "unlock";
  $("note").hidden = view !== "note";
  $("player").hidden = $("bottom").hidden = view !== "player";
  $("lock").hidden = view !== "player";
  if (view !== "player") $("all").hidden = true;
}

function note(text: string): void {
  $("note").textContent = text;
  show("note");
}

function counter(sec: number): string {
  const ms = Math.max(0, Math.floor(sec * 1000));
  const m = Math.floor(ms / 60000),
    s = Math.floor(ms / 1000) % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}:${String(ms % 1000).padStart(3, "0")}`;
}

function clock(sec: number): string {
  if (!isFinite(sec)) return "–:––";
  const s = Math.floor(sec);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

async function load(): Promise<void> {
  if (!id) return note("This link is not complete. Ask for it again.");
  const res = await fetch(api("info"), { cache: "no-store" });
  if (res.status === 401) {
    show("unlock");
    password.focus();
    return;
  }
  if (!res.ok) return note("This song is not here (any more).");
  const song = (await res.json()) as SongInfo;
  if (!song.ready) return note("The mix is still on its way. Try again in a minute.");
  document.title = `${song.title} · Tejp`;
  $("title").textContent = song.title;
  const all = $<HTMLAnchorElement>("all");
  all.hidden = !song.band;
  if (song.band) all.href = `/b/${song.band}`;
  audio.src = `${api("audio")}?v=${song.version}`;
  peaks = song.peaks;
  shown = song;
  if ("mediaSession" in navigator) {
    navigator.mediaSession.metadata = new MediaMetadata({ title: song.title, artist: "Tejp" });
  }
  show("player");
  // Drawn once the player shows, so it has its size.
  drawWave();
  details(song);
}

$("unlock").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("unlock-msg").textContent = "";
  const button = $("unlock").querySelector("button");
  if (button) button.disabled = true;
  try {
    const res = await fetch(api("unlock"), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ password: password.value }),
    });
    if (res.ok) {
      password.value = "";
      await load();
    } else {
      $("unlock-msg").textContent =
        res.status === 401 ? "That's not the password." : "Something went wrong. Try again.";
    }
  } catch {
    $("unlock-msg").textContent = "No connection.";
  } finally {
    if (button) button.disabled = false;
  }
});

$("lock").addEventListener("click", async () => {
  audio.pause();
  audio.removeAttribute("src");
  await fetch(api("lock"), { method: "POST" }).catch(() => {});
  show("unlock");
});

/** About the mix: length, when it was mixed, which mix, the file. */
function details(song: SongInfo): void {
  const len = song.seconds ?? audio.duration;
  $("d-length").textContent = isFinite(len) ? clock(len) : "–";
  const mixed = $("d-mixed");
  mixed.textContent = "–";
  if (song.updated) {
    const at = new Date(song.updated);
    const day = at.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
    const time = at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
    mixed.textContent = `${day} ${time} `;
    const small = document.createElement("small");
    small.textContent = ago(song.updated);
    mixed.append(small);
  }
  $("d-version").textContent = song.version > 1 ? `mix ${song.version}` : "first mix";
  const mb = song.size / 1e6;
  const kbps = isFinite(len) && len > 0 ? Math.round((song.size * 8) / len / 1000 / 32) * 32 : null;
  $("d-file").textContent = `MP3${kbps ? ` · ${kbps} kbps` : ""} · ${mb.toFixed(1)} MB`;
}

/** How long ago `ms` was, roughly: "today", "yesterday", "3 days ago"... */
function ago(ms: number): string {
  const day = (d: Date) => Math.floor((d.getTime() - d.getTimezoneOffset() * 60000) / 86400000);
  const days = day(new Date()) - day(new Date(ms));
  if (days <= 0) return "today";
  if (days === 1) return "yesterday";
  if (days < 14) return `${days} days ago`;
  if (days < 60) return `${Math.round(days / 7)} weeks ago`;
  if (days < 730) return `${Math.round(days / 30)} months ago`;
  return `${Math.round(days / 365)} years ago`;
}

/**
 * The waveform in the timeline, drawn into both canvases (the played one is
 * shown up to the playhead): bars mirrored about the middle, louder taller,
 * in decibels below the song's loudest part, so its sections stand apart
 * however loud the mix is. Without one, the lane stays a plain bar.
 */
const RANGE_DB = 30;
function drawWave(): void {
  const lane = $("lane");
  const w = lane.clientWidth,
    h = lane.clientHeight;
  if (!w || !h) return;
  const ratio = window.devicePixelRatio || 1;
  for (const canvas of [$<HTMLCanvasElement>("wave"), $<HTMLCanvasElement>("waveDone")]) {
    canvas.width = Math.round(w * ratio);
    canvas.height = Math.round(h * ratio);
    canvas.style.width = `${w}px`;
    const g = canvas.getContext("2d");
    if (!g) continue;
    g.setTransform(ratio, 0, 0, ratio, 0, 0);
    g.clearRect(0, 0, w, h);
    if (!peaks?.length) continue;
    g.fillStyle = getComputedStyle(canvas).color;
    // Lo-res on purpose: a bar every 3 px at most, each the loudest it covers.
    const bars = Math.min(peaks.length, Math.floor(w / 3));
    const top = Math.max(1, ...peaks);
    const step = w / bars;
    for (let i = 0; i < bars; i++) {
      const from = Math.floor((i * peaks.length) / bars),
        to = Math.max(from + 1, Math.floor(((i + 1) * peaks.length) / bars));
      const level = Math.max(...peaks.slice(from, to)) / top;
      const db = level > 0 ? 20 * Math.log10(level) : -99;
      const tall = Math.max(0.04, Math.min(1, (db + RANGE_DB) / RANGE_DB)) * (h - 8);
      g.fillRect(Math.round(i * step), Math.round((h - tall) / 2), Math.max(1, Math.round(step) - 1), Math.round(tall));
    }
  }
}
window.addEventListener("resize", drawWave);
matchMedia("(prefers-color-scheme: light)").addEventListener("change", drawWave);

// Transport.
const toggle = () => (audio.paused ? audio.play() : audio.pause());
const skip = (by: number) => {
  audio.currentTime = Math.max(0, Math.min(audio.duration || 0, audio.currentTime + by));
};
$("play").addEventListener("click", toggle);
$("stop").addEventListener("click", () => {
  // Stop stays where it is; stop when stopped returns to zero.
  if (stopped && audio.paused) audio.currentTime = 0;
  stopped = true;
  audio.pause();
  state();
});
audio.addEventListener("play", () => {
  stopped = false;
});
audio.addEventListener("ended", () => {
  stopped = true;
});
$("back").addEventListener("click", () => skip(-10));
$("fwd").addEventListener("click", () => skip(10));

if ("mediaSession" in navigator) {
  const ms = navigator.mediaSession;
  ms.setActionHandler("play", () => audio.play());
  ms.setActionHandler("pause", () => audio.pause());
  ms.setActionHandler("seekbackward", () => skip(-10));
  ms.setActionHandler("seekforward", () => skip(10));
  try {
    ms.setActionHandler("seekto", (d) => {
      if (d.seekTime !== undefined) audio.currentTime = d.seekTime;
    });
  } catch {}
}

// The timeline: a tap locates there; a drag shows where it will locate and
// goes there on letting go.
const timeline = $("timeline");
const pointAt = (e: PointerEvent) => {
  const r = timeline.getBoundingClientRect();
  return Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)) * (audio.duration || 0);
};
timeline.addEventListener("pointerdown", (e) => {
  if (!audio.duration) return;
  timeline.setPointerCapture(e.pointerId);
  dragging = pointAt(e);
  showPosition(dragging);
});
timeline.addEventListener("pointermove", (e) => {
  if (dragging === null) return;
  dragging = pointAt(e);
  showPosition(dragging);
});
timeline.addEventListener("pointerup", () => {
  if (dragging === null) return;
  audio.currentTime = dragging;
  dragging = null;
});
timeline.addEventListener("pointercancel", () => {
  dragging = null;
});
timeline.addEventListener("keydown", (e) => {
  const steps: Record<string, number> = { ArrowLeft: -5, ArrowRight: 5, PageDown: -30, PageUp: 30 };
  const by = steps[e.key];
  if (by) {
    e.preventDefault();
    skip(by);
  } else if (e.key === "Home") audio.currentTime = 0;
});

/** Counter, times and timeline at `sec`. */
function showPosition(sec: number): void {
  const len = audio.duration || 0;
  const pct = len ? (sec / len) * 100 : 0;
  $("counter").textContent = counter(sec);
  $("at").textContent = clock(sec);
  $("done").style.width = `${pct}%`;
  $("head").style.left = `${pct}%`;
  timeline.setAttribute("aria-valuenow", String(Math.round(sec)));
  timeline.setAttribute("aria-valuetext", clock(sec));
}

function state(): void {
  const playing = !audio.paused && !audio.ended;
  const play = $("play");
  play.querySelector(".sym")!.textContent = playing ? "❚❚" : "▶";
  play.querySelector("small")!.textContent = playing ? "PAUSE" : "PLAY";
  play.classList.toggle("lit", playing);
  $("state").textContent = playing ? "PLAYING" : stopped || audio.ended ? "STOPPED" : "PAUSED";
  // What stop does next, as on Tejp: stop; stopped, back to the start.
  $("stopsays").textContent = !playing && stopped && audio.currentTime > 0 ? "tap: to start" : "STOP";
}
["play", "pause", "ended", "seeked"].forEach((e) => audio.addEventListener(e, state));
audio.addEventListener("loadedmetadata", () => {
  // A song shared before Tejp sent its length: the MP3 tells.
  if (shown && shown.seconds === null) details(shown);
  $("length").textContent = clock(audio.duration);
  timeline.setAttribute("aria-valuemax", String(Math.round(audio.duration)));
});

// A play link expires after hours: on an error, ask for a new one and go on.
audio.addEventListener("error", () => {
  if (!audio.src) return;
  const at = audio.currentTime,
    wasPlaying = !audio.paused;
  load().then(() => {
    audio.currentTime = at;
    if (wasPlaying) audio.play().catch(() => {});
  });
});

function frame(): void {
  if (dragging === null && !$("player").hidden) showPosition(audio.currentTime);
  requestAnimationFrame(frame);
}

load().catch(() => note("No connection. Reload to try again."));
requestAnimationFrame(frame);
