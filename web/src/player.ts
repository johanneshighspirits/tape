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
  if ("mediaSession" in navigator) {
    navigator.mediaSession.metadata = new MediaMetadata({ title: song.title, artist: "Tejp" });
  }
  show("player");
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
  $("play").textContent = playing ? "❚❚" : "▶";
  $("play").classList.toggle("lit", playing);
  $("state").textContent = playing ? "PLAYING" : stopped || audio.ended ? "STOPPED" : "PAUSED";
}
["play", "pause", "ended", "seeked"].forEach((e) => audio.addEventListener(e, state));
audio.addEventListener("loadedmetadata", () => {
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
