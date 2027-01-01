use rusqlite::{ffi, Connection, ErrorCode, Result};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::AppHandle;
use tauri::Manager;
use uuid::Uuid;

// 只跳过单行类型转换失败，保留原始记录。数据库读写错误仍由调用方回滚。
pub(crate) fn readable_row<T>(row: Result<T>) -> Option<Result<T>> {
    match row {
        Err(
            rusqlite::Error::InvalidColumnType(..)
            | rusqlite::Error::FromSqlConversionFailure(..)
            | rusqlite::Error::IntegralValueOutOfRange(..),
        ) => {
            crate::app_log::warn("跳过字段类型异常的提醒，保留原始记录");
            None
        }
        other => Some(other),
    }
}

/// 数据库包装器
pub struct Database {
    pub conn: Mutex<Connection>,
}

impl Database {
    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        let db = Self {
            conn: Mutex::new(Connection::open_in_memory().unwrap()),
        };
        db.migrate().unwrap();
        db
    }

    // 工作线程异常退出后，先回滚尚未提交的事务再恢复锁，防止监督任务在同一把锁上再次退出。
    pub(crate) fn connection(&self) -> std::result::Result<MutexGuard<'_, Connection>, String> {
        match self.conn.lock() {
            Ok(conn) => Ok(conn),
            Err(poisoned) => {
                let conn = poisoned.into_inner();
                if !conn.is_autocommit() {
                    conn.execute_batch("ROLLBACK")
                        .map_err(|error| error.to_string())?;
                }
                self.conn.clear_poison();
                crate::app_log::warn("已恢复数据库锁");
                Ok(conn)
            }
        }
    }

    /// 初始化数据库
    pub fn init(app: &AppHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let dir = app.path().app_data_dir()?;
        std::fs::create_dir_all(&dir)?;
        Ok(Self::open_path(
            &dir.join("time-remind.db"),
            Duration::from_secs(5),
        )?)
    }

    fn open_path(path: &Path, timeout: Duration) -> Result<Self> {
        // 占用、权限和磁盘故障不等于文件损坏。仅由 SQLite 确认损坏后才允许隔离原库。
        let conn = match Self::try_open(path, timeout) {
            Ok(conn) => conn,
            Err(error)
                if matches!(
                    error.sqlite_error_code(),
                    Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
                ) =>
            {
                // 仍有日志文件时保持整组文件不动，以免新库误用旧日志。
                for suffix in ["-wal", "-shm", "-journal"] {
                    let mut sidecar = path.as_os_str().to_owned();
                    sidecar.push(suffix);
                    if Path::new(&sidecar).try_exists().unwrap_or(true) {
                        return Err(error);
                    }
                }
                match Self::backup_corrupted(path) {
                    Ok(Some(backup)) => {
                        crate::app_log::warn(format!("已将损坏的数据库备份至 {}", backup.display()))
                    }
                    Ok(None) => return Err(error),
                    Err(cause) => {
                        crate::app_log::error(format!("数据库备份失败，停止重建：{cause}"));
                        return Err(error);
                    }
                }
                Self::try_open(path, timeout)?
            }
            Err(error) => return Err(error),
        };
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.migrate()?;
        Ok(db)
    }

    fn try_open(path: &Path, timeout: Duration) -> Result<Connection> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(timeout)?;
        let integrity: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(rusqlite::Error::SqliteFailure(
                ffi::Error::new(ffi::SQLITE_CORRUPT),
                Some(integrity),
            ));
        }
        Ok(conn)
    }

    fn corrupted_backup_path(db_path: &Path) -> PathBuf {
        let timestamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
        let suffix = Uuid::new_v4().simple().to_string();
        let file_name = db_path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("time-remind.db");

        db_path.with_file_name(format!("{file_name}.corrupted.{timestamp}.{suffix}"))
    }

    /// 备份损坏的数据库
    fn backup_corrupted(db_path: &Path) -> std::io::Result<Option<PathBuf>> {
        if db_path.try_exists()? {
            let backup_path = Self::corrupted_backup_path(db_path);
            std::fs::rename(db_path, &backup_path)?;
            return Ok(Some(backup_path));
        }

        Ok(None)
    }

    /// 执行数据库迁移
    fn migrate(&self) -> Result<()> {
        let mut connection = self.conn.lock().unwrap();
        let conn = connection.transaction()?;
        conn.execute_batch(crate::lifecycle::SCHEMA)?;
        let existing_database: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'reminders')",
            [], |row| row.get(0),
        )?;

        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS reminders (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                reminder_type TEXT NOT NULL DEFAULT 'custom',
                icon TEXT NOT NULL DEFAULT 'custom',
                message TEXT NOT NULL DEFAULT '',
                interval_minutes INTEGER NOT NULL DEFAULT 60,
                break_duration_minutes INTEGER NOT NULL DEFAULT 0,
                break_notification_enabled INTEGER NOT NULL DEFAULT 0,
                action_enabled INTEGER NOT NULL DEFAULT 0,
                action_title TEXT NOT NULL DEFAULT '',
                action_message TEXT NOT NULL DEFAULT '',
                action_duration_seconds INTEGER NOT NULL DEFAULT 0,
                action_completion_mode TEXT NOT NULL DEFAULT 'auto',
                enabled INTEGER NOT NULL DEFAULT 1,
                next_trigger TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS reminder_logs (
                id TEXT PRIMARY KEY,
                reminder_id TEXT NOT NULL,
                action TEXT NOT NULL,
                triggered_at TEXT NOT NULL,
                responded_at TEXT,
                FOREIGN KEY (reminder_id) REFERENCES reminders(id)
            );

            CREATE INDEX IF NOT EXISTS idx_reminders_due
                ON reminders(next_trigger) WHERE enabled = 1;

            CREATE INDEX IF NOT EXISTS idx_reminder_logs_reminder_id
                ON reminder_logs(reminder_id);

            CREATE INDEX IF NOT EXISTS idx_reminder_logs_triggered_at
                ON reminder_logs(triggered_at);

            CREATE INDEX IF NOT EXISTS idx_reminder_logs_outcome_at
                ON reminder_logs(COALESCE(responded_at, triggered_at));

            CREATE INDEX IF NOT EXISTS idx_completed_reminder_days
                ON reminder_logs(reminder_id, COALESCE(responded_at, triggered_at))
                WHERE action = 'completed';

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS app_metadata (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;
        // An empty existing database can be an intentional user choice.
        // Keep this marker outside settings so replace-import cannot reset it.
        conn.execute(
            "INSERT OR IGNORE INTO app_metadata (key, value) VALUES ('defaults_initialized', ?1)",
            [if existing_database { "true" } else { "false" }],
        )?;

        let mut stmt = conn.prepare("PRAGMA table_info(reminders)")?;
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;

        if !columns
            .iter()
            .any(|column| column == "break_duration_minutes")
        {
            conn.execute(
                "ALTER TABLE reminders ADD COLUMN break_duration_minutes INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }

        if !columns
            .iter()
            .any(|column| column == "break_notification_enabled")
        {
            conn.execute(
                "ALTER TABLE reminders ADD COLUMN break_notification_enabled INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }

        if !columns
            .iter()
            .any(|column| column == "action_duration_seconds")
        {
            conn.execute(
                "ALTER TABLE reminders ADD COLUMN action_duration_seconds INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }

        if !columns.iter().any(|column| column == "action_enabled") {
            conn.execute(
                "ALTER TABLE reminders ADD COLUMN action_enabled INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }

        if !columns.iter().any(|column| column == "action_title") {
            conn.execute(
                "ALTER TABLE reminders ADD COLUMN action_title TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }

        if !columns.iter().any(|column| column == "action_message") {
            conn.execute(
                "ALTER TABLE reminders ADD COLUMN action_message TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }

        if !columns
            .iter()
            .any(|column| column == "action_completion_mode")
        {
            conn.execute(
                "ALTER TABLE reminders ADD COLUMN action_completion_mode TEXT NOT NULL DEFAULT 'auto'",
                [],
            )?;
        }

        if !columns.iter().any(|column| column == "template_fields") {
            conn.execute("ALTER TABLE reminders ADD COLUMN template_fields TEXT", [])?;
        }

        // Convert legacy action fields only when adding the action switch.
        // Running this on every launch would overwrite an explicit disabled value.
        if !columns.iter().any(|column| column == "action_enabled") {
            conn.execute(
                "UPDATE reminders
             SET action_duration_seconds = break_duration_minutes * 60
             WHERE reminder_type = 'rest'
               AND break_notification_enabled = 1
               AND break_duration_minutes > 0
               AND action_duration_seconds = 0",
                [],
            )?;

            conn.execute(
                "UPDATE reminders
             SET action_duration_seconds = 20
             WHERE reminder_type = 'eye_care'
               AND action_duration_seconds = 0",
                [],
            )?;

            conn.execute(
            "UPDATE reminders
             SET action_enabled = 1,
                 action_completion_mode = CASE WHEN action_completion_mode = '' THEN 'auto' ELSE action_completion_mode END
             WHERE reminder_type = 'rest'
               AND break_notification_enabled = 1
               AND action_duration_seconds > 0",
            [],
        )?;

            conn.execute(
            "UPDATE reminders
             SET action_enabled = 1,
                 action_completion_mode = CASE WHEN action_completion_mode = '' THEN 'auto' ELSE action_completion_mode END
             WHERE reminder_type = 'eye_care'
               AND action_duration_seconds > 0",
            [],
        )?;
        }

        drop(stmt);
        conn.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarting_does_not_reenable_disabled_actions() {
        let db = Database::in_memory();
        for kind in ["rest", "eye_care", "drink", "custom"] {
            db.conn.lock().unwrap().execute(
                "INSERT INTO reminders (id, name, reminder_type, break_notification_enabled, break_duration_minutes, created_at, updated_at) VALUES (?1, ?1, ?1, 1, 5, '', '')", [kind]).unwrap();
        }
        db.migrate().unwrap();
        let conn = db.conn.lock().unwrap();
        let enabled: i64 = conn.query_row("SELECT COUNT(*) FROM reminders WHERE action_enabled != 0 OR action_duration_seconds != 0", [], |row| row.get(0)).unwrap();
        assert_eq!(enabled, 0);
    }

    #[test]
    fn upgrading_an_empty_existing_database_marks_defaults_initialized() {
        let db = Database::in_memory();
        db.conn
            .lock()
            .unwrap()
            .execute("DROP TABLE app_metadata", [])
            .unwrap();
        db.migrate().unwrap();
        let marker: String = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM app_metadata WHERE key = 'defaults_initialized'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(marker, "true");
    }

    fn temp_db_path(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("time-remind-db-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("test dir should be created");
        dir.join(name)
    }

    #[test]
    fn locked_database_is_never_renamed_or_replaced() {
        let path = temp_db_path("locked.db");
        let writer = Connection::open(&path).unwrap();
        writer
            .execute_batch(
                "CREATE TABLE probe(n INTEGER); INSERT INTO probe VALUES(17); BEGIN EXCLUSIVE;",
            )
            .unwrap();
        let result = Database::open_path(&path, Duration::from_millis(25));
        assert!(
            matches!(result, Err(rusqlite::Error::SqliteFailure(err, _)) if err.code == ErrorCode::DatabaseBusy)
        );
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
        writer.execute_batch("ROLLBACK").unwrap();
        drop(writer);
        let db = Database::open_path(&path, Duration::from_secs(1)).unwrap();
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT n FROM probe", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            17
        );
        drop(db);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn recovery_requires_confirmed_corruption_and_a_successful_backup() {
        let path = temp_db_path("broken.db");
        let broken = b"not a sqlite database file";
        std::fs::write(&path, broken).unwrap();
        let db = Database::open_path(&path, Duration::from_secs(1)).unwrap();
        assert_eq!(
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM reminders", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        let original = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().contains(".corrupted."))
            .unwrap();
        assert_eq!(std::fs::read(original.path()).unwrap(), broken);
        drop(db);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn corruption_with_a_sidecar_keeps_both_files_in_place() {
        let path = temp_db_path("broken.db");
        let sidecar = path.with_file_name("broken.db-shm");
        let broken = b"not a sqlite database file";
        std::fs::write(&path, broken).unwrap();
        std::fs::write(&sidecar, b"journal").unwrap();
        assert!(Database::open_path(&path, Duration::from_millis(25)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), broken);
        assert_eq!(std::fs::read(&sidecar).unwrap(), b"journal");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn inaccessible_database_does_not_start_recovery() {
        let path = temp_db_path("directory.db");
        std::fs::create_dir(&path).unwrap();
        assert!(Database::open_path(&path, Duration::from_millis(25)).is_err());
        assert!(path.is_dir());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn backup_corrupted_preserves_database_content() {
        let db_path = temp_db_path("time-remind.db");
        std::fs::write(&db_path, b"broken database").expect("test database should be written");

        let backup_path = Database::backup_corrupted(&db_path)
            .expect("backup should succeed")
            .expect("backup path should exist");

        assert!(!db_path.exists());
        assert!(backup_path.exists());
        assert_eq!(
            std::fs::read(&backup_path).expect("backup should be readable"),
            b"broken database"
        );
        assert!(backup_path
            .file_name()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.starts_with("time-remind.db.corrupted.")));

        let _ = std::fs::remove_file(backup_path);
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }

    #[test]
    fn backup_corrupted_ignores_missing_database() {
        let db_path = temp_db_path("missing.db");

        let backup_path = Database::backup_corrupted(&db_path).expect("backup should not fail");

        assert!(backup_path.is_none());
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}
