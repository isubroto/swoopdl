// Swoopdl's download button over videos (a content script, in every page and
// frame). A small pill at the edge of a visible playing video. Hover and keyboard focus also
// show it on a paused player.
// Clicking it opens the app's Download video window for this page (an embedded player's own
// address, which yt-dlp understands), with the video's own address when it has a plain one. It can be dragged along the video's edge, and stays where
// it was put on that site. Its menu hides it on this video, keeps it off the site (the app's
// Options → General → Download panels lists those sites), or opens those settings. The app
// decides where it may show (the native host: browser enabled, button on, site not excluded).
(() => {
  // One button per page: a copy cut off from the extension (after an update) gives way to the
  // new one.
  const prev = globalThis.__sdlVideoButton;
  if (prev && typeof prev === "object" && prev.alive()) return;
  if (prev && typeof prev.teardown === "function") prev.teardown();
  const ext = globalThis.browser ?? globalThis.chrome;

  // A video worth a button: big enough to be content, not a short muted looping clip (an
  // animated picture or a background). A sound player (<audio> with controls) gets one too.
  const MIN_W = 160;
  const MIN_H = 90;
  const MIN_AUDIO_H = 24;
  const CLIP_S = 15;
  // Shown this long after the pointer last moved over the video, kept while it is on the button.
  const IDLE_MS = 2600;
  const INSET = 10;
  const DRAG_PX = 4;

  const t = (key, ...subs) => ext.i18n.getMessage(key, subs) || FALLBACK[key] || key;
  const FALLBACK = {
    menu: "Download with Swoopdl",
    video_more: "More options",
    video_hide_here: "Hide on this video",
    video_settings: "Button settings...",
    video_sent: "Sent to Swoopdl",
    video_failed: "Swoopdl isn't installed or didn't start",
    video_off: "The download button is off on this site",
    video_drm: "Protected video: it can't be saved",
    video_unnamed: "Can't tell which video this is: open its own page and try there",
    video_drag: "Drag to move it along the video's edge",
    // Swoopdl, modified 2026-12-23. Subtitle-only downloads adapted from MDM (GPL-3.0-or-later).
    video_subs_only: "Subtitles only",
    video_open_picker: "Choose quality in Swoopdl…",
    video_media_loading: "Finding media…",
    video_media_gone: "Media changed. Open the menu again.",
    popup_media: "Media on this page",
    popup_media_none: "No video or sound found on this page yet. Play it, then open this again.",
    popup_media_protected: "Protected",
    popup_media_live: "Live",
  };
  // To the background. After the extension was updated or removed, this page's copy of the script
  // is cut off from it (calls throw at once): then it takes itself away.
  const send = (m) => {
    try {
      if (!ext.runtime?.id) throw new Error("gone");
      return ext.runtime.sendMessage(m).catch(() => ({ ok: false }));
    } catch {
      teardown();
      return Promise.resolve({ ok: false, gone: true });
    }
  };
  const host = location.hostname;

  function siteTheme(doc) {
    const elements = [doc.documentElement, doc.body].filter(Boolean);
    for (const el of elements) {
      for (const attr of ["data-theme", "data-color-mode", "data-color-scheme", "data-bs-theme"]) {
        const value = el.getAttribute(attr)?.trim().toLowerCase();
        if (value === "dark" || value === "light") return value;
      }
      if (el.matches("[dark], .dark, .theme-dark, .dark-theme, .dark-mode, .__fb-dark-mode")) return "dark";
      if (el.matches("[light], .light, .theme-light, .light-theme, .light-mode, .__fb-light-mode")) return "light";
    }

    const styles = elements.map((el) => doc.defaultView.getComputedStyle(el));
    for (const style of styles) {
      const scheme = style.colorScheme.replace(/\bonly\b/g, "").trim();
      if (scheme === "dark" || scheme === "light") return scheme;
    }
    // The body usually supplies the page surface. Skip transparent layers and video pixels.
    for (const style of styles.reverse()) {
      const rgb = style.backgroundColor.match(/^rgba?\(([^)]+)\)$/)?.[1].split(",").map(Number);
      if (!rgb || rgb.length < 3 || (rgb[3] ?? 1) < 0.9) continue;
      const [r, g, b] = rgb.map((channel) => {
        const value = channel / 255;
        return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b < 0.18 ? "dark" : "light";
    }
    const declared = doc.querySelector('meta[name="color-scheme"]')?.content.trim().toLowerCase();
    if (declared === "dark" || declared === "light") return declared;
  }

  const systemTheme = matchMedia("(prefers-color-scheme: dark)");
  let nextThemeCheck = 0;
  function syncTheme() {
    const now = performance.now();
    if (now < nextThemeCheck) return;
    nextThemeCheck = now + 500;
    let theme = siteTheme(document);
    if (!theme && window.parent !== window) {
      try {
        theme = siteTheme(window.parent.document);
      } catch {
        // Cross-origin frames can only read their own document's theme.
      }
    }
    theme ??= systemTheme.matches ? "dark" : "light";
    if (root.dataset.theme !== theme) root.dataset.theme = theme;
  }
  // The address the app looks the video up by — the video's, not the page's. Most pages that play
  // a video are not the video's page: YouTube's home, a search, a channel or a playlist carries a
  // list in its address ("recommended", the results, the channel's videos), and yt-dlp reads such
  // an address as the list, so the app offered the whole feed instead of the video the button was
  // on. A watch page opened from a mix or a playlist has the same problem one level down
  // (…&list=…&index=…): its own page is watch?v=<id>, and nothing else.
  //
  // Null when the page plays a video but its DOM doesn't name it: YouTube's channel masthead player
  // has no video-id attribute, no link to the video inside the player and a blob: source. The page
  // itself never goes to the app then (a channel is a whole list to yt-dlp): the background asks
  // the player what it plays, in the page's own world (background.js playingVideo), and this
  // answer is only what it falls back on.
  function videoPage(v) {
    const watch = (id) =>
      /^[\w-]+$/.test(id || "") ? `https://www.youtube.com/watch?v=${id}` : null;
    try {
      const url = new URL(location.href);
      const name = url.hostname.replace(/^(www|m|music)\./, "");
      if (name === "youtu.be") {
        const id = url.pathname.split("/")[1];
        if (watch(id)) return `https://youtu.be/${id}`;
      }
      if (name === "youtube.com" || name === "youtube-nocookie.com") {
        // An embed's own page is the video's (…/embed/<id>).
        if (url.pathname.startsWith("/embed/")) {
          const id = watch(url.pathname.split("/")[2]);
          if (id) return id;
        }
        // A Short's or a live stream's own page (/shorts/<id>, /live/<id>). yt-dlp reads these as
        // the same one video as watch?v=<id>.
        const [, kind, pathId] = url.pathname.split("/");
        if (kind === "shorts" || kind === "live") {
          const id = watch(pathId);
          if (id) return id;
        }
        // The page is this video's own: a watch page, with or without a list on it.
        const own = watch(url.searchParams.get("v"));
        if (own && url.pathname.startsWith("/watch")) return own;
        const shown = watch(document.querySelector("ytd-watch-flexy")?.getAttribute("video-id"));
        if (shown && url.pathname.startsWith("/watch")) return shown;
        const player = watch(document.querySelector("#movie_player")?.getAttribute("video-id"));
        if (player) return player;
        // A player inside the card it belongs to (a feed, a search, a playlist): the card links to
        // the video. Only a container that names exactly one video counts — walking on into the
        // page's column would find some other card's link and send the wrong video, which is worse
        // than sending none.
        for (let node = v, i = 0; node && i < 12; i += 1, node = node.parentElement) {
          const ids = new Set();
          for (const a of node.querySelectorAll?.('a[href*="/watch?"], a[href*="youtu.be/"]') || []) {
            const link = new URL(a.href, location.href);
            const id = link.hostname.endsWith("youtu.be")
              ? link.pathname.split("/")[1]
              : link.searchParams.get("v");
            if (watch(id)) ids.add(id);
          }
          if (ids.size === 1) return watch([...ids][0]);
          if (ids.size > 1) break;
        }
        // A page that plays a video and names none: not the video's page, so not the app's.
        return null;
      }
    } catch {
      // Not an address this page can reason about: its own follows.
    }
    return location.href;
  }

  // The address this page first loaded at (`download`: a page that moves in place keeps its first
  // page's og:title).
  const landedAt = location.href;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

  // "Hide on this video": the video's address (players reuse one element for the next video),
  // else the element.
  const dismissed = new WeakSet();
  const dismissedSrc = new Set();
  const isDismissed = (v) => dismissed.has(v) || (v.currentSrc && dismissedSrc.has(v.currentSrc));
  let allowed = false;
  let panelCheckedAt = null;
  let pendingPanel = null;
  let locallyHidden = false;
  let loadedPosition = false;
  let active = true;
  let place = { x: 1, y: 0 }; // where on the edge: fractions of the room, top right by default
  let chosen = false; // the user put it where it is (dragged it, on this site): theirs, never moved for a page's control
  let auto = { v: null, at: null, t: 0 }; // the spot found for this video, kept for a moment
  const AUTO_MS = 400;
  let video = null; // the video it is over
  // A video gone from under its button (#503): a hover-to-play preview (YouTube's thumbnails)
  // stops as soon as the pointer leaves it for the button, since the page sees the pointer go.
  // The button stays where it was, for that video, while the pointer is on it (or its menu is
  // open), or for HOLD_MS while the pointer is still over where the video was, on its way to it;
  // a click downloads what the video was playing.
  let held = null; // { r: the video's last rectangle, at: the button's spot, d: what download sends, since }
  const HOLD_MS = 1500;
  let lastRect = null; // the video's rectangle when the button was last placed over it
  let entered = null; // what download would send, taken as the pointer reached the button: { v, d, t }
  let lastMove = 0;
  let pointer = { x: -1, y: -1 };
  let menuOpen = false;
  let dragging = null;
  let busy = false;
  let flashing = false;
  let raf = 0;
  let scan = 0;
  let lastLayout = -Infinity;
  // Fullscreen players may keep focus throughout playback. Keep the overlay up only while
  // its own controls have keyboard focus. Outside fullscreen, player focus also reveals it.
  const keyboardOn = () =>
    Boolean(shadow.activeElement && shadow.activeElement.matches(":focus-visible")) ||
    (!document.fullscreenElement && playerFocused());
  let focusedPlayer = null;
  const playerFocused = () =>
    Boolean(video && focusedPlayer && document.activeElement === focusedPlayer &&
      focusedPlayer.contains(video) && focusedPlayer.matches(":focus-visible"));

  // ---- the button: a closed shadow tree the page's styles and scripts can't reach ----------
  const root = document.createElement("sdl-video-button");
  // Each with !important: a page's own rules can't hide or move it.
  for (const [k, v] of Object.entries({
    all: "initial", position: "fixed", "z-index": "2147483647", left: "0", top: "0", display: "none",
    contain: "layout style", opacity: "1", visibility: "visible", "pointer-events": "auto",
  })) root.style.setProperty(k, v, "important");
  const shadow = root.attachShadow({ mode: "closed" });
  const CSS = `
:host {
  all: initial;
  /* Fluent palette: crates/app/assets/themes/fluent.toml. */
  --surface: #fbfcfc; --ink: #18222b; --muted: #4b5c6b;
  --border: #a5b5c4; --divider: #d3dbe2; --hover: #f2f5f8; --pressed: #e6edf3;
  --accent: #2f4d6b; --accent-surface: #e6edf3; --focus: #2f4d6b;
  --ok-bg: #e5f5eb; --ok-ink: #135637; --ok-border: #4f886a;
  --err-bg: #fff0ef; --err-ink: #872f36; --err-border: #a66165;
}
:host([data-theme="dark"]) {
  --surface: #20272f; --ink: #edf1f4; --muted: #aebdcb;
  --border: #566678; --divider: #3d4957; --hover: #304050; --pressed: #1d2630;
  --accent: #8db4da; --accent-surface: #2b3948; --focus: #ffffff;
  --ok-bg: #1e392f; --ok-ink: #bbf4d2; --ok-border: #6fb48d;
  --err-bg: #452930; --err-ink: #ffd5d8; --err-border: #d0888c;
}
* { box-sizing: border-box; }
.pill {
  display: flex; align-items: stretch; gap: 6px; height: 40px;
  font: 600 13px/1.15 "Segoe UI", system-ui, sans-serif;
  opacity: 0; transform: translateY(-4px);
  transition: opacity .16s ease-out, transform .16s ease-out;
  user-select: none; -webkit-user-select: none; touch-action: none; white-space: nowrap;
}
.pill.shown { opacity: 1; transform: none; }
.pill.dragging { cursor: grabbing; transition: none; }
.pill.dragging .go { cursor: grabbing; }
.pill.ok .go { background: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-ink); }
.pill.err .go { background: var(--err-bg); border-color: var(--err-border); color: var(--err-ink); }
button {
  /* all: unset resets box-sizing too, past the rule above: without it a menu item's 100 % width
     plus its padding ran past the menu's edge (#81). */
  all: unset; box-sizing: border-box; display: flex; align-items: center; gap: 8px;
  color: inherit; cursor: pointer; font: inherit;
}
.go, .more {
  color: var(--ink); background: var(--surface); border: 1px solid var(--border);
  box-shadow: 0 3px 12px #0005, inset 0 1px 0 #ffffff0a;
}
.go {
  padding-inline: 6px 12px; min-width: 0; border-radius: 10px; cursor: grab;
}
.more {
  flex: 0 0 40px; justify-content: center; border-radius: 10px;
}
.pill:not(.ok, .err) .go:hover { background: var(--hover); }
.pill:not(.ok, .err) .go:active { background: var(--pressed); }
.more:hover, .more[aria-expanded="true"] { background: var(--hover); }
.more[aria-expanded="true"] { border-color: var(--accent); color: var(--accent); }
.more:active { background: var(--pressed); }
.go:active { box-shadow: 0 1px 4px #0005; }
button:focus-visible { outline: 2px solid var(--focus); outline-offset: -2px; }
.go svg {
  box-sizing: content-box; padding: 5px; width: 16px; height: 16px; flex: none;
  color: var(--accent); background: var(--accent-surface); border-radius: 6px;
}
.more svg { width: 17px; height: 17px; flex: none; }
.label { max-width: min(248px, calc(100vw - 116px)); overflow: hidden; text-overflow: ellipsis; }
.compact .label, .media-meta[hidden] { display: none; }
.compact .go { padding-inline: 6px; }
.menu {
  position: absolute; width: min(310px, calc(100vw - 16px)); overflow-y: auto;
  padding: 9px; border-radius: 16px;
  background: var(--surface); color: var(--ink); border: 1px solid var(--border);
  box-shadow: 0 12px 32px rgba(0, 0, 0, .35);
  font: 400 13px/1.35 "Segoe UI", system-ui, sans-serif;
  display: none;
}
.menu.open { display: block; }
.menu button { display: block; width: 100%; min-height: 34px; padding: 8px 10px; border-radius: 8px; overflow-wrap: anywhere; }
.menu button:hover, .menu button:focus-visible { background: var(--hover); }
.menu button[data-act="download"] {
  background: var(--accent-surface); color: var(--ink); font-weight: 600; min-height: 40px;
  border-inline-start: 3px solid var(--accent);
}
.menu button[data-act="download"]:hover { background: var(--hover); }
.menu hr { border: 0; border-top: 1px solid var(--divider); margin: 7px 2px; }
.media-heading, .media-state { margin: 0; padding: 3px 8px 6px; color: var(--muted); font-size: 12px; }
.media-heading { font-weight: 700; }
.media-list { display: grid; gap: 4px; }
.menu .media-list button {
  display: grid; grid-template-columns: auto minmax(0, 1fr); text-align: start; gap: 9px;
  align-items: center; min-height: 46px; border: 1px solid var(--divider);
}
.media-format {
  align-self: start; min-width: 37px; max-width: 74px; margin-top: 1px; padding: 3px 5px;
  color: var(--accent); background: var(--accent-surface); border-radius: 5px;
  text-align: center; font: 650 10px/1.4 system-ui, sans-serif;
}
.media-copy { min-width: 0; }
.media-name, .media-meta { display: block; }
.media-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
.media-meta { margin-top: 3px; color: var(--muted); font-size: 12px; }
.menu button[aria-disabled="true"] { cursor: default; }
.status { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
@media (prefers-reduced-motion: reduce) { .pill { transition: none; transform: none; } }
`;
  // A constructed sheet: a page whose Content-Security-Policy refuses inline styles can't strip
  // it (Firefox applies the page's policy to what a content script adds).
  try {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(CSS);
    shadow.adoptedStyleSheets = [sheet];
  } catch {
    const style = document.createElement("style");
    style.textContent = CSS;
    shadow.appendChild(style);
  }
  shadow.innerHTML += `
<div class="pill" part="pill">
  <button class="go" type="button">
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9"
      stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12m-4-4 4 4 4-4M5 16v4a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-4"/></svg>
    <span class="label"></span>
  </button>
  <button class="more" type="button" aria-haspopup="menu" aria-expanded="false">
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7"
      stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h8m4 0h4M4 12h3m4 0h9M4 17h10m4 0h2"/><circle cx="14" cy="7" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="16" cy="17" r="2"/></svg>
  </button>
</div>
<span class="status" role="status"></span>
<div class="menu" role="menu">
  <button role="menuitem" data-act="download"></button>
      <button role="menuitem" data-act="subs"></button>
  <hr>
  <div class="media" role="group">
    <p class="media-heading" aria-hidden="true"></p>
    <p class="media-state" role="status"></p>
    <div class="media-list" role="presentation"></div>
  </div>
  <hr>
  <button role="menuitem" data-act="hide"></button>
  <button role="menuitem" data-act="never"></button>
  <hr>
  <button role="menuitem" data-act="settings"></button>
</div>`;
  const pill = shadow.querySelector(".pill");
  const go = shadow.querySelector(".go");
  const label = shadow.querySelector(".label");
  const more = shadow.querySelector(".more");
  const menu = shadow.querySelector(".menu");
  const mediaGroup = shadow.querySelector(".media");
  const mediaState = shadow.querySelector(".media-state");
  const mediaList = shadow.querySelector(".media-list");
  const mediaUrls = new WeakMap();
  let menuRequest = 0;
  const status = shadow.querySelector('[role="status"]');
  const item = (act) => menu.querySelector(`[data-act="${act}"]`);
  pill.dir = ext.i18n.getMessage("@@bidi_dir") || "ltr";
  menu.dir = pill.dir;
  const idleLabel = t("menu");
  label.textContent = idleLabel;
  go.title = `${idleLabel} — ${t("video_drag")}`;
  go.setAttribute("aria-label", idleLabel);
  more.title = t("video_more");
  more.setAttribute("aria-label", t("video_more"));
  item("subs").textContent = t("video_subs_only");
  item("download").textContent = t("video_open_picker");
  mediaGroup.setAttribute("aria-label", t("popup_media"));
  shadow.querySelector(".media-heading").textContent = t("popup_media");
  item("hide").textContent = t("video_hide_here");
  item("never").textContent = ext.i18n.getMessage("video_never_site", [host]) || `Never on ${host}`;
  item("settings").textContent = t("video_settings");

  // ---- which video ----------------------------------------------------------------------------
  const videos = document.getElementsByTagName("video");
  const audios = document.getElementsByTagName("audio");

  // Videos inside open shadow roots (players built as web components), looked for again every
  // few seconds at most.
  let shadowed = [];
  let shadowedAt = 0;
  function shadowVideos(maxAge = 3000) {
    if (Date.now() - shadowedAt < maxAge) return shadowed;
    shadowedAt = Date.now();
    const found = [];
    const walk = (root, depth) => {
      if (depth > 4) return;
      const w = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
      for (let n = w.nextNode(), seen = 0; n && seen < 20000; n = w.nextNode(), seen++) {
        if (n.shadowRoot) {
          found.push(...n.shadowRoot.querySelectorAll("video"));
          walk(n.shadowRoot, depth + 1);
        }
      }
    };
    walk(document.documentElement, 0);
    shadowed = found;
    return found;
  }

  function eligible(v) {
    if (!v.isConnected || isDismissed(v)) return false;
    const r = v.getBoundingClientRect();
    const audio = v instanceof HTMLAudioElement;
    const videoSize = (r.width >= MIN_W && r.height >= MIN_H) || (r.width >= MIN_H && r.height >= MIN_W);
    if (audio ? !v.controls || r.width < MIN_W || r.height < MIN_AUDIO_H : !videoSize) {
      return false;
    }
    // A short muted loop without controls: a moving picture, not something to save.
    if (v.muted && v.loop && !v.controls && r.width * r.height < 40000 && !(v.duration > CLIP_S)) return false;
    const s = getComputedStyle(v);
    return s.visibility !== "hidden" && s.display !== "none" && Number(s.opacity) > 0.05;
  }

  // The topmost eligible video under (x, y): players lay their controls over the video, so the
  // video itself rarely gets the pointer's events.
  function videoAt(x, y) {
    let best = null;
    for (const v of [...videos, ...audios, ...shadowVideos()]) {
      const r = v.getBoundingClientRect();
      if (x < r.left || x > r.right || y < r.top || y > r.bottom || !eligible(v)) continue;
      if (!best || r.width * r.height < best.r.width * best.r.height) best = { v, r };
    }
    return best && best.v;
  }

  // ---- placing it -------------------------------------------------------------------------
  // `place` is where it sits in the room the video leaves around it: x and y from 0 to 1, one of
  // them 0 or 1 (on an edge).
  function rects(r = held ? held.r : video.getBoundingClientRect()) {
    if (!held) lastRect = r;
    const w = pill.offsetWidth || 150;
    const h = pill.offsetHeight || 32;
    return { r, w, h, roomX: Math.max(0, r.width - w - 2 * INSET), roomY: Math.max(0, r.height - h - 2 * INSET) };
  }

  // Is a control of the page under this spot (a viewport rectangle)? What counts is something
  // on top of the video that the user clicks and that is much smaller than the video: a button,
  // a small link, a watch-later or menu button on a preview (#421); a link or layer over the
  // whole video isn't one. On the video itself, and below it, is nothing to cover.
  function onControl(b, video, videoRect) {
    const area = (x) => Math.max(0, x.width) * Math.max(0, x.height);
    const small = (el) => area(el.getBoundingClientRect()) < area(videoRect) / 5;
    const points = [
      [(b.left + b.right) / 2, (b.top + b.bottom) / 2],
      [b.left + 4, b.top + 4],
      [b.right - 4, b.top + 4],
      [b.left + 4, b.bottom - 4],
      [b.right - 4, b.bottom - 4],
    ];
    for (const [x, y] of points) {
      for (const el of document.elementsFromPoint(x, y)) {
        if (el === root) continue;
        if (el === video || el.contains(video)) break;
        const control = el.closest("button, [role=button], a[href], input, select, [onclick]");
        if (control && !control.contains(video) && small(control)) return true;
        if (small(el) && getComputedStyle(el).cursor === "pointer") return true;
      }
    }
    return false;
  }

  // Where it goes now: the place the user gave it, else the default corner, or the next corner
  // free of the page's own controls (a thumbnail's watch-later button at the top right, #421).
  function spot(r, w, h, roomX, roomY) {
    if (chosen) return place;
    const now = Date.now();
    if (auto.v === video && now - auto.t < AUTO_MS) return auto.at;
    let at = place;
    for (const c of [place, { x: 0, y: 0 }, { x: 0, y: 1 }, { x: 1, y: 1 }]) {
      const left = r.left + INSET + c.x * roomX;
      const top = r.top + INSET + c.y * roomY;
      if (!onControl({ left, top, right: left + w, bottom: top + h }, video, r)) {
        at = c;
        break;
      }
    }
    auto = { v: video, at, t: now };
    return at;
  }

  function position() {
    if (!video) return;
    syncTheme();
    // A narrow video gets the icon only.
    const r = held ? held.r : video.getBoundingClientRect();
    pill.classList.toggle("compact", Math.min(r.right, innerWidth) - Math.max(r.left, 0) < 360);
    const { w, h, roomX, roomY } = rects(r);
    // Held for a video gone (#503): where it was, not a corner found anew over what the page
    // shows there now.
    const at = dragging ? dragging.at : held && !chosen ? held.at : spot(r, w, h, roomX, roomY);
    const minLeft = Math.max(r.left, 0) + INSET;
    const maxLeft = Math.max(minLeft, Math.min(r.right, innerWidth) - INSET - w);
    const left = Math.min(Math.max(r.left + INSET + at.x * roomX, minLeft), maxLeft);
    // In the part of the video on screen: one scrolled half out keeps its button in view.
    const visTop = Math.max(r.top, 0) + INSET;
    const visBottom = Math.min(r.bottom, innerHeight) - INSET - h;
    const top = Math.min(Math.max(r.top + INSET + at.y * roomY, visTop), Math.max(visTop, visBottom));
    root.style.setProperty("transform", `translate(${Math.round(left)}px, ${Math.round(top)}px)`, "important");
    if (menuOpen) placeMenu(r, top, left, w, h);
  }

  // The menu opens below the button, or above it near the bottom of the window; aligned with
  // whichever of its sides is nearer the video's middle.
  function placeMenu(r, top, left, w, h) {
    const gap = 5;
    const roomBelow = innerHeight - top - h - gap - 8;
    const roomAbove = top - gap - 8;
    const below = menu.scrollHeight + 2 <= roomBelow || roomBelow >= roomAbove;
    menu.style.maxHeight = `${Math.max(0, below ? roomBelow : roomAbove)}px`;
    menu.style.top = below ? `${h + gap}px` : `${-menu.offsetHeight - gap}px`;
    const rightHalf = left + w / 2 > r.left + r.width / 2;
    const menuWidth = menu.offsetWidth;
    const wanted = rightHalf ? left + w - menuWidth : left;
    menu.style.left = `${Math.max(8, Math.min(wanted, innerWidth - menuWidth - 8)) - left}px`;
  }

  // Snap a free spot (fractions, after a drag) to the nearest edge.
  function snap(at) {
    const d = { left: at.x, right: 1 - at.x, top: at.y, bottom: 1 - at.y };
    const edge = Object.keys(d).reduce((a, b) => (d[a] <= d[b] ? a : b));
    // Along the edge it stays where it was dropped, but close to a corner it goes into it.
    const c = (n) => (n < 0.08 ? 0 : n > 0.92 ? 1 : n);
    if (edge === "left") return { x: 0, y: c(at.y) };
    if (edge === "right") return { x: 1, y: c(at.y) };
    if (edge === "top") return { x: c(at.x), y: 0 };
    return { x: c(at.x), y: 1 };
  }

  // ---- showing and hiding ---------------------------------------------------------------------
  function attach() {
    // Over the video in fullscreen: inside the fullscreen element (a fullscreen <video> itself
    // can't hold it: then it hides).
    const fs = document.fullscreenElement;
    const parent = fs && fs !== video && fs.contains(video) ? fs : document.documentElement;
    if (root.parentNode !== parent) parent.appendChild(root);
    return !(fs && (fs === video || !fs.contains(video)));
  }

  function show(v) {
    if (video !== v) {
      video = v;
      held = null;
      closeMenu();
    }
    if (!attach()) return hide(true);
    root.style.setProperty("display", "block", "important");
    position();
    if (!pill.classList.contains("shown")) requestAnimationFrame(() => pill.classList.add("shown"));
    if (!raf) raf = requestAnimationFrame(tick);
  }

  // `now`: at once and whatever has the focus (dismissed, the video gone).
  function hide(now) {
    if (!now && (menuOpen || dragging || keyboardOn())) return;
    if (now) {
      held = null;
      closeMenu();
      shadow.activeElement?.blur();
    }
    pill.classList.remove("shown");
    cancelAnimationFrame(raf);
    raf = 0;
    const was = video;
    setTimeout(() => {
      if (!pill.classList.contains("shown") && video === was) root.style.setProperty("display", "none", "important");
    }, now || reduced ? 0 : 180);
  }

  // What the button sends for `v` (its rectangle `r`): see `download`.
  function describe(v, r) {
    return {
      drm: Boolean(v.mediaKeys),
      src: /^https?:/i.test(v.currentSrc || "") ? v.currentSrc : "",
      url: videoPage(v),
      // The middle of the video: where the background asks the page's own player what it plays.
      at: { x: r.left + r.width / 2, y: r.top + r.height / 2 },
    };
  }

  // The video just went from under the button (#503): what it was, kept. What was taken as the
  // pointer reached the button, when that was a moment ago; else the video as it is now.
  function hold() {
    const now = Date.now();
    const d = entered && entered.v === video && now - entered.t < 1000 ? entered.d : describe(video, lastRect);
    return { r: lastRect, at: chosen ? place : (auto.v === video && auto.at) || place, d, since: now };
  }

  // Follow the player without measuring layout on every frame while the button is visible.
  function tick(now) {
    raf = 0;
    if (!video) return hide(true);
    if (!dragging && !menuOpen && now - lastLayout < 70) {
      raf = requestAnimationFrame(tick);
      return;
    }
    lastLayout = now;
    const fullscreen = document.fullscreenElement;
    const inFullscreen = fullscreen && fullscreen !== video && fullscreen.contains(video);
    const onButton = !inFullscreen && root.matches(":hover");
    if (!video.isConnected || !eligible(video)) {
      if (!held && lastRect && !isDismissed(video)) held = hold();
      const r = held && held.r;
      const over =
        r && pointer.x >= r.left && pointer.x <= r.right && pointer.y >= r.top && pointer.y <= r.bottom;
      if (!held || !(onButton || menuOpen || dragging || keyboardOn() || (over && Date.now() - held.since < HOLD_MS))) {
        const was = held;
        held = null;
        video = null;
        // Left after it was held: it fades, as when the pointer leaves a video.
        return was ? hide() : hide(true);
      }
      position();
      raf = requestAnimationFrame(tick);
      return;
    }
    held = null;
    const r = video.getBoundingClientRect();
    const over =
      pointer.x >= r.left && pointer.x <= r.right && pointer.y >= r.top && pointer.y <= r.bottom;
    if (!onButton && !menuOpen && !dragging && !keyboardOn() &&
        (!over || Date.now() - lastMove > IDLE_MS)) {
      return hide();
    }
    position();
    raf = requestAnimationFrame(tick);
  }

  // At most one look per frame, however fast the pointer moves.
  function onMove(e) {
    if (e.pointerType === "touch") return;
    pointer = { x: e.clientX, y: e.clientY };
    lastMove = Date.now();
    queueLook();
  }

  function onPointerOut(e) {
    if (e.relatedTarget || e.pointerType === "touch") return;
    pointer = { x: -1, y: -1 };
    lastMove = 0;
  }

  function queueLook() {
    if (active && !scan) scan = requestAnimationFrame(look);
  }

  function look() {
    scan = 0;
    if (!active || document.hidden || locallyHidden || dragging || menuOpen || keyboardOn() ||
        (!document.fullscreenElement && root.matches(":hover"))) return;
    const v = Date.now() - lastMove <= IDLE_MS && videoAt(pointer.x, pointer.y);
    if (!v) return;
    if (panelStale()) {
      if (!pendingPanel) void ask().then(queueLook);
      return;
    }
    if (allowed) show(v);
  }

  function panelStale() {
    return panelCheckedAt === null || Date.now() - panelCheckedAt >= (allowed ? 12000 : 2500);
  }

  function ask() {
    if (locallyHidden || !panelStale()) return Promise.resolve();
    if (pendingPanel) return pendingPanel;
    pendingPanel = (async () => {
      const r = await send({ type: "panel" });
      if (!active || locallyHidden) return;
      allowed = Boolean(r && r.on);
      panelCheckedAt = Date.now();
      if (!allowed && video) hide(true);
      if (allowed && !loadedPosition) {
        loadedPosition = true;
        try {
          const { positions } = await ext.storage.local.get({ positions: {} });
          if (positions[host]) {
            place = snap(positions[host]);
            chosen = true;
          }
        } catch {
          // Default spot.
        }
      }
    })().finally(() => { pendingPanel = null; });
    return pendingPanel;
  }

  // ---- acting ---------------------------------------------------------------------------------
  async function download(subsOnly = false) {
    if (busy || !video) return;
    busy = true;
    try {
      closeMenu();
      // Asked now, not kept: one <video> plays many videos at the same address (a feed's
      // previews). A video gone from under the button: what it played then (#503).
      const { drm, src, url, at } = held ? held.d : describe(video, video.getBoundingClientRect());
      // Encrypted (DRM): no tool can save it; say so rather than send it.
      if (drm) return flash("err", t("video_drm"));
      // A page that moved in place keeps its first page's og:title; its document title follows.
      const og = location.href === landedAt ? document.querySelector('meta[property="og:title"]')?.content : "";
      const title = (og || document.title || "").trim();
      const r = await send({ type: "video", src, title, url, at, ...(subsOnly === true ? { subsOnly: true } : {}) });
      if (r.gone) return;
      const error = { drm: "video_drm", options: "video_off", unnamed: "video_unnamed" };
      flash(r.ok ? "ok" : "err", t(r.ok ? "video_sent" : error[r.why] || "video_failed"));
    } finally {
      busy = false;
    }
  }

  // A short confirmation on the button itself, then back to normal.
  function flash(kind, text) {
    flashing = true;
    pill.classList.remove("ok", "err");
    pill.classList.add(kind);
    label.textContent = text;
    status.textContent = text;
    lastMove = Date.now();
    position();
    setTimeout(() => {
      flashing = false;
      pill.classList.remove(kind);
      label.textContent = idleLabel;
      status.textContent = "";
      if (video) position();
    }, 2200);
  }

  function mediaRow(media, context) {
    const row = document.createElement("button");
    row.type = "button";
    row.setAttribute("role", "menuitem");
    const name = document.createElement("span");
    const meta = document.createElement("span");
    const copy = document.createElement("span");
    const badge = document.createElement("span");
    name.className = "media-name";
    meta.className = "media-meta";
    copy.className = "media-copy";
    badge.className = "media-format";
    // The signed URL belongs to the handoff. Show only its file name, without a query string.
    const file = new URL(media.url).pathname.split("/").pop() || media.kind.toUpperCase();
    try { name.textContent = decodeURIComponent(file); } catch { name.textContent = file; }
    name.title = name.textContent;
    const format = media.kind === "hls" || media.kind === "dash" || media.kind === "mss"
      ? media.kind.toUpperCase()
      : ((/\.([\w]{2,5})$/.exec(file) || [])[1] || media.mime?.split("/")[1] || media.kind).toUpperCase();
    badge.textContent = format;
    const details = media.heights.map((height) => `${height}p`);
    if (media.size > 0) {
      const unit = media.size >= 1024 ** 2 ? "megabyte" : "kilobyte";
      const size = media.size / (unit === "megabyte" ? 1024 ** 2 : 1024);
      details.push(new Intl.NumberFormat(undefined, { style: "unit", unit, maximumFractionDigits: 1 }).format(size));
    }
    if (media.live) details.push(t("popup_media_live"));
    if (media.drm) {
      row.setAttribute("aria-disabled", "true");
      details.push(t("popup_media_protected"));
    }
    meta.textContent = details.join(" · ");
    meta.hidden = details.length === 0;
    copy.append(name, meta);
    row.append(badge, copy);
    if (!media.drm) mediaUrls.set(row, { url: media.url, context });
    return row;
  }

  function samePlayer({ page, current, src }) {
    return location.href === page && video === current &&
      (held ? held.d.src : video.currentSrc) === src;
  }

  async function loadMenuMedia() {
    const request = ++menuRequest;
    const current = video;
    const src = held ? held.d.src : current?.currentSrc || "";
    const page = location.href;
    mediaList.replaceChildren();
    mediaState.hidden = false;
    if (!current || current.mediaKeys || held?.d.drm) {
      mediaState.textContent = t("video_drm");
      return;
    }
    mediaState.textContent = t("video_media_loading");
    const reply = await send({ type: "player-media", src });
    if (request !== menuRequest || !menuOpen || current !== video) return;
    const context = { page, current, src };
    if (!samePlayer(context)) {
      mediaState.textContent = t("video_media_gone");
      return;
    }
    const rows = reply.media || [];
    mediaState.hidden = rows.length > 0;
    mediaState.textContent = t(reply.why === "options" ? "video_off" : reply.ok ? "popup_media_none" : "video_failed");
    mediaList.replaceChildren(...rows.map((media) => mediaRow(media, context)));
    position();
  }

  async function chooseMenuItem(button) {
    if (button.dataset.act) return run(button.dataset.act);
    const selected = mediaUrls.get(button);
    if (!selected || busy || !video) return;
    closeMenu();
    more.focus({ preventScroll: true });
    if (!samePlayer(selected.context)) return flash("err", t("video_media_gone"));
    if (video.mediaKeys || held?.d.drm) return flash("err", t("video_drm"));
    busy = true;
    try {
      const reply = await send({ type: "player-media-download", url: selected.url });
      if (reply.gone) return;
      const key = reply.ok ? "video_sent" : {
        drm: "video_drm", gone: "video_media_gone", options: "video_off",
      }[reply.why] || "video_failed";
      flash(reply.ok ? "ok" : "err", t(key));
    } finally {
      busy = false;
    }
  }

  function openMenu() {
    menuOpen = true;
    menu.classList.add("open");
    more.setAttribute("aria-expanded", "true");
    position();
    menu.querySelector("button").focus();
    loadMenuMedia();
  }

  function closeMenu() {
    if (!menuOpen) return;
    menuOpen = false;
    menu.classList.remove("open");
    more.setAttribute("aria-expanded", "false");
  }

  menu.addEventListener("click", (e) => {
    if (!e.isTrusted) return;
    const button = e.target.closest("button");
    if (button) chooseMenuItem(button);
  });

  async function run(act) {
    if (act === "subs") return download(true);
    if (act === "download") return download();
    closeMenu();
    if (act === "hide") {
      held = null;
      dismissed.add(video);
      if (video.currentSrc) dismissedSrc.add(video.currentSrc);
      video = null;
      return hide(true);
    }
    if (act === "never") {
      locallyHidden = true;
      allowed = false;
      video = null;
      hide(true);
      return send({ type: "hide-site" });
    }
    if (act === "settings") send({ type: "options" });
  }

  more.addEventListener("click", (e) => {
    if (e.isTrusted) menuOpen ? closeMenu() : openMenu();
  });

  // The pointer reached the button: what the video plays now, kept in case the page stops it for
  // that (a hover-to-play preview, #503).
  root.addEventListener("pointerenter", () => {
    if (video && !held && video.isConnected && eligible(video)) {
      entered = { v: video, d: describe(video, video.getBoundingClientRect()), t: Date.now() };
    }
  });

  // Keys: Escape closes the menu, arrows move through it.
  shadow.addEventListener("keydown", (e) => {
    if (!e.isTrusted) return;
    if (e.key === "Escape" && menuOpen) {
      closeMenu();
      more.focus();
      e.stopPropagation();
    } else if (menuOpen && (e.key === "Enter" || e.key === " ") && menu.contains(shadow.activeElement)) {
      // The focused command, whatever the browser does with a key on a button.
      chooseMenuItem(shadow.activeElement);
      e.preventDefault();
    } else if (menuOpen && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
      const items = [...menu.querySelectorAll("button")];
      const i = items.indexOf(shadow.activeElement);
      items[(i + (e.key === "ArrowDown" ? 1 : items.length - 1)) % items.length].focus();
      e.preventDefault();
    }
  });

  // The main part: a click downloads, a drag moves it (and is not a click).
  // Only the user's own clicks and keys (never events a page script makes up).
  go.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || !video || !e.isTrusted) return;
    const { r, roomX, roomY } = rects();
    dragging = {
      id: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      // Where in the button it was taken.
      dx: e.clientX - (r.left + INSET + (chosen ? place : auto.at || place).x * roomX),
      dy: e.clientY - (r.top + INSET + (chosen ? place : auto.at || place).y * roomY),
      at: chosen ? place : auto.at || place,
      moved: false,
    };
    go.setPointerCapture(e.pointerId);
    e.preventDefault();
  });
  go.addEventListener("pointermove", (e) => {
    if (!dragging || e.pointerId !== dragging.id) return;
    if (!dragging.moved && Math.hypot(e.clientX - dragging.startX, e.clientY - dragging.startY) < DRAG_PX) return;
    if (!dragging.moved) {
      dragging.moved = true;
      closeMenu();
      pill.classList.add("dragging");
    }
    const { r, roomX, roomY } = rects();
    const c = (n) => Math.min(1, Math.max(0, n));
    dragging.at = {
      x: roomX ? c((e.clientX - dragging.dx - r.left - INSET) / roomX) : 0,
      y: roomY ? c((e.clientY - dragging.dy - r.top - INSET) / roomY) : 0,
    };
    position();
  });
  const endDrag = (e) => {
    if (!dragging || e.pointerId !== dragging.id) return;
    const d = dragging;
    dragging = null;
    pill.classList.remove("dragging");
    if (!d.moved) {
      if (e.type === "pointerup") download();
      return;
    }
    place = snap(d.at);
    chosen = true;
    position();
    lastMove = Date.now();
    // Remembered per site, not in a private window (it would keep the site's name), and the
    // 200 sites used last only.
    if (ext.extension?.inIncognitoContext) return;
    try {
      ext.storage.local
        .get({ positions: {} })
        .then(({ positions }) => {
          delete positions[host];
          positions[host] = place;
          const sites = Object.keys(positions);
          for (const s of sites.slice(0, Math.max(0, sites.length - 200))) delete positions[s];
          return ext.storage.local.set({ positions });
        })
        .catch(() => {});
    } catch {
      teardown();
    }
  };
  go.addEventListener("pointerup", endDrag);
  go.addEventListener("pointercancel", endDrag);
  // Keyboard: Enter / Space (a real button's click without a pointer).
  go.addEventListener("click", (e) => {
    if (e.detail === 0 && e.isTrusted) download();
  });

  // ---- wiring -----------------------------------------------------------------------------------
  // The extension updated or removed under this page: the button and its listeners go (a fresh
  // copy of this script comes with the new extension).
  function teardown() {
    active = false;
    clearInterval(playerWatch);
    cancelAnimationFrame(raf);
    cancelAnimationFrame(scan);
    removeEventListener("pointermove", onMove, true);
    removeEventListener("pointerout", onPointerOut, true);
    removeEventListener("keydown", onTab, true);
    document.removeEventListener("visibilitychange", queueLook);
    document.removeEventListener("fullscreenchange", onFullscreenChange);
    root.remove();
    allowed = false;
    video = null;
  }
  globalThis.__sdlVideoButton = { alive: () => Boolean(ext.runtime?.id), teardown };
  const playerWatch = setInterval(queueLook, 800);
  document.addEventListener("visibilitychange", queueLook);
  addEventListener("pointermove", onMove, { capture: true, passive: true });
  addEventListener("pointerout", onPointerOut, { capture: true, passive: true });
  addEventListener("pointerdown", (e) => {
    if (menuOpen && !e.composedPath().includes(root)) closeMenu();
  }, { capture: true, passive: true });
  // A video with the keyboard's focus, or a player around one (its controls), gets the button
  // too, kept while the focus stays there; Tab goes from there to the button.
  addEventListener("focusin", (e) => {
    if (!(e.target instanceof Element) || e.composedPath().includes(root)) return;
    const t = e.target;
    if (!t.matches(":focus-visible")) return;
    const v =
      t instanceof HTMLMediaElement ? t : [...t.querySelectorAll("video, audio")].find(eligible) || null;
    if (!v || !eligible(v)) return;
    focusedPlayer = t;
    ask().then(() => {
      if (!allowed || document.activeElement !== t || !t.matches(":focus-visible") || !eligible(v)) return;
      show(v);
    });
  }, true);
  // Tab on the focused player moves into the button first; Tab from the button goes back to
  // the player and on from there (its own controls next), as if the button sat at its start.
  let tabOn = 0;
  function onTab(e) {
    if (e.key !== "Tab" || e.shiftKey) return;
    // The Tab that just left the button: on from the player, as the browser goes.
    if (Date.now() - tabOn < 100) {
      tabOn = 0;
      return;
    }
    if (video && playerFocused() && allowed && !locallyHidden && eligible(video) && attach()) {
      show(video);
      go.focus();
      e.preventDefault();
    }
  }
  addEventListener("keydown", onTab, true);
  go.addEventListener("keydown", (e) => {
    if (e.key === "Tab" && !e.shiftKey && focusedPlayer && focusedPlayer.isConnected) {
      tabOn = Date.now();
      focusedPlayer.focus();
    }
  });
  function onFullscreenChange() {
    if (document.fullscreenElement) lastMove = Date.now();
    if (video && pill.classList.contains("shown")) show(video);
  }
  document.addEventListener("fullscreenchange", onFullscreenChange);
  addEventListener("blur", () => hide());
})();
