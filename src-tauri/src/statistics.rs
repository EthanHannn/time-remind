use crate::db::Database;
use chrono::{Duration, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use tauri::State;

fn resolve_local_datetime(date: NaiveDate) -> Result<chrono::DateTime<Local>, String> {
    let naive = date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| crate::errors::code("invalidDate"))?;

    match Local.from_local_datetime(&naive) {
        LocalResult::Single(value) => Ok(value),
        LocalResult::Ambiguous(value, _) => Ok(value),
        LocalResult::None => Err(crate::errors::code("invalidDate")),
    }
}

fn local_day_bounds_utc(date: NaiveDate) -> Result<(String, String), String> {
    let next_date = date
        .checked_add_signed(Duration::days(1))
        .ok_or_else(|| crate::errors::code("invalidDate"))?;
    let start = resolve_local_datetime(date)?
        .with_timezone(&Utc)
        .format("%Y-%m-%dT%H:%M:%S")
        .to_string();
    let end = resolve_local_datetime(next_date)?
        .with_timezone(&Utc)
        .format("%Y-%m-%dT%H:%M:%S")
        .to_string();

    Ok((start, end))
}

fn parse_utc_timestamp_to_local_date(value: &str) -> Option<NaiveDate> {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
        .ok()
        .map(|timestamp| timestamp.and_utc().with_timezone(&Local).date_naive())
}

/// 获取今日统计
#[tauri::command]
pub fn get_daily_stats(db: State<'_, Database>) -> Result<Vec<ReminderStat>, String> {
    let conn = db.connection()?;
    read_daily_stats(&conn, Local::now().date_naive())
}

