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
}

pub async fn fetch_state(upstream_url: &str) -> Result<KaraokeState> {
    let state = reqwest::get(upstream_url)
        .await?
        .json::<KaraokeState>()
        .await?;
    Ok(state)
}
