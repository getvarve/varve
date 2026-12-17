//! The [`McpHost`] of the Tauri app: tells the window about changes the MCP
//! tools made, and reads and sets the update setting through the updater.

use async_trait::async_trait;
use varve_services::commands::CmdError;
use varve_services::mcp::{McpHost, RECORDS_CHANGED_EVENT, SETTINGS_CHANGED_EVENT};

/// [`McpHost`] of the running app.
pub struct TauriHost<R: tauri::Runtime>(pub tauri::AppHandle<R>);

#[async_trait]
impl<R: tauri::Runtime> McpHost for TauriHost<R> {
    fn records_changed(&self) {
        use tauri::Emitter;
        if let Err(error) = self.0.emit(RECORDS_CHANGED_EVENT, ()) {
            tracing::warn!(%error, "could not tell the window about an MCP change");
        }
    }

    fn settings_changed(&self) {
        use tauri::Emitter;
        if let Err(error) = self.0.emit(SETTINGS_CHANGED_EVENT, ()) {
            tracing::warn!(%error, "could not tell the window about an MCP settings change");
        }
    }

    async fn update_auto_check(&self) -> Result<Option<bool>, CmdError> {
        let info = crate::updates::update_info(self.0.clone()).await?;
        Ok(match info.mechanism {
            crate::updates::Mechanism::None => None,
            _ => Some(info.auto_check),
        })
    }

    async fn set_update_auto_check(&self, auto_check: bool) -> Result<(), CmdError> {
        crate::updates::set_update_auto_check(self.0.clone(), auto_check).await
    }
}
