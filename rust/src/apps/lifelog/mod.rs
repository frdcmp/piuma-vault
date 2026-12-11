//! The lifelog: the phone records all day and keeps only what it heard, leaving the silence
//! out, as clips of a few seconds to ten minutes. Each clip is uploaded here (`handlers::put_clip`),
//! its audio stored in S3 under `lifelog/{user}/{day}/{id}.m4a` and its row in `db_lifelog_clips`,
//! then read back by day. The clips are not transcribed yet.
//!
//! Reads need `recorder.read`, the rest `recorder.write` (`admin_access` passes both).

pub mod handlers;
pub mod models;
pub mod routes;
