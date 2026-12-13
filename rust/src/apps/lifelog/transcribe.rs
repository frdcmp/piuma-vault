//! The lifelog's transcripts: each clip's audio sent to a speech-to-text model on an
//! OpenAI-style AI gateway's GPU jobs (`AI_URL`, `AI_KEY`: `POST /uploads` gives a link to put
//! the file, `POST /jobs` runs the model on it, `GET /jobs/{id}` its state and its files), then
//! a second model for who speaks when, and both kept on the clip's row as JSON (`transcript`).
//!
//! Run by the cron-worker (`sweep`), a few clips at a time, oldest first, only in the hours
//! `LIFELOG_TRANSCRIBE_UTC_HOURS` names (`18-23`: from 18:00 to 23:00 UTC; unset: any time), so
//! the shared GPU is used when nobody else needs it. Off while `AI_URL` or `AI_KEY` isn't set.
//!
//! A clip's `transcript_status`: `waiting` (not yet), `done`, `no_speech` (only noise: no
//! segments) or `failed` (the model's job failed: `transcript_error`, not tried again). When the
//! gateway itself can't be reached, the clip stays `waiting` and the sweep stops till the next.
//! The audio of a `done` or `no_speech` clip is deleted from S3 once the clip is older than
//! `LIFELOG_AUDIO_KEEP_DAYS` (10 by default: time to redo a wrong transcript), by `prune_audio`;
//! `audio_deleted_at` says when. A `failed` or `waiting` clip keeps its audio.
//!
//! `transcript`, version 1:
//!
//! ```json
//! { "v": 1, "model": "gpu/speech-to-text", "whisper": "large-v3", "language": "it",
//!   "language_probability": 0.98, "text": "…", "speakers": 2, "speakers_model": "gpu/diarisation",
//!   "segments": [{ "start_ms": 1200, "end_ms": 4800, "speaker": "S1", "text": "…" }] }
//! ```
//!
//! Speakers are `S1`, `S2`… in the order they first speak in that clip (the same voice in two
//! clips may get two labels); `speaker` is null when the second model is off, the clip is
//! shorter than `LIFELOG_SPEAKERS_MIN_SECS` (60 by default: a few seconds are one voice, and the
//! second model would only load the GPU), or it found nobody there. A new field may be added to version 1; a change to what one means is version 2.

use std::time::Duration;

use chrono::{Timelike, Utc};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::apps::storage::handlers::s3_client;
use crate::db::db::DbPool;

/// The transcript's format, `v` in it.
pub const FORMAT: i64 = 1;
/// Clips transcribed per sweep at most (the cron-worker sweeps every few minutes).
const PER_SWEEP: i64 = 20;
/// How long a job may take before the clip is left for the next sweep.
const JOB_SECS: u64 = 15 * 60;
/// What `POST /jobs?wait=` holds the request for, in seconds, before polling.
const WAIT_SECS: u64 = 60;
const POLL_SECS: u64 = 5;
/// The most of a failure kept.
const ERROR_CHARS: usize = 500;
/// Clips shorter than this get no speakers, unless `LIFELOG_SPEAKERS_MIN_SECS` says otherwise.
const SPEAKERS_MIN_SECS: i32 = 60;

struct Gateway {
    base: String,
    key: String,
    model: String,
    whisper: String,
    speakers: Option<String>,
    /// The shortest clip, in ms, the speakers' model is run on.
    speakers_min_ms: i32,
    http: reqwest::Client,
}

/// Why a clip wasn't transcribed: the job failed (kept on the clip, not tried again), or the
/// gateway, the bucket or the network failed (the clip waits for the next sweep).
enum Failure {
    Job(String),
    Gateway(String),
}

impl Gateway {
    fn from_env() -> Option<Gateway> {
        let var = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let base = var("AI_URL")?.trim_end_matches('/').to_string();
        let key = var("AI_KEY")?;
        let speakers = match var("LIFELOG_SPEAKERS_MODEL") {
            Some(m) if m == "off" => None,
            Some(m) => Some(m),
            None => Some("gpu/diarisation".to_string()),
        };
        Some(Gateway {
            base,
            key,
            model: var("LIFELOG_TRANSCRIBE_MODEL").unwrap_or_else(|| "gpu/speech-to-text".into()),
            whisper: var("LIFELOG_WHISPER_SIZE").unwrap_or_else(|| "large-v3".into()),
            speakers,
            speakers_min_ms: var("LIFELOG_SPEAKERS_MIN_SECS").and_then(|v| v.parse::<i32>().ok()).unwrap_or(SPEAKERS_MIN_SECS) * 1000,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(WAIT_SECS + 60))
                .pool_idle_timeout(Duration::from_secs(30))
                .build()
                .ok()?,
        })
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value, Failure> {
        let res = req.bearer_auth(&self.key).send().await.map_err(|e| Failure::Gateway(e.to_string()))?;
        let status = res.status();
        let body = res.text().await.map_err(|e| Failure::Gateway(e.to_string()))?;
        if !status.is_success() {
            return Err(Failure::Gateway(format!("HTTP {status}: {}", clip_chars(&body, 200))));
        }
        serde_json::from_str(&body).map_err(|e| Failure::Gateway(format!("not JSON: {e}")))
    }

