use super::*;

fn now() -> DateTime<Utc> {
    crate::settings::timestamp("2026-12-26T04:00:00").unwrap()
}

fn stamp(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn initialized() -> Database {
    let db = Database::in_memory();
    {
        let mut conn = db.conn.lock().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
    }
    db
}

fn completed(conn: &Connection, id: &str) {
    conn.execute(
        "INSERT INTO reminder_logs VALUES ('history', ?1, 'completed', ?2, ?2)",
        (id, stamp(now())),
    )
    .unwrap();
}

fn history_owner(conn: &Connection) -> String {
    conn.query_row(
        "SELECT reminder_id FROM reminder_logs WHERE id = 'history'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn due(conn: &Connection, id: &str) -> DateTime<Utc> {
    let next = get_reminder_by_id(conn, id).unwrap().next_trigger.unwrap();
    crate::settings::timestamp(&next).unwrap()
}

#[test]
fn retyping_builtin_preserves_user_configuration_and_history_through_reset() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    completed(&conn, "default-rest");
    let edit = serde_json::from_value(serde_json::json!({
        "name": "拉伸", "reminder_type": "custom", "message": "活动手腕",
        "interval_minutes": 17, "action_enabled": false,
        "action_title": "", "action_message": ""
    }))
    .unwrap();
    let stretch = update_reminder_at(&mut conn, "default-rest", edit, now()).unwrap();
    assert_ne!(stretch.id, "default-rest");
    apply_reminder_mode_at(&mut conn, "focus", now()).unwrap();
    reset_default_reminders_at(&mut conn, None, now()).unwrap();
    let saved = get_reminder_by_id(&conn, &stretch.id).unwrap();
    assert_eq!(saved.name, "拉伸");
    assert_eq!(saved.message, "活动手腕");
    assert_eq!(saved.interval_minutes, 17);
    assert!(!saved.action_enabled);
    assert_eq!(saved.next_trigger, stretch.next_trigger);
    assert_eq!(history_owner(&conn), saved.id);
    assert_eq!(
        get_reminder_by_id(&conn, "default-rest")
            .unwrap()
            .reminder_type,
        "rest"
    );
    validate_import_data(&collect_export_data(&conn).unwrap()).unwrap();
}

#[test]
fn legacy_mismatched_types_survive_mode_reset_and_standing_toggle() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    completed(&conn, "default-stand");
    conn.execute_batch("UPDATE reminders SET name='个性提醒', reminder_type='custom', interval_minutes=73, enabled=1 WHERE id IN ('default-drink','default-stand')").unwrap();
    apply_reminder_mode_at(&mut conn, "focus", now()).unwrap();
    assert_eq!(
        get_reminder_by_id(&conn, "default-drink")
            .unwrap()
            .interval_minutes,
        73
    );
    let (release, stand) = set_standing_reminder_enabled_at(&mut conn, true, now()).unwrap();
    assert!(release && stand.enabled);
    assert_eq!(stand.reminder_type, "stand");
    let user_id = history_owner(&conn);
    assert_ne!(user_id, "default-stand");
    reset_default_reminders_at(&mut conn, None, now()).unwrap();
    assert_eq!(
        get_reminder_by_id(&conn, &user_id)
            .unwrap()
            .interval_minutes,
        73
    );
    let all = read_reminders(&conn).unwrap();
    assert_eq!(
        all.iter()
            .filter(|r| r.name == "个性提醒" && r.reminder_type == "custom")
            .count(),
        2
    );
    assert_eq!(all.len(), 6);
}

#[test]
fn legacy_retyped_eye_care_backup_is_repaired_and_merges_idempotently() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    completed(&conn, "default-eye-care");
    let mut old = collect_export_data(&conn).unwrap();
    let rest = old
        .reminders
        .iter_mut()
        .find(|r| r.id == "default-eye-care")
        .unwrap();
    rest.reminder_type = "rest".into();
    rest.name = "放松肩膀".into();
    let imported = prepare_import_data(old).unwrap();
    let id = &imported.logs[0].reminder_id;
    assert_ne!(id, "default-eye-care");
    restore::apply(&mut conn, &imported, &ImportMode::Replace, now()).unwrap();
    reset_default_reminders_at(&mut conn, None, now()).unwrap();
    restore::apply(&mut conn, &imported, &ImportMode::Merge, now()).unwrap();
    assert_eq!(read_reminders(&conn).unwrap().len(), 5);
    let rest = get_reminder_by_id(&conn, id).unwrap();
    assert_eq!(rest.name, "放松肩膀");
    assert_eq!(rest.break_duration_minutes, 1);
    assert_eq!(rest.action_duration_seconds, 20);
    assert_eq!(&history_owner(&conn), id);
    validate_import_data(&collect_export_data(&conn).unwrap()).unwrap();
}

