/*
 * SVO Portal - Rust API Server (v1)
 *
 * This is part of the SVO Portal microservices stack:
 * - Frontend: React/Vite application served at / (separate service)
 * - Backend Services:
 *   - Rust API (v1) at /BASE_URL/api/v1/ (this service)
 * - Database: PostGres with connection pooling
 * - Cache: Redis for high-performance caching
 * - Reverse Proxy: Nginx handling routing and load balancing
 *
 * The nginx configuration proxies all requests from /api/v1/
 * to this Rust server running on port 8080 in the container, providing a unified API gateway.
 */

use actix_web::{web, App, HttpServer, middleware::Logger};
use actix_web::dev::Service as _;
use std::io;

use backend::apps;

mod cors;

#[tokio::main]
async fn main() -> io::Result<()> {
    // Logging: env_logger for stdout, plus a tee that forwards warn!/error!
    // records into telemetry. Set the logger first so the pipeline's own
    // startup line is visible; the SENDER is installed right after.
    apps::telemetry::logging::init();

    // Start the fire-and-forget telemetry pipeline (no-op unless
    // TELEMETRY_INGEST_URL is configured). Events POST to the shared ingest-api.
    apps::telemetry::init();

    let base_url = std::env::var("BASE_URL").unwrap_or_else(|_| "/".to_string());
    
    println!("🚀 High-Speed Async Rust API Server starting");
    println!("📡 Accessible via Nginx proxy at: {}api/v1/", base_url);
    println!("🔧 Part of the stack - handles high-performance async operations");

    // A vault per person (`tenancy`): the registry, and each tenant's database brought up to the
    // schema (`db_init`) and seeded. There is no database of the process's own.
    let tenants = match backend::tenancy::Tenants::start().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("❌ The tenants' registry: {e}");
            return Err(io::Error::new(io::ErrorKind::Other, "registry failed"));
        }
    };
    match tenants.active().await {
        Ok(rows) => {
            for row in &rows {
                if let Err(e) = tenants.prepare(row).await {
                    eprintln!("❌ {}'s database: {e}", row.id);
                    return Err(io::Error::new(io::ErrorKind::Other, format!("{} not prepared: {e}", row.id)));
                }
            }
            println!("✅ {} vault(s) ready", rows.len());
        }
        Err(e) => {
            eprintln!("❌ The tenants: {e}");
            return Err(io::Error::new(io::ErrorKind::Other, "registry failed"));
        }
    }
    // the permission that gives someone a vault, told to the admin
    apps::auth::frdcmp::register_catalogue().await;

    println!("⚡ Starting high-performance HTTP server...");

    // Auth rate limiter — shared across all workers / requests so the limits
    // apply to the whole process, not per-thread.
    let rate_limiter = apps::auth::rate_limit::RateLimiter::new();
    let tenants = web::Data::new(tenants);

    // CORS policy is read from the environment once (see cors.rs) and used to
    // build a fresh middleware per worker.
    let cors_config = cors::CorsConfig::from_env();
    cors_config.log();

    // Configure HTTP server for maximum async performance
    HttpServer::new(move || {
        App::new()
            .wrap(cors_config.build())
            .wrap(Logger::default())   // Add request logging
            // Telemetry access log: one `http` event per request (filtered).
            .wrap_fn(|req, srv| {
                let start = std::time::Instant::now();
                let method = req.method().as_str().to_string();
                let path = req.path().to_string();
                let skip = apps::telemetry::http_skip(&path, &method);
                let ip = apps::telemetry::req_ip(&req);
                let ua = req
                    .headers()
                    .get(actix_web::http::header::USER_AGENT)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let fut = srv.call(req);
                async move {
                    let res = fut.await?;
                    if !skip {
                        let dur = start.elapsed().as_millis() as u32;
                        apps::telemetry::log_http(
                            &method,
                            &path,
                            res.status().as_u16(),
                            dur,
                            &ip,
                            &ua,
                        );
                    }
                    Ok(res)
                }
            })
            .app_data(web::Data::new(rate_limiter.clone()))
            .app_data(tenants.clone())
            .configure(apps::health::routes::configure_routes)
            .configure(apps::auth::routes::configure_routes)
            .configure(apps::agents::routes::configure_routes)
            .configure(apps::api_keys::routes::configure_routes)
            .configure(apps::notes::routes::configure_routes)
            .configure(apps::calendar::routes::configure_routes)
            .configure(apps::tasks::routes::configure_routes)
            .configure(apps::buckets::routes::configure_routes)
            .configure(apps::agenda::routes::configure_routes)
            .configure(apps::cron::routes::configure_routes)
            .configure(apps::notifications::routes::configure_routes)
            .configure(apps::shares::routes::configure_routes)
            .configure(apps::storage::routes::configure_routes)
            .configure(apps::storage_shares::routes::configure_routes)
            .configure(apps::settings::routes::configure_routes)
            .configure(apps::email::routes::configure_routes)
            .configure(apps::recorder::routes::configure_routes)
            .configure(apps::lifelog::routes::configure_routes)
            .configure(apps::sprites::routes::configure_routes)
            .configure(apps::db_dump::routes::configure_routes)
            .configure(apps::image_gen::routes::configure_routes)
            .configure(apps::voice::routes::configure_routes)
            .configure(apps::mcp::routes::configure_routes)
            .configure(apps::widgets::routes::configure_routes)
            .configure(apps::telemetry::routes::configure_routes)
            .configure(apps::pigeon::routes::configure_routes)
            .configure(apps::pigeon_door::routes::configure_routes)
    })
    .workers(num_cpus::get() * 2)  // 2 workers per CPU core for high concurrency
    .backlog(2048)  // Increased backlog for handling burst traffic
    .max_connections(25000)  // High connection limit
    .max_connection_rate(1000)  // Connection rate limiting
    .keep_alive(std::time::Duration::from_secs(75))  // Optimized keep-alive
    .client_request_timeout(std::time::Duration::from_secs(30))
    .client_disconnect_timeout(std::time::Duration::from_millis(5000))  // 5 seconds
    .bind("0.0.0.0:8080")?
    .run()
    .await
}
