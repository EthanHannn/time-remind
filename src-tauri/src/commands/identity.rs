use super::*;

// 用户可以修改内置提醒的类型。类型改变后，原来的预设键必须归还给系统。
fn retyped(id: &str, kind: &str) -> bool {
    let builtin = match id {
        "default-drink" => "drink",
        "default-eye-care" => "eye_care",
        "default-rest" => "rest",
        "default-stand" => "stand",
        _ => return false,
    };
    kind != builtin
}

// 相同旧备份多次合并时应落在同一条记录上。
fn converted_id(
    reminder: &Reminder,
    mut taken: impl FnMut(&str) -> Result<bool, String>,
) -> Result<String, String> {
    let created = crate::settings::timestamp(&reminder.created_at)?;
    let base = format!("converted-{}-{}", reminder.id, created.timestamp());
    let mut id = base.clone();
    let mut suffix = 0u64;
    while taken(&id)? {
        suffix += 1;
        id = format!("{base}-{suffix}");
    }
    Ok(id)
}

fn repair_legacy_break(reminder: &mut Reminder) {
    // 旧版本把护眼改为休息后再切换节奏，会留下 20 秒行动、0 分钟休息。
    // 只补齐这个旧字段，保留行动秒数及用户文案，其他非法值交由导入校验拒绝。
    if reminder.reminder_type == "rest"
        && reminder.action_enabled
        && reminder.break_duration_minutes == 0
        && (MIN_ACTION_DURATION_SECONDS..=MAX_ACTION_DURATION_SECONDS)
            .contains(&reminder.action_duration_seconds)
    {
        reminder.break_duration_minutes = (reminder.action_duration_seconds + 59) / 60;
        reminder.break_notification_enabled = true;
    }
}

pub(super) fn normalize_backup(data: &mut ExportData) -> Result<(), String> {
    let mut converted = HashMap::new();
    let mut ids = HashSet::new();
    for reminder in &data.reminders {
        if !ids.insert(reminder.id.clone()) {
            return Err(crate::errors::code("invalidBackup"));
        }
    }
    for reminder in &mut data.reminders {
        if retyped(&reminder.id, &reminder.reminder_type) {
            repair_legacy_break(reminder);
            let new_id = converted_id(reminder, |id| Ok(ids.contains(id)))?;
            converted.insert(reminder.id.clone(), new_id.clone());
            reminder.id = new_id;
            reminder.template_fields = Some(Vec::new());
        }
    }
    if !converted.is_empty() {
        for log in &mut data.logs {
            if let Some(id) = converted.get(&log.reminder_id) {
                log.reminder_id.clone_from(id);
            }
        }
    }
    Ok(())
}

// 先插入新父记录，再迁移历史并移除旧记录。在开启外键约束时也无需暂时关闭校验。
pub(super) fn detach(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    now: DateTime<Utc>,
) -> Result<Option<String>, String> {
    let kind: Option<String> = tx
        .query_row(
            "SELECT reminder_type FROM reminders WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if !kind.is_some_and(|kind| retyped(id, &kind)) {
        return Ok(None);
    }
    crate::lifecycle::interrupt_in_transaction(tx, Some(id), now)?;
    let mut reminder = get_reminder_by_id(tx, id)?;
    repair_legacy_break(&mut reminder);
    let new_id = converted_id(&reminder, |id| {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM reminders WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())
    })?;
    reminder.id.clone_from(&new_id);
    reminder.template_fields = Some(Vec::new());
    import_reminders(tx, &[reminder], &ImportMode::Replace)?;
    tx.execute(
        "UPDATE reminder_logs SET reminder_id = ?1 WHERE reminder_id = ?2",
        (&new_id, id),
    )
    .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM reminders WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    Ok(Some(new_id))
}