#[test]
fn merge_counts_conflicts_and_orphans_without_reusing_previous_log_values() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    completed(&conn, "default-rest");
    let mut data = collect_export_data(&conn).unwrap();
    data.logs[0].reminder_id = "default-drink".into();
    data.logs.push(ReminderLog {
        id: "orphan".into(),
        reminder_id: "missing".into(),
        ..data.logs[0].clone()
    });
    data.logs.push(ReminderLog {
        id: "fresh".into(),
        action: "timeout".into(),
        responded_at: None,
        ..data.logs[0].clone()
    });
    let (added, skipped, _) = restore::apply(&mut conn, &data, &ImportMode::Merge, now()).unwrap();
    assert_eq!((added, skipped), (1, 2));
    assert_eq!(history_owner(&conn), "default-rest");
    let logs = collect_export_data(&conn).unwrap().logs;
    assert_eq!(logs.len(), 2);
    let fresh = logs.iter().find(|log| log.id == "fresh").unwrap();
    assert_eq!(fresh.reminder_id, "default-drink");
    assert_eq!(fresh.action, "timeout");
    assert!(fresh.responded_at.is_none());
}

#[test]
fn replace_rolls_back_earlier_log_writes_on_late_insert_failure() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    completed(&conn, "default-rest");
    let mut data = collect_export_data(&conn).unwrap();
    data.logs[0].id = "first".into();
    data.logs.push(ReminderLog {
        id: "second".into(),
        ..data.logs[0].clone()
    });
    conn.execute_batch(
        "CREATE TRIGGER reject_second BEFORE INSERT ON reminder_logs WHEN NEW.id = 'second'
         BEGIN SELECT RAISE(ABORT,'disk full'); END;",
    )
    .unwrap();
    let error = restore::apply(&mut conn, &data, &ImportMode::Replace, now()).unwrap_err();
    assert!(error.contains("disk full"));
    assert_eq!(history_owner(&conn), "default-rest");
    assert_eq!(collect_export_data(&conn).unwrap().logs.len(), 1);
}

#[test]
fn merge_does_not_replace_locally_retyped_legacy_reminder() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    let stock = collect_export_data(&conn).unwrap();
    completed(&conn, "default-eye-care");
    conn.execute_batch(
        "UPDATE reminders SET reminder_type='rest', name='放松肩膀' WHERE id='default-eye-care'",
    )
    .unwrap();
    let snapshot = collect_export_data(&conn).unwrap();
    validate_import_data(&snapshot).unwrap();
    restore::apply(&mut conn, &stock, &ImportMode::Merge, now()).unwrap();
    assert_eq!(
        get_reminder_by_id(&conn, &history_owner(&conn))
            .unwrap()
            .name,
        "放松肩膀"
    );
    assert_eq!(
        get_reminder_by_id(&conn, "default-eye-care")
            .unwrap()
            .reminder_type,
        "eye_care"
    );
}

#[test]
fn saving_copy_keeps_due_date_but_real_interval_change_reschedules() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    let soon = now() + Duration::minutes(1);
    conn.execute(
        "UPDATE reminders SET next_trigger=?1 WHERE id='default-drink'",
        [stamp(soon)],
    )
    .unwrap();
    for (interval, expected) in [(60, soon), (42, now() + Duration::minutes(42))] {
        let edit = serde_json::from_value(
            serde_json::json!({"name":"补水", "interval_minutes":interval, "enabled":true}),
        )
        .unwrap();
        update_reminder_at(&mut conn, "default-drink", edit, now()).unwrap();
        assert_eq!(due(&conn, "default-drink"), expected);
    }
}

#[test]
fn failed_delete_keeps_active_action_schedule_and_logs() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    completed(&conn, "default-rest");
    let next = due(&conn, "default-rest");
    let reminder = get_reminder_by_id(&conn, "default-rest").unwrap();
    crate::lifecycle::shown(&conn, &reminder.id, "alert", now()).unwrap();
    crate::lifecycle::respond(&conn, &reminder, "alert", "completed", None, now()).unwrap();
    conn.execute_batch("CREATE TRIGGER reject_delete BEFORE DELETE ON reminders BEGIN SELECT RAISE(ABORT,'disk full'); END;").unwrap();
    assert!(delete_reminder_at(&mut conn, &reminder.id, now()).is_err());
    assert_eq!(history_owner(&conn), reminder.id);
    assert_eq!(due(&conn, &reminder.id), next);
    assert!(crate::lifecycle::progress(&conn, "alert", now())
        .unwrap()
        .is_some());
    conn.execute_batch("DROP TRIGGER reject_delete;").unwrap();
    delete_reminder_at(&mut conn, &reminder.id, now()).unwrap();
    assert!(get_reminder_by_id(&conn, &reminder.id).is_err());
    assert!(collect_export_data(&conn).unwrap().logs.is_empty());
}

