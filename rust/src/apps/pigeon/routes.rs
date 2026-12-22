use actix_web::web;

use super::{connect, events, handlers as h, mcp_server, webhooks};
use crate::tenancy::TenantFrom;

/// A provider's delivery, at most.
const WEBHOOK_BODY: usize = 4 * 1024 * 1024;

/// One MCP message, at most: room for `pigeon_upload`'s file (25 MB, a third more in base64).
const MCP_BODY: usize = 36 * 1024 * 1024;

pub fn configure_routes(cfg: &mut web::ServiceConfig) {
    // the tools over MCP (signed in, or a key)
    cfg.service(
        web::resource("/mcp")
            .app_data(web::JsonConfig::default().limit(MCP_BODY))
            .route(web::post().to(mcp_server::post))
            .route(web::get().to(mcp_server::no_stream))
            .route(web::delete().to(mcp_server::no_stream)),
    );
    // the Inbox (signed in); fixed sub-paths before the `{id}` ones
    cfg.route("/admin/pigeon/events", web::get().to(events::stream))
        .route("/admin/pigeon/conversations", web::get().to(h::list_conversations))
        .route("/admin/pigeon/conversations/{id}", web::get().to(h::get_conversation))
        .route("/admin/pigeon/conversations/{id}/items", web::get().to(h::conversation_items))
        .route("/admin/pigeon/conversations/{id}/send", web::post().to(h::send))
        .route("/admin/pigeon/conversations/{id}/send-file", web::post().to(h::send_file))
        .route("/admin/pigeon/conversations/{id}/read", web::post().to(h::mark_read))
        .route("/admin/pigeon/conversations/{id}/handled", web::post().to(h::mark_handled))
        .route("/admin/pigeon/conversations/{id}/resume", web::post().to(h::resume_auto))
        .route("/admin/pigeon/conversations/{id}/draft", web::post().to(h::draft))
        .route("/admin/pigeon/conversations/{id}/composed", web::post().to(h::composed))
        .route("/admin/pigeon/conversations/{id}/summary", web::get().to(h::summary))
        .route("/admin/pigeon/conversations/{id}/switches", web::put().to(h::conversation_switches))
        .route("/admin/pigeon/conversations/{id}/instructions", web::put().to(h::set_conversation_instructions))
        .route("/admin/pigeon/files", web::post().to(h::upload))
        .route("/admin/pigeon/general", web::get().to(h::general))
        .route("/admin/pigeon/cards/{kind}/{id}", web::post().to(h::press))
        .route("/admin/pigeon/contacts", web::get().to(h::list_contacts))
        .route("/admin/pigeon/contacts", web::put().to(h::set_contact))
        .route("/admin/pigeon/contacts/learn", web::post().to(h::learn_all))
        .route("/admin/pigeon/contacts/whatsapp", web::post().to(h::import_whatsapp))
        .route("/admin/pigeon/chats", web::get().to(h::list_chats))
        .route("/admin/pigeon/chats/person/{id}", web::get().to(h::get_person_chat))
        .route("/admin/pigeon/chats/person/{id}/items", web::get().to(h::person_items))
        .route("/admin/pigeon/chats/person/{id}/read", web::post().to(h::person_read))
        .route("/admin/pigeon/chats/person/{id}/handled", web::post().to(h::person_handled))
        .route("/admin/pigeon/chats/person/{id}/resume", web::post().to(h::person_resume_auto))
        .route("/admin/pigeon/items/{id}/html", web::get().to(h::item_html))
        .route("/admin/pigeon/items/{id}/media/{file}", web::get().to(h::item_media))
        .route("/admin/pigeon/items/{id}/email/{action}", web::post().to(h::email_action))
        .route("/admin/pigeon/items/{id}/react", web::post().to(h::react))
        .route("/admin/pigeon/away", web::get().to(h::get_away))
        .route("/admin/pigeon/away", web::put().to(h::set_away))
        .route("/admin/pigeon/away", web::delete().to(h::end_away))
        .route("/admin/pigeon/access", web::get().to(h::access_overview))
        .route("/admin/pigeon/access/pause", web::put().to(h::access_pause))
        .route("/admin/pigeon/access/pause", web::delete().to(h::access_resume))
        .route("/admin/pigeon/access/groups", web::put().to(h::access_save_group))
        .route("/admin/pigeon/access/groups/{id}", web::get().to(h::access_group))
        .route("/admin/pigeon/access/groups/{id}", web::delete().to(h::access_delete_group))
        .route("/admin/pigeon/access/grants", web::post().to(h::access_grant))
        .route("/admin/pigeon/access/grants/{id}", web::delete().to(h::access_revoke))
        .route("/admin/pigeon/access/notes", web::get().to(h::access_notes))
        .route("/admin/pigeon/access/uses", web::get().to(h::access_uses))
        .route("/admin/pigeon/access/try", web::post().to(h::access_try))
        .route("/admin/pigeon/access/contacts/{id}/suggest", web::get().to(h::access_suggest))
        .route("/admin/pigeon/access/contacts/{id}", web::get().to(h::access_contact))
        .route("/admin/pigeon/access/conversations/{id}", web::get().to(h::access_conversation))
        .route("/admin/pigeon/facts", web::get().to(h::list_facts))
        .route("/admin/pigeon/facts", web::put().to(h::set_fact))
        .route("/admin/pigeon/facts/{id}", web::delete().to(h::delete_fact))
        .route("/admin/pigeon/actions/{id}/wrong", web::post().to(h::action_wrong))
        .route("/admin/pigeon/tools", web::get().to(h::list_tools))
        .route("/admin/pigeon/tools/{name}", web::post().to(h::run_tool))
        .route("/admin/pigeon/contacts/{id}", web::get().to(h::get_contact))
        .route("/admin/pigeon/contacts/{id}/note", web::put().to(h::set_contact_note))
        .route("/admin/pigeon/contacts/{id}/merge", web::post().to(h::merge_contacts))
        .route("/admin/pigeon/contacts/{id}/switches", web::put().to(h::contact_switches))
        .route("/admin/pigeon/contacts/{id}/learn", web::post().to(h::learn_contact))
        .route("/admin/pigeon/contacts/{id}/facts/{fact}", web::post().to(h::judge_fact))
        .route("/admin/pigeon/rules", web::get().to(h::list_rules))
        .route("/admin/pigeon/rules", web::put().to(h::set_rule))
        .route("/admin/pigeon/rules/{id}", web::delete().to(h::delete_rule))
        .route("/admin/pigeon/rules/{id}/try", web::post().to(h::try_rule))
        .route("/admin/pigeon/rules/{id}/runs", web::get().to(h::rule_runs))
        .route("/admin/pigeon/settings", web::get().to(h::get_settings))
        .route("/admin/pigeon/settings", web::put().to(h::set_settings))
        .route("/admin/pigeon/connections", web::get().to(h::list_connections))
        .route("/admin/pigeon/connections/{id}", web::delete().to(h::disconnect))
        .route("/admin/pigeon/connections/{connector}/link", web::post().to(h::connect_link))
        .route("/admin/pigeon/connections/{connector}/pairing", web::get().to(h::connect_pairing))
        .route("/admin/pigeon/console/receive", web::post().to(h::console_receive))
        // the providers' side (no sign-in: a one-time link's token, a signature)
        .service(
            web::resource("/pigeon/connect/{token}").app_data(TenantFrom::Link).route(web::get().to(connect::start)),
        )
        .service(
            web::resource("/pigeon/connect/{connector}/callback").app_data(TenantFrom::Link).route(web::get().to(connect::finish)),
        )
        .service(
            web::resource("/pigeon/webhooks/{connector}")
                // WhatsApp's history comes in batches of up to ~1 MB
                .app_data(web::PayloadConfig::new(WEBHOOK_BODY))
                .route(web::get().to(webhooks::verify))
                .route(web::post().to(webhooks::deliver)),
        );
}
