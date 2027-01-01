use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::db::Database;
use crate::models::*;
use crate::scheduler::Scheduler;

mod identity;
#[cfg(test)]
mod regression;
mod restore;

pub(crate) const ALL_REMINDERS_PAUSED_KEY: &str = "all_reminders_paused";
const ALL_REMINDERS_PAUSED_AT_KEY: &str = "all_reminders_paused_at";
pub(crate) const SYSTEM_PAUSED_AT_KEY: &str = "system_paused_at";
const TEMP_DND_UNTIL_KEY: &str = "temp_dnd_until";
const TEMP_DND_PERIODS_KEY: &str = "temp_dnd_compensated_periods";
const MIN_INTERVAL_MINUTES: i64 = 1;
const MAX_INTERVAL_MINUTES: i64 = 1440;
const MIN_BREAK_DURATION_MINUTES: i64 = 1;
const MAX_BREAK_DURATION_MINUTES: i64 = 120;
const MIN_ACTION_DURATION_SECONDS: i64 = 1;
const MAX_ACTION_DURATION_SECONDS: i64 = 7200;
const MAX_BACKUP_FILE_BYTES: u64 = 64 * 1024 * 1024;

fn now_utc_string() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn validate_backup_file_path(path: &Path) -> Result<(), String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return Err(crate::errors::code("backupExtension"));
    }
    Ok(())
}

fn validate_backup_content_size(content: &str) -> Result<(), String> {
    if content.len() as u64 > MAX_BACKUP_FILE_BYTES {
        return Err(crate::errors::params(
            "backupTooLarge",
            serde_json::json!({"max": 64}),
        ));
    }

    Ok(())
}

fn read_backup(path: &Path) -> Result<ExportData, String> {
    validate_backup_file_path(path)?;
    if !std::fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err(crate::errors::code("invalidBackup"));
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err(crate::errors::code("invalidBackup"));
    }
    if metadata.len() > MAX_BACKUP_FILE_BYTES {
        return Err(crate::errors::params(
            "backupTooLarge",
            serde_json::json!({"max": 64}),
        ));
    }
    // 文件在打开后仍可能增长，按同一文件句柄限制实际读取量。
    let mut content = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_BACKUP_FILE_BYTES + 1)
        .read_to_end(&mut content)
        .map_err(|e| e.to_string())?;
    if content.len() as u64 > MAX_BACKUP_FILE_BYTES {
        return Err(crate::errors::params(
            "backupTooLarge",
            serde_json::json!({"max": 64}),
        ));
    }
    let data = serde_json::from_slice(&content).map_err(|error| {
        crate::app_log::warn(format!(
            "备份解析失败，位置 {} 行 {} 列",
            error.line(),
            error.column()
        ));
        crate::errors::code("invalidBackup")
    })?;
    drop(content);
    prepare_import_data(data)
}

// 先在目标目录独占创建临时文件，写入或同步失败时保留已有备份。
fn replace_backup(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<(), String> {
    validate_backup_file_path(path)?;
    let dir = path
        .parent()
        .ok_or_else(|| crate::errors::code("invalidBackup"))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    write(temp.as_file_mut()).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

fn write_backup(path: &Path, data: &ExportData) -> Result<(), String> {
    let content = serde_json::to_string(data).map_err(|e| e.to_string())?;
    validate_backup_content_size(&content)?;
    replace_backup(path, |file| file.write_all(content.as_bytes()))
}

#[cfg(test)]
fn build_next_trigger_from(base: chrono::DateTime<Utc>, minutes: i64) -> String {
    (base + Duration::minutes(minutes))
        .format("%Y-%m-%dT%H:%M:%S")
        .to_string()
}

// New schedules share the frozen clock of the currently active pauses. Resume
// can then shift every reminder once, including ones created or re-enabled
// halfway through a pause, without counting time before their creation.
pub(crate) fn schedule_base(
    conn: &Connection,
    now: chrono::DateTime<Utc>,
) -> chrono::DateTime<Utc> {
    let manual = all_reminders_paused(conn)
        .then(|| setting_timestamp(conn, ALL_REMINDERS_PAUSED_AT_KEY))
        .flatten();
    [manual, setting_timestamp(conn, SYSTEM_PAUSED_AT_KEY)]
        .into_iter()
        .flatten()
        .fold(now, |base, start| base.min(start))
}

fn build_next_trigger_for_state(conn: &Connection, minutes: i64) -> String {
    build_next_trigger_for_state_at(conn, minutes, Utc::now())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CompensatedPeriod {
    start: i64,
    end: i64,
}

fn temp_dnd_periods(conn: &Connection) -> Vec<CompensatedPeriod> {
    conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        [TEMP_DND_PERIODS_KEY],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .and_then(|value| serde_json::from_str(&value).ok())
    .unwrap_or_default()
}

fn covered_seconds(periods: &[CompensatedPeriod], start: i64, end: i64) -> i64 {
    let mut spans: Vec<_> = periods
        .iter()
        .map(|p| (p.start.max(start), p.end.min(end)))
        .filter(|(left, right)| left < right)
        .collect();
    spans.sort_unstable();
    let mut cursor = start;
    let mut covered = 0;
    for (left, right) in spans {
        covered += right.saturating_sub(left.max(cursor)).max(0);
        cursor = cursor.max(right);
    }
    covered
}

pub(crate) fn build_next_trigger_for_state_at(
    conn: &Connection,
    minutes: i64,
    now: chrono::DateTime<Utc>,
) -> String {
    let base = schedule_base(conn, now);
    let periods = temp_dnd_periods(conn);
    let end = periods
        .iter()
        .map(|period| period.end)
        .max()
        .unwrap_or(now.timestamp());
    build_next_trigger_from_parts(
        base,
        minutes,
        covered_seconds(&periods, base.timestamp(), end),
    )
}

pub(crate) fn all_reminders_paused(conn: &Connection) -> bool {
    crate::settings::read_value(conn, ALL_REMINDERS_PAUSED_KEY).as_deref() == Some("true")
}

pub(crate) fn pause_all_reminders(conn: &Connection) -> Result<(), String> {
    if all_reminders_paused(conn) {
        return Ok(());
    }
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let conn = &tx;
    let now = Utc::now();
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, 'true')",
        [ALL_REMINDERS_PAUSED_KEY],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        (
            ALL_REMINDERS_PAUSED_AT_KEY,
            now.format("%Y-%m-%dT%H:%M:%S").to_string(),
        ),
    )
    .map_err(|e| e.to_string())?;
    crate::lifecycle::interrupt_in_transaction(conn, None, now)?;
    tx.commit().map_err(|e| e.to_string())
}

fn shift_enabled_reminder_schedule(
    conn: &Connection,
    start: chrono::DateTime<Utc>,
    end: chrono::DateTime<Utc>,
    now: chrono::DateTime<Utc>,
) -> Result<(), String> {
    let paused_seconds = (end - start).num_seconds().max(0)
        - covered_seconds(&temp_dnd_periods(conn), start.timestamp(), end.timestamp());
    if paused_seconds == 0 {
        return Ok(());
    }
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut stmt = conn
        .prepare("SELECT id, interval_minutes, next_trigger FROM reminders WHERE enabled = 1")
        .map_err(|e| e.to_string())?;

    let reminders: Vec<(String, i64, Option<String>)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let mut update = conn
        .prepare("UPDATE reminders SET next_trigger = ?1, updated_at = ?2 WHERE id = ?3")
        .map_err(|e| e.to_string())?;
    for (id, interval_minutes, next_trigger) in reminders {
        let new_next = next_trigger
            .and_then(|value| NaiveDateTime::parse_from_str(&value, "%Y-%m-%dT%H:%M:%S").ok())
            .map(|timestamp| timestamp.and_utc() + Duration::seconds(paused_seconds))
            .unwrap_or_else(|| now + Duration::minutes(interval_minutes))
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();

        update
            .execute((&new_next, &now_str, &id))
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

fn shift_enabled_reminder_schedule_for_temp_dnd(
    conn: &Connection,
    paused_seconds: i64,
    now: chrono::DateTime<Utc>,
    resume_at: chrono::DateTime<Utc>,
) -> Result<(), String> {
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut stmt = conn
        .prepare("SELECT id, interval_minutes, next_trigger FROM reminders WHERE enabled = 1")
        .map_err(|e| e.to_string())?;

    let reminders: Vec<(String, i64, Option<String>)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let mut update = conn
        .prepare("UPDATE reminders SET next_trigger = ?1, updated_at = ?2 WHERE id = ?3")
        .map_err(|e| e.to_string())?;
    let base = schedule_base(conn, now);
    for (id, interval_minutes, next_trigger) in reminders {
        let new_next = next_trigger
            .and_then(|value| NaiveDateTime::parse_from_str(&value, "%Y-%m-%dT%H:%M:%S").ok())
            .map(|timestamp| timestamp.and_utc())
            .filter(|timestamp| *timestamp > base)
            .map(|timestamp| timestamp + Duration::seconds(paused_seconds))
            .unwrap_or_else(|| {
                if base < now {
                    NaiveDateTime::parse_from_str(
                        &build_next_trigger_for_state_at(conn, interval_minutes, now),
                        "%Y-%m-%dT%H:%M:%S",
                    )
                    .unwrap()
                    .and_utc()
                } else {
                    resume_at + Duration::minutes(interval_minutes)
                }
            })
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();

        update
            .execute((&new_next, &now_str, &id))
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

pub(crate) fn start_temp_dnd(conn: &Connection, minutes: i64) -> Result<(), String> {
    start_temp_dnd_at(conn, minutes, Utc::now())
}

fn start_temp_dnd_at(
    conn: &Connection,
    minutes: i64,
    now: chrono::DateTime<Utc>,
) -> Result<(), String> {
    if !(1..=480).contains(&minutes) {
        return Err(crate::errors::params(
            "dndRange",
            serde_json::json!({"min": 1, "max": 480}),
        ));
    }

    let transaction = conn
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    let conn = &transaction;
    let requested_until = now + Duration::minutes(minutes);
    let previous_until = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [TEMP_DND_UNTIL_KEY],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|value| NaiveDateTime::parse_from_str(&value, "%Y-%m-%dT%H:%M:%S").ok())
        .map(|timestamp| timestamp.and_utc())
        .filter(|until| *until > now);
    let resume_at = previous_until
        .map(|until| until.max(requested_until))
        .unwrap_or(requested_until);
    let paused_seconds = (resume_at - previous_until.unwrap_or(now))
        .num_seconds()
        .max(0);

    // Retain past DND intervals while an older manual/system pause is still
    // open. Those intervals have already shifted next_trigger and must not be
    // added again when that pause ends, even if DND expired in the meantime.
    let base = schedule_base(conn, now).timestamp();
    let mut periods = temp_dnd_periods(conn);
    periods.retain(|period| period.end > base);
    periods.push(CompensatedPeriod {
        start: previous_until.unwrap_or(now).timestamp(),
        end: resume_at.timestamp(),
    });
    periods.sort_by_key(|period| period.start);
    let mut merged: Vec<CompensatedPeriod> = Vec::new();
    for period in periods {
        if period.end <= period.start {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            if period.start <= last.end {
                last.end = last.end.max(period.end);
                continue;
            }
        }
        merged.push(period);
    }
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        (
            TEMP_DND_PERIODS_KEY,
            serde_json::to_string(&merged).map_err(|e| e.to_string())?,
        ),
    )
    .map_err(|e| e.to_string())?;

    if paused_seconds > 0 {
        shift_enabled_reminder_schedule_for_temp_dnd(conn, paused_seconds, now, resume_at)?;
    }

    let until = resume_at.format("%Y-%m-%dT%H:%M:%S").to_string();
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        (TEMP_DND_UNTIL_KEY, &until),
    )
    .map_err(|e| e.to_string())?;

    crate::lifecycle::interrupt_in_transaction(conn, None, now)?;
    transaction.commit().map_err(|error| error.to_string())
}

pub(crate) fn resume_all_reminders(conn: &Connection) -> Result<(), String> {
    resume_all_reminders_at(conn, Utc::now())
}

pub(crate) fn setting_timestamp(conn: &Connection, key: &str) -> Option<chrono::DateTime<Utc>> {
    crate::settings::read_value(conn, key)
        .and_then(|value| NaiveDateTime::parse_from_str(&value, "%Y-%m-%dT%H:%M:%S").ok())
        .map(|timestamp| timestamp.and_utc())
}

// An overlapping pause that is still active owns compensation from its start.
// Whichever pause ends first only accounts for its non-overlapping prefix.
fn exclusive_pause_seconds(
    start: chrono::DateTime<Utc>,
    end: chrono::DateTime<Utc>,
    other_start: Option<chrono::DateTime<Utc>>,
) -> i64 {
    (other_start.map(|other| other.min(end)).unwrap_or(end) - start)
        .num_seconds()
        .max(0)
}

pub(crate) fn compensate_system_pause(
    conn: &Connection,
    started_at: chrono::DateTime<Utc>,
    now: chrono::DateTime<Utc>,
) -> Result<(), String> {
    let transaction = conn
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    let conn = &transaction;
    crate::lifecycle::extend_deadlines(conn, (now - started_at).num_seconds())?;
    let manual_start = if all_reminders_paused(conn) {
        setting_timestamp(conn, ALL_REMINDERS_PAUSED_AT_KEY)
    } else {
        None
    };
    let seconds = exclusive_pause_seconds(started_at, now, manual_start);
    if seconds > 0 {
        shift_enabled_reminder_schedule(
            conn,
            started_at,
            started_at + Duration::seconds(seconds),
            now,
        )?;
    }
    conn.execute(
        "DELETE FROM settings WHERE key = ?1",
        [SYSTEM_PAUSED_AT_KEY],
    )
    .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())
}

fn resume_all_reminders_at(conn: &Connection, now: chrono::DateTime<Utc>) -> Result<(), String> {
    if !all_reminders_paused(conn) {
        return Ok(());
    }
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let conn = &tx;
    let paused_at = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [ALL_REMINDERS_PAUSED_AT_KEY],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|value| NaiveDateTime::parse_from_str(&value, "%Y-%m-%dT%H:%M:%S").ok())
        .map(|timestamp| timestamp.and_utc());

    if let Some(paused_at) = paused_at {
        let paused_seconds = exclusive_pause_seconds(
            paused_at,
            now,
            setting_timestamp(conn, SYSTEM_PAUSED_AT_KEY),
        );
        if paused_seconds > 0 {
            shift_enabled_reminder_schedule(
                conn,
                paused_at,
                paused_at + Duration::seconds(paused_seconds),
                now,
            )?;
        }
    }

    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, 'false')",
        [ALL_REMINDERS_PAUSED_KEY],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM settings WHERE key = ?1",
        [ALL_REMINDERS_PAUSED_AT_KEY],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn build_next_trigger_from_parts(
    base: chrono::DateTime<Utc>,
    minutes: i64,
    seconds: i64,
) -> String {
    (base + Duration::minutes(minutes) + Duration::seconds(seconds))
        .format("%Y-%m-%dT%H:%M:%S")
        .to_string()
}

