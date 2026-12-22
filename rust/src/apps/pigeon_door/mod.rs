//! What Pigeon (its own app) may ask of someone's vault, as them: the notes they share, their notes
//! on the people they talk to, their tasks and calendar. `POST /internal/pigeon/{op}`, with
//! Pigeon's key (`PIGEON_KEY`; none set: closed) and whose vault it is (`user_id`, their admin
//! account). Between the two servers only: nginx keeps `/internal/` from the outside.
//!
//! Answers: 200 and what was asked; 404 with `no_vault` when they have none; 422 with `error` when
//! what was asked isn't there or isn't right.
//!
//! What may be told to others (`shared`) never holds a note in the trash or one of `/contacts`,
//! whatever Pigeon asks for.

pub mod handlers;
pub mod notes;
pub mod routes;