fn read_daily_stats(conn: &Connection, today: NaiveDate) -> Result<Vec<ReminderStat>, String> {
    let (start_utc, end_utc) = local_day_bounds_utc(today)?;

    // 先按响应时间索引截取当天的日志，再关联全部提醒，保留停用和无记录的提醒。
    let mut stmt = conn
        .prepare(
            "WITH daily AS (
                 SELECT reminder_id,
                        COUNT(CASE WHEN action = 'completed' THEN 1 END) AS completed_count,
                        COUNT(CASE WHEN action IN ('completed', 'skipped', 'timeout', 'interrupted') THEN 1 END) AS total_count,
                        COUNT(CASE WHEN action = 'postponed' THEN 1 END) AS postponed_count
                 FROM reminder_logs
                 WHERE COALESCE(responded_at, triggered_at) >= ?1
                   AND COALESCE(responded_at, triggered_at) < ?2
                 GROUP BY reminder_id
             )
             SELECT r.id, r.name, r.icon, r.reminder_type,
                    COALESCE(d.completed_count, 0), COALESCE(d.total_count, 0), COALESCE(d.postponed_count, 0)
             FROM reminders r LEFT JOIN daily d ON r.id = d.reminder_id
             ORDER BY r.id",
        )
        .map_err(|e| e.to_string())?;

    let stats = stmt
        .query_map([&start_utc, &end_utc], |row| {
            Ok(ReminderStat {
                reminder_id: row.get(0)?,
                name: row.get(1)?,
                icon: row.get(2)?,
                reminder_type: row.get(3)?,
                completed_count: row.get(4)?,
                total_count: row.get(5)?,
                postponed_count: row.get(6)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    Ok(stats)
}

/// 统计数据结构
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReminderStat {
    pub reminder_id: String,
    pub name: String,
    pub icon: String,
    pub reminder_type: String,
    pub completed_count: i64,
    pub total_count: i64,
    pub postponed_count: i64,
}

/// 趋势统计数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrendStat {
    pub date: String,
    pub completed_count: i64,
    pub total_count: i64,
    pub postponed_count: i64,
}

/// 连续打卡天数
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreakInfo {
    pub reminder_id: String,
    pub name: String,
    pub icon: String,
    pub reminder_type: String,
    pub current_streak: i64,
    pub max_streak: i64,
}

#[derive(Serialize)]
pub struct StatisticsSnapshot {
    daily: Vec<ReminderStat>,
    trend: Vec<TrendStat>,
    streaks: Vec<StreakInfo>,
}

#[tauri::command]
pub fn get_statistics(
    db: State<'_, Database>,
    days: Option<i64>,
) -> Result<StatisticsSnapshot, String> {
    let conn = db.connection()?;
    let today = Local::now().date_naive();
    Ok(StatisticsSnapshot {
        daily: read_daily_stats(&conn, today)?,
        trend: read_trend_stats(&conn, days.unwrap_or(7), today)?,
        streaks: read_streak_stats(&conn, today)?,
    })
}

/// 获取趋势统计（过去 N 天）
#[tauri::command]
pub fn get_trend_stats(
    db: State<'_, Database>,
    days: Option<i64>,
) -> Result<Vec<TrendStat>, String> {
    let conn = db.connection()?;
    read_trend_stats(&conn, days.unwrap_or(7), Local::now().date_naive())
}

fn read_trend_stats(
    conn: &Connection,
    days: i64,
    end_date: NaiveDate,
) -> Result<Vec<TrendStat>, String> {
    let days = days.clamp(1, 365);
    let start_date = end_date
        .checked_sub_signed(Duration::days(days - 1))
        .ok_or_else(|| crate::errors::code("invalidDate"))?;
    let (start_utc, _) = local_day_bounds_utc(start_date)?;
    let (_, end_utc) = local_day_bounds_utc(end_date)?;

    let mut stmt = conn
        .prepare(
            "SELECT COALESCE(responded_at, triggered_at), action
              FROM reminder_logs
              WHERE COALESCE(responded_at, triggered_at) >= ?1 AND COALESCE(responded_at, triggered_at) < ?2",
        )
        .map_err(|e| e.to_string())?;

    let logs = stmt
        .query_map([&start_utc, &end_utc], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;

    let mut stats_by_date: HashMap<NaiveDate, (i64, i64, i64)> = HashMap::new();
    for item in logs {
        let (triggered_at, action) = item.map_err(|e| e.to_string())?;
        if let Some(date) = parse_utc_timestamp_to_local_date(&triggered_at) {
            let entry = stats_by_date.entry(date).or_insert((0, 0, 0));
            if action == "completed" {
                entry.0 += 1;
            }
            if matches!(
                action.as_str(),
                "completed" | "skipped" | "timeout" | "interrupted"
            ) {
                entry.1 += 1;
            }
            if action == "postponed" {
                entry.2 += 1;
            }
        }
    }

    let mut stats = Vec::new();
    let mut current = start_date;
    while current <= end_date {
        let (completed_count, total_count, postponed_count) =
            stats_by_date.get(&current).copied().unwrap_or((0, 0, 0));
        stats.push(TrendStat {
            date: current.format("%Y-%m-%d").to_string(),
            completed_count,
            total_count,
            postponed_count,
        });
        current = current
            .checked_add_signed(Duration::days(1))
            .ok_or_else(|| crate::errors::code("invalidDate"))?;
    }

    Ok(stats)
}

/// 获取连续打卡天数
#[tauri::command]
pub fn get_streak_stats(db: State<'_, Database>) -> Result<Vec<StreakInfo>, String> {
    let conn = db.connection()?;
    read_streak_stats(&conn, Local::now().date_naive())
}

fn read_streak_stats(conn: &Connection, today: NaiveDate) -> Result<Vec<StreakInfo>, String> {
    // 对所有提醒一次读取完成记录，以响应的本地日期去重，保留停用项和零记录项。
    let mut completed = HashMap::<String, BTreeSet<NaiveDate>>::new();
    let mut statement = conn
        .prepare(
            "SELECT reminder_id, COALESCE(responded_at, triggered_at)
         FROM reminder_logs WHERE action = 'completed'",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = statement.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let time = row
            .get_ref(1)
            .map_err(|e| e.to_string())?
            .as_str()
            .map_err(|e| e.to_string())?;
        if let Some(date) = parse_utc_timestamp_to_local_date(time).filter(|day| *day <= today) {
            let id = row
                .get_ref(0)
                .map_err(|e| e.to_string())?
                .as_str()
                .map_err(|e| e.to_string())?;
            if let Some(days) = completed.get_mut(id) {
                days.insert(date);
            } else {
                completed.insert(id.to_owned(), BTreeSet::from([date]));
            }
        }
    }
    let mut stmt = conn
        .prepare("SELECT id, name, icon, reminder_type FROM reminders")
        .map_err(|e| e.to_string())?;
    let reminders = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut results = Vec::new();
    for reminder in reminders {
        let (id, name, icon, reminder_type) = reminder.map_err(|e| e.to_string())?;
        let completed_dates = completed.remove(&id).unwrap_or_default();
        let mut current_streak = 0i64;
        let mut current_date = if completed_dates.contains(&today) {
            today
        } else {
            today
                .pred_opt()
                .ok_or_else(|| crate::errors::code("invalidDate"))?
        };
        while completed_dates.contains(&current_date) {
            current_streak += 1;
            let Some(previous_date) = current_date.checked_sub_signed(Duration::days(1)) else {
                break;
            };
            current_date = previous_date;
        }

        let mut max_streak = 0i64;
        let mut temp_streak = 0i64;
        let mut previous_date: Option<NaiveDate> = None;
        for date in &completed_dates {
            if let Some(last_date) = previous_date {
                let next_expected = last_date
                    .checked_add_signed(Duration::days(1))
                    .ok_or_else(|| crate::errors::code("invalidDate"))?;
                if *date == next_expected {
                    temp_streak += 1;
                } else {
                    max_streak = max_streak.max(temp_streak);
                    temp_streak = 1;
                }
            } else {
                temp_streak = 1;
            }
            previous_date = Some(*date);
        }
        max_streak = max_streak.max(temp_streak);

        results.push(StreakInfo {
            reminder_id: id,
            name,
            icon,
            reminder_type,
            current_streak,
            max_streak,
        });
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_totals_keep_empty_reminders_and_exclude_the_next_midnight() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        let today = Local::now().date_naive();
        let (start, end) = local_day_bounds_utc(today).unwrap();
        conn.execute(
            "INSERT INTO reminders (id, name, enabled, created_at, updated_at)
             VALUES ('c','C',1,'',''), ('b','B',0,'',''), ('a','A',1,'','')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminder_logs VALUES
             ('1','a','completed',?1,NULL), ('2','a','postponed',?1,?1),
             ('3','b','skipped',?1,NULL), ('4','b','timeout',?1,?1),
             ('5','b','interrupted',?1,?1), ('6','b','completed',?1,?2)",
            [&start, &end],
        )
        .unwrap();
        let daily = read_daily_stats(&conn, today).unwrap();
        let counts: Vec<_> = daily
            .iter()
            .map(|s| {
                (
                    s.reminder_id.as_str(),
                    s.completed_count,
                    s.total_count,
                    s.postponed_count,
                )
            })
            .collect();
        assert_eq!(counts, [("a", 1, 1, 1), ("b", 0, 3, 0), ("c", 0, 0, 0)]);
    }

    #[test]
    fn statistics_keep_disabled_history_and_count_final_outcomes_on_response_day() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        conn.execute("INSERT INTO reminders (id, name, created_at, updated_at) VALUES ('one', 'One', '', '')", []).unwrap();
        let today = Local::now().date_naive();
        let (midnight, _) = local_day_bounds_utc(today).unwrap();
        let before = (crate::settings::timestamp(&midnight).unwrap() - Duration::seconds(10))
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        for (id, action) in [
            ("one", "postponed"),
            ("two", "postponed"),
            ("three", "completed"),
        ] {
            conn.execute(
                "INSERT INTO reminder_logs VALUES (?1, 'one', ?2, ?3, ?4)",
                (id, action, &before, &midnight),
            )
            .unwrap();
        }
        for enabled in [true, false] {
            conn.execute("UPDATE reminders SET enabled = ?1", [enabled])
                .unwrap();
            let daily = read_daily_stats(&conn, today).unwrap();
            let trend = read_trend_stats(&conn, 1, today).unwrap();
            assert_eq!(
                (
                    daily[0].completed_count,
                    daily[0].total_count,
                    daily[0].postponed_count
                ),
                (1, 1, 2)
            );
            assert_eq!(
                (
                    trend[0].completed_count,
                    trend[0].total_count,
                    trend[0].postponed_count
                ),
                (1, 1, 2)
            );
            assert_eq!(
                read_streak_stats(&conn, today).unwrap()[0].current_streak,
                1
            );
        }
    }

    #[test]
    fn streak_is_retained_until_today_ends_and_includes_history_older_than_ninety_days() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        conn.execute("INSERT INTO reminders (id, name, created_at, updated_at) VALUES ('one', 'One', '', '')", []).unwrap();
        let today = Local::now().date_naive();
        for days in 1..=120 {
            let date = today - Duration::days(days);
            let (timestamp, _) = local_day_bounds_utc(date).unwrap();
            conn.execute(
                "INSERT INTO reminder_logs VALUES (?1, 'one', 'completed', ?1, ?1)",
                [timestamp],
            )
            .unwrap();
        }
        let stats = read_streak_stats(&conn, today).unwrap();
        assert_eq!((stats[0].current_streak, stats[0].max_streak), (120, 120));
        let next = read_streak_stats(&conn, today.succ_opt().unwrap()).unwrap();
        assert_eq!((next[0].current_streak, next[0].max_streak), (0, 120));
    }

    #[test]
    fn grouped_history_separates_reminders_and_preserves_local_days() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        conn.execute_batch("INSERT INTO reminders (id, name, created_at, updated_at) VALUES ('a','A','',''),('b','B','',''),('c','C','','');").unwrap();
        let today = Local::now().date_naive();
        for (i, (id, offset, action)) in [
            ("a", 3, "completed"),
            ("a", 2, "completed"),
            ("a", 2, "completed"),
            ("a", 1, "timeout"),
            ("a", 0, "completed"),
            ("b", 0, "skipped"),
            ("b", -1, "completed"),
        ]
        .into_iter()
        .enumerate()
        {
            let time = local_day_bounds_utc(today - Duration::days(offset))
                .unwrap()
                .0;
            conn.execute(
                "INSERT INTO reminder_logs VALUES (?1, ?2, ?3, ?4, NULL)",
                (i.to_string(), id, action, time),
            )
            .unwrap();
        }
        let streaks = read_streak_stats(&conn, today).unwrap();
        assert_eq!(streaks.len(), 3);
        for row in streaks {
            let expected = if row.reminder_id == "a" {
                (1, 2)
            } else {
                (0, 0)
            };
            assert_eq!((row.current_streak, row.max_streak), expected);
        }
        let trend = read_trend_stats(&conn, 4, today).unwrap();
        assert_eq!(
            trend
                .iter()
                .map(|day| day.completed_count)
                .collect::<Vec<_>>(),
            [1, 2, 0, 1]
        );
    }
}