#[test]
fn prune_only_recognizes_own_regular_snapshots() {
    let dir = std::env::temp_dir().join(format!("time-remind-prune-{}", Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let manual = dir.join("manual.json");
    let malformed = dir.join("before-import-20261226-000000-user.json");
    let folder = dir.join(format!(
        "before-import-20261226-060000-{}.json",
        Uuid::new_v4()
    ));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(&manual, "keep").unwrap();
    std::fs::write(&malformed, "keep").unwrap();
    for _ in 0..12 {
        let file = dir.join(format!(
            "before-import-20261226-080000-{}.json",
            Uuid::new_v4()
        ));
        std::fs::write(file, "{}").unwrap();
    }
    let newest = dir.join(format!(
        "before-import-20261226-080001-{}.json",
        Uuid::new_v4()
    ));
    std::fs::write(&newest, "current").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&newest)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
        .unwrap();
    prune_backup_files(&dir, &newest, 10).unwrap();
    assert_eq!(std::fs::read_to_string(newest).unwrap(), "current");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 13);
    assert_eq!(std::fs::read_to_string(manual).unwrap(), "keep");
    assert_eq!(std::fs::read_to_string(malformed).unwrap(), "keep");
    assert!(folder.is_dir());
    std::fs::remove_dir_all(dir).unwrap();
}

fn pause_at(conn: &Connection, start: DateTime<Utc>) {
    conn.execute("INSERT OR REPLACE INTO settings VALUES ('all_reminders_paused','true'),('all_reminders_paused_at',?1)",[stamp(start)]).unwrap();
}

fn paused_backup(start: DateTime<Utc>) -> ExportData {
    let db = initialized();
    let conn = db.conn.lock().unwrap();
    conn.execute(
        "UPDATE reminders SET next_trigger = ?1 WHERE id = 'default-drink'",
        [stamp(start + Duration::minutes(5))],
    )
    .unwrap();
    pause_at(&conn, start);
    start_temp_dnd_at(&conn, 30, start + Duration::minutes(10)).unwrap();
    let mut data = collect_export_data(&conn).unwrap();
    data.reminders.retain(|r| r.id == "default-drink");
    data.exported_at = stamp(start + Duration::minutes(11));
    prepare_import_data(data).unwrap()
}

#[test]
fn merging_week_old_pause_preserves_local_schedule_and_imported_remaining_time() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    let local_due = now() + Duration::minutes(7);
    conn.execute(
        "UPDATE reminders SET next_trigger = ?1 WHERE id = 'default-rest'",
        [stamp(local_due)],
    )
    .unwrap();
    let data = paused_backup(now() - Duration::days(7));
    restore::apply(&mut conn, &data, &ImportMode::Merge, now()).unwrap();
    assert!(!all_reminders_paused(&conn));
    assert!(setting_timestamp(&conn, TEMP_DND_UNTIL_KEY).is_none());
    resume_all_reminders_at(&conn, now()).unwrap();
    assert_eq!(due(&conn, "default-rest"), local_due);
    assert_eq!(due(&conn, "default-drink"), now() + Duration::minutes(5));
}

#[test]
fn merge_into_local_pause_preserves_only_the_local_dnd() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    let start = now() - Duration::minutes(12);
    conn.execute(
        "UPDATE reminders SET next_trigger=?1 WHERE id='default-rest'",
        [stamp(start + Duration::minutes(7))],
    )
    .unwrap();
    pause_at(&conn, start);
    start_temp_dnd_at(&conn, 30, now() - Duration::minutes(4)).unwrap();
    let data = paused_backup(now() - Duration::days(7));
    restore::apply(&mut conn, &data, &ImportMode::Merge, now()).unwrap();
    assert_eq!(
        setting_timestamp(&conn, ALL_REMINDERS_PAUSED_AT_KEY),
        Some(start)
    );
    assert_eq!(
        setting_timestamp(&conn, TEMP_DND_UNTIL_KEY),
        Some(now() + Duration::minutes(26))
    );
    resume_all_reminders_at(&conn, now()).unwrap();
    assert_eq!(
        due(&conn, "default-rest"),
        now() + Duration::minutes(26 + 7)
    );
    assert_eq!(
        due(&conn, "default-drink"),
        now() + Duration::minutes(26 + 5)
    );
}

