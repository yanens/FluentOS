//! IPC commands of the `context-overlay` window (Smart Capsule). Actions
//! reference the overlay's stored payload by `token`; the WebView never hands
//! file paths back for execution.

use crate::win32::context_overlay::{self, ContextPayload, ContextSettings, ContextSettingsPatch};

type CmdResult<T> = Result<T, String>;

/// The overlay rendered `token` and measured its height (logical px).
#[tauri::command]
pub async fn context_overlay_ready(token: u64, height: f64) -> CmdResult<()> {
    context_overlay::present(token, Some(height));
    Ok(())
}

#[tauri::command]
pub async fn dismiss_context_overlay() -> CmdResult<()> {
    context_overlay::dismiss("esc");
    Ok(())
}

/// Recovery after a WebView reload: the payload currently open (if any).
#[tauri::command]
pub async fn get_context_payload() -> CmdResult<Option<ContextPayload>> {
    Ok(context_overlay::current_payload())
}

/// Runs a capsule action; returns an optional info message.
#[tauri::command]
pub async fn execute_context_action(token: u64, action: String, arg: Option<String>) -> CmdResult<Option<String>> {
    run(token, &action, arg).await
}

async fn run(token: u64, action: &str, arg: Option<String>) -> CmdResult<Option<String>> {
    let r = context_overlay::execute(token, action, arg).await;
    context_overlay::report(&r);
    r
}

#[tauri::command]
pub async fn open_with_editor(token: u64, editor_id: String) -> CmdResult<Option<String>> {
    run(token, "editor", Some(editor_id)).await
}

#[tauri::command]
pub async fn create_new_folder(token: u64) -> CmdResult<Option<String>> {
    run(token, "newFolder", None).await
}

#[tauri::command]
pub async fn create_new_text_file(token: u64) -> CmdResult<Option<String>> {
    run(token, "newNote", None).await
}

#[tauri::command]
pub async fn get_context_settings() -> CmdResult<ContextSettings> {
    context_overlay::settings()
}

#[tauri::command]
pub async fn set_context_settings(patch: ContextSettingsPatch) -> CmdResult<ContextSettings> {
    context_overlay::set_settings(patch)
}

/// v4.2-Step 1: renames the open batch-rename session's selection (two-phase, collision-safe).
#[tauri::command]
pub async fn batch_rename_execute(token: u64, rules: crate::batch_rename::RenameRules) -> CmdResult<crate::batch_rename::BatchOutcome> {
    let items = context_overlay::rename_items(token)?;
    let r = tauri::async_runtime::spawn_blocking(move || crate::batch_rename::execute(token, &items, &rules)).await.map_err(|e| e.to_string())?;
    if let Err(e) = &r {
        tracing::info!("batch rename refused: {e}");
    }
    r
}

/// v4.2-Step 2: QuickLook previous / next sibling (`delta` ±1).
#[tauri::command]
pub async fn quicklook_step(delta: i32) -> CmdResult<()> {
    context_overlay::quicklook_step(delta.clamp(-1, 1)).await
}

/// v4.2-Step 2: `open` / `reveal` / `extract` / `playInMiniPlayer` / `copyText` / `close`.
#[tauri::command]
pub async fn quicklook_action(action: String) -> CmdResult<Option<String>> {
    context_overlay::quicklook_action(&action).await
}

/// v4.2-Step 1 Polish 1: batch-rename header drag (`start` / `move` / `end`).
#[tauri::command]
pub async fn overlay_drag(phase: String) -> CmdResult<()> {
    context_overlay::drag(&phase);
    Ok(())
}

/// v4.2-Step 1: restores the names of the batch applied in this session.
#[tauri::command]
pub async fn batch_rename_undo(token: u64) -> CmdResult<usize> {
    context_overlay::rename_items(token)?;
    tauri::async_runtime::spawn_blocking(move || crate::batch_rename::undo(token)).await.map_err(|e| e.to_string())?
}

/// Job toast "Show in Explorer": reveals a finished job's output by id.
#[tauri::command]
pub async fn reveal_job_output(id: u64) -> CmdResult<()> {
    context_overlay::reveal_job_output(id)
}
