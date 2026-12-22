use actix_web::web;

use super::handlers::ask;

pub fn configure_routes(cfg: &mut web::ServiceConfig) {
    cfg.route("/internal/pigeon/{op}", web::post().to(ask));
}
