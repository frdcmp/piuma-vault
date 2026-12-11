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

use backend::{apps, db};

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

    // Create optimized database connection pool for high-speed async operations
    let pool = match db::db::create_pool().await {
        Ok(pool) => {
            println!("✅ Database connection pool established (max: 20, min: 5 connections)");
            pool
        }
        Err(e) => {
            eprintln!("❌ Failed to connect to database: {}", e);
            return Err(io::Error::new(io::ErrorKind::Other, "Database connection failed"));
        }
    };

    // Initialize database
    match db::db_init::init_db(&pool).await {
        Ok(result) => {
            println!("✅ Database initialized successfully");
            if !result.tables_created.is_empty() {
                println!("📋 Tables created: {}", result.tables_created.join(", "));
            }
            if !result.tables_skipped.is_empty() {
                println!("⏭️  Tables skipped (already exist): {}", result.tables_skipped.join(", "));
            }
        }
        Err(e) => {
            eprintln!("❌ Failed to initialize database: {}", e);
            return Err(io::Error::new(io::ErrorKind::Other, format!("DB init failed: {}", e)));
        }
    }

    // Seed the first agent (vault_agent / piuma) if not already configured.
    apps::agents::seed::seed_defaults(&pool).await;

    // Seed the built-in mascot sprites (only when the table is empty).
    apps::sprites::seed::seed_builtins(&pool).await;

    println!("⚡ Starting high-performance HTTP server...");

    // Auth rate limiter — shared across all workers / requests so the limits
    // apply to the whole process, not per-thread.
    let rate_limiter = apps::auth::rate_limit::RateLimiter::new();

    // Shared event buses for live cross-device sync (SSE). Any handler that
    // mutates a resource publishes here; connected clients re-fetch via the
    // regular auth-protected routes. Notes uses its own bus; tasks/calendar use
    // the generic `apps::realtime` bus.
    let notes_bus = apps::notes::events::NotesEventBus::new();
    let tasks_bus = apps::tasks::events::TasksEventBus::new();
    let calendar_bus = apps::calendar::events::CalendarEventBus::new();
    let cron_bus = apps::cron::events::CronEventBus::new();
    let sprites_bus = apps::sprites::events::SpritesEventBus::new();
    // In-flight and recent AI sprite generations (drafts, not data).
    let sprite_generations = apps::sprites::generate::GenerationStore::new();
    let notifications_bus = apps::notifications::events::NotificationsEventBus::new();
    // Control plane for in-flight chat turns: STOP (cancel) + INJECT (mailbox).
    let turn_control = apps::agents::control::TurnControl::new();
    // Live recording sessions: shared between the recorder WS relay and the
    // stop/status REST endpoints.
    let recorder_registry = apps::recorder::session::SessionRegistry::new();
    // The Inbox (Pigeon): its state, and the live updates from Postgres (the pigeon-worker
    // changes things too).
    let pigeon = web::Data::new(apps::pigeon::state::shared(&pool));
    let pigeon_bus = web::Data::new(apps::pigeon::events::Bus::start(pool.clone()));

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
            .app_data(web::Data::new(pool.clone()))
            .app_data(web::Data::new(rate_limiter.clone()))
            .app_data(web::Data::new(notes_bus.clone()))
            .app_data(web::Data::new(tasks_bus.clone()))
            .app_data(web::Data::new(calendar_bus.clone()))
            .app_data(web::Data::new(cron_bus.clone()))
            .app_data(web::Data::new(sprites_bus.clone()))
            .app_data(web::Data::new(sprite_generations.clone()))
            .app_data(web::Data::new(notifications_bus.clone()))
            .app_data(web::Data::new(turn_control.clone()))
            .app_data(web::Data::new(recorder_registry.clone()))
            .app_data(pigeon.clone())
            .app_data(pigeon_bus.clone())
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
