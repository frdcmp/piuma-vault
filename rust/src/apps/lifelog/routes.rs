use actix_web::web;

use super::handlers;

pub fn configure_routes(cfg: &mut web::ServiceConfig) {
    cfg.service(web::resource("/lifelog/days").route(web::get().to(handlers::days)))
        .service(web::resource("/lifelog/clips").route(web::get().to(handlers::clips)))
        .service(
            web::resource("/lifelog/events")
                .app_data(web::JsonConfig::default().limit(2 * 1024 * 1024))
                .route(web::post().to(handlers::events)),
        )
        .service(
            web::resource("/lifelog/clips/{id}/audio").route(web::get().to(handlers::audio_url)),
        )
        .service(
            web::resource("/lifelog/clips/{id}")
                .app_data(web::PayloadConfig::new(handlers::MAX_CLIP_BYTES))
                .route(web::put().to(handlers::put_clip))
                .route(web::delete().to(handlers::delete_clip)),
        );
}
