# Todo

## kroak-time `/api/state` additions (reference for the items below)

From kroak-time branch `trunk/ticker-api-additions` (full spec in kroak-time's `docs/API.md`).
All are additive; an older kroak-time simply omits them, so read them with `#[serde(default)]`.

Top-level fields:

| Field | Type | Meaning |
|-------|------|---------|
| `song_position_ms` | integer \| null | How far into the song on stage playback is, in ms of *song time* (same value as kroak-time's progress bar). Sent while playing **and while paused** (`is_playing` tells them apart). `null` while idle, and for the first moment of a song before the player reports a position. Can be up to ~1 s old (sampled every 500 ms, snapshot rebuilt every 500 ms on a separate timer). |
| `song_duration_ms` | integer \| null | Length of the song on stage, in ms of song time, as reported by the player. Always present or `null` **together with** `song_position_ms`. |
| `playback_rate` | number \| null | Speed the song on stage plays at, from the tempo control: `1.0` normal, `0.9` = 90 %, range `0.5`–`1.5`. `null` while idle. Can change mid-song. Song time runs `playback_rate` times faster than real time. |

New field on every Singer object (`current_singer`, `next_up`, `rotation[]`, `waiting[]`):

| Field | Type | Meaning |
|-------|------|---------|
| `next_song_duration_ms` | integer \| null | Catalog length of the singer's next unsung song, in ms at normal speed (not adjusted for the tempo it's queued at). `null` with nothing queued or when the catalog has no length. For `current_singer` during a song this *is* the song on stage, so it's available straight away, before the player reports `song_duration_ms`. |

Useful formulas:
- Local clock between polls (while `is_playing`): `position = song_position_ms + elapsed_real_ms * playback_rate`.
- Real time left: `(song_duration_ms - position) / playback_rate`.
- Before the player reports anything (`is_playing` true, `song_position_ms` null): position 0, length from
  `current_singer.next_song_duration_ms`.

- [x] **Use kroak-time's new `playback_rate` field so the song clock stays right when the tempo is changed:**
  **Done:** steps 1–3 as described, plus the start-of-song fix below: a rate with no position shows
  0:00 against `current_singer.next_song_duration_ms`, and the player's real length replaces that
  estimate without moving the clock. Two deviations:
  - **Step 4 (drift check) kept at +0 / −3000 ms, not ±1500.** kroak-time's value is up to ~1 s
    old, but the ticker re-polls it only every 1.5 s, so what the page sees can be ~2.5 s old. A
    −1500 limit would make the clock tick backwards whenever a staler-than-usual sample arrived.
  - **"Clock keeps running while paused" didn't apply.** A paused song has `is_playing: false`,
    which the page treats as between songs: there's no "Now Singing" singer, so the progress row is
    hidden and the clock stopped. Only relevant if the row should later stay visible, frozen, while
    paused.

  Original note — kroak-time's `/api/state` now sends `playback_rate` (number | null) next to `song_position_ms` /
  `song_duration_ms` (kroak-time branch `trunk/ticker-api-additions`, documented in its `docs/API.md`).
  It's the tempo control as a rate: `1.0` = normal, `0.9` = 90 %, range `0.5`–`1.5`, `null` while idle,
  and it can change mid-song. Position and duration are in *song* time, so at any rate other than 1.0
  the singer page's clock is wrong today:
  - `progressNow()` in `src/static/list.html` counts forward one song-ms per real ms. At 0.8 it runs
    ahead and snaps back every ~3 s (the `drift < -3000` resync); at 1.2 it falls behind and jumps
    forward on every poll (`drift > 0`).
  - The "−m:ss" remaining time shows song time, not real time — at 0.8 a song with 2:00 of song time
    left actually has 2:30 to go.

  What to change:
  1. **Pass the field through.** The ticker re-serves kroak-time's state through the typed
     `KaraokeState` struct (`src/state.rs`), so a field missing from that struct gets dropped
     without any error. Add `#[serde(default)] pub playback_rate: Option<f64>` there (an older
     kroak-time that doesn't send it should be read as 1.0), and
     `#[serde(default)] pub next_song_duration_ms: Option<u64>` to `Singer` (same file).
  2. **Count at the rate.** In `progressNow()`, advance by `(performance.now() - progress.at) * rate`,
     storing `rate` in `progress` on each sync (`s.playback_rate ?? 1`). Re-anchor (`posMs`/`at`)
     whenever the rate changes, so the part counted at the old rate isn't recalculated at the new one.
  3. **Show remaining time in real time:** `(durMs - p) / rate`. Elapsed and the progress bar can stay
     in song time (they then match kroak-time's own progress bar). Note the existing comment
     "elapsed + remaining always adds up to the length" stops being true at rate ≠ 1.0, so either
     update it or decide whether elapsed should be real time too.
  4. **Tighten the drift check.** With the rate applied, local counting should track kroak-time
     closely. kroak-time's value can be up to ~1 s old (it samples every 500 ms and rebuilds the
     snapshot every 500 ms on a separate timer), so allow about −1500 / +1500 ms before resyncing
     rather than the current asymmetric 0 / −3000.

  Related, spotted while reading `syncProgress()`:
  - **The clock keeps running while paused.** `progress.running` is set to true whenever
    `song_position_ms` is a number, but kroak-time also sends a position while paused (with
    `is_playing: false`). The page's clock creeps forward during a pause and snaps back every ~3 s.
    Only count forward while `s.is_playing`; while paused, show the reported position frozen.
  - **"Playing, no position yet" is the start of a song.** For the first moment of a song kroak-time
    sends both `song_position_ms` and `song_duration_ms` as `null` (they're always both present or
    both null). The page currently hides the progress row then, so it flickers in a second after
    each song starts. Showing 0:00 instead, with the length from
    `current_singer.next_song_duration_ms`, would avoid that.

- [x] **Follow requests by id, not by matching titles (needs kroak-time-pro).**
  **Done (2026-12-14, `feature/pro-request-status-and-catalog`)** against kroak-time-pro's Q6
  (`/api/state` `requests`, its docs/API.md). The store reads the entries whose `source` is the
  contract's `id` (`kroak-time-ticker` by default; `Contract::source_id`). `pending` → with the
  host. `queued` → queued, up next (the act is `next_up`, or current between songs, with this as
  its next song) or on hold (act in `waiting`). `on_stage` → on now. `sung`, `deleted`, `dismissed`
  are new stages: "Off the list" / "Not this one" on the phone, and neither blocks the
  duplicate check. The last status is kept per request (`Sent::host`), so sung / deleted /
  dismissed survive kroak-time-pro forgetting the request (a restart is a new session there).
  Requests it doesn't list fall back to the old matching. The phone and TUI show the queued
  song when it differs ("The host queued: …"). `requests` isn't passed on in the ticker's own
  `/api/state`. **Left:** the live check with kroak-time-pro (its OUTSTANDING SH7): add, play,
  Stop, end, delete, swap, dismiss, and across a restart of each side. Known edge: deleting
  `song-requests.json` restarts the ticker's ids at 1, which kroak-time-pro would then report
  against the old requests of its session.

  Original note — A request is matched
  to kroak-time's state by singer *and* title (`Sent::is`, `src/requests.rs`). Seen live
  2026-11-28, all stuck on "With the host" for up to `HISTORY_SECS` (12 h), never queued / up next
  / on now / sung:
  - **Swapped song:** Nehanda & b requested Chaka Khan – "I'm Every Woman" (#479); the host
    queued Candi Staton – "Young Hearts Run Free" instead.
  - **Another library copy:** Christy requested "Son Of A Preacher Man" (#473); the host queued
    the library's second copy (`…_1.mp3`), titled "Son Of A Preacher Man 1". She sang it.
  - **Different title or artist** (owner): e.g. people request Miley Cyrus – "The Climb", which
    the library has as Hannah Montana.
  - **Deleted song:** a request the host deletes from the act's list goes back to "With the host",
    indistinguishable from one not added yet (`/api/state` shows only each act's *next* song).

  Owner's decision (2026-11-28): **procedural, not matching** (no suffix stripping or fuzzy
  matching). kroak-time-pro links the list entry it queued to the request, and reports each
  request's status by `request_id` in a new `requests` array in `/api/state` (`pending`, `queued`,
  `on_stage`, `sung`, `deleted`, `dismissed`, plus the act, the song actually queued and its time).
  Spec: kroak-time-pro `HANDOFF-ticker-request-status.md`.

  Ticker side, once that lands:
  - `KaraokeState` (`src/state.rs`): `#[serde(default)] requests: Vec<…>`, so an older
    kroak-time / kroak-time-pro still parses.
  - `Sent::stage` and `RequestStore::observe`: when `requests` lists this request, take its stage
    from `status` (up next when its act is `next_up` / current between songs); fall back to
    today's matching (including the stop/skip logic) only when kroak-time doesn't send it.
  - Phone (`src/static/list.html`): show the queued song when it differs from the request's
    ("In the queue — Young Hearts Run Free"), and new stages for `deleted` and `dismissed`
    ("Not this one"). Neither counts toward the per-phone limit or the duplicate check.
  - TUI: the same stages in the host list.
  Workaround meanwhile: a host reply from the TUI.

- [x] **Read kroak-time-pro's catalogue (L9).** **Done (2026-12-14)**: `[requests] catalog_path`
  accepts a URL (`http://127.0.0.1:8765/api/catalog`). The poll loop reads `catalog_serial` from
  `/api/state` and calls `CatalogStore::follow`. That fetches with `If-None-Match` whenever the
  serial differs from the last one fetched with (a lower one too). A `200` goes through
  `normalize` / `serve` / `catalog-cache.json`. A `304` keeps the list. A `503` or a failure
  keeps the last good list and retries after 15 s. Serial `0` or none fetches nothing. **Left:**
  try it live against kroak-time-pro's full library (about 2 MB of JSON for 40k songs).

- [x] **Emoticons in singer names, with kroak-time-pro (its Q8).** **Done (2026-12-24,
  `feature/reject-nameless-requests`, `c53086b`)**: kroak-time-pro turns emoticons in a requested
  name into emoji (`<3` ♥, `:D` 😀); the ticker refuses a name with no letter or digit besides
  emoticons, on the singer page and in `POST /api/request` (`src/singer_name.rs`). **Tested** by
  the owner in both the app and the ticker (2026-12-24).

- [ ] **Let the host reject or remove a request in the ticker.** Today the host can only reply with
  a message (`set_message`). Rejections and deletions made in kroak-time-pro will arrive through
  the item above; this is for the ticker's own TUI (e.g. before kroak-time-pro takes a request, or
  without kroak-time-pro). Wanted:
  - **Reject:** the singer sees "Not this one" (with the reply, if any) instead of "With the host".
    It stops counting toward the per-phone limit, and the song can be asked for again without
    being refused as a duplicate. Works whether or not kroak-time has already taken it.
  - **Delete:** take it off the host's list entirely (a mistake, a test, spam). Decide whether the
    phone shows it as removed or it just disappears.
  - If kroak-time hasn't taken it yet, it must also come off what kroak-time collects (the
    contract's `requests` list), like a singer's cancel before it's taken.
  - TUI keys for both; share the phone stages with the item above.

- [ ] **Serve the "Now Singing" chiron from the ticker, so OBS can load it by URL.** The chiron
  lives outside this repo (`~/Projects/obs-ticker/now-singing.html`, with `now-singing.json` and
  `karaoke-common.json` beside it) and polls this ticker's `/api/state`. OBS loads it as a local
  file. Since OBS's browser moved to CEF 150 (seen live 2026-12-11), every poll is blocked:
  `Access to fetch at 'http://192.168.137.1:8080/api/state' from origin 'http://absolute' has been
  blocked by CORS policy: The request client is not a secure context and the resource is in
  more-private address space 'local'.` That's Chromium's Private/Local Network Access rule: a local
  file in OBS gets the non-secure origin `http://absolute`, which may not call a LAN address. CORS
  headers can't fix it; `CorsLayer::permissive()` is already on. `/scroll` is fine because it's
  same-origin.

  Workaround in use: on the OBS Mac, `python3 -m http.server 8787 --bind 127.0.0.1` in
  `~/Projects/obs-ticker`, with the OBS source set to `http://localhost:8787/now-singing.html`.
  (localhost counts as a secure context, and loopback → LAN is allowed.) It has to be running
  whenever OBS is.

  What to change:
  1. **Bring the page in** as `src/static/now-singing.html`, embedded with `include_str!` like
     `list.html` / `scroll.html` (`src/server.rs`), and serve it at `GET /now-singing`. OBS then
     uses `http://<ticker-ip>:8080/now-singing`, same-origin with `/api/state`.
  2. **Relative API URL.** Its default `apiUrl` is the hard-coded
     `http://192.168.137.1:8080/api/state`; when served from the ticker, use `/api/state` so it
     follows whatever IP/port the ticker has (and works through ngrok too).
  3. **Config.** It loads `./now-singing.json` (apiUrl, label, pollMs) and
     `./karaoke-common.json` (transition, colours, bar width, font size, timings) from beside
     itself, falling back to localStorage then built-in defaults. Served from the ticker those
     fetches would 404. Either move the settings into a `[now_singing]` section of
     `kroak-time-ticker.toml` and render them into the page like `render_scroll_html` does for
     `[scroll]`, or serve those two JSON files at those paths. The TOML route is consistent with
     `/scroll` and makes them editable in one place; current values are in the obs-ticker repo.
  4. **Keep the page's own behaviour:** shown only while `status == "ok"` and `is_playing`; hidden
     after 3 failed polls; "Name - Title" (just the name with no title); progress bar from
     `song_position_ms` / `song_duration_ms` / `playback_rate`, falling back to
     `current_singer.next_song_duration_ms`.
  5. **List it** with the other URLs in `print_startup_info` and the TUI status pane
     (`StartupInfo`: `local_…` / `lan_…` / ngrok), e.g. "Now Singing: http://<ip>:8080/now-singing".
  6. Once OBS points at it, retire the Mac's localhost server.

  `obs-ticker.html` (the scrolling message ticker) doesn't call the API, so it can stay a local
  file.
