//! Which Tauri commands the native apps can call yet.
//!
//! Every Tauri command (`app/src-tauri/src/ipc.rs`) is in exactly one of
//! four places: [`crate::api::METHODS`] (ported), [`REPLACED`] (a native
//! method does its work in another shape), [`WINDOW_ONLY`] (belongs to the
//! Tauri window and has a native counterpart in the app itself), or
//! [`NOT_PORTED`] (still to do). The test below reads `ipc.rs`, so a new
//! Tauri command fails the build of this crate's tests until it is placed,
//! and porting a method means moving its name out of [`NOT_PORTED`].

/// Commands that belong to the Tauri window: Liquid Glass shapes and menu
/// state of the webview, the Tauri updater and its relaunch handshake, the
/// webview's quit handshake and page reloads. The native app does these
/// with AppKit, SwiftUI and Sparkle directly.
pub const WINDOW_ONLY: &[&str] = &[
    "set_glass_shapes",
    "set_menu_enabled",
    "update_info",
    "update_check",
    "update_download",
    "update_install",
    "set_update_auto_check",
    "update_relaunch",
    "update_listening",
    "confirm_quit",
    "cancel_quit",
    "quit_ready",
    "quit_acknowledged",
    "reload_report",
];

/// Tauri commands whose work a native method does in another shape, with
/// that method. The object browser and the overview read the catalog in
/// the core, which answers with the tree and the listing to draw. The editor sends its whole form and the services run the
/// steps the Vue UI ran one command at a time; a connect answers prompts
/// through a flow instead of being called again with the typed secrets. A
/// run keeps its output in the core, which writes and records exports.
pub const REPLACED: &[(&str, &str)] = &[
    ("create_connection", "connection_form_save"),
    ("update_connection", "connection_form_save"),
    ("save_secret", "connection_form_save"),
    ("test_connection", "connection_form_test"),
    ("open_session", "connect_start"),
    ("trust_ssh_host_key", "connect_answer"),
    ("create_query", "saved_query_save"),
    ("update_query", "saved_query_save"),
    ("execute", "query_run"),
    ("cancel", "query_cancel"),
    ("record_export", "query_export"),
    ("catalog_capabilities", "overview_prepare"),
    ("catalog_databases", "objects_browse"),
    ("catalog_schemas", "objects_expand"),
    ("catalog_kinds", "objects_expand"),
    ("catalog_list", "objects_expand"),
    ("redis_keyspace", "objects_browse"),
    ("open_database_session", "connect_start"),
];

