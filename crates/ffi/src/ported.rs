//! Which Tauri commands the native apps can call yet.
//!
//! Every Tauri command (`app/src-tauri/src/ipc.rs`) is in exactly one of
//! three places: [`crate::api::METHODS`] (ported), [`WINDOW_ONLY`] (belongs
//! to the Tauri window and has a native counterpart in the app itself), or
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

/// Tauri commands the native apps cannot call yet. Shrinks as screens are
/// ported (plan: phases 2 to 10).
pub const NOT_PORTED: &[&str] = &[
    "ext_invoke",
    "update_folder",
    "move_folder",
    "folder_contents",
    "delete_folder",
    "reorder",
    "create_connection",
    "update_connection",
    "move_connection",
    "duplicate_connection",
    "delete_connection",
    "save_secret",
    "forget_secret",
    "trust_ssh_host_key",
    "create_query",
    "update_query",
    "delete_query",
    "test_connection",
    "open_session",
    "execute",
    "cancel",
    "close_session",
    "open_transactions",
    "busy_sessions",
    "activity",
    "query_history",
    "clear_activity",
    "record_export",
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
    "redis_keyspace",
    "catalog_capabilities",
    "catalog_databases",
    "catalog_schemas",
    "catalog_kinds",
    "catalog_list",
    "catalog_describe",
    "catalog_ddl",
    "catalog_drop_impact",
    "catalog_engines",
    "catalog_row_count",
    "catalog_available_extensions",
    "open_database_session",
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

    use super::{NOT_PORTED, WINDOW_ONLY};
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
        for name in METHODS.iter().chain(WINDOW_ONLY).chain(NOT_PORTED) {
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
}
