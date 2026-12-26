use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::models::Reminder;

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS active_notifications (
    notification_id TEXT PRIMARY KEY, reminder_id TEXT NOT NULL UNIQUE,
    triggered_at TEXT NOT NULL, started_at TEXT, deadline TEXT
);";

fn stamp(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%dT%H:%M:%S").to_string()
}

#[derive(Debug, Serialize)]
pub struct ActionProgress {
    pub remaining_seconds: i64,
    pub duration_seconds: i64,
}

pub fn shown(
    conn: &Connection,
    reminder_id: &str,
    notification_id: &str,
    now: DateTime<Utc>,
) -> Result<(), String> {
    conn.execute("INSERT INTO active_notifications (notification_id, reminder_id, triggered_at) VALUES (?1, ?2, ?3)",
        (notification_id, reminder_id, stamp(now))).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn progress(
    conn: &Connection,
    notification_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<ActionProgress>, String> {
    let (deadline, started): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT deadline, started_at FROM active_notifications WHERE notification_id = ?1",
            [notification_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| e.to_string())?;
    deadline
        .zip(started)
        .map(|(deadline, started)| {
            let deadline = crate::settings::timestamp(&deadline)?;
            let millis = (deadline - now).num_milliseconds();
            Ok(ActionProgress {
                remaining_seconds: ((millis + 999) / 1000).max(0),
                duration_seconds: (deadline - crate::settings::timestamp(&started)?)
                    .num_seconds()
                    .max(0),
            })
        })
        .transpose()
}

pub fn respond(
    conn: &Connection,
    reminder: &Reminder,
    notification_id: &str,
    action: &str,
    postpone_minutes: Option<i64>,
    now: DateTime<Utc>,
) -> Result<Option<ActionProgress>, String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let (triggered, started): (String, Option<String>) = tx.query_row(
        "SELECT triggered_at, started_at FROM active_notifications WHERE notification_id = ?1 AND reminder_id = ?2",
        (notification_id, &reminder.id), |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| crate::errors::code("unavailable"))?;
    if !reminder.enabled {
        return Err(crate::errors::code("unavailable"));
    }
    if action == "completed" && reminder.action_enabled && reminder.action_duration_seconds > 0 {
        if started.is_none() {
            tx.execute("UPDATE active_notifications SET started_at = ?1, deadline = ?2 WHERE notification_id = ?3",
                (stamp(now), stamp(now + Duration::seconds(reminder.action_duration_seconds)), notification_id)).map_err(|e| e.to_string())?;
        }
        let result = progress(&tx, notification_id, now)?;
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(result);
    }
    if started.is_some() {
        return Err(crate::errors::code("actionRunning"));
    }
    let minutes = postpone_minutes.unwrap_or(reminder.interval_minutes);
    record_outcome(
        &tx,
        reminder,
        notification_id,
        action,
        &triggered,
        now,
        minutes,
    )?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(None)
}

fn record_outcome(
    conn: &Connection,
    reminder: &Reminder,
    id: &str,
    action: &str,
    triggered: &str,
    now: DateTime<Utc>,
    interval: i64,
) -> Result<(), String> {
    conn.execute("INSERT INTO reminder_logs (id, reminder_id, action, triggered_at, responded_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        (id, &reminder.id, action, triggered, stamp(now))).map_err(|e| e.to_string())?;
    conn.execute(
        "UPDATE reminders SET next_trigger = ?1, updated_at = ?2 WHERE id = ?3",
        (
            reminder
                .enabled
                .then(|| stamp(now + Duration::minutes(interval))),
            stamp(now),
            &reminder.id,
        ),
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM active_notifications WHERE notification_id = ?1",
        [id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

const REST_EYE_CARE_RESET_MIN_ACTION_SECONDS: i64 = 120;
const REST_EYE_CARE_RESET_MIN_ELAPSED_SECONDS: i64 = 20;
const REST_STAND_BUFFER_MINUTES: i64 = 15;
const STAND_REST_BUFFER_MIN_ACTION_SECONDS: i64 = 300;
const STAND_REST_BUFFER_MIN_ELAPSED_SECONDS: i64 = 60;
const STAND_REST_BUFFER_MINUTES: i64 = 10;

fn should_coordinate_after_rest(
    reminder: &Reminder,
    started_at: &str,
    manual: bool,
    now: DateTime<Utc>,
) -> Result<bool, String> {
    if reminder.reminder_type != "rest"
        || !reminder.action_enabled
        || reminder.action_duration_seconds < REST_EYE_CARE_RESET_MIN_ACTION_SECONDS
    {
        return Ok(false);
    }
    if !manual {
        return Ok(true);
    }
    let elapsed_seconds = (now - crate::settings::timestamp(started_at)?).num_seconds();
    Ok(elapsed_seconds >= REST_EYE_CARE_RESET_MIN_ELAPSED_SECONDS)
}

fn should_coordinate_after_stand(
    reminder: &Reminder,
    started_at: &str,
    manual: bool,
    now: DateTime<Utc>,
) -> Result<bool, String> {
    if reminder.reminder_type != "stand"
        || !reminder.action_enabled
        || reminder.action_duration_seconds < STAND_REST_BUFFER_MIN_ACTION_SECONDS
    {
        return Ok(false);
    }
    if !manual {
        return Ok(true);
    }
    let elapsed_seconds = (now - crate::settings::timestamp(started_at)?).num_seconds();
    Ok(elapsed_seconds >= STAND_REST_BUFFER_MIN_ELAPSED_SECONDS)
}

fn reset_enabled_eye_care_after_rest(
    tx: &Connection,
    rest_reminder_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<String>, String> {
    let mut stmt = tx
        .prepare(
            "SELECT id, interval_minutes
             FROM reminders
             WHERE enabled = 1
               AND reminder_type = 'eye_care'
               AND id != ?1
               AND id NOT IN (SELECT reminder_id FROM active_notifications WHERE started_at IS NOT NULL)",
        )
        .map_err(|e| e.to_string())?;
    let targets = stmt
        .query_map([rest_reminder_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let now_str = stamp(now);
    let mut reset_ids = Vec::with_capacity(targets.len());
    for (eye_id, interval_minutes) in targets {
        let next_trigger =
            crate::commands::build_next_trigger_for_state_at(tx, interval_minutes, now);
        tx.execute(
            "UPDATE reminders SET next_trigger = ?1, updated_at = ?2 WHERE id = ?3",
            (&next_trigger, &now_str, &eye_id),
        )
        .map_err(|e| e.to_string())?;
        reset_ids.push(eye_id);
    }
    Ok(reset_ids)
}

fn buffer_nearby_reminders(
    tx: &Connection,
    source_reminder_id: &str,
    target_type: &str,
    buffer_minutes: i64,
    now: DateTime<Utc>,
) -> Result<Vec<String>, String> {
    let mut stmt = tx
        .prepare(
            "SELECT id, interval_minutes, next_trigger
             FROM reminders
             WHERE enabled = 1
               AND reminder_type = ?1
               AND id != ?2
               AND id NOT IN (SELECT reminder_id FROM active_notifications WHERE started_at IS NOT NULL)",
        )
        .map_err(|e| e.to_string())?;
    let targets = stmt
        .query_map((target_type, source_reminder_id), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let now_str = stamp(now);
    let mut adjusted_ids = Vec::new();
    for (target_id, interval_minutes, next_trigger) in targets {
        let delay = buffer_minutes.min(interval_minutes.max(1));
        let min_next = now + Duration::minutes(delay);
        let needs_buffer = match next_trigger.as_deref() {
            Some(value) => crate::settings::timestamp(value)
                .map(|scheduled| scheduled < min_next)
                .unwrap_or(true),
            None => false,
        };
        if !needs_buffer {
            continue;
        }
        let next = crate::commands::build_next_trigger_for_state_at(tx, delay, now);
        tx.execute(
            "UPDATE reminders SET next_trigger = ?1, updated_at = ?2 WHERE id = ?3",
            (&next, &now_str, &target_id),
        )
        .map_err(|e| e.to_string())?;
        adjusted_ids.push(target_id);
    }
    Ok(adjusted_ids)
}

pub fn finish(
    conn: &Connection,
    reminder: &Reminder,
    id: &str,
    manual: bool,
    now: DateTime<Utc>,
) -> Result<Vec<String>, String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let (triggered, started, deadline): (String, String, String) = tx.query_row(
        "SELECT triggered_at, started_at, deadline FROM active_notifications WHERE notification_id = ?1 AND reminder_id = ?2 AND started_at IS NOT NULL",
        (id, &reminder.id), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|_| crate::errors::code("unavailable"))?;
    if !manual && crate::settings::timestamp(&deadline)? > now {
        return Err(crate::errors::code("actionPending"));
    }
    record_outcome(
        &tx,
        reminder,
        id,
        "completed",
        &triggered,
        now,
        reminder.interval_minutes,
    )?;
    let mut coordinated_ids = Vec::new();
    if should_coordinate_after_rest(reminder, &started, manual, now)? {
        coordinated_ids.extend(reset_enabled_eye_care_after_rest(&tx, &reminder.id, now)?);
        coordinated_ids.extend(buffer_nearby_reminders(
            &tx,
            &reminder.id,
            "stand",
            REST_STAND_BUFFER_MINUTES,
            now,
        )?);
    } else if should_coordinate_after_stand(reminder, &started, manual, now)? {
        coordinated_ids.extend(buffer_nearby_reminders(
            &tx,
            &reminder.id,
            "rest",
            STAND_REST_BUFFER_MINUTES,
            now,
        )?);
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(coordinated_ids)
}

// Manual pause, disable, import and restart interrupt an action; they never complete it.
pub fn interrupt(
    conn: &Connection,
    reminder_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    interrupt_in_transaction(&tx, reminder_id, now)?;
    tx.commit().map_err(|e| e.to_string())
}

pub fn interrupt_in_transaction(
    tx: &Connection,
    reminder_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), String> {
    let mut stmt = tx.prepare("SELECT notification_id, reminder_id, triggered_at FROM active_notifications WHERE started_at IS NOT NULL AND (?1 IS NULL OR reminder_id = ?1)").map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([reminder_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    for (id, reminder, triggered) in rows {
        tx.execute("INSERT OR IGNORE INTO reminder_logs (id, reminder_id, action, triggered_at, responded_at) VALUES (?1, ?2, 'interrupted', ?3, ?4)",
            (&id, &reminder, triggered, stamp(now))).map_err(|e| e.to_string())?;
        let interval = tx
            .query_row(
                "SELECT interval_minutes FROM reminders WHERE id = ?1 AND enabled = 1",
                [&reminder],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(interval) = interval {
            tx.execute(
                "UPDATE reminders SET next_trigger = ?1 WHERE id = ?2",
                (
                    crate::commands::build_next_trigger_for_state_at(tx, interval, now),
                    &reminder,
                ),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    tx.execute(
        "DELETE FROM active_notifications WHERE ?1 IS NULL OR reminder_id = ?1",
        [reminder_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn extend_deadlines(conn: &Connection, seconds: i64) -> Result<(), String> {
    // 行动起点与截止时间同步顺延，手动结束时只计算有效行动时长，日志仍保留原始触发时间。
    conn.execute(
        "UPDATE active_notifications
         SET started_at = strftime('%Y-%m-%dT%H:%M:%S', started_at, ?1 || ' seconds'),
             deadline = strftime('%Y-%m-%dT%H:%M:%S', deadline, ?1 || ' seconds')
         WHERE deadline IS NOT NULL",
        [seconds.max(0)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn setup() -> (Database, Reminder, DateTime<Utc>) {
        let db = Database::in_memory();
        let now = crate::settings::timestamp("2026-10-10T10:00:00").unwrap();
        db.conn.lock().unwrap().execute("INSERT INTO reminders (id, name, message, enabled, interval_minutes, action_enabled, action_duration_seconds, created_at, updated_at) VALUES ('one','Rest','Rest',1,60,1,20,?1,?1)", [stamp(now)]).unwrap();
        let reminder =
            crate::commands::get_reminder_by_id(&db.conn.lock().unwrap(), "one").unwrap();
        (db, reminder, now)
    }

    #[test]
    fn start_does_not_complete_and_finish_is_atomic_and_idempotent() {
        let (db, reminder, now) = setup();
        let conn = db.conn.lock().unwrap();
        shown(&conn, "one", "instance", now).unwrap();
        respond(
            &conn,
            &reminder,
            "instance",
            "completed",
            None,
            now + Duration::seconds(3),
        )
        .unwrap();
        respond(
            &conn,
            &reminder,
            "instance",
            "completed",
            None,
            now + Duration::seconds(4),
        )
        .unwrap();
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM reminder_logs", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(finish(
            &conn,
            &reminder,
            "instance",
            false,
            now + Duration::seconds(5)
        )
        .is_err());
        finish(
            &conn,
            &reminder,
            "instance",
            false,
            now + Duration::seconds(23),
        )
        .unwrap();
        assert!(finish(
            &conn,
            &reminder,
            "instance",
            true,
            now + Duration::seconds(24)
        )
        .is_err());
        let log: (String, String, String) = conn
            .query_row(
                "SELECT action, triggered_at, responded_at FROM reminder_logs",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            log,
            (
                "completed".into(),
                stamp(now),
                stamp(now + Duration::seconds(23))
            )
        );
        assert_eq!(
            conn.query_row("SELECT next_trigger FROM reminders", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "2026-10-10T11:00:23"
        );
    }

    #[test]
    fn interruptions_and_system_pause_do_not_fabricate_completions() {
        let (db, reminder, now) = setup();
        let conn = db.conn.lock().unwrap();
        shown(&conn, "one", "instance", now).unwrap();
        respond(&conn, &reminder, "instance", "completed", None, now).unwrap();
        extend_deadlines(&conn, 3600).unwrap();
        assert!(finish(
            &conn,
            &reminder,
            "instance",
            false,
            now + Duration::seconds(20)
        )
        .is_err());
        interrupt(&conn, None, now + Duration::seconds(10)).unwrap();
        interrupt(&conn, None, now + Duration::seconds(11)).unwrap();
        assert_eq!(
            conn.query_row("SELECT action FROM reminder_logs", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "interrupted"
        );
        assert!(respond(&conn, &reminder, "instance", "completed", None, now).is_err());
        shown(&conn, "one", "new-instance", now + Duration::minutes(61)).unwrap();
        respond(
            &conn,
            &reminder,
            "new-instance",
            "completed",
            None,
            now + Duration::minutes(61),
        )
        .unwrap();
        finish(
            &conn,
            &reminder,
            "new-instance",
            true,
            now + Duration::minutes(61),
        )
        .unwrap();
    }

    #[test]
    fn completing_rest_action_resets_enabled_eye_care_reminders() {
        let db = Database::in_memory();
        let now = crate::settings::timestamp("2026-10-10T10:00:00").unwrap();
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO reminders (id, name, reminder_type, message, enabled, interval_minutes, action_enabled, action_duration_seconds, next_trigger, created_at, updated_at) VALUES ('rest-1','Rest','rest','Rest',1,50,1,180,?1,?1,?1)",
            [stamp(now)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminders (id, name, reminder_type, message, enabled, interval_minutes, action_enabled, action_duration_seconds, next_trigger, created_at, updated_at) VALUES ('eye-1','Eye','eye_care','Eye',1,20,1,20,?1,?1,?1)",
            [stamp(now + Duration::minutes(1))],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminders (id, name, reminder_type, message, enabled, interval_minutes, action_enabled, action_duration_seconds, next_trigger, created_at, updated_at) VALUES ('eye-off','Eye off','eye_care','Eye',0,20,1,20,?1,?1,?1)",
            [stamp(now + Duration::minutes(1))],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminders (id, name, reminder_type, message, enabled, interval_minutes, action_enabled, action_duration_seconds, next_trigger, created_at, updated_at) VALUES ('drink-1','Drink','drink','Drink',1,60,0,0,?1,?1,?1)",
            [stamp(now + Duration::minutes(10))],
        )
        .unwrap();

        let rest = crate::commands::get_reminder_by_id(&conn, "rest-1").unwrap();

        // Manual finish after only 5s should NOT reset eye care.
        shown(&conn, "rest-1", "inst-short", now).unwrap();
        respond(&conn, &rest, "inst-short", "completed", None, now).unwrap();
        let reset = finish(&conn, &rest, "inst-short", true, now + Duration::seconds(5)).unwrap();
        assert!(reset.is_empty());
        let eye_next: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'eye-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(eye_next, stamp(now + Duration::minutes(1)));

        // Completing the full 180s rest countdown resets enabled eye_care, leaving disabled eye_care and drink untouched.
        let round2 = now + Duration::minutes(50);
        shown(&conn, "rest-1", "inst-full", round2).unwrap();
        respond(&conn, &rest, "inst-full", "completed", None, round2).unwrap();
        let finished_at = round2 + Duration::seconds(180);
        let reset = finish(&conn, &rest, "inst-full", false, finished_at).unwrap();
        assert_eq!(reset, vec!["eye-1".to_string()]);
        let eye_next: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'eye-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(eye_next, stamp(finished_at + Duration::minutes(20)));
        let disabled_eye_next: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'eye-off'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(disabled_eye_next, stamp(now + Duration::minutes(1)));
        let drink_next: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'drink-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(drink_next, stamp(now + Duration::minutes(10)));
    }

    #[test]
    fn manual_finish_excludes_locked_and_sleeping_time_from_coordination() {
        let start = crate::settings::timestamp("2026-10-10T10:00:00").unwrap();
        for (source, target, threshold) in [
            ("default-rest", "default-eye-care", 20),
            ("default-stand", "default-rest", 60),
        ] {
            for active_seconds in [threshold - 1, threshold] {
                let db = Database::in_memory();
                let mut conn = db.conn.lock().unwrap();
                crate::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
                conn.execute(
                    "UPDATE reminders SET enabled = 1, next_trigger = ?1",
                    [stamp(start + Duration::minutes(2))],
                )
                .unwrap();
                let reminder = crate::commands::get_reminder_by_id(&conn, source).unwrap();
                shown(&conn, source, "instance", start).unwrap();
                respond(&conn, &reminder, "instance", "completed", None, start).unwrap();
                let paused_at = start + Duration::seconds(5);
                let pause = Duration::minutes(10);
                crate::commands::compensate_system_pause(&conn, paused_at, paused_at + pause)
                    .unwrap();
                let finish_at = start + pause + Duration::seconds(active_seconds);
                let ids = finish(&conn, &reminder, "instance", true, finish_at).unwrap();
                assert_eq!(
                    ids.iter().any(|id| id == target),
                    active_seconds >= threshold
                );
                let triggered_at: String = conn
                    .query_row(
                        "SELECT triggered_at FROM reminder_logs WHERE id = 'instance'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(triggered_at, stamp(start));
            }
        }
    }

    #[test]
    fn rest_and_stand_coordinate_without_redundant_interruptions() {
        let db = Database::in_memory();
        let now = crate::settings::timestamp("2026-10-10T10:00:00").unwrap();
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO reminders (id, name, reminder_type, message, enabled, interval_minutes, action_enabled, action_duration_seconds, next_trigger, created_at, updated_at) VALUES ('rest-1','Rest','rest','Rest',1,50,1,180,?1,?1,?1)",
            [stamp(now)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminders (id, name, reminder_type, message, enabled, interval_minutes, action_enabled, action_duration_seconds, next_trigger, created_at, updated_at) VALUES ('stand-1','Stand','stand','Stand',1,60,1,900,?1,?1,?1)",
            [stamp(now + Duration::minutes(4))],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminders (id, name, reminder_type, message, enabled, interval_minutes, action_enabled, action_duration_seconds, next_trigger, created_at, updated_at) VALUES ('eye-1','Eye','eye_care','Eye',1,20,1,20,?1,?1,?1)",
            [stamp(now + Duration::minutes(12))],
        )
        .unwrap();

        let rest = crate::commands::get_reminder_by_id(&conn, "rest-1").unwrap();
        shown(&conn, "rest-1", "rest-run", now).unwrap();
        respond(&conn, &rest, "rest-run", "completed", None, now).unwrap();
        let rest_end = now + Duration::seconds(180);
        let coordinated = finish(&conn, &rest, "rest-run", false, rest_end).unwrap();
        assert!(coordinated.contains(&"eye-1".to_string()));
        assert!(coordinated.contains(&"stand-1".to_string()));

        let stand_next: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'stand-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stand_next, stamp(rest_end + Duration::minutes(15)));

        // Now complete standing when rest is due in 2 minutes: rest gets buffered by 10m, eye_care is untouched.
        let stand_start = rest_end + Duration::minutes(15);
        conn.execute(
            "UPDATE reminders SET next_trigger = ?1 WHERE id = 'rest-1'",
            [stamp(
                stand_start + Duration::seconds(900) + Duration::minutes(2),
            )],
        )
        .unwrap();
        let eye_before: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'eye-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let stand = crate::commands::get_reminder_by_id(&conn, "stand-1").unwrap();
        shown(&conn, "stand-1", "stand-run", stand_start).unwrap();
        respond(&conn, &stand, "stand-run", "completed", None, stand_start).unwrap();
        let stand_end = stand_start + Duration::seconds(900);
        let stand_coordinated = finish(&conn, &stand, "stand-run", false, stand_end).unwrap();
        assert_eq!(stand_coordinated, vec!["rest-1".to_string()]);
        let rest_next: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'rest-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rest_next, stamp(stand_end + Duration::minutes(10)));
        let eye_after: String = conn
            .query_row(
                "SELECT next_trigger FROM reminders WHERE id = 'eye-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(eye_after, eye_before);
    }

    #[test]
    fn failed_log_write_keeps_action_and_schedule_available_for_retry() {
        let (db, reminder, now) = setup();
        let conn = db.conn.lock().unwrap();
        shown(&conn, "one", "instance", now).unwrap();
        respond(&conn, &reminder, "instance", "completed", None, now).unwrap();
        conn.execute_batch("CREATE TRIGGER fail_log BEFORE INSERT ON reminder_logs BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        assert!(finish(&conn, &reminder, "instance", true, now).is_err());
        assert!(progress(&conn, "instance", now).unwrap().is_some());
        conn.execute_batch("DROP TRIGGER fail_log").unwrap();
        finish(&conn, &reminder, "instance", true, now).unwrap();
    }
}
