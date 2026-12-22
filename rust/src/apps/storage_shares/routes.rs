use actix_web::web;

use super::handlers;
use crate::tenancy::TenantFrom;

/// Folder shares' slugs in the registry.
pub const KIND: &str = "folder-share";

pub fn configure_routes(cfg: &mut web::ServiceConfig) {
    cfg
        // Admin (auth + storage.access)
        .service(
            web::resource("/admin/storage/shares")
                .route(web::post().to(handlers::create_share))
                .route(web::get().to(handlers::list_shares)),
        )
        .service(
            web::resource("/admin/storage/shares/{id}")
                .route(web::put().to(handlers::update_share))
                .route(web::delete().to(handlers::delete_share)),
        )
        .service(
            web::resource("/admin/storage/shares/{id}/renew")
                .route(web::post().to(handlers::renew_share)),
        )
        // Public (slug-based, no auth)
        .service(web::resource("/share/f/{slug}").app_data(TenantFrom::Share(KIND)).route(web::get().to(handlers::meta)))
        .service(web::resource("/share/f/{slug}/list").app_data(TenantFrom::Share(KIND)).route(web::get().to(handlers::list)))
        .service(
            web::resource("/share/f/{slug}/signed-url").app_data(TenantFrom::Share(KIND)).route(web::post().to(handlers::signed_url)),
        )
        .service(web::resource("/share/f/{slug}/zip").app_data(TenantFrom::Share(KIND)).route(web::post().to(handlers::zip)))
        .service(
            web::resource("/share/f/{slug}/upload").app_data(TenantFrom::Share(KIND))
                .route(web::post().to(handlers::presign_upload)),
        )
        .service(
            web::resource("/share/f/{slug}/object").app_data(TenantFrom::Share(KIND))
                .route(web::delete().to(handlers::delete_object)),
        )
        .service(
            web::resource("/share/f/{slug}/folder").app_data(TenantFrom::Share(KIND))
                .route(web::post().to(handlers::create_folder))
                .route(web::delete().to(handlers::delete_folder)),
        )
        .service(web::resource("/share/f/{slug}/move").app_data(TenantFrom::Share(KIND)).route(web::post().to(handlers::move_item)));
}
