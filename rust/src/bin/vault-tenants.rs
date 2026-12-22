//! The vaults (`tenancy`), from the command line: what the registry holds, and the steps that
//! aren't anyone's sign-in (a vault made by hand, an API key for a script, the end of one).
//!
//!   vault-tenants list
//!   vault-tenants create <admin user id> <email> [name] [--vault-user-id <id>]
//!   vault-tenants suspend <tenant> | resume <tenant>
//!   vault-tenants delete <tenant> --yes          drops its database and role, for good
//!   vault-tenants key <tenant> <name> [scope …]   an API key in that vault, printed once
//!
//! Same settings as the backend (DB_*, VAULT_TENANT_SECRET).

use backend::apps::api_keys::middleware::hash_api_key;
use backend::tenancy::{TenantId, Tenants};

fn usage() -> ! {
    eprintln!(
        "vault-tenants list | create <admin user id> <email> [name] [--vault-user-id <id>] | suspend <tenant> | resume <tenant> | delete <tenant> --yes | key <tenant> <name> [scope …]"
    );
    std::process::exit(2)
}

fn tenant(arg: Option<&String>) -> TenantId {
    arg.and_then(|a| TenantId::parse(a)).unwrap_or_else(|| usage())
}

#[tokio::main]
async fn main() {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else { usage() };
    let tenants = match Tenants::start().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("the registry: {e}");
            std::process::exit(1);
        }
    };
    let done = match cmd.as_str() {
        "list" => match tenants.active().await {
            Ok(rows) => {
                for r in rows {
                    println!("{}  {}  {}  {}  admin {}  vault user {}", r.id, r.status, r.email, r.name.unwrap_or_default(), r.admin_user_id, r.vault_user_id);
                }
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        },
        "create" => {
            let (Some(admin), Some(email)) = (args.get(1), args.get(2)) else { usage() };
            let mut name = None;
            let mut vault_user = admin.clone();
            let mut rest = args[3..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--vault-user-id" => vault_user = rest.next().cloned().unwrap_or_else(|| usage()),
                    other => name = Some(other.to_string()),
                }
            }
            tenants.create(admin, email, name.as_deref(), &vault_user).await.map(|r| println!("made {}", r.id)).map_err(|e| e.to_string())
        }
        "suspend" => tenants.suspend(&tenant(args.get(1))).await.map_err(|e| e.to_string()),
        "resume" => tenants.resume(&tenant(args.get(1))).await.map_err(|e| e.to_string()),
        "delete" => {
            let id = tenant(args.get(1));
            if args.get(2).map(String::as_str) != Some("--yes") {
                eprintln!("this drops {id}'s database for good: add --yes");
                std::process::exit(2);
            }
            tenants.delete(&id).await.map_err(|e| e.to_string())
        }
        "key" => {
            let id = tenant(args.get(1));
            let Some(name) = args.get(2) else { usage() };
            let scopes: Vec<String> = if args.len() > 3 { args[3..].to_vec() } else { vec!["notes.read".into(), "notes.write".into()] };
            make_key(&tenants, &id, name, &scopes).await
        }
        _ => usage(),
    };
    if let Err(e) = done {
        eprintln!("{cmd}: {e}");
        std::process::exit(1);
    }
}

/// As the API Keys page makes one: in the vault's database, and its hash in the registry.
async fn make_key(tenants: &Tenants, id: &TenantId, name: &str, scopes: &[String]) -> Result<(), String> {
    let t = tenants.get(id).await.map_err(|e| e.to_string())?;
    let raw = format!("frd_{}", uuid::Uuid::new_v4().simple());
    let hash = hash_api_key(&raw);
    tenants.add_key(id, &hash).await.map_err(|e| e.to_string())?;
    sqlx::query("INSERT INTO api_keys (name, key_prefix, key_hash, permissions, created_by, is_active) VALUES ($1, $2, $3, $4, $5, TRUE)")
        .bind(name)
        .bind(&raw[..8])
        .bind(&hash)
        .bind(scopes)
        .bind(&t.vault_user_id)
        .execute(&t.pool)
        .await
        .map_err(|e| e.to_string())?;
    println!("{raw}");
    Ok(())
}