/// Tauri commands the native apps cannot call yet. Shrinks as screens are
/// ported (plan: phases 2 to 10).
pub const NOT_PORTED: &[&str] = &[
    "ext_invoke",
    "reorder",
    "open_transactions",
    "activity",
    "clear_activity",
    "activity_settings",
    "set_activity_settings",
    "secret_settings",
    "set_secret_settings",
    "mcp_status",
    "set_mcp_settings",
    "rotate_mcp_token",
    "forget_cached_secrets",
    "export_activity",
    "redis_scan",
    "redis_key_info",
    "redis_read_value",
    "redis_select_db",
    "catalog_describe",
    "catalog_ddl",
    "catalog_drop_impact",
    "catalog_engines",
    "catalog_row_count",
    "catalog_available_extensions",
    "edit_plan",
    "edit_apply",
    "ddl_apply",
    "pending_keychain_deletions",
    "retry_keychain_cleanup",
    "ddl_pending_restores",
    "ddl_restore_collation",
    "ddl_dismiss_pending_restore",
    "explain_capabilities",
    "explain",
    "editable_key",
    "row_edit_plan",
    "row_edit_apply",
    "process_list",
    "kill_process",
    "server_variables",
    "variable_change_plan",
    "variable_change_apply",
    "server_status",
    "galera_status",
    "redis_info",
    "redis_databases",
    "redis_slowlog",
    "redis_slowlog_reset",
    "redis_latency",
    "redis_latency_history",
    "redis_latency_reset",
    "redis_clients",
    "redis_client_kill",
    "redis_config",
    "redis_config_plan",
    "redis_function_plan",
    "redis_plan_apply",
    "redis_memory_analysis",
    "redis_memory_analysis_stop",
    "redis_modules",
    "redis_search_indexes",
    "redis_search_index",
    "redis_ts_range",
    "redis_module_query",
    "redis_command_help",
    "redis_bulk_ttl_preview",
    "redis_bulk_ttl_start",
    "redis_bulk_ttl_jobs",
    "redis_bulk_ttl_status",
    "redis_bulk_ttl_stop",
    "redis_topology",
    "redis_functions",
    "redis_pubsub",
    "notify_state",
    "notify_listen",
    "notify_unlisten",
    "notify_send",
    "notify_ack",
    "notify_stop",
    "redis_key_version",
    "redis_key_digest_cancel",
    "redis_edit_plan",
    "redis_edit_apply",
    "redis_zset_range",
    "redis_stream_info",
    "redis_stream_groups",
    "redis_stream_consumers",
    "redis_stream_pending_summary",
    "redis_stream_pending",
    "redis_stream_group_plan",
    "redis_pubsub_subscribe",
    "redis_pubsub_change",
    "redis_pubsub_ack",
    "redis_pubsub_unsubscribe",
    "redis_pubsub_subscriptions",
    "redis_publish",
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{NOT_PORTED, REPLACED, WINDOW_ONLY};
    use crate::api::METHODS;

    /// The command names in `tauri::generate_handler![...]` of `ipc.rs`.
    fn tauri_commands() -> BTreeSet<String> {
        let ipc = include_str!("../../../app/src-tauri/src/ipc.rs");
        let start = ipc.find("tauri::generate_handler![").unwrap_or(ipc.len());
        let list = &ipc[start..];
        let end = list.find(']').unwrap_or(list.len());
        // Comments in the list (`// B2: ...`) are not commands.
        let code: String = list[..end]
            .trim_start_matches("tauri::generate_handler![")
            .lines()
            .map(|line| line.split("//").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        code.split(',')
            .map(|path| path.trim().rsplit("::").next().unwrap_or("").to_string())
            .filter(|name| !name.is_empty())
            .collect()
    }

    #[test]
    fn every_tauri_command_is_ported_window_only_or_listed_as_not_ported() {
        let tauri = tauri_commands();
        assert!(
            tauri.len() > 100,
            "found only {} Tauri commands",
            tauri.len()
        );
        let mut placed = BTreeSet::new();
        let replaced = REPLACED.iter().map(|(tauri, _)| tauri);
        for name in METHODS
            .iter()
            .chain(replaced)
            .chain(WINDOW_ONLY)
            .chain(NOT_PORTED)
        {
            if tauri.contains(*name) {
                assert!(placed.insert(*name), "{name} is in more than one list");
            }
        }
        let missing: Vec<&String> = tauri
            .iter()
            .filter(|n| !placed.contains(n.as_str()))
            .collect();
        assert!(missing.is_empty(), "Tauri commands in no list: {missing:?}");
    }

    #[test]
    fn the_window_only_and_not_ported_lists_name_only_tauri_commands() {
        let tauri = tauri_commands();
        for name in WINDOW_ONLY.iter().chain(NOT_PORTED) {
            assert!(tauri.contains(*name), "{name} is no Tauri command");
            assert!(!METHODS.contains(name), "{name} is ported and still listed");
        }
    }

    #[test]
    fn every_replaced_command_names_a_ported_method() {
        let tauri = tauri_commands();
        for (command, method) in REPLACED {
            assert!(tauri.contains(*command), "{command} is no Tauri command");
            assert!(METHODS.contains(method), "{method} is not a method");
            assert!(
                !METHODS.contains(command),
                "{command} is ported and replaced"
            );
        }
    }
}
