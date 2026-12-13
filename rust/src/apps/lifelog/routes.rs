use actix_web::web;

use super::{handlers, photos, search};

pub fn configure_routes(cfg: &mut web::ServiceConfig) {
    cfg.service(web::resource("/lifelog/days").route(web::get().to(handlers::days)))
        .service(web::resource("/lifelog/search").route(web::get().to(search::search)))
        .service(web::resource("/lifelog/clips").route(web::get().to(handlers::clips)))
        .service(
            web::resource("/lifelog/events")
                .app_data(web::JsonConfig::default().limit(2 * 1024 * 1024))
                .route(web::post().to(handlers::events)),
        )
        .service(web::resource("/lifelog/photos").route(web::get().to(photos::photos)))
        .service(web::resource("/lifelog/chat-photos").route(web::get().to(photos::chat_photos)))
        .service(
            web::resource("/lifelog/settings")
                .route(web::get().to(photos::get_settings))
                .route(web::put().to(photos::put_settings)),
        )
        .service(
            web::resource("/lifelog/photos/{id}")
                .app_data(web::PayloadConfig::new(photos::MAX_PHOTO_BYTES))
                .route(web::put().to(photos::put_photo))
                .route(web::delete().to(photos::delete_photo)),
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
