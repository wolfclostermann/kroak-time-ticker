use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Singer {
    pub name: String,
    pub next_song_artist: Option<String>,
    pub next_song_title: Option<String>,
    /// Catalog length of that song in ms, at normal speed; `null` when
    /// unknown or from an older kroak-time.
    #[serde(default)]
    pub next_song_duration_ms: Option<u64>,
    pub is_current: bool,
    /// Estimated seconds from now until this singer next starts singing (0 =
    /// on stage now). `null`/absent when kroak-time has rotation timing off,
    /// the singer was skipped as empty, or an older kroak-time doesn't send
    /// the field yet. `#[serde(default)]` keeps this ticker working against
    /// that older kroak-time.
    #[serde(default)]
    pub sings_in_secs: Option<i64>,
    /// The same estimate as a Unix timestamp (seconds), for clock-time display.
    #[serde(default)]
    pub sings_at: Option<i64>,
    /// kroak-time-pro: this act won't finish its next song before the night's
    /// end time. `false` with no end time set, and absent from kroak-time,
    /// which doesn't send it. See `hide_past_end_*` in `[ticker]`.
    #[serde(default)]
    pub past_end_time: bool,
    /// kroak-time-pro: the number the host's Queue shows for this act. `null`
    /// for the act singing when the next one is number 1 ("chaos mode"), and
    /// for held acts; absent from kroak-time, and then we count for ourselves.
    #[serde(default)]
    pub number: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct KaraokeState {
    pub current_singer: Option<Singer>,
    pub next_up: Option<Singer>,
    pub rotation: Vec<Singer>,
    /// Acts on hold (kroak-time-pro's held acts; kroak-time's Waiting list),
    /// in hold order. They are not in `rotation`. `#[serde(default)]` for an
    /// older kroak-time that doesn't send it.
    #[serde(default)]
    pub waiting: Vec<Singer>,
    pub singer_count: usize,
    pub is_playing: bool,
    pub status: String,
    /// Raw estimated seconds for the full rotation to complete, as reported by
    /// kroak-time. `#[serde(default)]` so this ticker keeps working against an
    /// older kroak-time that doesn't send the field yet.
    #[serde(default)]
    pub queue_duration_secs: i64,
    /// Playback position of the song on stage, in ms of song time; `null`
    /// while idle, for the first moment of a song, or from an older
    /// kroak-time that doesn't send it.
    #[serde(default)]
    pub song_position_ms: Option<u64>,
    /// Length of the song on stage, in ms of song time; present or `null`
    /// together with `song_position_ms`.
    #[serde(default)]
    pub song_duration_ms: Option<u64>,
    /// Tempo of the song on stage (1.0 = normal): song time runs this many
    /// times faster than real time. `null` while idle or from an older
    /// kroak-time, which the dashboard reads as 1.0.
    #[serde(default)]
    pub playback_rate: Option<f64>,
    /// kroak-time-pro: what became of each song request, by the request
    /// source's own id (Q6). Empty from kroak-time and older kroak-time-pro
    /// builds, which don't send it; the ticker then matches by name and title.
    /// Read by the request store only, so not passed on in `/api/state`.
    #[serde(default, skip_serializing)]
    pub requests: Vec<RequestStatus>,
    /// kroak-time-pro: moves whenever its `/api/catalog` changes (L9); `0`
    /// before its library's first list, absent from kroak-time. Read only by
    /// the poll loop, so not passed on.
    #[serde(default, skip_serializing)]
    pub catalog_serial: Option<u64>,
}

/// One entry of kroak-time-pro's `requests` array (its docs/API.md).
#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct RequestStatus {
    /// The request source's `id` from its definition file; this ticker's
    /// built-in contract says `kroak-time-ticker`.
    pub source: String,
    pub request_id: i64,
    pub status: HostStatus,
    /// The act's public name, as in `rotation`. `null` while pending or
    /// dismissed.
    #[serde(default)]
    pub act: Option<String>,
    /// The song actually queued for it, with the library's names.
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// Only while queued, and only when it's the act's next song.
    #[serde(default)]
    pub sings_in_secs: Option<i64>,
    /// What the phone shows beside it, as it is: the host's wording while the
    /// act is on hold, or while the song is still being found.
    #[serde(default)]
    pub message: Option<String>,
}

/// kroak-time-pro's `status` for a request.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostStatus {
    /// In its Requests pane, nothing done with it yet.
    Pending,
    /// A song added for it waits in an act's list (also a held act's, from
    /// builds that don't send `held`).
    Queued,
    /// The same, its act on hold.
    Held,
    /// Its song is loaded, playing or paused.
    OnStage,
    Sung,
    /// Its song was deleted unplayed (or its act left the rotation).
    Deleted,
    /// The host turned it down without adding a song.
    Dismissed,
    /// A status this build doesn't know: falls back to title matching.
    #[serde(other)]
    Unknown,
}

pub async fn fetch_state(upstream_url: &str) -> Result<KaraokeState> {
    let state = reqwest::get(upstream_url)
        .await?
        .json::<KaraokeState>()
        .await?;
    Ok(state)
}
