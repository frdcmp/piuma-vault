use actix_web::web;
use super::{frdcmp, handlers};

pub fn configure_routes(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/auth")
            // Signing in is frdcmp's: its session cookie for the vault's tokens.
            .route("/frdcmp", web::get().to(frdcmp::login))
            .route("/frdcmp/session", web::post().to(frdcmp::session))
            // the phone app: the system browser, then a one-time code for the tokens
            .route("/frdcmp/app", web::get().to(frdcmp::app))
            .route("/frdcmp/app/token", web::post().to(frdcmp::app_token))
            .route("/refresh", web::post().to(handlers::refresh_token))
            .route("/me", web::get().to(handlers::get_me))
            .route("/profile", web::put().to(handlers::update_profile))
    );
}