    /// One job: the audio uploaded for `model`, queued with `input`, waited for; its result and
    /// its files (name → link).
    async fn run(&self, model: &str, input: Value, audio: &[u8], name: &str, mime: &str, reference: &str) -> Result<(Value, Value), Failure> {
        let up = self
            .send(self.http.post(format!("{}/uploads", self.base)).json(&json!({ "model": model, "filename": name, "content_type": mime })))
            .await?;
        let (Some(url), Some(key)) = (up["url"].as_str(), up["key"].as_str()) else {
            return Err(Failure::Gateway("an upload without its link".into()));
        };
        let mut put = self.http.put(url).body(audio.to_vec());
        for (k, v) in up["headers"].as_object().into_iter().flatten() {
            if let Some(v) = v.as_str() {
                put = put.header(k.as_str(), v);
            }
        }
        let res = put.send().await.map_err(|e| Failure::Gateway(format!("the upload: {e}")))?;
        if !res.status().is_success() {
            return Err(Failure::Gateway(format!("the upload: HTTP {}", res.status())));
        }
        let mut job = self
            .send(self.http.post(format!("{}/jobs?wait={WAIT_SECS}", self.base)).json(&json!({
                "model": model,
                "input": input,
                "files": { "audio": { "key": key } },
                "client_ref": reference,
            })))
            .await?;
        let id = job["id"].as_str().map(str::to_string).ok_or_else(|| Failure::Gateway("a job without its id".into()))?;
        let until = std::time::Instant::now() + Duration::from_secs(JOB_SECS);
        loop {
            match job["state"].as_str().unwrap_or_default() {
                "done" => break,
                "failed" | "cancelled" => {
                    return Err(Failure::Job(job["error"].as_str().unwrap_or("the job failed").to_string()));
                }
                _ if std::time::Instant::now() > until => {
                    return Err(Failure::Gateway(format!("job {id} still running after {JOB_SECS} s")));
                }
                _ => {
                    tokio::time::sleep(Duration::from_secs(POLL_SECS)).await;
                    job = self.send(self.http.get(format!("{}/jobs/{id}", self.base))).await?;
                }
            }
        }
        let mut files = serde_json::Map::new();
        for o in job["outputs"].as_array().into_iter().flatten() {
            if let (Some(n), Some(u)) = (o["name"].as_str(), o["url"].as_str()) {
                files.insert(n.to_string(), json!(u));
            }
        }
        Ok((job["result"].clone(), Value::Object(files)))
    }

    /// A job's JSON file, by its link.
    async fn file(&self, files: &Value, name: &str) -> Result<Value, Failure> {
        let url = files[name].as_str().ok_or_else(|| Failure::Job(format!("the job gave no {name}")))?;
        // Once more on a dropped connection (an idle one the bucket had closed).
        let res = match self.http.get(url).send().await {
            Ok(r) => r,
            Err(_) => self.http.get(url).send().await.map_err(|e| Failure::Gateway(format!("{name}: {e}")))?,
        };
        if !res.status().is_success() {
            return Err(Failure::Gateway(format!("{name}: HTTP {}", res.status())));
        }
        res.json().await.map_err(|e| Failure::Job(format!("{name}: {e}")))
    }
}