fn validate_interval_minutes(minutes: i64) -> Result<(), String> {
    if !(MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(&minutes) {
        return Err(crate::errors::code("interval"));
    }

    Ok(())
}

fn validate_required_text(value: &str, field_name: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(crate::errors::code("required"));
    }
    let limit = if field_name == "提醒名称" {
        1024
    } else {
        16_384
    };
    if value.len() > limit {
        return Err(crate::errors::code("invalidReminder"));
    }

    Ok(())
}

fn validate_reminder_metadata(icon: &str, completion_mode: Option<&str>) -> Result<(), String> {
    if icon.len() > 128 || completion_mode.is_some_and(|mode| mode != "auto") {
        return Err(crate::errors::code("invalidReminder"));
    }
    Ok(())
}

fn validate_break_duration_minutes(minutes: i64) -> Result<(), String> {
    if !(MIN_BREAK_DURATION_MINUTES..=MAX_BREAK_DURATION_MINUTES).contains(&minutes) {
        return Err(crate::errors::code("breakDuration"));
    }

    Ok(())
}

fn validate_action_duration_seconds(seconds: i64) -> Result<(), String> {
    if !(MIN_ACTION_DURATION_SECONDS..=MAX_ACTION_DURATION_SECONDS).contains(&seconds) {
        return Err(crate::errors::params(
            "actionDuration",
            serde_json::json!({"min": MIN_ACTION_DURATION_SECONDS, "max": MAX_ACTION_DURATION_SECONDS}),
        ));
    }

    Ok(())
}

struct BreakSettings {
    break_duration_minutes: i64,
    break_notification_enabled: bool,
    action_enabled: bool,
    action_title: String,
    action_message: String,
    action_duration_seconds: i64,
    action_completion_mode: String,
}

fn normalize_break_settings(
    reminder_type: &str,
    break_duration_minutes: i64,
    _break_notification_enabled: bool,
    action_enabled: bool,
    action_title: String,
    action_message: String,
    action_duration_seconds: i64,
) -> Result<BreakSettings, String> {
    if !matches!(
        reminder_type,
        "rest" | "eye_care" | "drink" | "stand" | "custom"
    ) || action_title.len() > 1024
        || action_message.len() > 16_384
    {
        return Err(crate::errors::code("invalidReminder"));
    }
    // 旧配置在输入时补齐默认值，明确关闭行动的设置始终优先。
    if action_enabled {
        validate_action_duration_seconds(action_duration_seconds)?;
        if reminder_type == "rest" {
            validate_break_duration_minutes(break_duration_minutes)?;
        }
    }
    let is_break = reminder_type == "rest" && action_enabled;
    Ok(BreakSettings {
        break_duration_minutes: if is_break { break_duration_minutes } else { 0 },
        break_notification_enabled: is_break,
        action_enabled,
        action_title: action_title.trim().to_string(),
        action_message: action_message.trim().to_string(),
        action_duration_seconds: if action_enabled {
            action_duration_seconds
        } else {
            0
        },
        action_completion_mode: "auto".to_string(),
    })
}

fn validate_response_action(action: &str) -> Result<(), String> {
    match action {
        "completed" | "skipped" | "timeout" => Ok(()),
        _ => Err(crate::errors::code("invalidReminder")),
    }
}

pub(crate) fn get_reminder_by_id(conn: &Connection, id: &str) -> Result<Reminder, String> {
    read_reminder_by_id(conn, id).map_err(|e| e.to_string())
}

pub(crate) fn read_reminder_by_id(conn: &Connection, id: &str) -> rusqlite::Result<Reminder> {
    conn.query_row(
        "SELECT id, name, reminder_type, icon, message, interval_minutes, break_duration_minutes, break_notification_enabled, action_enabled, action_title, action_message, action_duration_seconds, action_completion_mode, enabled, next_trigger, created_at, updated_at, template_fields FROM reminders WHERE id = ?1",
        [id],
        |row| {
            Ok(Reminder {
                id: row.get(0)?,
                name: row.get(1)?,
                reminder_type: row.get(2)?,
                icon: row.get(3)?,
                message: row.get(4)?,
                interval_minutes: row.get(5)?,
                break_duration_minutes: row.get(6)?,
                break_notification_enabled: row.get::<_, i32>(7)? != 0,
                action_enabled: row.get::<_, i32>(8)? != 0,
                action_title: row.get(9)?,
                action_message: row.get(10)?,
                action_duration_seconds: row.get(11)?,
                action_completion_mode: row.get(12)?,
                enabled: row.get::<_, i32>(13)? != 0,
                next_trigger: row.get(14)?,
                created_at: row.get(15)?,
                updated_at: row.get(16)?,
                template_fields: row.get::<_, Option<String>>(17)?.map(|value| serde_json::from_str(&value).unwrap_or_default()),
            })
        },
    )
}

