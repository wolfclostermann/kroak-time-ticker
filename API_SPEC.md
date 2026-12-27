# kroak-time `/api/state` endpoint spec

kroak-time-ticker polls this endpoint every 1500 ms to drive its OBS overlays. Implement it in kroak-time as described below.

---

## What's new — request status by id and the catalogue (kroak-time-pro Q6, L9)

kroak-time-pro adds two top-level fields, both optional and read only by this ticker (they
aren't passed on in its own `/api/state`):

- `requests`: each song request's status by `request_id`. A phone follows the song the host
  actually queued (a swap, another copy) instead of matching titles, and learns when it was
  deleted or dismissed.
- `catalog_serial`: moves when kroak-time-pro's `GET /api/catalog` changes. Set
  `[requests] catalog_path = "http://127.0.0.1:8765/api/catalog"` and the request form searches
  kroak-time-pro's library, refetched only when the serial moves.

---

## What's new — held acts (kroak-time-pro hold-acts release)

The response gains `waiting`: the acts on hold, in hold order, each a Singer object with
`is_waiting: true`. Held acts are **not** in `rotation`, and `current_singer` / `next_up` pass
over them, except for a held act singing by hand (`current_singer`) or the one coming back next
(`next_up`, the only held act with a `sings_in_secs`). An older kroak-time that doesn't send
`waiting` is read as nobody held. This ticker lists held acts at the bottom of the dashboard (/)
unless `[ticker].show_held_on_dashboard = false`, and after the rotation on /scroll unless
`[ticker].omit_held_from_ticker = true`. A phone request whose singer is held shows as *On hold*.

---

## What's new — estimated singing times (rotation-timing release)

Every Singer object gains two fields, `sings_in_secs` and `sings_at` (see the Singer object
table below). Both are raw values — this ticker owns formatting (absolute clock time or a
relative "15m" / "1h20m" countdown) and whether to show them at all, per the
`[ticker.sing_time]` section of `kroak-time-ticker.toml`. Nothing else in the response shape
changed.

---

## Endpoint

```
GET /api/state
Content-Type: application/json
```

No authentication. No query parameters. Always returns JSON.

---

## Response shape

```json
{
  "current_singer": <Singer | null>,
  "next_up":        <Singer | null>,
  "rotation":       <Singer[]>,
  "waiting":        <Singer[]>,
  "singer_count":   <integer>,
  "is_playing":     <boolean>,
  "status":         <string>,
  "queue_duration_secs": <integer>,
  "song_position_ms": <integer | null>,
  "song_duration_ms": <integer | null>,
  "playback_rate":    <number | null>
}
```

### Top-level fields

| Field | Type | Description |
|-------|------|-------------|
| `current_singer` | Singer \| null | The singer who is currently up at the microphone (their turn in rotation). `null` when the rotation is empty. |
| `next_up` | Singer \| null | The singer immediately after `current_singer` in rotation order. If `current_singer` is last, wrap to the first singer. `null` when there is only one singer or the rotation is empty. |
| `rotation` | Singer[] | All singers in rotation order, starting from position 1. Always the full list — the ticker decides how many to display. |
| `waiting` | Singer[] | Optional. Acts on hold, in hold order; they are not in `rotation`. Empty or absent with nobody held. |
| `singer_count` | integer | A display hint passed through to the ticker unchanged. Set it to however many singers beyond NOW/NEXT you want shown in the overlay (default: 8). |
| `is_playing` | boolean | `true` when a song is actively being performed by `current_singer`. `false` between songs or when the rotation is idle. |
| `status` | string | Health string (see Status values below). |
| `queue_duration_secs` | integer | Raw estimated seconds for the full rotation to complete (sum of each singer's next queued song duration plus the gap between singers). This is deliberately unformatted — the ticker owns all display decisions (whether/when to show it, precise vs. rounded phrasing, legend text). See the `[ticker.queue_info]` section of `kroak-time-ticker.toml`. |
| `song_position_ms` | integer \| null | Optional. How far into the song on stage playback is, in milliseconds of *song time*. `null` (or absent, from an older kroak-time) while idle, and for the first moment of a song before the player reports a position. Up to about 1 s old; the dashboard counts forward locally between polls at `playback_rate`. Shown under the current singer when `[ticker].show_song_progress` is on. |
| `song_duration_ms` | integer \| null | Optional. Length of the song on stage, in milliseconds of song time. Present or `null` together with `song_position_ms`. |
| `requests` | object[] | Optional (kroak-time-pro only). What became of each song request, by the request source's own id: `source`, `request_id`, `status` (`pending` / `queued` / `held` / `on_stage` / `sung` / `deleted` / `dismissed`), `act`, `artist` / `title` (the song actually queued), `sings_in_secs` / `sings_at`, `message` (shown on the phone as it is while the request waits: its act is on hold, or its song isn't in the library yet). Spec: kroak-time-pro `docs/API.md`. The ticker reads the entries whose `source` is its contract's `id` and follows each phone request by them. It matches by singer name and `next_song_title` only for requests not listed (and against kroak-time, which doesn't send this). Not passed on in the ticker's own `/api/state`. |
| `catalog_serial` | integer | Optional (kroak-time-pro only). Moves whenever kroak-time-pro's `/api/catalog` changes; `0` before its first list. With `[requests] catalog_path` set to that URL, the ticker fetches the catalogue when this changes. Not passed on. |
| `playback_rate` | number \| null | Optional. Tempo of the song on stage: `1.0` = normal, `0.9` = 90 %, range `0.5`–`1.5`; can change mid-song. `null` while idle; absent from an older kroak-time, which the dashboard reads as `1.0`. Song time runs this many times faster than real time, so the dashboard's remaining time is `(song_duration_ms - song_position_ms) / playback_rate`. A rate with a `null` position means the song has just started: the dashboard shows 0:00 against `current_singer.next_song_duration_ms`. |

