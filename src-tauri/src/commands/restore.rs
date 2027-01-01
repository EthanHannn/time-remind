use super::*;

// next_trigger 已经包含临时免打扰的补偿。只扣掉冻结起点之后、已补偿区间的并集。
fn clock_origin(
    base: DateTime<Utc>,
    periods: &[CompensatedPeriod],
) -> Result<DateTime<Utc>, String> {
    let seconds = covered_seconds(periods, base.timestamp(), i64::MAX);
    DateTime::from_timestamp(base.timestamp() + seconds, 0)
        .ok_or_else(|| crate::errors::code("invalidDate"))
}

fn backup_clock(data: &ExportData, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
    let read = |key: &str| {
        data.settings
            .get(key)
            .map(|s| crate::settings::timestamp(s))
            .transpose()
    };
    let mut base = now;
    if data
        .settings
        .get(ALL_REMINDERS_PAUSED_KEY)
        .is_some_and(|s| s == "true")
    {
        base = base.min(read(ALL_REMINDERS_PAUSED_AT_KEY)?.unwrap_or(now));
    }
    base = base.min(read(SYSTEM_PAUSED_AT_KEY)?.unwrap_or(now));
    let periods: Vec<CompensatedPeriod> = data
        .settings
        .get(TEMP_DND_PERIODS_KEY)
        .map(|s| serde_json::from_str(s))
        .transpose()
        .map_err(|_| crate::errors::code("invalidBackup"))?
        .unwrap_or_default();
    clock_origin(base, &periods)
}

pub(super) fn repair_schedule(
    conn: &Connection,
    source: DateTime<Utc>,
    now: DateTime<Utc>,
    ids: &[&str],
) -> Result<(), String> {
    if all_reminders_paused(conn)
        && setting_timestamp(conn, ALL_REMINDERS_PAUSED_AT_KEY).is_none_or(|start| start > now)
    {
        conn.execute(
            "INSERT OR REPLACE INTO settings VALUES (?1, ?2)",
            (
                ALL_REMINDERS_PAUSED_AT_KEY,
                now.format("%Y-%m-%dT%H:%M:%S").to_string(),
            ),
        )
        .map_err(|e| e.to_string())?;
    }
    let target = clock_origin(schedule_base(conn, now), &temp_dnd_periods(conn))?;
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut read = conn
        .prepare(
            "SELECT interval_minutes, next_trigger FROM reminders WHERE id = ?1 AND enabled = 1",
        )
        .map_err(|e| e.to_string())?;
    let mut write = conn
        .prepare("UPDATE reminders SET next_trigger = ?1, updated_at = ?2 WHERE id = ?3")
        .map_err(|e| e.to_string())?;
    // 合并时只重算来自备份的提醒，保留本机其它提醒的到期时间。
    for &id in ids {
        let row: Option<(i64, Option<String>)> = read
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((interval, next)) = row else {
            continue;
        };
        let remaining = next
            .as_deref()
            .map(crate::settings::timestamp)
            .transpose()?
            .map(|due| due.timestamp() - source.timestamp())
            .filter(|seconds| *seconds > 0)
            .unwrap_or(interval * 60);
        let due = target
            .checked_add_signed(Duration::seconds(remaining))
            .ok_or_else(|| crate::errors::code("invalidDate"))?
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        if next.as_deref() != Some(due.as_str()) {
            write
                .execute((&due, &now_str, id))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub(super) fn apply(
    conn: &mut Connection,
    data: &ExportData,
    mode: &ImportMode,
    now: DateTime<Utc>,
) -> Result<(usize, usize, usize), String> {
    let source = backup_clock(data, now)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let previous_language =
        crate::template::ensure_language(&tx, "en-US").map_err(|e| e.to_string())?;
    crate::lifecycle::interrupt_in_transaction(&tx, None, now)?;
    if matches!(mode, ImportMode::Replace) {
        tx.execute("DELETE FROM reminder_logs", [])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM reminders", [])
            .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM settings WHERE key NOT IN (?1, 'last_boot_marker')",
            [SYSTEM_PAUSED_AT_KEY],
        )
        .map_err(|e| e.to_string())?;
    } else {
        // 避免合并其它设备的内置提醒时覆盖本机早期版本中已改类型的记录。
        for spec in crate::default_reminder_specs("scientific", &previous_language) {
            identity::detach(&tx, spec.id, now)?;
        }
    }
    import_reminders(&tx, &data.reminders, mode)?;

    let mut reminder_ids_stmt = tx
        .prepare("SELECT id FROM reminders")
        .map_err(|e| e.to_string())?;
    let reminder_ids = reminder_ids_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(reminder_ids_stmt);

    let mut logs_imported = 0usize;
    let mut skipped_logs = 0usize;
    let log_insert_sql = if matches!(mode, ImportMode::Merge) {
        "INSERT OR IGNORE INTO reminder_logs (id, reminder_id, action, triggered_at, responded_at) VALUES (?1, ?2, ?3, ?4, ?5)"
    } else {
        "INSERT INTO reminder_logs (id, reminder_id, action, triggered_at, responded_at) VALUES (?1, ?2, ?3, ?4, ?5)"
    };

    let mut insert_log = tx.prepare(log_insert_sql).map_err(|e| e.to_string())?;
    for log in &data.logs {
        if !reminder_ids.contains(&log.reminder_id) {
            skipped_logs += 1;
            continue;
        }

        let affected = insert_log
            .execute((
                &log.id,
                &log.reminder_id,
                &log.action,
                &log.triggered_at,
                &log.responded_at,
            ))
            .map_err(|e| e.to_string())?;

        if affected > 0 {
            logs_imported += 1;
        } else {
            skipped_logs += 1;
        }
    }

    drop(insert_log);
    let mut settings_imported = 0;
    for (key, value) in &data.settings {
        // 合并保留本机运行状态。覆盖恢复手动暂停与临时免打扰，始终保留本机的系统锁定状态与启动标记。
        if key == SYSTEM_PAUSED_AT_KEY
            || key == "last_boot_marker"
            || (matches!(mode, ImportMode::Merge) && crate::settings::is_internal(key))
        {
            continue;
        }
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            (key, value),
        )
        .map_err(|e| e.to_string())?;
        settings_imported += 1;
    }

    let language =
        crate::template::ensure_language(&tx, &previous_language).map_err(|e| e.to_string())?;
    crate::template::sync(&tx, &language).map_err(|e| e.to_string())?;
    let ids: Vec<_> = data
        .reminders
        .iter()
        .filter(|r| r.enabled)
        .map(|r| r.id.as_str())
        .collect();
    repair_schedule(&tx, source, now, &ids)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok((logs_imported, skipped_logs, settings_imported))
}

// 早期备份只有免打扰截止时间，无法还原此前的起点。至少保留导出时还未结束的部分。
pub(super) fn normalize_legacy_dnd(data: &mut ExportData) -> Result<(), String> {
    if data.settings.contains_key(TEMP_DND_PERIODS_KEY) {
        return Ok(());
    }
    if let Some(until) = data.settings.get(TEMP_DND_UNTIL_KEY) {
        let start = crate::settings::timestamp(&data.exported_at)?.timestamp();
        let end = crate::settings::timestamp(until)?.timestamp();
        if end > start {
            let periods = serde_json::to_string(&[CompensatedPeriod { start, end }])
                .map_err(|e| e.to_string())?;
            data.settings.insert(TEMP_DND_PERIODS_KEY.into(), periods);
        }
    }
    Ok(())
}