fn clip_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Whether now is inside `LIFELOG_TRANSCRIBE_UTC_HOURS` (`from-to`, UTC hours, `to` not
/// included, wrapping past midnight; unset or unreadable: always).
fn in_hours() -> bool {
    let Ok(v) = std::env::var("LIFELOG_TRANSCRIBE_UTC_HOURS") else { return true };
    let Some((a, b)) = v.trim().split_once('-') else { return true };
    let (Ok(a), Ok(b)) = (a.trim().parse::<u32>(), b.trim().parse::<u32>()) else { return true };
    let h = Utc::now().hour();
    if a <= b {
        (a..b).contains(&h)
    } else {
        h >= a || h < b
    }
}

/// Each segment's speaker: the one whose boxes overlap it most, labelled S1, S2… in the order
/// they first speak.
fn speakers_of(segments: &[Value], boxes: &[Value]) -> (Vec<Option<String>>, usize) {
    let mut labels: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(segments.len());
    for seg in segments {
        let (s0, s1) = (seg["start"].as_f64().unwrap_or(0.0), seg["end"].as_f64().unwrap_or(0.0));
        let mut best: Option<(&str, f64)> = None;
        for b in boxes {
            let Some(who) = b["speaker"].as_str() else { continue };
            let (b0, b1) = (b["start"].as_f64().unwrap_or(0.0), b["end"].as_f64().unwrap_or(0.0));
            let overlap = s1.min(b1) - s0.max(b0);
            if overlap > 0.0 && best.is_none_or(|(_, o)| overlap > o) {
                best = Some((who, overlap));
            }
        }
        out.push(best.map(|(who, _)| {
            let i = labels.iter().position(|l| l == who).unwrap_or_else(|| {
                labels.push(who.to_string());
                labels.len() - 1
            });
            format!("S{}", i + 1)
        }));
    }
    (out, labels.len())
}

/// One clip: its transcript, or None when it held no speech.
async fn transcribe(gw: &Gateway, id: Uuid, audio: &[u8], mime: &str, name: &str, duration_ms: i32) -> Result<Option<Value>, Failure> {
    let reference = format!("lifelog:{id}");
    let (result, files) = gw
        .run(&gw.model, json!({ "model": gw.whisper }), audio, name, mime, &reference)
        .await?;
    if result["segments"].as_i64().unwrap_or(0) == 0 {
        return Ok(None);
    }
    let heard = gw.file(&files, "transcript.json").await?;
    let segments = heard["segments"].as_array().cloned().unwrap_or_default();
    if segments.is_empty() {
        return Ok(None);
    }
    // Who speaks: a failure here keeps the words, without speakers.
    let mut boxes: Vec<Value> = Vec::new();
    let mut speakers_model = Value::Null;
    if let Some(model) = gw.speakers.as_ref().filter(|_| duration_ms >= gw.speakers_min_ms) {
        match gw.run(model, json!({ "method": "auto" }), audio, name, mime, &format!("{reference}:speakers")).await {
            Ok((_, files)) => match gw.file(&files, "boxes.json").await {
                Ok(b) => {
                    boxes = b["boxes"].as_array().or(b.as_array()).cloned().unwrap_or_default();
                    speakers_model = json!(model);
                }
                Err(Failure::Job(e) | Failure::Gateway(e)) => log::warn!("[lifelog] {id}: speakers: {e}"),
            },
            Err(Failure::Job(e) | Failure::Gateway(e)) => log::warn!("[lifelog] {id}: speakers: {e}"),
        }
    }
    let (who, speakers) = speakers_of(&segments, &boxes);
    let segments: Vec<Value> = segments
        .iter()
        .zip(who)
        .map(|(s, w)| {
            json!({
                "start_ms": (s["start"].as_f64().unwrap_or(0.0) * 1000.0).round() as i64,
                "end_ms": (s["end"].as_f64().unwrap_or(0.0) * 1000.0).round() as i64,
                "speaker": w,
                "text": s["text"].as_str().unwrap_or_default().trim(),
            })
        })
        .collect();
    let text = segments.iter().filter_map(|s| s["text"].as_str()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
    Ok(Some(json!({
        "v": FORMAT,
        "model": gw.model,
        "whisper": heard["model"].as_str().unwrap_or(&gw.whisper),
        "language": heard["language"],
        "language_probability": heard["language_probability"],
        "text": text,
        "speakers": speakers,
        "speakers_model": speakers_model,
        "segments": segments,
    })))
}

/// Deletes the audio of the clips whose transcript is in (words, or only noise) and that are
/// older than `LIFELOG_AUDIO_KEEP_DAYS` (10 by default); the clip's row and its text stay.
/// Run hourly by the cron-worker; a failed or waiting clip keeps its audio.
pub async fn prune_audio(pool: &DbPool) -> usize {
    let days: i64 = std::env::var("LIFELOG_AUDIO_KEEP_DAYS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|d| *d >= 1)
        .unwrap_or(10);
    let rows: Vec<(Uuid, String)> = match sqlx::query_as(
        "SELECT id, storage_key FROM db_lifelog_clips WHERE transcript_status IN ('done', 'no_speech') \
         AND audio_deleted_at IS NULL AND started_at < NOW() - make_interval(days => $1::int) \
         ORDER BY started_at LIMIT 200",
    )
    .bind(days as i32)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            log::error!("[lifelog] audio retention: listing the old clips: {e}");
            return 0;
        }
    };
    if rows.is_empty() {
        return 0;
    }
    let (s3, bucket) = match s3_client(pool).await {
        Ok(v) => v,
        Err(e) => {
            log::error!("[lifelog] audio retention: the bucket: {e}");
            return 0;
        }
    };
    let mut deleted = 0;
    for (id, key) in rows {
        if let Err(e) = s3.delete_object().bucket(&bucket).key(&key).send().await {
            log::warn!("[lifelog] {id}: deleting its audio: {e}");
            continue;
        }
        match sqlx::query("UPDATE db_lifelog_clips SET audio_deleted_at = NOW() WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
        {
            Ok(_) => deleted += 1,
            Err(e) => log::error!("[lifelog] {id}: marking its audio deleted: {e}"),
        }
    }
    deleted
}

/// The cron-worker's turn: the oldest waiting clips, one after another. Returns how many were
/// settled (done, no speech or failed).
pub async fn sweep(pool: &DbPool) -> usize {
    let Some(gw) = Gateway::from_env() else { return 0 };
    if !in_hours() {
        return 0;
    }
    let rows: Vec<(Uuid, String, String, i32)> = match sqlx::query_as(
        "SELECT id, storage_key, mime, duration_ms FROM db_lifelog_clips WHERE transcript_status = 'waiting' \
         ORDER BY started_at LIMIT $1",
    )
    .bind(PER_SWEEP)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(e) => {
            log::error!("[lifelog] transcripts: listing the waiting clips: {e}");
            return 0;
        }
    };
    if rows.is_empty() {
        return 0;
    }
    let (s3, bucket) = match s3_client(pool).await {
        Ok(v) => v,
        Err(e) => {
            log::error!("[lifelog] transcripts: the bucket: {e}");
            return 0;
        }
    };
    let mut settled = 0;
    for (id, key, mime, duration_ms) in rows {
        let audio = match s3.get_object().bucket(&bucket).key(&key).send().await {
            Ok(o) => match o.body.collect().await {
                Ok(b) => b.into_bytes().to_vec(),
                Err(e) => {
                    log::warn!("[lifelog] {id}: reading its audio: {e}");
                    break;
                }
            },
            Err(e) => {
                log::warn!("[lifelog] {id}: its audio: {e}");
                break;
            }
        };
        let name = key.rsplit('/').next().unwrap_or("clip").to_string();
        let started = std::time::Instant::now();
        let (status, transcript, error) = match transcribe(&gw, id, &audio, &mime, &name, duration_ms).await {
            Ok(Some(t)) => ("done", Some(t), None),
            Ok(None) => ("no_speech", None, None),
            Err(Failure::Job(e)) => ("failed", None, Some(clip_chars(&e, ERROR_CHARS))),
            Err(Failure::Gateway(e)) => {
                log::warn!("[lifelog] {id}: the gateway: {e} (waits for the next sweep)");
                break;
            }
        };
        log::info!("[lifelog] {id}: {status} in {:.1} s", started.elapsed().as_secs_f64());
        if let Err(e) = sqlx::query(
            "UPDATE db_lifelog_clips SET transcript_status = $2, transcript = $3, transcript_error = $4, \
             transcribed_at = NOW() WHERE id = $1",
        )
        .bind(id)
        .bind(status)
        .bind(transcript)
        .bind(error)
        .execute(pool)
        .await
        {
            log::error!("[lifelog] {id}: saving its transcript: {e}");
            break;
        }
        settled += 1;
    }
    settled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speakers_by_overlap_in_order_of_first_speech() {
        let segs = vec![
            json!({"start": 0.0, "end": 2.0}),
            json!({"start": 2.0, "end": 4.0}),
            json!({"start": 4.0, "end": 5.0}),
            json!({"start": 9.0, "end": 10.0}),
        ];
        let boxes = vec![
            json!({"start": 0.0, "end": 2.1, "speaker": "SPEAKER_01"}),
            json!({"start": 2.1, "end": 4.5, "speaker": "SPEAKER_00"}),
            json!({"start": 4.5, "end": 6.0, "speaker": "SPEAKER_01"}),
        ];
        let (who, n) = speakers_of(&segs, &boxes);
        assert_eq!(who, vec![Some("S1".into()), Some("S2".into()), Some("S2".into()), None]);
        assert_eq!(n, 2);
    }
}
