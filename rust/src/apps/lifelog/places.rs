//! Where a lifelog photo was taken: the phone's EXIF gives the coordinates, and OpenStreetMap's
//! Nominatim turns them into a readable place (free, no key: one request a second at most, with
//! our User-Agent and the result cached on the photos).

use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::db::db::DbPool;

/// Nominatim asks for a User-Agent that names the app and where it runs: the site's own address
/// (`SITE_URL`) is added at start, so no instance is named in the code.
fn user_agent() -> String {
    match std::env::var("SITE_URL").ok().filter(|u| !u.trim().is_empty()) {
        Some(site) => format!("PiumaVault/1.0 (+{})", site.trim()),
        None => "PiumaVault/1.0".to_string(),
    }
}
const REVERSE: &str = "https://nominatim.openstreetmap.org/reverse";
/// How close (in degrees: about 100 m) another photo with a known place counts as the same place.
const CACHE_DEGREES: f64 = 0.001;
const PLACE_CHARS: usize = 200;
const PER_SWEEP: i64 = 20;

/// The last request to Nominatim; held while one runs, and at least a second apart.
static NOMINATIM: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(user_agent())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn push_part(parts: &mut Vec<String>, value: Option<&str>) {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else { return };
    if !parts.iter().any(|p| p.eq_ignore_ascii_case(value)) {
        parts.push(value.to_string());
    }
}

/// A place made short from Nominatim's `address`, else its `display_name`; none when it has neither.
fn place_from(body: &Value) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(address) = body.get("address") {
        let pick = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| address.get(*key).and_then(|v| v.as_str()).map(str::trim))
                .filter(|v| !v.is_empty())
        };
        push_part(
            &mut parts,
            pick(&["road", "pedestrian", "neighbourhood", "suburb", "quarter", "hamlet", "village", "town"]),
        );
        push_part(&mut parts, pick(&["city", "town", "village", "municipality", "county", "state"]));
        push_part(&mut parts, pick(&["country"]));
    }
    if parts.is_empty() {
        push_part(&mut parts, body.get("display_name").and_then(|v| v.as_str()));
    }
    let place: String = parts.join(", ").chars().take(PLACE_CHARS).collect();
    (!place.is_empty()).then_some(place)
}

async fn cached_place(pool: &DbPool, user_id: &str, lat: f64, lon: f64) -> Option<String> {
    sqlx::query_scalar(
        "SELECT place FROM db_lifelog_photos \
         WHERE user_id = $1 AND place IS NOT NULL AND place <> '' \
           AND lat IS NOT NULL AND lon IS NOT NULL \
           AND ABS(lat - $2) < $3 AND ABS(lon - $4) < $3 \
         ORDER BY taken_at DESC LIMIT 1",
    )
    .bind(user_id)
    .bind(lat)
    .bind(CACHE_DEGREES)
    .bind(lon)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

async fn lookup(lat: f64, lon: f64) -> Result<Option<String>, String> {
    let lat_s = lat.to_string();
    let lon_s = lon.to_string();
    let res = http()
        .get(REVERSE)
        .query(&[
            ("format", "jsonv2"),
            ("lat", lat_s.as_str()),
            ("lon", lon_s.as_str()),
            ("zoom", "16"),
            ("addressdetails", "1"),
            ("accept-language", "en"),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status()));
    }
    let body: Value = res.json().await.map_err(|e| e.to_string())?;
    Ok(place_from(&body))
}

async fn store(pool: &DbPool, id: Uuid, place: &str) {
    if let Err(e) = sqlx::query("UPDATE db_lifelog_photos SET place = $2 WHERE id = $1")
        .bind(id)
        .bind(place)
        .execute(pool)
        .await
    {
        log::warn!("[lifelog] photo {id}: saving its place: {e}");
    }
}

/// Resolves one photo's coordinates to a place and keeps it on the row. A photo near one already
/// resolved reuses that place; otherwise Nominatim is asked, one request a second at most.
pub async fn resolve_and_store(pool: &DbPool, user_id: &str, id: Uuid, lat: f64, lon: f64) -> Option<String> {
    let mut last = NOMINATIM.lock().await;
    if let Some(place) = cached_place(pool, user_id, lat, lon).await {
        store(pool, id, &place).await;
        return Some(place);
    }
    if let Some(t) = *last {
        let wait = Duration::from_secs(1).saturating_sub(t.elapsed());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
    let place = match lookup(lat, lon).await {
        Ok(place) => place,
        Err(e) => {
            log::warn!("[lifelog] photo {id}: Nominatim: {e}");
            *last = Some(Instant::now());
            return None;
        }
    };
    *last = Some(Instant::now());
    if let Some(place) = &place {
        store(pool, id, place).await;
    }
    place
}

/// Resolves the places of the photos that have coordinates but no place yet (the backfill, and
/// any photo whose lookup failed). Returns how many were resolved.
pub async fn fill_missing(pool: &DbPool) -> usize {
    let rows: Vec<(Uuid, String, f64, f64)> = match sqlx::query_as(
        "SELECT id, user_id, lat, lon FROM db_lifelog_photos \
         WHERE place IS NULL AND lat IS NOT NULL AND lon IS NOT NULL \
         ORDER BY taken_at DESC LIMIT $1",
    )
    .bind(PER_SWEEP)
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            log::error!("[lifelog] places: listing the photos: {e}");
            return 0;
        }
    };
    let mut resolved = 0;
    for (id, user_id, lat, lon) in rows {
        if resolve_and_store(pool, &user_id, id, lat, lon).await.is_some() {
            resolved += 1;
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::place_from;
    use serde_json::json;

    #[test]
    fn a_place_is_short_and_from_the_address() {
        let place = place_from(&json!({
            "display_name": "Example Street, Old Town, Example City, 00000, Exampleland",
            "address": {
                "road": "Example Street",
                "suburb": "Old Town",
                "city": "Example City",
                "country": "Exampleland"
            }
        }));
        assert_eq!(place.as_deref(), Some("Example Street, Example City, Exampleland"));
    }

    #[test]
    fn repeated_parts_are_kept_once_and_display_name_is_the_fallback() {
        let same = place_from(&json!({
            "address": { "village": "Somewhere", "town": "Somewhere", "country": "Nowhere" }
        }));
        assert_eq!(same.as_deref(), Some("Somewhere, Nowhere"));
        let fallback = place_from(&json!({ "display_name": "A road, A city, A country" }));
        assert_eq!(fallback.as_deref(), Some("A road, A city, A country"));
        assert_eq!(place_from(&json!({})), None);
    }
}
