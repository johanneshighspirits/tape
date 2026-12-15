// The band page: /b/<id>. Asks for the band's password, then lists every
// song shared with it, newest first. The band's pass cookie (set by the
// server) also opens each song's player, so the password is typed once.
//
// Compiled to public/band.js (npm run build), loaded as a classic script.

/** One song, as /api/bands/<id>/songs lists it. */
interface BandSong {
  id: string;
  title: string;
  /** When its latest mix arrived (ms since 1970). */
  updated: number;
  /** Its length, if Tejp sent it. */
  seconds: number | null;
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

async function showSongs(): Promise<void> {
  if (!band) return say("This link is not complete. Ask for it again.");
  const res = await fetch(bandApi("songs"), { cache: "no-store" });
  if (res.status === 401) {
    view("unlock");
    input.focus();
    return;
  }
  if (!res.ok) return say("Something went wrong. Reload to try again.");
  const { songs } = (await res.json()) as { songs: BandSong[] };
  if (songs.length === 0) return say("No songs here yet.");
  list.replaceChildren(
    ...songs.map((song) => {
      const a = document.createElement("a");
      a.href = `/s/${song.id}`;
      const title = document.createElement("span");
      title.textContent = song.title;
      const date = document.createElement("small");
      const len = song.seconds ? `${Math.floor(song.seconds / 60)}:${String(Math.floor(song.seconds % 60)).padStart(2, "0")} · ` : "";
      date.textContent = len + when(song.updated);
      a.append(title, date);
      const li = document.createElement("li");
      li.append(a);
      return li;
    }),
  );
  view("songs");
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
  list.replaceChildren();
  view("unlock");
});

// Coming back (the back button) shows songs added meanwhile.
addEventListener("pageshow", (e) => {
  if (e.persisted) showSongs().catch(() => {});
});

showSongs().catch(() => say("No connection. Reload to try again."));