---

### Singer object

```json
{
  "name":             <string>,
  "next_song_artist": <string | null>,
  "next_song_title":  <string | null>,
  "next_song_duration_ms": <integer | null>,
  "is_current":       <boolean>,
  "sings_in_secs":    <integer | null>,
  "sings_at":         <integer | null>
}
```

| Field | Type | Description |
|-------|------|-------------|
| `name` | string | Display name of the singer. |
| `next_song_artist` | string \| null | Artist of the singer's next queued song, or `null` if their queue is empty. |
| `next_song_title` | string \| null | Title of the singer's next queued song, or `null` if their queue is empty. |
| `next_song_duration_ms` | integer \| null | Optional. Catalog length of that song in milliseconds, at normal speed. `null` with an empty queue, when the catalog doesn't know the length, or from an older kroak-time. |
| `is_current` | boolean | `true` only for the singer who matches `current_singer`. Set to `false` for all others, including `next_up`. |
| `is_waiting` | boolean | `true` for the entries in `waiting`. This ticker doesn't read it: it goes by which list a singer is in. |
| `sings_in_secs` | integer \| null | Estimated seconds from now until this singer next starts singing. `0` for the singer performing now (or, between songs, the singer at the top of the rotation). `null` when kroak-time has rotation timing switched off, when the singer was skipped as empty, or from an older kroak-time that doesn't send the field. |
| `sings_at` | integer \| null | The same estimate as a Unix timestamp (UTC epoch seconds): snapshot time + `sings_in_secs`. `null` whenever `sings_in_secs` is `null`. |
| `number` | integer \| null | Optional (kroak-time-pro only). The number the host's queue shows for this act; `/scroll` and `/` show it instead of counting. `null` for the act singing when the host counts from the next one, and for `waiting` entries; absent from kroak-time. |
| `past_end_time` | boolean | Optional (kroak-time-pro only). `true` when this act won't finish its next song before the night's end time. `false` or absent with no end time set. The ticker (/scroll) leaves these acts out of NEXT, THEN and ON HOLD (`[ticker].hide_past_end_from_ticker`, default on); the dashboard (/) does too with `[ticker].hide_past_end_on_dashboard` (default off). |

Both fields are raw values; this ticker owns formatting and display (see
`[ticker.sing_time]` in `kroak-time-ticker.toml`).

---

### Status values

| Value | Meaning |
|-------|---------|
| `"ok"` | Normal operation — rotation data is available. |
| `"not_ready"` | kroak-time has started but data is not yet available (e.g., still loading). |
| `"database_not_found"` | The underlying data source cannot be located. |

The ticker displays a "waiting" message for any status other than `"ok"`.

---

## Semantics

### `is_playing` vs `current_singer`

These are independent:

- `current_singer` is whoever is **up next / at the mic** — it changes when the host advances the rotation.
- `is_playing` reflects whether a song is **actively being performed** right now.

The ticker uses both together:

| `is_playing` | `current_singer` | Ticker shows |
|---|---|---|
| `true` | Alice | "NOW Alice · Song Title … NEXT Bob" |
| `false` | Alice | "NEXT Alice · Song Title …" (between songs) |
| `false` | null | Idle / no rotation |

### Rotation ordering

`rotation` must be sorted by position (slot order), not alphabetically. `current_singer` will typically be `rotation[0]` or wherever the host has set the current position. `next_up` is the singer immediately after `current_singer` in that ordered list.

### When the queue is empty

If a singer has no songs queued, set `next_song_artist` and `next_song_title` to `null`. The ticker will show the singer's name without a song title.

---

## Example responses

**Normal — song playing:**
```json
{
  "current_singer": {
    "name": "Alice",
    "next_song_artist": "The Beatles",
    "next_song_title": "Let It Be",
    "is_current": true,
    "sings_in_secs": 0,
    "sings_at": 1791230400
  },
  "next_up": {
    "name": "Bob",
    "next_song_artist": "Journey",
    "next_song_title": "Don't Stop Believin'",
    "is_current": false,
    "sings_in_secs": 185,
    "sings_at": 1791230585
  },
  "rotation": [
    { "name": "Alice", "next_song_artist": "The Beatles", "next_song_title": "Let It Be", "is_current": true, "sings_in_secs": 0, "sings_at": 1791230400 },
    { "name": "Bob",   "next_song_artist": "Journey",     "next_song_title": "Don't Stop Believin'", "is_current": false, "sings_in_secs": 185, "sings_at": 1791230585 },
    { "name": "Carol", "next_song_artist": null,           "next_song_title": null, "is_current": false, "sings_in_secs": 435, "sings_at": 1791230835 }
  ],
  "singer_count": 8,
  "is_playing": true,
  "status": "ok",
  "queue_duration_secs": 1980
}
```

**Between songs (rotation advanced, no song started yet):**
```json
{
  "current_singer": { "name": "Bob", "next_song_artist": "Journey", "next_song_title": "Don't Stop Believin'", "is_current": true, "sings_in_secs": 0, "sings_at": 1791230400 },
  "next_up":        { "name": "Carol", "next_song_artist": null, "next_song_title": null, "is_current": false, "sings_in_secs": 250, "sings_at": 1791230650 },
  "rotation": [ ... ],
  "singer_count": 8,
  "is_playing": false,
  "status": "ok",
  "queue_duration_secs": 1980
}
```

**Not ready:**
```json
{
  "current_singer": null,
  "next_up": null,
  "rotation": [],
  "singer_count": 8,
  "is_playing": false,
  "status": "not_ready",
  "queue_duration_secs": 0
}
```