#[test]
fn replacing_paused_data_keeps_local_lock_and_only_counts_overlaps_once() {
    for age in [20, 7 * 24 * 60] {
        let db = initialized();
        let mut conn = db.conn.lock().unwrap();
        let lock = now() - Duration::hours(1);
        conn.execute(
            "INSERT INTO settings VALUES ('system_paused_at',?1),('last_boot_marker','local')",
            [stamp(lock)],
        )
        .unwrap();
        let start = now() - Duration::minutes(age);
        let mut data = paused_backup(start);
        data.settings
            .insert("last_boot_marker".into(), "source".into());
        restore::apply(&mut conn, &data, &ImportMode::Replace, now()).unwrap();
        assert_eq!(setting_timestamp(&conn, SYSTEM_PAUSED_AT_KEY), Some(lock));
        assert_eq!(
            setting_timestamp(&conn, ALL_REMINDERS_PAUSED_AT_KEY),
            Some(start)
        );
        assert_eq!(
            collect_export_data(&conn).unwrap().settings["last_boot_marker"],
            "local"
        );
        resume_all_reminders_at(&conn, now()).unwrap();
        compensate_system_pause(&conn, lock, now()).unwrap();
        let remaining_dnd = (40 - age).max(0);
        assert_eq!(
            due(&conn, "default-drink"),
            now() + Duration::minutes(remaining_dnd + 5)
        );
    }
}

#[test]
fn active_source_dnd_is_kept_only_on_replace() {
    let source = initialized();
    let conn = source.conn.lock().unwrap();
    conn.execute(
        "UPDATE reminders SET next_trigger = ?1 WHERE id = 'default-drink'",
        [stamp(now() - Duration::minutes(5))],
    )
    .unwrap();
    start_temp_dnd_at(&conn, 30, now() - Duration::minutes(10)).unwrap();
    let data = prepare_import_data(collect_export_data(&conn).unwrap()).unwrap();
    for (mode, minutes) in [(ImportMode::Merge, 5), (ImportMode::Replace, 25)] {
        let destination = initialized();
        let mut target = destination.conn.lock().unwrap();
        restore::apply(&mut target, &data, &mode, now()).unwrap();
        assert_eq!(
            due(&target, "default-drink"),
            now() + Duration::minutes(minutes)
        );
    }
}

#[test]
fn older_backup_with_only_dnd_deadline_does_not_extend_local_reminders() {
    let source = initialized();
    let mut data = collect_export_data(&source.conn.lock().unwrap()).unwrap();
    data.exported_at = stamp(now() - Duration::minutes(1));
    data.settings.insert(
        TEMP_DND_UNTIL_KEY.into(),
        stamp(now() + Duration::minutes(14)),
    );
    let drink = data
        .reminders
        .iter_mut()
        .find(|r| r.id == "default-drink")
        .unwrap();
    drink.next_trigger = Some(stamp(now() + Duration::minutes(17)));
    let restored = prepare_import_data(data).unwrap();
    let target = initialized();
    let mut conn = target.conn.lock().unwrap();
    restore::apply(&mut conn, &restored, &ImportMode::Merge, now()).unwrap();
    assert_eq!(due(&conn, "default-drink"), now() + Duration::minutes(3));
}

#[test]
fn mode_reenables_actions_with_complete_copy_without_replacing_custom_text() {
    let db = initialized();
    let mut conn = db.conn.lock().unwrap();
    conn.execute_batch("UPDATE reminders SET action_enabled=0, action_duration_seconds=0, action_title='', action_message='站起来活动肩颈' WHERE id='default-rest'").unwrap();
    apply_reminder_mode_at(&mut conn, "focus", now()).unwrap();
    let rest = get_reminder_by_id(&conn, "default-rest").unwrap();
    assert!(rest.action_enabled);
    assert_eq!(
        rest.action_title,
        crate::reminder_template_text("zh-CN").rest_action_title
    );
    assert_eq!(rest.action_message, "站起来活动肩颈");
    crate::template::sync(&conn, "en-US").unwrap();
    let translated = get_reminder_by_id(&conn, "default-rest").unwrap();
    assert_eq!(
        translated.action_title,
        crate::reminder_template_text("en-US").rest_action_title
    );
    assert_eq!(translated.action_message, "站起来活动肩颈");
}

