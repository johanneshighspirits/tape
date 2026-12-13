// The listening page for one song: /s/<id>. Asks for the password, then
// plays the mix. The password is checked by the server, which answers with a
// cookie only this song's API sees; the MP3 comes as a link that expires.

const $ = (id) => document.getElementById(id);
const id = (location.pathname.match(/^\/s\/([A-Za-z0-9_-]{22})\/?$/) || [])[1];
const api = (path) => `/api/songs/${id}/${path}`;
const audio = $("audio");
let seeking = false;

function show(view) {
  $("unlock").hidden = view !== "unlock";
  $("note").hidden = view !== "note";
  $("player").hidden = $("bottom").hidden = view !== "player";
  $("lock").hidden = view !== "player";
}

function note(text) {
  $("note").textContent = text;
  show("note");
}

function counter(sec) {
  const ms = Math.max(0, Math.floor(sec * 1000));
  const m = Math.floor(ms / 60000), s = Math.floor(ms / 1000) % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}:${String(ms % 1000).padStart(3, "0")}`;
}

function clock(sec) {
  if (!isFinite(sec)) return "–:––";
  const s = Math.floor(sec);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

async function load() {
  if (!id) return note("This link is not complete. Ask for it again.");
  const res = await fetch(api("info"), { cache: "no-store" });
  if (res.status === 401) {
    show("unlock");
    $("password").focus();
    return;
  }
  if (!res.ok) return note("This song is not here (any more).");
  const song = await res.json();
  if (!song.ready) return note("The mix is still on its way. Try again in a minute.");
  document.title = `${song.title} · Tape`;
  $("title").textContent = song.title;
  audio.src = `${api("audio")}?v=${song.version}`;
  if ("mediaSession" in navigator) {
    navigator.mediaSession.metadata = new MediaMetadata({ title: song.title, artist: "Tape" });
  }
  show("player");
}

$("unlock").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("unlock-msg").textContent = "";
  const button = e.submitter || $("unlock").querySelector("button");
  button.disabled = true;
  try {
    const res = await fetch(api("unlock"), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ password: $("password").value }),
    });
    if (res.ok) {
      $("password").value = "";
      await load();
    } else {
      $("unlock-msg").textContent = res.status === 401 ? "That's not the password." : "Something went wrong. Try again.";
    }
  } catch {
    $("unlock-msg").textContent = "No connection.";
  } finally {
    button.disabled = false;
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
const skip = (by) => { audio.currentTime = Math.max(0, Math.min(audio.duration || 0, audio.currentTime + by)); };
$("play").addEventListener("click", toggle);
$("stop").addEventListener("click", () => { audio.pause(); audio.currentTime = 0; });
$("back").addEventListener("click", () => skip(-10));
$("fwd").addEventListener("click", () => skip(10));

if ("mediaSession" in navigator) {
  const ms = navigator.mediaSession;
  ms.setActionHandler("play", () => audio.play());
  ms.setActionHandler("pause", () => audio.pause());
  ms.setActionHandler("seekbackward", () => skip(-10));
  ms.setActionHandler("seekforward", () => skip(10));
  try { ms.setActionHandler("seekto", (d) => { audio.currentTime = d.seekTime; }); } catch {}
}

$("seek").addEventListener("input", () => {
  seeking = true;
  const to = ($("seek").value / 1000) * (audio.duration || 0);
  $("counter").textContent = counter(to);
});
$("seek").addEventListener("change", () => {
  audio.currentTime = ($("seek").value / 1000) * (audio.duration || 0);
  seeking = false;
});

function state() {
  const playing = !audio.paused && !audio.ended;
  $("play").textContent = playing ? "❚❚" : "▶";
  $("play").classList.toggle("lit", playing);
  $("state").textContent = playing ? "PLAYING" : audio.currentTime > 0 && !audio.ended ? "PAUSED" : "STOPPED";
}
["play", "pause", "ended", "seeked"].forEach((e) => audio.addEventListener(e, state));
audio.addEventListener("loadedmetadata", () => { $("length").textContent = clock(audio.duration); });

// A play link expires after hours: on an error, ask for a new one and go on.
audio.addEventListener("error", () => {
  if (!audio.src) return;
  const at = audio.currentTime, wasPlaying = !audio.paused;
  load().then(() => {
    audio.currentTime = at;
    if (wasPlaying) audio.play().catch(() => {});
  });
});

function frame() {
  if (!seeking && !$("player").hidden) {
    $("counter").textContent = counter(audio.currentTime);
    $("at").textContent = clock(audio.currentTime);
    if (audio.duration) $("seek").value = Math.round((audio.currentTime / audio.duration) * 1000);
  }
  requestAnimationFrame(frame);
}

load().catch(() => note("No connection. Reload to try again."));
requestAnimationFrame(frame);
