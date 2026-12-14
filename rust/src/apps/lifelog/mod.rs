//! The lifelog: the phone records all day and keeps only what it heard, leaving the silence
//! out, as clips of a few seconds to ten minutes; it also brings the audio files that appear in
//! the folders the user chose (the phone's call recordings). Each one is uploaded here
//! (`handlers::put_clip`), its audio stored in S3 under `lifelog/{user}/{day}/{id}.{ext}` and its
//! row in `db_lifelog_clips`, then read back by day. Photos too (`photos`): the ones from the
//! phone's folders, described by a model that sees images, and the Inbox's chats' (as Pigeon saw
//! them) when the user keeps them in. A photo's GPS becomes a place name through OpenStreetMap
//! (`places`). The phone's engine log goes on to clicklog (`events`).
//! Each clip is transcribed at night, by the cron-worker (`transcribe`), onto its own row.
//! Everything is searched together, by words, kind and dates (`search`).
//!
//! Reads need `recorder.read`, the rest `recorder.write` (`admin_access` passes both).

pub mod handlers;
pub mod models;
pub mod photos;
pub mod places;
pub mod retention;
pub mod routes;
pub mod search;
pub mod transcribe;
