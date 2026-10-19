use crate::db;
use crate::error::lock_err;

#[tauri::command]
pub fn get_agent_memories(
    state: tauri::State<'_, db::DbState>,
) -> Result<Vec<db::AgentMemory>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_all_agent_memories(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_agent_memory(
    state: tauri::State<'_, db::DbState>,
    memory_type: String,
    content: String,
) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::add_agent_memory(&conn, &memory_type, &content).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_agent_memory(state: tauri::State<'_, db::DbState>, id: String) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::delete_agent_memory(&conn, &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clear_agent_memories(state: tauri::State<'_, db::DbState>) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::clear_agent_memories(&conn).map_err(|e| e.to_string())
}