#[test]
fn failed_manual_pause_and_resume_are_atomic() {
    let db = initialized();
    let conn = db.connection().unwrap();
    let before = due(&conn, "default-rest");
    conn.execute_batch("CREATE TRIGGER reject_start BEFORE INSERT ON settings WHEN new.key='all_reminders_paused_at' BEGIN SELECT RAISE(ABORT,'busy'); END;").unwrap();
    assert!(pause_all_reminders(&conn).is_err());
    assert!(!all_reminders_paused(&conn));
    conn.execute_batch("DROP TRIGGER reject_start").unwrap();
    pause_all_reminders(&conn).unwrap();
    let start = setting_timestamp(&conn, ALL_REMINDERS_PAUSED_AT_KEY).unwrap();
    let end = start + Duration::minutes(2);
    conn.execute_batch("CREATE TRIGGER reject_resume BEFORE INSERT ON settings WHEN new.key='all_reminders_paused' BEGIN SELECT RAISE(ABORT,'busy'); END;").unwrap();
    assert!(resume_all_reminders_at(&conn, end).is_err());
    assert!(all_reminders_paused(&conn));
    assert_eq!(due(&conn, "default-rest"), before);
    conn.execute_batch("DROP TRIGGER reject_resume").unwrap();
    resume_all_reminders_at(&conn, end).unwrap();
    assert_eq!(due(&conn, "default-rest"), before + Duration::minutes(2));
    assert!(!all_reminders_paused(&conn));
}

#[test]
fn failed_action_interruption_keeps_enabled_state_and_queue_record() {
    let db = initialized();
    let mut conn = db.connection().unwrap();
    let reminder = get_reminder_by_id(&conn, "default-rest").unwrap();
    crate::lifecycle::shown(&conn, &reminder.id, "alert", now()).unwrap();
    crate::lifecycle::respond(&conn, &reminder, "alert", "completed", None, now()).unwrap();
    conn.execute_batch("CREATE TRIGGER reject_log BEFORE INSERT ON reminder_logs BEGIN SELECT RAISE(ABORT,'busy'); END;").unwrap();
    assert!(toggle_reminder_at(&mut conn, &reminder.id, now()).is_err());
    assert!(pause_all_reminders(&conn).is_err());
    assert!(start_temp_dnd_at(&conn, 30, now()).is_err());
    assert!(!all_reminders_paused(&conn));
    assert!(setting_timestamp(&conn, TEMP_DND_UNTIL_KEY).is_none());
    assert!(get_reminder_by_id(&conn, &reminder.id).unwrap().enabled);
    assert!(crate::lifecycle::progress(&conn, "alert", now())
        .unwrap()
        .is_some());
    conn.execute_batch("DROP TRIGGER reject_log").unwrap();
    assert!(
        !toggle_reminder_at(&mut conn, &reminder.id, now())
            .unwrap()
            .enabled
    );
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM active_notifications", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let logs = collect_export_data(&conn).unwrap().logs;
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].action, "interrupted");
}

#[test]
fn indexed_due_query_preserves_creation_and_insertion_order() {
    let db = Database::in_memory();
    let conn = db.connection().unwrap();
    conn.execute_batch(
        "INSERT INTO reminders (id,name,created_at,updated_at,enabled,next_trigger) VALUES
        ('x','x','2','',1,'2027-01-01T02:00:00'),
        ('a','a','2','',1,'2027-01-01T01:00:00'),
        ('b','b','1','',1,'2027-01-01T02:00:00'),
        ('z','z','0','',0,'2027-01-01T01:00:00'),
        ('n','n','0','',1,NULL)",
    )
    .unwrap();
    let due = read_scheduled_reminders(&conn, Some("2027-01-01T02:00:00")).unwrap();
    assert_eq!(
        due.into_iter().map(|r| r.id).collect::<Vec<_>>(),
        ["b", "x", "a"]
    );
    assert_eq!(read_reminders(&conn).unwrap().len(), 5);
}

#[test]
fn unknown_backup_setting_names_stay_out_of_error_messages() {
    let db = initialized();
    let mut data = collect_export_data(&db.connection().unwrap()).unwrap();
    let key = "sensitive-setting";
    data.settings.insert(key.into(), "1".into());
    assert_eq!(
        prepare_import_data(data.clone()).unwrap_err(),
        crate::errors::code("invalidBackup")
    );
    data.settings.remove(key);
    data.frontend_settings = Some(HashMap::from([(key.into(), serde_json::json!(true))]));
    assert_eq!(
        prepare_import_data(data).unwrap_err(),
        crate::errors::code("invalidBackup")
    );
}