fn collect_export_data(conn: &Connection) -> Result<ExportData, String> {
    let reminders = read_reminders(conn)?;

    let mut logs_stmt = conn
        .prepare(
            "SELECT id, reminder_id, action, triggered_at, responded_at
             FROM reminder_logs
             ORDER BY triggered_at",
        )
        .map_err(|e| e.to_string())?;

    let logs = logs_stmt
        .query_map([], |row| {
            Ok(ReminderLog {
                id: row.get(0)?,
                reminder_id: row.get(1)?,
                action: row.get(2)?,
                triggered_at: row.get(3)?,
                responded_at: row.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let mut settings_stmt = conn
        .prepare("SELECT key, value FROM settings")
        .map_err(|e| e.to_string())?;

    let settings = settings_stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<HashMap<String, String>, _>>()
        .map_err(|e| e.to_string())?;

    let mut data = ExportData {
        version: "1.2".to_string(),
        exported_at: now_utc_string(),
        reminders,
        logs,
        settings,
        frontend_settings: None,
    };
    identity::normalize_backup(&mut data)?;
    Ok(data)
}

fn validate_import_data(data: &ExportData) -> Result<(), String> {
    if !matches!(data.version.as_str(), "1.0" | "1.1" | "1.2") {
        return Err(crate::errors::code("unsupportedBackupVersion"));
    }
    // Use the same byte budget as export and automatic snapshots, rather than
    // rejecting a valid exported history with a separate record-count ceiling.
    validate_backup_content_size(&serde_json::to_string(data).map_err(|e| e.to_string())?)?;

    let mut reminder_ids = HashSet::new();
    for reminder in &data.reminders {
        if reminder.id.trim().is_empty() {
            return Err(crate::errors::code("invalidBackup"));
        }
        if reminder.name.trim().is_empty() {
            return Err(crate::errors::code("invalidBackup"));
        }
        if reminder.message.trim().is_empty() {
            return Err(crate::errors::code("invalidBackup"));
        }
        if reminder.id.len() > 128
            || reminder.name.len() > 1024
            || reminder.message.len() > 16_384
            || reminder.icon.len() > 128
            || reminder.action_title.len() > 1024
            || reminder.action_message.len() > 16_384
        {
            return Err(crate::errors::code("invalidReminder"));
        }
        if !matches!(
            reminder.reminder_type.as_str(),
            "drink" | "rest" | "eye_care" | "stand" | "custom"
        ) || reminder.action_completion_mode != "auto"
        {
            return Err(crate::errors::code("invalidReminder"));
        }
        crate::settings::timestamp(&reminder.created_at)?;
        crate::settings::timestamp(&reminder.updated_at)?;
        if let Some(next) = &reminder.next_trigger {
            crate::settings::timestamp(next)?;
        }
        validate_interval_minutes(reminder.interval_minutes)?;
        let _ = normalize_break_settings(
            &reminder.reminder_type,
            reminder.break_duration_minutes,
            reminder.break_notification_enabled,
            reminder.action_enabled,
            reminder.action_title.clone(),
            reminder.action_message.clone(),
            reminder.action_duration_seconds,
        )?;
        if !reminder_ids.insert(reminder.id.as_str()) {
            return Err(crate::errors::code("invalidBackup"));
        }
    }

    let mut log_ids = HashSet::new();
    for log in &data.logs {
        if log.id.trim().is_empty() {
            return Err(crate::errors::code("invalidBackup"));
        }
        if !log_ids.insert(log.id.as_str()) {
            return Err(crate::errors::code("invalidBackup"));
        }
        if log.id.len() > 128
            || log.reminder_id.trim().is_empty()
            || log.reminder_id.len() > 128
            || !matches!(
                log.action.as_str(),
                "completed" | "postponed" | "skipped" | "timeout" | "interrupted"
            )
        {
            return Err(crate::errors::code("invalidBackup"));
        }
        let triggered = crate::settings::timestamp(&log.triggered_at)?;
        if let Some(responded) = &log.responded_at {
            if crate::settings::timestamp(responded)? < triggered {
                return Err(crate::errors::code("invalidBackup"));
            }
        }
    }

    crate::settings::timestamp(&data.exported_at)?;
    for (key, value) in &data.settings {
        crate::settings::validate(key, value)?;
    }

    Ok(())
}

fn get_backup_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let app_data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let backup_dir = app_data_dir.join("backups");
    std::fs::create_dir_all(&backup_dir).map_err(|e| e.to_string())?;
    Ok(backup_dir)
}

fn is_import_snapshot(path: &Path) -> bool {
    let Some(name) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("before-import-"))
        .and_then(|name| name.strip_suffix(".json"))
    else {
        return false;
    };
    let Some((stamp, id)) = name.split_at_checked(15) else {
        return false;
    };
    let Some(id) = id.strip_prefix('-') else {
        return false;
    };
    NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").is_ok()
        && Uuid::parse_str(id)
            .is_ok_and(|parsed| parsed.to_string() == id && parsed.get_version_num() == 4)
}

fn prune_backup_files(backup_dir: &Path, newest: &Path, keep_count: usize) -> Result<(), String> {
    // 只清理能确认来源和修改时间的文件。系统回拨或同秒写入时也要保住本次快照。
    let mut candidates = std::fs::read_dir(backup_dir)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if path == newest || !is_import_snapshot(&path) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            Some((metadata.modified().ok()?, path))
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable();
    let remove_count = candidates
        .len()
        .saturating_sub(keep_count.saturating_sub(1));
    for (_, path) in candidates.into_iter().take(remove_count) {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn create_import_backup(app: &AppHandle, conn: &Connection) -> Result<String, String> {
    let backup_dir = get_backup_dir(app)?;
    let timestamp = Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let backup_path = backup_dir.join(format!(
        "before-import-{}-{}.json",
        timestamp,
        Uuid::new_v4()
    ));
    let snapshot = collect_export_data(conn)?;
    write_backup(&backup_path, &snapshot)?;
    prune_backup_files(&backup_dir, &backup_path, 10)?;

    Ok(backup_path.to_string_lossy().into_owned())
}

/// 获取所有提醒
#[tauri::command]
pub fn get_reminders(db: State<'_, Database>) -> Result<Vec<Reminder>, String> {
    let conn = db.connection()?;
    read_reminders(&conn)
}

fn read_reminders(conn: &Connection) -> Result<Vec<Reminder>, String> {
    read_scheduled_reminders(conn, None)
}

pub(crate) fn read_scheduled_reminders(
    conn: &Connection,
    due_by: Option<&str>,
) -> Result<Vec<Reminder>, String> {
    // 分开准备两种查询，后台空闲时直接定位到期索引，不遍历未到期项。
    const SELECT: &str = "SELECT id, name, reminder_type, icon, message, interval_minutes, break_duration_minutes, break_notification_enabled, action_enabled, action_title, action_message, action_duration_seconds, action_completion_mode, enabled, next_trigger, created_at, updated_at, template_fields FROM reminders";
    static ALL: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| format!("{SELECT} ORDER BY created_at, rowid"));
    static DUE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        format!("{SELECT} WHERE enabled = 1 AND next_trigger <= ?1 ORDER BY created_at, rowid")
    });
    let mut stmt = conn
        .prepare_cached(if due_by.is_some() { &DUE } else { &ALL })
        .map_err(|e| e.to_string())?;

    let reminders = stmt
        .query_map(rusqlite::params_from_iter(due_by), |row| {
            Ok(Reminder {
                id: row.get(0)?,
                name: row.get(1)?,
                reminder_type: row.get(2)?,
                icon: row.get(3)?,
                message: row.get(4)?,
                interval_minutes: row.get(5)?,
                break_duration_minutes: row.get(6)?,
                break_notification_enabled: row.get::<_, i32>(7)? != 0,
                action_enabled: row.get::<_, i32>(8)? != 0,
                action_title: row.get(9)?,
                action_message: row.get(10)?,
                action_duration_seconds: row.get(11)?,
                action_completion_mode: row.get(12)?,
                enabled: row.get::<_, i32>(13)? != 0,
                next_trigger: row.get(14)?,
                created_at: row.get(15)?,
                updated_at: row.get(16)?,
                template_fields: row
                    .get::<_, Option<String>>(17)?
                    .map(|value| serde_json::from_str(&value).unwrap_or_default()),
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    Ok(reminders)
}

#[derive(Serialize)]
pub struct ReminderOverview {
    pub(crate) reminders: Vec<Reminder>,
    #[serde(flatten)]
    pub runtime: RuntimeSnapshot,
}

#[derive(Debug, Serialize)]
pub struct ReminderRuntime {
    state: &'static str,
    reason: Option<&'static str>,
    until: Option<String>,
}

#[derive(Serialize)]
pub struct RuntimeSnapshot {
    revision: u64,
    pub(crate) all_paused: bool,
    pub(crate) suppression: Option<ReminderRuntime>,
    countdowns: HashMap<String, i64>,
    states: HashMap<String, ReminderRuntime>,
}

static RUNTIME_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[tauri::command]
pub fn get_reminder_overview(
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
) -> Result<ReminderOverview, String> {
    let conn = db.connection()?;
    read_reminder_overview(
        &conn,
        scheduler.overview_queue(),
        Utc::now(),
        crate::fullscreen::is_foreground_window_fullscreen,
    )
}

pub(crate) fn read_reminder_overview(
    conn: &Connection,
    queue: crate::scheduler::QueueOverview,
    now: DateTime<Utc>,
    fullscreen: impl FnOnce() -> bool,
) -> Result<ReminderOverview, String> {
    let reminders = read_reminders(conn)?;
    let runtime = read_runtime(conn, &reminders, queue, now, fullscreen)?;
    Ok(ReminderOverview { reminders, runtime })
}

fn read_runtime(
    conn: &Connection,
    reminders: &[Reminder],
    queue: crate::scheduler::QueueOverview,
    now: chrono::DateTime<Utc>,
    fullscreen: impl FnOnce() -> bool,
) -> Result<RuntimeSnapshot, String> {
    let manual = all_reminders_paused(conn);
    let system = setting_timestamp(conn, SYSTEM_PAUSED_AT_KEY).is_some();
    let paused = manual || system;
    let suppression = if paused {
        Some(ReminderRuntime {
            state: "paused",
            reason: Some(if manual { "manual" } else { "system" }),
            until: None,
        })
    } else {
        crate::scheduler::dnd_status(conn, now, fullscreen).map(|(reason, until)| ReminderRuntime {
            state: "dnd",
            reason: Some(reason),
            until,
        })
    };
    let reference = if paused {
        schedule_base(conn, now)
    } else {
        now
    };
    let mut deadlines = conn
        .prepare_cached(
            "SELECT reminder_id, deadline FROM active_notifications WHERE started_at IS NOT NULL",
        )
        .map_err(|e| e.to_string())?;
    let deadlines: HashMap<String, String> = deadlines
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut countdowns = HashMap::new();
    let mut states = HashMap::new();
    for reminder in reminders {
        let deadline = deadlines
            .get(&reminder.id)
            .or(reminder.next_trigger.as_ref());
        let remaining = deadline
            .and_then(|value| crate::settings::timestamp(value).ok())
            .map(|time| (((time - reference).num_milliseconds() + 999) / 1000).max(0));
        if reminder.enabled {
            if let Some(seconds) = remaining {
                countdowns.insert(reminder.id.clone(), seconds);
            }
        }
        let state = if !reminder.enabled {
            "disabled"
        } else if paused {
            "paused"
        } else if deadlines.contains_key(&reminder.id) {
            "acting"
        } else if queue.current.as_deref() == Some(reminder.id.as_str()) {
            "notifying"
        } else if suppression.is_some() {
            "dnd"
        } else if queue.pending.contains(&reminder.id) {
            "queued"
        } else if remaining == Some(0) {
            "due"
        } else {
            "scheduled"
        };
        let suppressed = matches!(state, "paused" | "dnd");
        states.insert(
            reminder.id.clone(),
            ReminderRuntime {
                state,
                reason: if suppressed {
                    suppression.as_ref().and_then(|s| s.reason)
                } else {
                    None
                },
                until: if suppressed {
                    suppression.as_ref().and_then(|s| s.until.clone())
                } else {
                    None
                },
            },
        );
    }
    Ok(RuntimeSnapshot {
        revision: RUNTIME_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
        all_paused: paused,
        suppression,
        countdowns,
        states,
    })
}

/// 创建提醒
#[tauri::command]
pub fn create_reminder(
    db: State<'_, Database>,
    request: CreateReminderRequest,
) -> Result<Reminder, String> {
    validate_interval_minutes(request.interval_minutes)?;
    validate_required_text(&request.name, "提醒名称")?;
    validate_required_text(&request.message, "提醒内容")?;
    validate_reminder_metadata(&request.icon, request.action_completion_mode.as_deref())?;
    let requested_break_duration = request.break_duration_minutes.unwrap_or_else(|| {
        if request.reminder_type == "rest" {
            3
        } else {
            0
        }
    });
    let requested_break_notification = request
        .break_notification_enabled
        .unwrap_or(request.reminder_type == "rest");
    let requested_action_duration_seconds =
        request
            .action_duration_seconds
            .unwrap_or_else(|| match request.reminder_type.as_str() {
                "rest" => requested_break_duration.saturating_mul(60),
                "eye_care" => 20,
                "stand" => 900,
                _ => 0,
            });
    let requested_action_enabled = request.action_enabled.unwrap_or(
        requested_break_notification
            || request.reminder_type == "eye_care"
            || request.reminder_type == "stand",
    );
    let requested_action_title = request.action_title.unwrap_or_default();
    let requested_action_message = request.action_message.unwrap_or_default();
    let BreakSettings {
        break_duration_minutes,
        break_notification_enabled,
        action_enabled,
        action_title,
        action_message,
        action_duration_seconds,
        action_completion_mode,
    } = normalize_break_settings(
        &request.reminder_type,
        requested_break_duration,
        requested_break_notification,
        requested_action_enabled,
        requested_action_title,
        requested_action_message,
        requested_action_duration_seconds,
    )?;

    let conn = db.connection()?;
    let now = now_utc_string();
    let id = Uuid::new_v4().to_string();
    let enabled = request.enabled.unwrap_or(true);
    let next_trigger = if enabled {
        Some(build_next_trigger_for_state(
            &conn,
            request.interval_minutes,
        ))
    } else {
        None
    };

    conn.execute(
        "INSERT INTO reminders (id, name, reminder_type, icon, message, interval_minutes, break_duration_minutes, break_notification_enabled, action_enabled, action_title, action_message, action_duration_seconds, action_completion_mode, enabled, next_trigger, created_at, updated_at, template_fields) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, '[]')",
        params![&id, &request.name, &request.reminder_type, &request.icon, &request.message, request.interval_minutes, break_duration_minutes, break_notification_enabled as i32, action_enabled as i32, &action_title, &action_message, action_duration_seconds, &action_completion_mode, enabled as i32, &next_trigger, &now, &now],
    ).map_err(|e| e.to_string())?;

    Ok(Reminder {
        id,
        name: request.name,
        reminder_type: request.reminder_type,
        icon: request.icon,
        message: request.message,
        interval_minutes: request.interval_minutes,
        break_duration_minutes,
        break_notification_enabled,
        action_enabled,
        action_title,
        action_message,
        action_duration_seconds,
        action_completion_mode,
        enabled,
        next_trigger,
        created_at: now.clone(),
        updated_at: now,
        template_fields: Some(vec![]),
    })
}

/// 更新提醒
#[tauri::command]
pub fn update_reminder(
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    id: String,
    request: UpdateReminderRequest,
) -> Result<Reminder, String> {
    let updated = update_reminder_at(&mut *db.connection()?, &id, request, Utc::now())?;
    if !updated.enabled || updated.id != id {
        scheduler.release_notification(&id);
    }
    Ok(updated)
}

fn update_reminder_at(
    conn: &mut Connection,
    id: &str,
    request: UpdateReminderRequest,
    timestamp: DateTime<Utc>,
) -> Result<Reminder, String> {
    if let Some(interval_minutes) = request.interval_minutes {
        validate_interval_minutes(interval_minutes)?;
    }

    let conn = conn.transaction().map_err(|e| e.to_string())?;
    let now = timestamp.format("%Y-%m-%dT%H:%M:%S").to_string();
    let current = get_reminder_by_id(&conn, id)?;
    let template_fields = crate::template::after_edit(&current, &request);

    let name = request.name.unwrap_or(current.name);
    let reminder_type = request.reminder_type.unwrap_or(current.reminder_type);
    let icon = request.icon.unwrap_or(current.icon);
    let message = request.message.unwrap_or(current.message);
    validate_reminder_metadata(&icon, request.action_completion_mode.as_deref())?;
    validate_required_text(&name, "提醒名称")?;
    validate_required_text(&message, "提醒内容")?;
    let interval_minutes = request.interval_minutes.unwrap_or(current.interval_minutes);
    let requested_break_duration = request
        .break_duration_minutes
        .unwrap_or(current.break_duration_minutes);
    let requested_break_notification = request
        .break_notification_enabled
        .unwrap_or(current.break_notification_enabled);
    let requested_action_duration_seconds = request
        .action_duration_seconds
        .unwrap_or(current.action_duration_seconds);
    let requested_action_enabled = request.action_enabled.unwrap_or(current.action_enabled);
    let requested_action_title = request.action_title.unwrap_or(current.action_title);
    let requested_action_message = request.action_message.unwrap_or(current.action_message);
    let BreakSettings {
        break_duration_minutes,
        break_notification_enabled,
        action_enabled,
        action_title,
        action_message,
        action_duration_seconds,
        action_completion_mode,
    } = normalize_break_settings(
        &reminder_type,
        requested_break_duration,
        requested_break_notification,
        requested_action_enabled,
        requested_action_title,
        requested_action_message,
        requested_action_duration_seconds,
    )?;
    let enabled = request.enabled.unwrap_or(current.enabled);

    // 如果间隔改变或重新启用，重算 next_trigger
    let next_trigger = if enabled {
        if interval_minutes != current.interval_minutes || !current.enabled {
            Some(build_next_trigger_for_state_at(
                &conn,
                interval_minutes,
                timestamp,
            ))
        } else {
            current.next_trigger
        }
    } else {
        None
    };

    conn.execute(
        "UPDATE reminders SET name = ?1, reminder_type = ?2, icon = ?3, message = ?4, interval_minutes = ?5, break_duration_minutes = ?6, break_notification_enabled = ?7, action_enabled = ?8, action_title = ?9, action_message = ?10, action_duration_seconds = ?11, action_completion_mode = ?12, enabled = ?13, next_trigger = ?14, updated_at = ?15, template_fields = ?17 WHERE id = ?16",
        params![&name, &reminder_type, &icon, &message, interval_minutes, break_duration_minutes, break_notification_enabled as i32, action_enabled as i32, &action_title, &action_message, action_duration_seconds, &action_completion_mode, enabled as i32, &next_trigger, &now, &id, serde_json::to_string(&template_fields).unwrap()],
    ).map_err(|e| e.to_string())?;
    if !enabled {
        crate::lifecycle::interrupt_in_transaction(&conn, Some(id), timestamp)?;
    }
    let new_id = identity::detach(&conn, id, timestamp)?;
    let updated = get_reminder_by_id(&conn, new_id.as_deref().unwrap_or(id))?;
    conn.commit().map_err(|e| e.to_string())?;
    Ok(updated)
}

/// 删除提醒
#[tauri::command]
pub fn delete_reminder(
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    id: String,
) -> Result<(), String> {
    delete_reminder_at(&mut *db.connection()?, &id, Utc::now())?;
    scheduler.release_notification(&id);
    Ok(())
}

fn delete_reminder_at(conn: &mut Connection, id: &str, now: DateTime<Utc>) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    crate::lifecycle::interrupt_in_transaction(&tx, Some(id), now)?;
    tx.execute("DELETE FROM reminder_logs WHERE reminder_id = ?1", [id])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM reminders WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// 切换提醒启用/禁用
#[tauri::command]
pub fn toggle_reminder(
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    id: String,
) -> Result<Reminder, String> {
    let mut conn = db.connection()?;
    let reminder = toggle_reminder_at(&mut conn, &id, Utc::now())?;
    if !reminder.enabled {
        scheduler.release_notification(&id);
    }
    Ok(reminder)
}

fn toggle_reminder_at(
    conn: &mut Connection,
    id: &str,
    now: DateTime<Utc>,
) -> Result<Reminder, String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut reminder = get_reminder_by_id(&tx, id)?;
    reminder.enabled = !reminder.enabled;
    reminder.next_trigger = reminder
        .enabled
        .then(|| build_next_trigger_for_state_at(&tx, reminder.interval_minutes, now));
    reminder.updated_at = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    tx.execute(
        "UPDATE reminders SET enabled = ?1, next_trigger = ?2, updated_at = ?3 WHERE id = ?4",
        (
            reminder.enabled,
            &reminder.next_trigger,
            &reminder.updated_at,
            id,
        ),
    )
    .map_err(|e| e.to_string())?;
    if !reminder.enabled {
        crate::lifecycle::interrupt_in_transaction(&tx, Some(id), now)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(reminder)
}

/// 记录提醒响应
#[tauri::command]
pub fn respond_reminder(
    app: AppHandle,
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    reminder_id: String,
    notification_id: String,
    action: String,
    hold_notification: Option<bool>,
) -> Result<Option<crate::lifecycle::ActionProgress>, String> {
    validate_response_action(&action)?;
    scheduler.refresh_power()?;
    let conn = db.connection()?;
    validate_live_notification(&conn, &scheduler, &reminder_id, &notification_id)?;
    let current = get_reminder_by_id(&conn, &reminder_id)?;
    let result =
        crate::lifecycle::respond(&conn, &current, &notification_id, &action, None, Utc::now())?;
    // The backend decides whether this action has a countdown.
    let _ = hold_notification;
    if result.is_none() {
        scheduler.release_notification(&reminder_id);
    }
    let _ = app.emit("reminders:changed", ());
    Ok(result)
}

fn validate_live_notification(
    conn: &Connection,
    scheduler: &Scheduler,
    reminder_id: &str,
    notification_id: &str,
) -> Result<(), String> {
    if all_reminders_paused(conn)
        || setting_timestamp(conn, SYSTEM_PAUSED_AT_KEY).is_some()
        || !scheduler.is_current_notification(reminder_id, notification_id)
    {
        return Err(crate::errors::code("unavailable"));
    }
    Ok(())
}

#[tauri::command]
pub fn get_action_progress(
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    reminder_id: String,
    notification_id: String,
) -> Result<Option<crate::lifecycle::ActionProgress>, String> {
    scheduler.refresh_power()?;
    let conn = db.connection()?;
    validate_live_notification(&conn, &scheduler, &reminder_id, &notification_id)?;
    crate::lifecycle::progress(&conn, &notification_id, Utc::now())
}

/// 延后提醒
#[tauri::command]
pub fn postpone_reminder(
    app: AppHandle,
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    reminder_id: String,
    notification_id: String,
    minutes: i64,
) -> Result<(), String> {
    validate_interval_minutes(minutes)?;
    scheduler.refresh_power()?;
    let conn = db.connection()?;
    validate_live_notification(&conn, &scheduler, &reminder_id, &notification_id)?;
    let current = get_reminder_by_id(&conn, &reminder_id)?;
    crate::lifecycle::respond(
        &conn,
        &current,
        &notification_id,
        "postponed",
        Some(minutes),
        Utc::now(),
    )?;
    scheduler.release_notification(&reminder_id);
    let _ = app.emit("reminders:changed", ());
    Ok(())
}

/// 完成当前动作，并短暂保留完成反馈。
#[tauri::command]
pub fn release_notification(
    app: AppHandle,
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    reminder_id: String,
    notification_id: String,
    finish_break_now: Option<bool>,
) -> Result<(), String> {
    scheduler.refresh_power()?;
    let conn = db.connection()?;
    validate_live_notification(&conn, &scheduler, &reminder_id, &notification_id)?;
    if scheduler.is_completed_notification(&reminder_id, &notification_id) {
        return Ok(());
    }
    let current = get_reminder_by_id(&conn, &reminder_id)?;
    let reset_ids = crate::lifecycle::finish(
        &conn,
        &current,
        &notification_id,
        finish_break_now.unwrap_or(false),
        Utc::now(),
    )?;
    scheduler.drop_pending_reminders(&reset_ids);
    scheduler.complete_notification(&conn, &reminder_id, &notification_id);
    let _ = app.emit("reminders:changed", ());
    Ok(())
}

fn current_language(conn: &Connection) -> String {
    conn.query_row(
        "SELECT value FROM settings WHERE key = 'language'",
        [],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .unwrap_or_else(|| "zh-CN".to_string())
}

fn current_reminder_mode(conn: &Connection) -> String {
    conn.query_row(
        "SELECT value FROM settings WHERE key = 'reminder_mode'",
        [],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .map(|value| crate::normalize_reminder_mode(&value).to_string())
    .unwrap_or_else(|| "scientific".to_string())
}

fn reschedule_staggered_reminders_in_tx(
    tx: &Connection,
    target_ids: &[String],
    now: DateTime<Utc>,
) -> Result<(), String> {
    if target_ids.is_empty() {
        return Ok(());
    }
    let targets: HashSet<&str> = target_ids.iter().map(String::as_str).collect();
    let mut stmt = tx
        .prepare("SELECT id, reminder_type, interval_minutes FROM reminders WHERE enabled = 1")
        .map_err(|e| e.to_string())?;
    let enabled_rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let intervals = crate::EnabledIntervals::new(enabled_rows.iter().map(|r| r.2));
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();

    for (id, rtype, interval) in &enabled_rows {
        if !targets.contains(id.as_str()) {
            continue;
        }
        let delay = intervals.delay(rtype, *interval);
        let next_trigger = build_next_trigger_for_state_at(tx, delay, now);
        tx.execute(
            "UPDATE reminders SET next_trigger = ?1, updated_at = ?2 WHERE id = ?3",
            (&next_trigger, &now_str, id),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn apply_reminder_mode_at(
    conn: &mut Connection,
    mode: &str,
    now: DateTime<Utc>,
) -> Result<(Vec<String>, Vec<Reminder>), String> {
    crate::settings::validate("reminder_mode", mode)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('reminder_mode', ?1)",
        [mode],
    )
    .map_err(|e| e.to_string())?;

    let language = current_language(&tx);
    let specs = crate::default_reminder_specs(mode, &language);
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut updated_ids = Vec::new();

    for spec in specs {
        let exists: Option<i32> = tx
            .query_row(
                "SELECT enabled FROM reminders WHERE id = ?1 AND reminder_type = ?2",
                (spec.id, spec.reminder_type),
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(enabled) = exists else {
            continue;
        };
        let current = get_reminder_by_id(&tx, spec.id)?;
        let mut fields = crate::template::fields(&current);
        if spec.action_enabled {
            // 旧版关闭倒计时时会清空文案。重新启用时，仅补回空字段及其翻译标记。
            if current.action_title.is_empty() {
                fields.push("action_title".into());
            }
            if current.action_message.is_empty() {
                fields.push("action_message".into());
            }
        }
        crate::lifecycle::interrupt_in_transaction(&tx, Some(spec.id), now)?;
        tx.execute(
            "UPDATE reminders
             SET interval_minutes = ?1,
                 break_duration_minutes = ?2,
                 break_notification_enabled = ?3,
                 action_enabled = ?4,
                 action_duration_seconds = ?5,
                 updated_at = ?6,
                 action_title = CASE WHEN ?4 AND action_title = '' THEN ?8 ELSE action_title END,
                 action_message = CASE WHEN ?4 AND action_message = '' THEN ?9 ELSE action_message END,
                 template_fields = ?10
             WHERE id = ?7",
            (
                spec.interval_minutes,
                spec.break_duration_minutes,
                i32::from(spec.break_notification_enabled),
                i32::from(spec.action_enabled),
                spec.action_duration_seconds,
                &now_str,
                spec.id,
                spec.action_title,
                spec.action_message,
                serde_json::to_string(&fields).map_err(|e| e.to_string())?,
            ),
        )
        .map_err(|e| e.to_string())?;
        if enabled == 0 {
            tx.execute(
                "UPDATE reminders SET next_trigger = NULL WHERE id = ?1",
                [spec.id],
            )
            .map_err(|e| e.to_string())?;
        }
        updated_ids.push(spec.id.to_string());
    }

    reschedule_staggered_reminders_in_tx(&tx, &updated_ids, now)?;
    let reminders = read_reminders(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok((updated_ids, reminders))
}

fn set_standing_reminder_enabled_at(
    conn: &mut Connection,
    enabled: bool,
    now: DateTime<Utc>,
) -> Result<(bool, Reminder), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let language = current_language(&tx);
    let mode = current_reminder_mode(&tx);
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut should_release = identity::detach(&tx, "default-stand", now)?.is_some();
    let existing: Option<i32> = tx
        .query_row(
            "SELECT enabled FROM reminders WHERE id = 'default-stand'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    match existing {
        Some(_) => {
            if !enabled {
                crate::lifecycle::interrupt_in_transaction(&tx, Some("default-stand"), now)?;
                should_release = true;
            }
            tx.execute(
                "UPDATE reminders SET enabled = ?1, next_trigger = CASE WHEN ?1 = 0 THEN NULL ELSE next_trigger END, updated_at = ?2 WHERE id = 'default-stand'",
                (i32::from(enabled), &now_str),
            )
            .map_err(|e| e.to_string())?;
        }
        None => {
            let spec = crate::default_reminder_specs(&mode, &language)
                .into_iter()
                .find(|item| item.id == "default-stand")
                .expect("default-stand spec should exist");
            tx.execute(
                "INSERT INTO reminders (id, name, reminder_type, icon, message, interval_minutes, break_duration_minutes, break_notification_enabled, action_enabled, action_title, action_message, action_duration_seconds, action_completion_mode, enabled, next_trigger, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, ?15, ?16)",
                (
                    spec.id,
                    spec.name,
                    spec.reminder_type,
                    spec.icon,
                    spec.message,
                    spec.interval_minutes,
                    spec.break_duration_minutes,
                    i32::from(spec.break_notification_enabled),
                    i32::from(spec.action_enabled),
                    spec.action_title,
                    spec.action_message,
                    spec.action_duration_seconds,
                    spec.action_completion_mode,
                    i32::from(enabled),
                    &now_str,
                    &now_str,
                ),
            )
            .map_err(|e| e.to_string())?;
            crate::template::sync(&tx, &language).map_err(|e| e.to_string())?;
        }
    }

    if enabled {
        reschedule_staggered_reminders_in_tx(&tx, &["default-stand".to_string()], now)?;
    }

    let reminder = get_reminder_by_id(&tx, "default-stand")?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok((should_release, reminder))
}

fn reset_default_reminders_at(
    conn: &mut Connection,
    mode: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(Vec<String>, Vec<Reminder>), String> {
    let resolved_mode = match mode {
        Some(value) => {
            crate::settings::validate("reminder_mode", value)?;
            value.to_string()
        }
        None => current_reminder_mode(conn),
    };
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('reminder_mode', ?1)",
        [&resolved_mode],
    )
    .map_err(|e| e.to_string())?;

    let language = current_language(&tx);
    let specs = crate::default_reminder_specs(&resolved_mode, &language);
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut reset_ids = Vec::with_capacity(specs.len());

    for spec in specs {
        identity::detach(&tx, spec.id, now)?;
        let existing_enabled: Option<i32> = tx
            .query_row(
                "SELECT enabled FROM reminders WHERE id = ?1",
                [spec.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let target_enabled = if spec.id == "default-stand" {
            existing_enabled
                .map(|v| v != 0)
                .unwrap_or(spec.default_enabled)
        } else {
            spec.default_enabled
        };

        if existing_enabled.is_some() {
            crate::lifecycle::interrupt_in_transaction(&tx, Some(spec.id), now)?;
            tx.execute(
                "UPDATE reminders
                 SET name = ?1,
                     reminder_type = ?2,
                     icon = ?3,
                     message = ?4,
                     interval_minutes = ?5,
                     break_duration_minutes = ?6,
                     break_notification_enabled = ?7,
                     action_enabled = ?8,
                     action_title = ?9,
                     action_message = ?10,
                     action_duration_seconds = ?11,
                     action_completion_mode = ?12,
                     enabled = ?13,
                     next_trigger = NULL,
                     template_fields = NULL,
                     updated_at = ?14
                 WHERE id = ?15",
                (
                    spec.name,
                    spec.reminder_type,
                    spec.icon,
                    spec.message,
                    spec.interval_minutes,
                    spec.break_duration_minutes,
                    i32::from(spec.break_notification_enabled),
                    i32::from(spec.action_enabled),
                    spec.action_title,
                    spec.action_message,
                    spec.action_duration_seconds,
                    spec.action_completion_mode,
                    i32::from(target_enabled),
                    &now_str,
                    spec.id,
                ),
            )
            .map_err(|e| e.to_string())?;
        } else {
            tx.execute(
                "INSERT INTO reminders (id, name, reminder_type, icon, message, interval_minutes, break_duration_minutes, break_notification_enabled, action_enabled, action_title, action_message, action_duration_seconds, action_completion_mode, enabled, next_trigger, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, ?15, ?16)",
                (
                    spec.id,
                    spec.name,
                    spec.reminder_type,
                    spec.icon,
                    spec.message,
                    spec.interval_minutes,
                    spec.break_duration_minutes,
                    i32::from(spec.break_notification_enabled),
                    i32::from(spec.action_enabled),
                    spec.action_title,
                    spec.action_message,
                    spec.action_duration_seconds,
                    spec.action_completion_mode,
                    i32::from(target_enabled),
                    &now_str,
                    &now_str,
                ),
            )
            .map_err(|e| e.to_string())?;
        }

        reset_ids.push(spec.id.to_string());
    }

    crate::template::sync(&tx, &language).map_err(|e| e.to_string())?;
    reschedule_staggered_reminders_in_tx(&tx, &reset_ids, now)?;
    let reminders = read_reminders(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok((reset_ids, reminders))
}

#[tauri::command]
pub fn apply_reminder_mode(
    app: AppHandle,
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    mode: String,
) -> Result<Vec<Reminder>, String> {
    let (affected_ids, reminders) = {
        let mut conn = db.connection()?;
        apply_reminder_mode_at(&mut conn, &mode, Utc::now())?
    };
    for id in &affected_ids {
        scheduler.release_notification(id);
    }
    let _ = app.emit("settings:changed", ());
    let _ = app.emit("reminders:changed", ());
    Ok(reminders)
}

#[tauri::command]
pub fn set_standing_reminder_enabled(
    app: AppHandle,
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    enabled: bool,
) -> Result<Reminder, String> {
    let (should_release, reminder) = {
        let mut conn = db.connection()?;
        set_standing_reminder_enabled_at(&mut conn, enabled, Utc::now())?
    };
    if should_release {
        scheduler.release_notification("default-stand");
    }
    let _ = app.emit("reminders:changed", ());
    Ok(reminder)
}

#[tauri::command]
pub fn reset_default_reminders(
    app: AppHandle,
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    mode: Option<String>,
) -> Result<Vec<Reminder>, String> {
    let (affected_ids, reminders) = {
        let mut conn = db.connection()?;
        reset_default_reminders_at(&mut conn, mode.as_deref(), Utc::now())?
    };
    for id in &affected_ids {
        scheduler.release_notification(id);
    }
    let _ = app.emit("settings:changed", ());
    let _ = app.emit("reminders:changed", ());
    Ok(reminders)
}

/// 保存设置
#[tauri::command]
pub fn save_setting(
    app: AppHandle,
    db: State<'_, Database>,
    key: String,
    value: String,
) -> Result<(), String> {
    save_settings(app, db, HashMap::from([(key, value)]))
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    db: State<'_, Database>,
    settings: HashMap<String, String>,
) -> Result<(), String> {
    crate::settings::save_batch(&mut *db.connection()?, &settings)?;
    if let Some(language) = settings.get("language") {
        crate::refresh_tray_menu_text(&app, language);
    }
    let _ = app.emit("settings:changed", ());
    let _ = app.emit("reminders:changed", ());
    Ok(())
}

/// 获取设置
#[tauri::command]
pub fn get_setting(db: State<'_, Database>, key: String) -> Result<Option<String>, String> {
    let conn = db.connection()?;
    let result = conn.query_row("SELECT value FROM settings WHERE key = ?1", [&key], |row| {
        row.get::<_, String>(0)
    });

    match result {
        Ok(value) => Ok(Some(value)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// 获取所有设置
#[tauri::command]
pub fn get_all_settings(
    db: State<'_, Database>,
) -> Result<std::collections::HashMap<String, String>, String> {
    let conn = db.connection()?;
    let mut stmt = conn
        .prepare("SELECT key, value FROM settings")
        .map_err(|e| e.to_string())?;

    let settings = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<std::collections::HashMap<String, String>, _>>()
        .map_err(|e| e.to_string())?;

    Ok(settings)
}

#[tauri::command]
pub fn get_platform_capabilities() -> PlatformCapabilities {
    PlatformCapabilities::current()
}

/// 导出数据结构
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportData {
    pub version: String,
    pub exported_at: String,
    #[serde(deserialize_with = "deserialize_backup_reminders")]
    pub reminders: Vec<Reminder>,
    #[serde(default)]
    pub logs: Vec<ReminderLog>,
    pub settings: std::collections::HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontend_settings: Option<HashMap<String, serde_json::Value>>,
}

fn prepare_import_data(mut data: ExportData) -> Result<ExportData, String> {
    if let Some(frontend) = data.frontend_settings.take() {
        for (field, value) in frontend {
            let (key, expected) = match field.as_str() {
                "theme" => ("theme", "string"),
                "mascotStyle" => ("mascot_style", "string"),
                "notificationAppearance" => ("notification_appearance", "string"),
                "language" => ("language", "string"),
                "notificationDuration" => ("notification_duration", "number"),
                "postponeOptions" => ("postpone_options", "array"),
                "soundEnabled" => ("sound_enabled", "boolean"),
                "soundPreset" => ("sound_preset", "string"),
                "soundVolume" => ("sound_volume", "number"),
                _ => return Err(crate::errors::code("invalidBackup")),
            };
            let typed = match expected {
                "string" => value.is_string(),
                "number" => value.is_i64(),
                "array" => value.is_array(),
                "boolean" => value.is_boolean(),
                _ => false,
            };
            if !typed {
                return Err(crate::errors::params(
                    "invalidSetting",
                    serde_json::json!({"key": key}),
                ));
            }
            let text = value
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| value.to_string());
            crate::settings::validate(key, &text)?;
            // Database settings are authoritative; old frontend-only backups still work.
            data.settings.entry(key.to_string()).or_insert(text);
        }
    }
    identity::normalize_backup(&mut data)?;
    restore::normalize_legacy_dnd(&mut data)?;
    validate_import_data(&data)?;
    let normalize = |value: &str| {
        crate::settings::timestamp(value).map(|t| t.format("%Y-%m-%dT%H:%M:%S").to_string())
    };
    for reminder in &mut data.reminders {
        reminder.created_at = normalize(&reminder.created_at)?;
        reminder.updated_at = normalize(&reminder.updated_at)?;
        reminder.next_trigger = reminder
            .next_trigger
            .as_deref()
            .map(normalize)
            .transpose()?;
    }
    for log in &mut data.logs {
        log.triggered_at = normalize(&log.triggered_at)?;
        log.responded_at = log.responded_at.as_deref().map(normalize).transpose()?;
    }
    for key in [
        ALL_REMINDERS_PAUSED_AT_KEY,
        SYSTEM_PAUSED_AT_KEY,
        TEMP_DND_UNTIL_KEY,
    ] {
        if let Some(value) = data.settings.get_mut(key) {
            *value = normalize(value)?;
        }
    }
    Ok(data)
}

fn deserialize_backup_reminders<'de, D>(deserializer: D) -> Result<Vec<Reminder>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let values = Vec::<serde_json::Value>::deserialize(deserializer)?;
    values
        .into_iter()
        .map(|mut value| {
            if let Some(fields) = value.as_object_mut() {
                let kind = fields
                    .get("reminder_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                if !fields.contains_key("action_enabled") {
                    let enabled = kind == "eye_care"
                        || (kind == "rest"
                            && fields
                                .get("break_notification_enabled")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false));
                    fields.insert("action_enabled".into(), enabled.into());
                    fields.entry("action_duration_seconds").or_insert_with(|| {
                        (if !enabled {
                            0
                        } else if kind == "eye_care" {
                            20
                        } else {
                            0
                        })
                        .into()
                    });
                    if enabled
                        && kind == "rest"
                        && fields
                            .get("action_duration_seconds")
                            .and_then(|v| v.as_i64())
                            == Some(0)
                    {
                        let seconds = fields
                            .get("break_duration_minutes")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0)
                            .saturating_mul(60);
                        fields.insert("action_duration_seconds".into(), seconds.into());
                    }
                }
            }
            serde_json::from_value(value).map_err(serde::de::Error::custom)
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    #[default]
    Replace,
    Merge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportResult {
    pub mode: ImportMode,
    pub backup_path: String,
    pub reminders_imported: usize,
    pub logs_imported: usize,
    pub settings_imported: usize,
    pub skipped_logs: usize,
    pub autostart_sync_failed: bool,
    pub refresh_failed: bool,
}

// 只有主窗口可以发起操作。路径由原生对话框提供，备份正文不穿过前端。
fn choose_backup(window: &tauri::WebviewWindow, save: bool) -> Result<Option<PathBuf>, String> {
    if window.label() != "main" {
        return Err(crate::errors::code("unavailable"));
    }
    let dialog = window
        .dialog()
        .file()
        .set_parent(window)
        .add_filter("JSON", &["json"]);
    let selected = if save {
        dialog
            .set_file_name("time-remind-backup.json")
            .blocking_save_file()
    } else {
        dialog.blocking_pick_file()
    };
    selected
        .map(|file| {
            file.into_path()
                .map_err(|_| crate::errors::code("invalidBackup"))
        })
        .transpose()
}

fn export_selected(
    path: Option<PathBuf>,
    collect: impl FnOnce() -> Result<ExportData, String>,
) -> Result<bool, String> {
    let Some(path) = path else { return Ok(false) };
    validate_backup_file_path(&path)?;
    write_backup(&path, &collect()?)?;
    Ok(true)
}

#[tauri::command]
pub async fn export_data(window: tauri::WebviewWindow) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        export_selected(choose_backup(&window, true)?, || {
            let db = window.state::<Database>();
            let conn = db.connection()?;
            collect_export_data(&conn)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

fn import_reminders(
    conn: &Connection,
    reminders: &[Reminder],
    mode: &ImportMode,
) -> Result<(), String> {
    let reminder_insert_sql = if matches!(mode, ImportMode::Merge) {
        "INSERT OR REPLACE INTO reminders (id, name, reminder_type, icon, message, interval_minutes, break_duration_minutes, break_notification_enabled, action_enabled, action_title, action_message, action_duration_seconds, action_completion_mode, enabled, next_trigger, created_at, updated_at, template_fields) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"
    } else {
        "INSERT INTO reminders (id, name, reminder_type, icon, message, interval_minutes, break_duration_minutes, break_notification_enabled, action_enabled, action_title, action_message, action_duration_seconds, action_completion_mode, enabled, next_trigger, created_at, updated_at, template_fields) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"
    };

    let mut insert_reminder = conn
        .prepare(reminder_insert_sql)
        .map_err(|e| e.to_string())?;
    for reminder in reminders {
        let BreakSettings {
            break_duration_minutes,
            break_notification_enabled,
            action_enabled,
            action_title,
            action_message,
            action_duration_seconds,
            action_completion_mode,
        } = normalize_break_settings(
            &reminder.reminder_type,
            reminder.break_duration_minutes,
            reminder.break_notification_enabled,
            reminder.action_enabled,
            reminder.action_title.clone(),
            reminder.action_message.clone(),
            reminder.action_duration_seconds,
        )?;
        insert_reminder
            .execute(params![
                &reminder.id,
                &reminder.name,
                &reminder.reminder_type,
                &reminder.icon,
                &reminder.message,
                reminder.interval_minutes,
                break_duration_minutes,
                break_notification_enabled as i32,
                action_enabled as i32,
                &action_title,
                &action_message,
                action_duration_seconds,
                &action_completion_mode,
                reminder.enabled as i32,
                &reminder.next_trigger,
                &reminder.created_at,
                &reminder.updated_at,
                serde_json::to_string(&crate::template::fields(reminder)).unwrap(),
            ])
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[tauri::command]
pub async fn import_data(
    window: tauri::WebviewWindow,
    mode: ImportMode,
) -> Result<Option<ImportResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = choose_backup(&window, false)? else {
            return Ok(None);
        };
        let data = read_backup(&path)?;
        apply_backup(window.app_handle().clone(), data, mode).map(Some)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn apply_backup(
    app: AppHandle,
    data: ExportData,
    mode: ImportMode,
) -> Result<ImportResult, String> {
    let db = app.state::<Database>();
    let scheduler = app.state::<Scheduler>();
    let mut conn = db.connection()?;
    let backup_path = create_import_backup(&app, &conn)?;
    let (logs_imported, skipped_logs, settings_imported) =
        restore::apply(&mut conn, &data, &mode, Utc::now())?;

    scheduler.clear_committed_notifications(&conn);
    if all_reminders_paused(&conn) {
        crate::set_tray_visual_state(&app, crate::TrayVisualState::Muted);
    }
    let language = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'language'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap_or_else(|_| "en-US".into());
    let auto_start = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'auto_start'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap_or_default()
        == "true";
    drop(conn);
    let autostart_warning = reconcile_imported_autostart(&app, auto_start).err();
    if let Some(error) = &autostart_warning {
        crate::app_log::warn(format!("Imported autostart sync failed: {error}"));
    }
    // 事务已经提交，刷新失败只能提示重新加载，不能引导用户再次导入。
    crate::refresh_tray_menu_text(&app, &language);
    let settings_failed = app.emit("settings:changed", ()).is_err();
    let reminders_failed = app.emit("reminders:changed", ()).is_err();

    Ok(ImportResult {
        mode,
        backup_path,
        reminders_imported: data.reminders.len(),
        logs_imported,
        settings_imported,
        skipped_logs,
        autostart_sync_failed: autostart_warning.is_some(),
        refresh_failed: settings_failed || reminders_failed,
    })
}

fn reconcile_imported_autostart(app: &AppHandle, desired: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use tauri_plugin_autostart::ManagerExt;
        let autostart = app.autolaunch();
        crate::settings::reconcile_autostart(
            desired,
            || autostart.is_enabled().map_err(|e| e.to_string()),
            |enabled| {
                (if enabled {
                    autostart.enable()
                } else {
                    autostart.disable()
                })
                .map_err(|e| e.to_string())
            },
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, desired);
        Ok(())
    }
}

/// 批量切换所有提醒的启用状态
#[tauri::command]
pub fn toggle_all_reminders(
    app: AppHandle,
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    enabled: bool,
) -> Result<(), String> {
    let conn = db.connection()?;

    if enabled {
        resume_all_reminders(&conn)?;
        crate::set_tray_visual_state(&app, crate::TrayVisualState::Idle);
    } else {
        pause_all_reminders(&conn)?;
        scheduler.clear_committed_notifications(&conn);
        crate::set_tray_visual_state(&app, crate::TrayVisualState::Muted);
    }
    drop(conn);

    app.emit("reminders:changed", ())
        .map_err(|e| e.to_string())?;

    Ok(())
}

/// 设置临时免打扰
#[tauri::command]
pub fn set_temp_dnd(
    app: AppHandle,
    db: State<'_, Database>,
    scheduler: State<'_, Scheduler>,
    minutes: i64,
) -> Result<(), String> {
    let conn = db.connection()?;
    start_temp_dnd(&conn, minutes)?;

    scheduler.clear_committed_notifications(&conn);
    drop(conn);
    app.emit("reminders:changed", ())
        .map_err(|e| e.to_string())?;
    crate::set_tray_visual_state(&app, crate::TrayVisualState::Muted);

    Ok(())
}

/// 获取最近一次触发的提醒信息
#[tauri::command]
pub fn get_last_triggered(
    db: State<'_, Database>,
) -> Result<Option<HashMap<String, String>>, String> {
    let conn = db.connection()?;
    let result = conn.query_row(
        "SELECT r.name, r.icon, l.triggered_at
         FROM reminder_logs l
         JOIN reminders r ON r.id = l.reminder_id
         ORDER BY l.triggered_at DESC
         LIMIT 1",
        [],
        |row| {
            let mut map = HashMap::new();
            map.insert("name".to_string(), row.get::<_, String>(0)?);
            map.insert("icon".to_string(), row.get::<_, String>(1)?);
            map.insert("triggered_at".to_string(), row.get::<_, String>(2)?);
            Ok(map)
        },
    );

    match result {
        Ok(map) => Ok(Some(map)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn failed_system_resume_rolls_back_action_and_schedule_compensation_before_retry() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        let start = crate::settings::timestamp("2026-10-10T01:00:00").unwrap();
        conn.execute("INSERT INTO reminders (id,name,next_trigger,created_at,updated_at) VALUES ('one','One','2026-10-10T02:00:00','','')", []).unwrap();
        crate::lifecycle::shown(&conn, "one", "instance", start).unwrap();
        conn.execute("UPDATE active_notifications SET started_at = '2026-10-10T01:00:00', deadline = '2026-10-10T01:00:20'", []).unwrap();
        conn.execute(
            "INSERT INTO settings VALUES ('system_paused_at', '2026-10-10T01:00:00')",
            [],
        )
        .unwrap();
        conn.execute_batch("CREATE TRIGGER fail_schedule BEFORE UPDATE ON reminders BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        assert!(compensate_system_pause(&conn, start, start + Duration::minutes(1)).is_err());
        assert_eq!(
            crate::lifecycle::progress(&conn, "instance", start)
                .unwrap()
                .unwrap()
                .remaining_seconds,
            20
        );
        assert!(setting_timestamp(&conn, SYSTEM_PAUSED_AT_KEY).is_some());
        conn.execute_batch("DROP TRIGGER fail_schedule").unwrap();
        compensate_system_pause(&conn, start, start + Duration::minutes(1)).unwrap();
        assert_eq!(
            crate::lifecycle::progress(&conn, "instance", start)
                .unwrap()
                .unwrap()
                .remaining_seconds,
            80
        );
        assert!(setting_timestamp(&conn, SYSTEM_PAUSED_AT_KEY).is_none());
    }

    #[test]
    fn runtime_snapshot_distinguishes_due_queue_action_pause_and_dnd() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        let now = crate::settings::timestamp("2026-10-10T01:00:00").unwrap();
        conn.execute("INSERT INTO reminders (id,name,next_trigger,created_at,updated_at) VALUES ('one','One','2026-10-10T01:00:00','','')", []).unwrap();
        let reminders = read_reminders(&conn).unwrap();
        let read = |queue| read_runtime(&conn, &reminders, queue, now, || false).unwrap();
        let due = read(crate::scheduler::QueueOverview::default());
        assert_eq!(due.countdowns["one"], 0);
        assert_eq!(due.states["one"].state, "due");
        let queued = read(crate::scheduler::QueueOverview {
            current: None,
            pending: HashSet::from(["one".into()]),
        });
        assert_eq!(queued.states["one"].state, "queued");
        let shown = read(crate::scheduler::QueueOverview {
            current: Some("one".into()),
            pending: HashSet::new(),
        });
        assert_eq!(shown.states["one"].state, "notifying");
        crate::lifecycle::shown(&conn, "one", "instance", now).unwrap();
        conn.execute("UPDATE active_notifications SET started_at = '2026-10-10T01:00:00', deadline = '2026-10-10T01:00:20'", []).unwrap();
        let acting = read(crate::scheduler::QueueOverview::default());
        assert_eq!(
            (acting.states["one"].state, acting.countdowns["one"]),
            ("acting", 20)
        );
        assert!(acting.revision > shown.revision);
        conn.execute(
            "INSERT INTO settings VALUES ('system_paused_at','2026-10-10T01:00:00')",
            [],
        )
        .unwrap();
        let paused = read(crate::scheduler::QueueOverview::default());
        assert_eq!(paused.states["one"].state, "paused");
        assert!(paused.all_paused);
        conn.execute("DELETE FROM settings", []).unwrap();
        conn.execute("DELETE FROM active_notifications", [])
            .unwrap();
        conn.execute(
            "INSERT INTO settings VALUES ('temp_dnd_until','2026-10-10T01:30:00')",
            [],
        )
        .unwrap();
        let dnd = read(crate::scheduler::QueueOverview::default());
        assert_eq!(dnd.states["one"].state, "dnd");
        assert_eq!(
            dnd.states["one"].until.as_deref(),
            Some("2026-10-10T01:30:00")
        );
    }

    #[test]
    fn import_validates_legacy_frontend_settings_versions_and_log_times() {
        let db = Database::in_memory();
        let base = collect_export_data(&db.conn.lock().unwrap()).unwrap();
        for version in ["1.0", "1.1", "1.2"] {
            let mut data = base.clone();
            data.version = version.into();
            data.frontend_settings = Some(HashMap::from([
                ("soundVolume".into(), 0.into()),
                ("theme".into(), "dark".into()),
            ]));
            let imported = prepare_import_data(data).unwrap();
            assert_eq!(imported.settings["sound_volume"], "0");
            assert_eq!(imported.settings["theme"], "dark");
        }
        let mut future = base.clone();
        future.version = "99".into();
        assert!(prepare_import_data(future).is_err());
        let mut bad = base.clone();
        bad.frontend_settings = Some(HashMap::from([(
            "notificationDuration".into(),
            "NaN".into(),
        )]));
        assert!(prepare_import_data(bad).is_err());
        let mut log = ReminderLog {
            id: "id".into(),
            reminder_id: "reminder".into(),
            action: "completed".into(),
            triggered_at: "2026-10-10T09:00:00+08:00".into(),
            responded_at: Some("2026-10-10T01:01:00Z".into()),
        };
        let mut data = base.clone();
        data.logs.push(log.clone());
        assert_eq!(
            prepare_import_data(data).unwrap().logs[0].triggered_at,
            "2026-10-10T01:00:00"
        );
        for (action, triggered, responded) in [
            ("invented", "2026-10-10T01:00:00", "2026-10-10T01:01:00"),
            ("completed", "invalid", "2026-10-10T01:01:00"),
            ("completed", "2026-10-10T01:01:00", "2026-10-10T01:00:00"),
        ] {
            log.action = action.into();
            log.triggered_at = triggered.into();
            log.responded_at = Some(responded.into());
            let mut data = base.clone();
            data.logs.push(log.clone());
            assert!(prepare_import_data(data).is_err());
        }
    }

    #[test]
    fn explicit_action_switch_is_respected_for_every_reminder_type() {
        for kind in ["rest", "eye_care", "drink", "custom"] {
            for enabled in [false, true] {
                let result = normalize_break_settings(
                    kind,
                    if enabled { 5 } else { 0 },
                    true,
                    enabled,
                    String::new(),
                    String::new(),
                    if enabled { 300 } else { 0 },
                )
                .unwrap();
                assert_eq!(result.action_enabled, enabled, "{kind}");
                assert_eq!(
                    result.action_duration_seconds,
                    if enabled { 300 } else { 0 }
                );
            }
            assert!(normalize_break_settings(
                kind,
                5,
                false,
                true,
                String::new(),
                String::new(),
                0
            )
            .is_err());
        }
    }

    #[test]
    fn backup_distinguishes_missing_action_switch_from_explicit_false() {
        let base = serde_json::json!({"version":"1.2", "exported_at":"", "settings":{},
            "reminders":[{"id":"eye", "name":"Eye", "reminder_type":"eye_care", "icon":"eye_care",
                "message":"Look away", "interval_minutes":20, "enabled":true, "created_at":"", "updated_at":""}]});
        let legacy: ExportData = serde_json::from_value(base.clone()).unwrap();
        assert!(legacy.reminders[0].action_enabled);
        assert_eq!(legacy.reminders[0].action_duration_seconds, 20);
        let mut explicit = base;
        explicit["reminders"][0]["action_enabled"] = false.into();
        let imported: ExportData = serde_json::from_value(explicit).unwrap();
        assert!(!imported.reminders[0].action_enabled);
        assert_eq!(imported.reminders[0].action_duration_seconds, 0);
    }

    #[test]
    fn reminder_writes_reject_values_that_cannot_round_trip_through_backups() {
        assert!(validate_required_text(&"n".repeat(1025), "提醒名称").is_err());
        assert!(validate_reminder_metadata("custom", Some("manual")).is_err());
        assert!(normalize_break_settings(
            "unknown",
            0,
            false,
            false,
            String::new(),
            String::new(),
            0
        )
        .is_err());
        assert!(normalize_break_settings(
            "rest",
            i64::MAX,
            true,
            true,
            String::new(),
            String::new(),
            i64::MAX.saturating_mul(60)
        )
        .is_err());
    }

    #[test]
    fn accepts_json_backup_file_path() {
        assert!(validate_backup_file_path(Path::new("backup.JSON")).is_ok());
    }

    #[test]
    fn rejects_non_json_backup_file_path() {
        let error = validate_backup_file_path(Path::new("backup.txt"))
            .expect_err("non-json path should be rejected");

        assert_eq!(error, crate::errors::code("backupExtension"));
    }

    #[test]
    fn rejects_oversized_backup_content() {
        let content = "x".repeat(MAX_BACKUP_FILE_BYTES as usize + 1);
        let error =
            validate_backup_content_size(&content).expect_err("oversized content should fail");

        assert_eq!(
            error,
            crate::errors::params("backupTooLarge", serde_json::json!({"max": 64}))
        );
    }

    #[test]
    fn large_history_backup_round_trips_through_file_commands() {
        let db = Database::in_memory();
        db.conn.lock().unwrap().execute(
            "INSERT INTO reminders (id, name, message, created_at, updated_at) VALUES ('reminder-id', 'Reminder', 'Take a break', '2026-10-10T01:00:00', '2026-10-10T01:00:00')", []
        ).unwrap();
        let mut data = collect_export_data(&db.conn.lock().unwrap()).unwrap();
        for i in 0..210_000 {
            data.logs.push(ReminderLog {
                id: format!("history-log-{i:06}"),
                reminder_id: "reminder-id".into(),
                action: "completed".into(),
                triggered_at: "2026-10-10T01:00:00".into(),
                responded_at: Some("2026-10-10T01:00:20".into()),
            });
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        write_backup(&path, &data).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 2 * 1024 * 1024);
        drop(data);
        let restored = read_backup(&path).unwrap();
        assert_eq!(restored.logs.len(), 210_000);
    }

    #[test]
    fn cancelled_or_invalid_export_does_not_read_history() {
        assert!(!export_selected(None, || panic!("取消后不应读取数据")).unwrap());
        assert!(export_selected(Some("backup.txt".into()), || panic!(
            "路径无效时不应读取数据"
        ))
        .is_err());
    }

    #[test]
    fn interrupted_write_preserves_previous_backup_and_removes_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("backup.json");
        std::fs::write(&path, b"previous").unwrap();
        assert!(replace_backup(&path, |file| {
            file.write_all(b"partial")?;
            Err(std::io::Error::other("disk full"))
        })
        .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        replace_backup(&path, |file| file.write_all(b"complete")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"complete");
    }

    #[test]
    fn selected_backup_rejects_invalid_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("backup.json");
        std::fs::write(&path, br#"{"version":"private"}"#).unwrap();
        assert_eq!(
            read_backup(&path).unwrap_err(),
            crate::errors::code("invalidBackup")
        );
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_BACKUP_FILE_BYTES + 1)
            .unwrap();
        assert_eq!(
            read_backup(&path).unwrap_err(),
            crate::errors::params("backupTooLarge", serde_json::json!({"max":64}))
        );
    }

    #[test]
    fn rejects_import_with_empty_reminder_message() {
        let reminder = Reminder {
            id: "broken".to_string(),
            template_fields: None,
            name: "Broken reminder".to_string(),
            reminder_type: "custom".to_string(),
            icon: "custom".to_string(),
            message: " ".to_string(),
            interval_minutes: 30,
            break_duration_minutes: 0,
            break_notification_enabled: false,
            action_enabled: false,
            action_title: String::new(),
            action_message: String::new(),
            action_duration_seconds: 0,
            action_completion_mode: "auto".to_string(),
            enabled: true,
            next_trigger: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let data = ExportData {
            version: "1.2".to_string(),
            exported_at: String::new(),
            reminders: vec![reminder],
            logs: Vec::new(),
            settings: HashMap::new(),
            frontend_settings: None,
        };

        let error = validate_import_data(&data).expect_err("empty message should fail");

        assert_eq!(error, crate::errors::code("invalidBackup"));
    }

    #[test]
    fn backup_import_preserves_custom_fields_and_infers_only_legacy_builtin_fields() {
        let source = Database::in_memory();
        let mut conn = source.conn.lock().unwrap();
        crate::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
        conn.execute(
            "UPDATE reminders SET template_fields = '[]' WHERE id = 'default-drink'",
            [],
        )
        .unwrap();
        conn.execute("UPDATE reminders SET template_fields = NULL, name = 'Custom rest' WHERE id = 'default-rest'", []).unwrap();
        let backup = collect_export_data(&conn).unwrap();
        let backup: ExportData =
            serde_json::from_str(&serde_json::to_string(&backup).unwrap()).unwrap();
        let backup = prepare_import_data(backup).unwrap();
        for mode in [ImportMode::Replace, ImportMode::Merge] {
            let destination = Database::in_memory();
            let conn = destination.conn.lock().unwrap();
            import_reminders(&conn, &backup.reminders, &mode).unwrap();
            crate::template::sync(&conn, "en-US").unwrap();
            let rest = get_reminder_by_id(&conn, "default-rest").unwrap();
            assert_eq!(rest.name, "Custom rest");
            assert_eq!(
                rest.message,
                crate::reminder_template_text("en-US").rest_message
            );
            let drink = get_reminder_by_id(&conn, "default-drink").unwrap();
            assert_eq!(
                drink.name,
                crate::reminder_template_text("zh-CN").drink_name
            );
            assert_eq!(drink.template_fields, Some(vec![]));
            let exported = collect_export_data(&conn).unwrap();
            assert!(exported
                .reminders
                .iter()
                .all(|reminder| reminder.template_fields.is_some()));
        }
    }

    fn prepare_pause_test_db() -> Connection {
        let conn = Connection::open_in_memory().expect("test database should open");
        conn.execute_batch(
            "
            CREATE TABLE reminders (
                id TEXT PRIMARY KEY,
                interval_minutes INTEGER NOT NULL,
                enabled INTEGER NOT NULL,
                next_trigger TEXT,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )
        .expect("test schema should be created");
        conn.execute_batch(crate::lifecycle::SCHEMA).unwrap();
        conn
    }

    #[test]
    fn manual_and_system_pause_overlap_is_compensated_once_in_every_order() {
        let base = NaiveDateTime::parse_from_str("2026-09-20T10:00:00", "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_utc();
        // Event offsets in minutes: manual start/end and system start/end.
        for (manual_start, manual_end, system_start, system_end) in [
            (0, 30, 10, 20),
            (0, 20, 10, 30),
            (10, 30, 0, 20),
            (10, 20, 0, 30),
            (0, 10, 20, 30),
            (20, 30, 0, 10),
            (0, 30, 0, 30),
        ] {
            let conn = prepare_pause_test_db();
            conn.execute(
                "INSERT INTO reminders VALUES ('test', 20, 1, '2026-09-20T10:05:00', '')",
                [],
            )
            .unwrap();
            let mut events = vec![
                (manual_start, 0),
                (manual_end, 1),
                (system_start, 2),
                (system_end, 3),
            ];
            events.sort();
            for (offset, kind) in events {
                let at = base + Duration::minutes(offset);
                match kind {
                    0 => {
                        conn.execute(
                            "INSERT OR REPLACE INTO settings VALUES (?1, 'true')",
                            [ALL_REMINDERS_PAUSED_KEY],
                        )
                        .unwrap();
                        conn.execute(
                            "INSERT OR REPLACE INTO settings VALUES (?1, ?2)",
                            (
                                ALL_REMINDERS_PAUSED_AT_KEY,
                                at.format("%Y-%m-%dT%H:%M:%S").to_string(),
                            ),
                        )
                        .unwrap();
                    }
                    1 => resume_all_reminders_at(&conn, at).unwrap(),
                    2 => {
                        conn.execute(
                            "INSERT OR REPLACE INTO settings VALUES (?1, ?2)",
                            (
                                SYSTEM_PAUSED_AT_KEY,
                                at.format("%Y-%m-%dT%H:%M:%S").to_string(),
                            ),
                        )
                        .unwrap();
                    }
                    3 => compensate_system_pause(&conn, base + Duration::minutes(system_start), at)
                        .unwrap(),
                    _ => unreachable!(),
                }
            }
            let overlap = (manual_end.min(system_end) - manual_start.max(system_start)).max(0);
            let total = manual_end - manual_start + system_end - system_start - overlap;
            let next: String = conn
                .query_row("SELECT next_trigger FROM reminders", [], |row| row.get(0))
                .unwrap();
            assert_eq!(
                next,
                (base + Duration::minutes(5 + total))
                    .format("%Y-%m-%dT%H:%M:%S")
                    .to_string(),
                "manual {manual_start}..{manual_end}, system {system_start}..{system_end}"
            );
        }
    }

    #[test]
    fn system_resume_preserves_remaining_time_and_repairs_missing_schedule() {
        let conn = prepare_pause_test_db();
        conn.execute("INSERT INTO reminders VALUES ('scheduled', 20, 1, '2026-09-20T10:05:00', ''), ('missing', 20, 1, NULL, '')", []).unwrap();
        let start = NaiveDateTime::parse_from_str("2026-09-20T10:00:00", "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_utc();
        compensate_system_pause(&conn, start, start + Duration::minutes(30)).unwrap();
        for (id, expected) in [
            ("scheduled", "2026-09-20T10:35:00"),
            ("missing", "2026-09-20T10:50:00"),
        ] {
            let next: String = conn
                .query_row(
                    "SELECT next_trigger FROM reminders WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(next, expected);
        }
    }

    #[test]
    fn pause_all_preserves_individual_enabled_state() {
        let conn = prepare_pause_test_db();
        conn.execute(
            "INSERT INTO reminders (id, interval_minutes, enabled, next_trigger, updated_at) VALUES ('on', 20, 1, '2026-07-01T10:20:00', ''), ('off', 30, 0, NULL, '')",
            [],
        )
        .expect("test reminders should be inserted");

        pause_all_reminders(&conn).expect("pause should succeed");

        let states = conn
            .prepare("SELECT id, enabled, next_trigger FROM reminders ORDER BY id")
            .expect("query should prepare")
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i32>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .expect("query should run")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows should collect");

        assert_eq!(
            states,
            vec![
                ("off".to_string(), 0, None),
                ("on".to_string(), 1, Some("2026-07-01T10:20:00".to_string())),
            ]
        );
        assert!(all_reminders_paused(&conn));
    }

    #[test]
    fn repeated_pause_preserves_the_original_baseline() {
        let conn = prepare_pause_test_db();
        conn.execute(
            "INSERT INTO reminders VALUES ('test', 20, 1, '2026-09-20T10:05:00', '')",
            [],
        )
        .unwrap();
        pause_all_reminders(&conn).unwrap();
        conn.execute(
            "UPDATE settings SET value = '2026-09-20T10:00:00' WHERE key = ?1",
            [ALL_REMINDERS_PAUSED_AT_KEY],
        )
        .unwrap();
        pause_all_reminders(&conn).unwrap();
        pause_all_reminders(&conn).unwrap();
        let start = setting_timestamp(&conn, ALL_REMINDERS_PAUSED_AT_KEY).unwrap();
        assert_eq!(
            start.format("%Y-%m-%dT%H:%M:%S").to_string(),
            "2026-09-20T10:00:00"
        );
        resume_all_reminders_at(&conn, start + Duration::minutes(30)).unwrap();
        let next: String = conn
            .query_row("SELECT next_trigger FROM reminders", [], |row| row.get(0))
            .unwrap();
        assert_eq!(next, "2026-09-20T10:35:00");
    }

    #[test]
    fn resume_preserves_individually_disabled_reminders_even_when_all_are_off() {
        for paused in [false, true] {
            let conn = prepare_pause_test_db();
            conn.execute("INSERT INTO reminders VALUES ('off', 20, 0, NULL, '')", [])
                .unwrap();
            if paused {
                pause_all_reminders(&conn).unwrap();
            }
            resume_all_reminders(&conn).unwrap();
            resume_all_reminders(&conn).unwrap();
            let (enabled, next): (bool, Option<String>) = conn
                .query_row("SELECT enabled, next_trigger FROM reminders", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .unwrap();
            assert!(!enabled);
            assert!(next.is_none());
            assert!(!all_reminders_paused(&conn));
        }
    }

    #[test]
    fn resume_without_a_pause_timestamp_does_not_guess_legacy_enabled_state() {
        let conn = prepare_pause_test_db();
        conn.execute("INSERT INTO reminders VALUES ('off', 20, 0, NULL, '')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO settings VALUES (?1, 'true')",
            [ALL_REMINDERS_PAUSED_KEY],
        )
        .unwrap();
        resume_all_reminders(&conn).unwrap();
        let enabled: bool = conn
            .query_row("SELECT enabled FROM reminders", [], |row| row.get(0))
            .unwrap();
        assert!(!enabled);
        assert!(!all_reminders_paused(&conn));
    }

    #[test]
    fn repeated_resume_does_not_shift_schedule_twice_or_enable_disabled_items() {
        let conn = prepare_pause_test_db();
        conn.execute("INSERT INTO reminders VALUES ('on', 20, 1, '2026-09-20T10:05:00', ''), ('off', 20, 0, NULL, '')", []).unwrap();
        pause_all_reminders(&conn).unwrap();
        conn.execute(
            "UPDATE settings SET value = '2026-09-20T10:00:00' WHERE key = ?1",
            [ALL_REMINDERS_PAUSED_AT_KEY],
        )
        .unwrap();
        let now = NaiveDateTime::parse_from_str("2026-09-20T10:30:00", "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_utc();
        resume_all_reminders_at(&conn, now).unwrap();
        resume_all_reminders_at(&conn, now + Duration::minutes(10)).unwrap();
        let next: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'on'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(next, "2026-09-20T10:35:00");
        let enabled: bool = conn
            .query_row(
                "SELECT enabled FROM reminders WHERE id = 'off'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!enabled);
    }

    #[test]
    fn temp_dnd_keeps_enabled_reminders_staggered() {
        let conn = prepare_pause_test_db();
        conn.execute(
            "INSERT INTO reminders (id, interval_minutes, enabled, next_trigger, updated_at) VALUES ('drink', 90, 1, '2026-07-01T10:10:00', ''), ('eye', 20, 1, '2026-07-01T10:35:00', '')",
            [],
        )
        .expect("test reminders should be inserted");
        let now = Utc
            .with_ymd_and_hms(2026, 7, 1, 10, 0, 0)
            .single()
            .expect("fixed test time should be valid");
        let resume_at = now + Duration::hours(1);

        shift_enabled_reminder_schedule_for_temp_dnd(&conn, 3600, now, resume_at)
            .expect("temporary dnd should shift reminder schedules");

        let schedules = conn
            .prepare("SELECT id, next_trigger FROM reminders ORDER BY id")
            .expect("query should prepare")
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .expect("query should run")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows should collect");

        assert_eq!(
            schedules,
            vec![
                ("drink".to_string(), "2026-07-01T11:10:00".to_string()),
                ("eye".to_string(), "2026-07-01T11:35:00".to_string()),
            ]
        );
    }

    #[test]
    fn temp_dnd_reschedules_overdue_reminders_after_the_next_interval() {
        let conn = prepare_pause_test_db();
        conn.execute(
            "INSERT INTO reminders (id, interval_minutes, enabled, next_trigger, updated_at) VALUES ('due', 20, 1, '2026-07-01T09:59:00', '')",
            [],
        )
        .expect("test reminder should be inserted");
        let now = Utc
            .with_ymd_and_hms(2026, 7, 1, 10, 0, 0)
            .single()
            .expect("fixed test time should be valid");
        let resume_at = now + Duration::hours(1);

        shift_enabled_reminder_schedule_for_temp_dnd(&conn, 3600, now, resume_at)
            .expect("temporary dnd should reset overdue reminder");

        let next_trigger: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'due'",
                [],
                |row| row.get(0),
            )
            .expect("reminder should exist");

        assert_eq!(next_trigger, "2026-07-01T11:20:00");
    }

    #[test]
    fn new_or_reenabled_schedule_uses_the_frozen_pause_clock() {
        let conn = prepare_pause_test_db();
        let start = NaiveDateTime::parse_from_str("2026-09-20T10:00:00", "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_utc();
        conn.execute("INSERT INTO settings VALUES ('all_reminders_paused', 'true'), ('all_reminders_paused_at', '2026-09-20T10:00:00')", []).unwrap();
        let next = build_next_trigger_from(schedule_base(&conn, start + Duration::minutes(15)), 20);
        conn.execute(
            "INSERT INTO reminders VALUES ('new', 20, 1, ?1, '')",
            [&next],
        )
        .unwrap();
        resume_all_reminders_at(&conn, start + Duration::minutes(30)).unwrap();
        let next: String = conn
            .query_row("SELECT next_trigger FROM reminders", [], |row| row.get(0))
            .unwrap();
        assert_eq!(next, "2026-09-20T10:50:00");
    }

    #[test]
    fn new_schedule_uses_the_earliest_active_pause_and_normal_clock_after_resume() {
        let conn = prepare_pause_test_db();
        let now = Utc::now();
        let manual = now - Duration::minutes(30);
        let system = now - Duration::minutes(20);
        conn.execute(
            "INSERT INTO settings VALUES ('all_reminders_paused', 'true')",
            [],
        )
        .unwrap();
        for (key, start) in [
            (ALL_REMINDERS_PAUSED_AT_KEY, manual),
            (SYSTEM_PAUSED_AT_KEY, system),
        ] {
            conn.execute(
                "INSERT INTO settings VALUES (?1, ?2)",
                (key, start.format("%Y-%m-%dT%H:%M:%S").to_string()),
            )
            .unwrap();
        }
        assert_eq!(schedule_base(&conn, now).timestamp(), manual.timestamp());
        resume_all_reminders_at(&conn, now).unwrap();
        assert_eq!(schedule_base(&conn, now).timestamp(), system.timestamp());
        compensate_system_pause(&conn, system, now).unwrap();
        assert_eq!(schedule_base(&conn, now), now);
    }

    #[test]
    fn temporary_dnd_overlap_is_compensated_once_for_manual_and_system_pauses() {
        let base = NaiveDateTime::parse_from_str("2026-09-20T10:00:00", "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_utc();
        for manual in [false, true] {
            for (dnd_start, dnd_end, pause_start, pause_end) in [
                (0, 30, 0, 30),
                (10, 40, 0, 30),
                (0, 30, 10, 40),
                (10, 20, 0, 40),
                (0, 40, 10, 20),
                (0, 10, 20, 30),
            ] {
                let conn = prepare_pause_test_db();
                conn.execute(
                    "INSERT INTO reminders VALUES ('test', 120, 1, '2026-09-20T12:00:00', '')",
                    [],
                )
                .unwrap();
                let mut events = vec![(dnd_start, 0), (pause_start, 1), (pause_end, 2)];
                events.sort();
                for (offset, kind) in events {
                    let at = base + Duration::minutes(offset);
                    match kind {
                        0 => start_temp_dnd_at(&conn, dnd_end - dnd_start, at).unwrap(),
                        1 => {
                            let key = if manual {
                                ALL_REMINDERS_PAUSED_AT_KEY
                            } else {
                                SYSTEM_PAUSED_AT_KEY
                            };
                            conn.execute(
                                "INSERT OR REPLACE INTO settings VALUES (?1, ?2)",
                                (key, at.format("%Y-%m-%dT%H:%M:%S").to_string()),
                            )
                            .unwrap();
                            if manual {
                                conn.execute("INSERT OR REPLACE INTO settings VALUES ('all_reminders_paused', 'true')", []).unwrap();
                            }
                        }
                        2 => {
                            if manual {
                                resume_all_reminders_at(&conn, at).unwrap();
                            } else {
                                compensate_system_pause(
                                    &conn,
                                    base + Duration::minutes(pause_start),
                                    at,
                                )
                                .unwrap();
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                let overlap = (dnd_end.min(pause_end) - dnd_start.max(pause_start)).max(0);
                let total = dnd_end - dnd_start + pause_end - pause_start - overlap;
                let next: String = conn
                    .query_row("SELECT next_trigger FROM reminders", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(
                    next,
                    (base + Duration::minutes(120 + total))
                        .format("%Y-%m-%dT%H:%M:%S")
                        .to_string(),
                    "manual={manual}, dnd={dnd_start}..{dnd_end}, pause={pause_start}..{pause_end}"
                );
            }
        }
    }

    #[test]
    fn new_schedule_and_multiple_dnd_periods_during_manual_pause_keep_one_interval() {
        let conn = prepare_pause_test_db();
        let base = NaiveDateTime::parse_from_str("2026-09-20T10:00:00", "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_utc();
        conn.execute("INSERT INTO settings VALUES ('all_reminders_paused', 'true'), ('all_reminders_paused_at', '2026-09-20T10:00:00')", []).unwrap();
        start_temp_dnd_at(&conn, 10, base + Duration::minutes(5)).unwrap();
        start_temp_dnd_at(&conn, 10, base + Duration::minutes(20)).unwrap();
        start_temp_dnd_at(&conn, 10, base + Duration::minutes(25)).unwrap();
        let next = build_next_trigger_for_state_at(&conn, 20, base + Duration::minutes(30));
        conn.execute(
            "INSERT INTO reminders VALUES ('new', 20, 1, ?1, '')",
            [&next],
        )
        .unwrap();
        resume_all_reminders_at(&conn, base + Duration::minutes(40)).unwrap();
        let next: String = conn
            .query_row("SELECT next_trigger FROM reminders", [], |row| row.get(0))
            .unwrap();
        assert_eq!(next, "2026-09-20T11:00:00");
    }

    #[test]
    fn new_schedule_during_dnd_starts_its_interval_after_dnd() {
        let conn = prepare_pause_test_db();
        let base = Utc::now();
        start_temp_dnd_at(&conn, 30, base).unwrap();
        let next = build_next_trigger_for_state_at(&conn, 20, base + Duration::minutes(15));
        assert_eq!(
            next,
            (base + Duration::minutes(50))
                .format("%Y-%m-%dT%H:%M:%S")
                .to_string()
        );
    }

    #[test]
    fn importing_a_paused_schedule_preserves_remaining_time() {
        let conn = prepare_pause_test_db();
        let now = Utc::now();
        let start = now - Duration::hours(1);
        let next = (start + Duration::minutes(5))
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        conn.execute(
            "INSERT INTO reminders VALUES ('test', 20, 1, ?1, '')",
            [&next],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO settings VALUES ('all_reminders_paused', 'true')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO settings VALUES (?1, ?2)",
            (
                ALL_REMINDERS_PAUSED_AT_KEY,
                start.format("%Y-%m-%dT%H:%M:%S").to_string(),
            ),
        )
        .unwrap();
        restore::repair_schedule(&conn, start, now, &["test"]).unwrap();
        let preserved: String = conn
            .query_row("SELECT next_trigger FROM reminders", [], |row| row.get(0))
            .unwrap();
        assert_eq!(preserved, next);
        resume_all_reminders_at(&conn, now).unwrap();
        let next: String = conn
            .query_row("SELECT next_trigger FROM reminders", [], |row| row.get(0))
            .unwrap();
        let next = NaiveDateTime::parse_from_str(&next, "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_utc();
        assert!((next - now - Duration::minutes(5)).num_seconds().abs() <= 1);
    }

    #[test]
    fn missing_imported_schedule_is_repaired_against_the_pause_baseline() {
        let conn = prepare_pause_test_db();
        let now = Utc::now();
        let start = now - Duration::hours(1);
        conn.execute("INSERT INTO reminders VALUES ('test', 20, 1, NULL, '')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO settings VALUES ('all_reminders_paused', 'true')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO settings VALUES (?1, ?2)",
            (
                ALL_REMINDERS_PAUSED_AT_KEY,
                start.format("%Y-%m-%dT%H:%M:%S").to_string(),
            ),
        )
        .unwrap();
        restore::repair_schedule(&conn, start, now, &["test"]).unwrap();
        resume_all_reminders_at(&conn, now).unwrap();
        let next: String = conn
            .query_row("SELECT next_trigger FROM reminders", [], |row| row.get(0))
            .unwrap();
        let next = NaiveDateTime::parse_from_str(&next, "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_utc();
        assert!((next - now - Duration::minutes(20)).num_seconds().abs() <= 1);
    }

    #[test]
    fn mode_switch_standing_toggle_and_reset_preserve_history_and_custom_reminders() {
        let db = Database::in_memory();
        let mut conn = db.conn.lock().unwrap();
        crate::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
        let now = crate::settings::timestamp("2026-10-10T09:00:00").unwrap();
        let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();

        // Add a custom reminder and historical logs for default reminders.
        conn.execute(
            "INSERT INTO reminders (id, name, reminder_type, icon, message, interval_minutes, enabled, next_trigger, created_at, updated_at) VALUES ('custom-1','Stretch wrists','custom','custom_leaf','Stretch',45,1,?1,?1,?1)",
            [&now_str],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminder_logs (id, reminder_id, action, triggered_at, responded_at) VALUES ('log-1','default-drink','completed',?1,?1)",
            [&now_str],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminder_logs (id, reminder_id, action, triggered_at, responded_at) VALUES ('log-2','default-rest','completed',?1,?1)",
            [&now_str],
        )
        .unwrap();

        // Enable standing desk reminder.
        let (_, stand) = set_standing_reminder_enabled_at(&mut conn, true, now).unwrap();
        assert!(stand.enabled);
        assert_eq!(stand.interval_minutes, 60);
        assert_eq!(stand.action_duration_seconds, 900);
        assert!(stand.next_trigger.is_some());

        // Switch to focus mode: built-in timings update, stand stays enabled, custom & logs stay intact.
        apply_reminder_mode_at(&mut conn, "focus", now).unwrap();
        assert_eq!(current_reminder_mode(&conn), "focus");
        assert_eq!(
            get_reminder_by_id(&conn, "default-drink")
                .unwrap()
                .interval_minutes,
            75
        );
        let focus_rest = get_reminder_by_id(&conn, "default-rest").unwrap();
        assert_eq!(focus_rest.interval_minutes, 60);
        assert_eq!(focus_rest.action_duration_seconds, 300);
        assert_eq!(
            get_reminder_by_id(&conn, "default-eye-care")
                .unwrap()
                .interval_minutes,
            30
        );
        let focus_stand = get_reminder_by_id(&conn, "default-stand").unwrap();
        assert!(focus_stand.enabled);
        assert_eq!(focus_stand.interval_minutes, 90);
        assert_eq!(focus_stand.action_duration_seconds, 1200);
        assert_eq!(
            get_reminder_by_id(&conn, "custom-1")
                .unwrap()
                .interval_minutes,
            45
        );

        // Customize a default, delete eye_care, then restore defaults for current (focus) mode.
        conn.execute(
            "UPDATE reminders SET name = 'My Drink', interval_minutes = 15 WHERE id = 'default-drink'",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM reminders WHERE id = 'default-eye-care'", [])
            .unwrap();

        reset_default_reminders_at(&mut conn, None, now).unwrap();
        let restored_drink = get_reminder_by_id(&conn, "default-drink").unwrap();
        assert_eq!(restored_drink.name, "喝水提醒");
        assert_eq!(restored_drink.interval_minutes, 75);
        let restored_eye = get_reminder_by_id(&conn, "default-eye-care").unwrap();
        assert!(restored_eye.enabled);
        assert_eq!(restored_eye.interval_minutes, 30);
        let restored_stand = get_reminder_by_id(&conn, "default-stand").unwrap();
        assert!(restored_stand.enabled);
        assert_eq!(restored_stand.interval_minutes, 90);
        assert!(get_reminder_by_id(&conn, "custom-1").is_ok());

        let log_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM reminder_logs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(log_count, 2);
    }
}
