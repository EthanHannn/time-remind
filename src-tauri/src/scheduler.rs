use chrono::{DateTime, Duration as ChronoDuration, Local, NaiveTime, Utc};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::{interval, sleep, Duration};

use crate::db::Database;
use crate::fullscreen::is_foreground_window_fullscreen;
use crate::models::Reminder;
use crate::power::PowerMonitor;

const NOTIFICATION_WINDOW_WIDTH: f64 = 400.0;
const NOTIFICATION_WINDOW_HEIGHT: f64 = 232.0;
const NOTIFICATION_WINDOW_RIGHT_MARGIN: f64 = 20.0;
const NOTIFICATION_WINDOW_BOTTOM_MARGIN: f64 = 96.0;
const NEXT_NOTIFICATION_DELAY_MS: u64 = 220;
const COMPLETION_FEEDBACK_MS: u64 = 1800;

pub(crate) fn notification_window_position(
    work_area_position: tauri::PhysicalPosition<i32>,
    work_area_size: tauri::PhysicalSize<u32>,
    scale_factor: f64,
    size: tauri::LogicalSize<f64>,
) -> tauri::PhysicalPosition<i32> {
    let window_width = size.width * scale_factor;
    let window_height = size.height * scale_factor;
    let right_margin = NOTIFICATION_WINDOW_RIGHT_MARGIN * scale_factor;
    let bottom_margin = NOTIFICATION_WINDOW_BOTTOM_MARGIN * scale_factor;

    let left = f64::from(work_area_position.x);
    let top = f64::from(work_area_position.y);
    let x = (left + f64::from(work_area_size.width) - window_width - right_margin).max(left);
    let y = (top + f64::from(work_area_size.height) - window_height - bottom_margin).max(top);

    tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32)
}

pub(crate) fn notification_window_size(window: &tauri::WebviewWindow) -> tauri::LogicalSize<f64> {
    window
        .inner_size()
        .ok()
        .map(|size| size.to_logical(window.scale_factor().unwrap_or(1.0)))
        .unwrap_or(tauri::LogicalSize::new(
            NOTIFICATION_WINDOW_WIDTH,
            NOTIFICATION_WINDOW_HEIGHT,
        ))
}

#[tauri::command]
pub fn resize_notification_window(
    window: tauri::WebviewWindow,
    width: f64,
    height: f64,
) -> Result<(), String> {
    if !matches!(window.label(), "notification" | "notification-preview")
        || !width.is_finite()
        || !height.is_finite()
        || !(280.0..=420.0).contains(&width)
        || !(64.0..=440.0).contains(&height)
    {
        return Err("Invalid notification size".into());
    }
    let monitor = window
        .current_monitor()
        .map_err(|error| error.to_string())?;
    let size = tauri::LogicalSize::new(width, height);

    #[cfg(target_os = "windows")]
    if let (Some(monitor), Ok(hwnd)) = (monitor.as_ref(), window.hwnd()) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER,
        };
        let scale = monitor.scale_factor();
        let area = monitor.work_area();
        let position = notification_window_position(area.position, area.size, scale, size);
        let physical_width = (width * scale).round() as i32;
        let physical_height = (height * scale).round() as i32;
        unsafe {
            SetWindowPos(
                HWND(hwnd.0),
                None,
                position.x,
                position.y,
                physical_width,
                physical_height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
            .map_err(|error| error.to_string())?;
        }
        return Ok(());
    }

    window
        .set_size(tauri::Size::Logical(size))
        .map_err(|error| error.to_string())?;
    if let Some(monitor) = monitor {
        let area = monitor.work_area();
        let position =
            notification_window_position(area.position, area.size, monitor.scale_factor(), size);
        window
            .set_position(tauri::Position::Physical(position))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// 通知窗口显示数据
#[derive(Debug, Clone, Serialize)]
pub struct NotificationData {
    pub queue_revision: u64,
    pub notification_id: String,
    pub reminder_id: String,
    pub name: String,
    pub icon: String,
    pub reminder_type: String,
    pub message: String,
    pub break_duration_minutes: i64,
    pub break_notification_enabled: bool,
    pub action_enabled: bool,
    pub action_title: String,
    pub action_title_is_default: bool,
    pub action_message: String,
    pub action_duration_seconds: i64,
    pub action_completion_mode: String,
    pub pending_count: usize,
    pub action_remaining_seconds: Option<i64>,
    pub visible: bool,
    pub system_paused: bool,
}

impl NotificationData {
    fn new(reminder: Reminder, notification_id: String) -> Self {
        Self {
            queue_revision: 0,
            notification_id,
            reminder_id: reminder.id,
            name: reminder.name,
            icon: reminder.icon,
            reminder_type: reminder.reminder_type,
            message: reminder.message,
            break_duration_minutes: reminder.break_duration_minutes,
            break_notification_enabled: reminder.break_notification_enabled,
            action_enabled: reminder.action_enabled,
            action_title: reminder.action_title,
            action_title_is_default: reminder
                .template_fields
                .as_ref()
                .is_some_and(|fields| fields.iter().any(|field| field == "action_title")),
            action_message: reminder.action_message,
            action_duration_seconds: reminder.action_duration_seconds,
            action_completion_mode: reminder.action_completion_mode,
            pending_count: 0,
            action_remaining_seconds: None,
            visible: true,
            system_paused: false,
        }
    }

    fn refresh_copy(&mut self, conn: &Connection) -> Result<(), String> {
        let reminder = crate::commands::get_reminder_by_id(conn, &self.reminder_id)?;
        self.name = reminder.name;
        self.message = reminder.message;
        self.action_title = reminder.action_title;
        self.action_title_is_default = reminder
            .template_fields
            .as_ref()
            .is_some_and(|fields| fields.iter().any(|field| field == "action_title"));
        self.action_message = reminder.action_message;
        Ok(())
    }
}

#[derive(Clone)]
struct NotificationIdentity {
    reminder_id: String,
    notification_id: String,
}

impl NotificationIdentity {
    fn matches(&self, reminder_id: &str, notification_id: &str) -> bool {
        self.reminder_id == reminder_id && self.notification_id == notification_id
    }
}

/// 通知队列状态
#[derive(Debug, Clone, Serialize)]
struct NotificationQueueState {
    pub queue_revision: u64,
    pub current_notification_id: Option<String>,
    pub current_reminder_id: Option<String>,
    pub pending_count: usize,
}

#[derive(Default)]
struct NotificationQueue {
    current: Option<NotificationIdentity>,
    current_completed_until: Option<std::time::Instant>,
    current_hidden_for_fullscreen: bool,
    pending: VecDeque<NotificationData>,
    revision: u64,
    last_emitted_revision: u64,
}

#[derive(Debug, PartialEq)]
enum PresentationChange {
    None,
    Hide,
    Show,
    Close,
}

#[derive(Clone, Serialize)]
struct NotificationPresentation {
    notification_id: String,
    reminder_id: String,
    visible: bool,
}

impl NotificationQueue {
    fn has_work(&self) -> bool {
        self.current.is_some() || !self.pending.is_empty()
    }

    fn take_update(&mut self) -> Option<NotificationQueueState> {
        if self.revision == self.last_emitted_revision {
            return None;
        }
        self.last_emitted_revision = self.revision;
        Some(self.snapshot())
    }

    fn remove(&mut self, reminder_id: &str) -> bool {
        let current = self
            .current
            .as_ref()
            .is_some_and(|item| item.reminder_id == reminder_id);
        if current {
            self.clear_current();
        }
        let before = self.pending.len();
        self.pending.retain(|item| item.reminder_id != reminder_id);
        if current || self.pending.len() != before {
            self.revision += 1;
        }
        current
    }

    // 窗口可能晚于首条通知完成事件注册。仅恢复当前仍在数据库中生效的实例，
    // 不重复入队、写日志或重启动作。锁屏时按冻结的时钟读取剩余时间。
    fn current_data(
        &self,
        conn: &Connection,
        now: DateTime<Utc>,
    ) -> Result<Option<NotificationData>, String> {
        let Some(current) = self.current.as_ref() else {
            return Ok(None);
        };
        if self.current_completed_until.is_some() || crate::commands::all_reminders_paused(conn) {
            return Ok(None);
        }
        let active: bool = conn
            .query_row(
                "SELECT EXISTS(
                SELECT 1 FROM active_notifications a
                JOIN reminders r ON r.id = a.reminder_id
                WHERE a.notification_id = ?1 AND a.reminder_id = ?2 AND r.enabled = 1
            )",
                (&current.notification_id, &current.reminder_id),
                |r| r.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !active {
            return Ok(None);
        }
        let pause = crate::commands::setting_timestamp(conn, crate::commands::SYSTEM_PAUSED_AT_KEY);
        let progress =
            crate::lifecycle::progress(conn, &current.notification_id, pause.unwrap_or(now))?;
        if progress
            .as_ref()
            .is_some_and(|value| value.remaining_seconds == 0)
        {
            return Ok(None);
        }
        let reminder = crate::commands::get_reminder_by_id(conn, &current.reminder_id)?;
        let mut data = NotificationData::new(reminder, current.notification_id.clone());
        data.queue_revision = self.revision;
        data.pending_count = self.pending.len();
        data.visible = !self.current_hidden_for_fullscreen;
        data.system_paused = pause.is_some();
        if let Some(progress) = progress {
            data.action_enabled = true;
            data.action_duration_seconds = progress.duration_seconds;
            data.action_remaining_seconds = Some(progress.remaining_seconds);
        }
        Ok(Some(data))
    }

    fn clear_current(&mut self) {
        self.current = None;
        self.current_completed_until = None;
        self.current_hidden_for_fullscreen = false;
    }

    fn presentation_change(&self, fullscreen: bool, now: std::time::Instant) -> PresentationChange {
        if self.current.is_none() {
            return PresentationChange::None;
        }
        if self
            .current_completed_until
            .is_some_and(|until| until <= now || fullscreen)
        {
            return PresentationChange::Close;
        }
        match (fullscreen, self.current_hidden_for_fullscreen) {
            (true, false) => PresentationChange::Hide,
            (false, true) => PresentationChange::Show,
            _ => PresentationChange::None,
        }
    }

    fn snapshot(&self) -> NotificationQueueState {
        NotificationQueueState {
            queue_revision: self.revision,
            current_reminder_id: self.current.as_ref().map(|item| item.reminder_id.clone()),
            current_notification_id: self
                .current
                .as_ref()
                .map(|item| item.notification_id.clone()),
            pending_count: self.pending.len(),
        }
    }
}

#[tauri::command]
pub fn get_current_notification(
    db: tauri::State<'_, Database>,
    scheduler: tauri::State<'_, Scheduler>,
) -> Result<Option<NotificationData>, String> {
    scheduler.refresh_power()?;
    let conn = db.connection()?;
    let queue = scheduler
        .queue
        .lock()
        .map_err(|_| crate::errors::code("unavailable"))?;
    queue.current_data(&conn, Utc::now())
}

/// 免打扰配置
#[derive(Debug, Clone)]
struct DndConfig {
    start: NaiveTime,
    end: NaiveTime,
}

/// 静默调度决策
#[derive(Debug, Clone)]
struct DndDecision {
    next_trigger: DateTime<Utc>,
    reason: &'static str,
}

/// 从数据库读取免打扰配置
fn get_dnd_config_from_db(conn: &Connection) -> Option<DndConfig> {
    if crate::settings::read_value(conn, "dnd_enabled").as_deref() != Some("true") {
        return None;
    }

    let time = |key, default_hour| {
        crate::settings::read_value(conn, key)
            .and_then(|value| NaiveTime::parse_from_str(&value, "%H:%M").ok())
            .unwrap_or_else(|| NaiveTime::from_hms_opt(default_hour, 0, 0).unwrap())
    };
    Some(DndConfig {
        start: time("dnd_start", 22),
        end: time("dnd_end", 8),
    })
}

/// 检查当前是否在免打扰时间段内
fn is_in_dnd_period(config: &DndConfig, now: DateTime<Utc>) -> bool {
    let now = now.with_timezone(&Local).time();

    if config.start <= config.end {
        now >= config.start && now < config.end
    } else {
        now >= config.start || now < config.end
    }
}

fn next_dnd_end_utc(config: &DndConfig, now: DateTime<Utc>) -> DateTime<Utc> {
    let local_now = now.with_timezone(&Local);
    let today = local_now.date_naive();
    let end_date = if config.start <= config.end {
        today
    } else if local_now.time() >= config.start {
        today
            .checked_add_signed(ChronoDuration::days(1))
            .unwrap_or(today)
    } else {
        today
    };

    let end_naive = end_date.and_time(config.end);
    match end_naive.and_local_timezone(Local) {
        chrono::LocalResult::Single(value) => value.with_timezone(&Utc),
        chrono::LocalResult::Ambiguous(value, _) => value.with_timezone(&Utc),
        chrono::LocalResult::None => now + ChronoDuration::minutes(5),
    }
}

fn is_fullscreen_detection_enabled(conn: &Connection) -> bool {
    crate::settings::read_value(conn, "fullscreen_detection_enabled").as_deref() != Some("false")
}

fn resolve_dnd_decision(
    conn: &Connection,
    now: DateTime<Utc>,
    fullscreen: impl FnOnce() -> bool,
) -> Option<DndDecision> {
    if let Some(dnd_config) =
        get_dnd_config_from_db(conn).filter(|config| is_in_dnd_period(config, now))
    {
        return Some(DndDecision {
            next_trigger: next_dnd_end_utc(&dnd_config, now),
            reason: "scheduled",
        });
    }

    if let Some(temp_until) = crate::commands::setting_timestamp(conn, "temp_dnd_until") {
        if temp_until > now {
            return Some(DndDecision {
                next_trigger: temp_until,
                reason: "temporary",
            });
        }
    }

    if is_fullscreen_detection_enabled(conn) && fullscreen() {
        return Some(DndDecision {
            next_trigger: now + ChronoDuration::minutes(5),
            reason: "fullscreen",
        });
    }

    None
}

pub(crate) fn dnd_status(
    conn: &Connection,
    now: DateTime<Utc>,
    fullscreen: impl FnOnce() -> bool,
) -> Option<(&'static str, Option<String>)> {
    resolve_dnd_decision(conn, now, fullscreen).map(|decision| {
        (
            decision.reason,
            (decision.reason != "fullscreen").then(|| {
                decision
                    .next_trigger
                    .format("%Y-%m-%dT%H:%M:%S")
                    .to_string()
            }),
        )
    })
}

#[derive(Default)]
pub(crate) struct QueueOverview {
    pub current: Option<String>,
    pub pending: HashSet<String>,
}

fn notifications_suppressed(
    conn: &Connection,
    now: DateTime<Utc>,
    system_paused: bool,
    fullscreen: impl FnOnce() -> bool,
) -> bool {
    crate::commands::all_reminders_paused(conn)
        || system_paused
        || resolve_dnd_decision(conn, now, fullscreen).is_some()
}

struct SchedulerTick {
    reminders: Vec<Reminder>,
    runtime: Option<crate::commands::RuntimeSnapshot>,
    paused: bool,
    suppressed: bool,
}

fn read_tick(
    conn: &Connection,
    visible_queue: Option<QueueOverview>,
    now: DateTime<Utc>,
    fullscreen: impl FnOnce() -> bool,
) -> Result<SchedulerTick, String> {
    if let Some(queue) = visible_queue {
        let overview = crate::commands::read_reminder_overview(conn, queue, now, fullscreen)?;
        return Ok(SchedulerTick {
            paused: overview.runtime.all_paused,
            suppressed: overview.runtime.suppression.is_some(),
            reminders: overview.reminders,
            runtime: Some(overview.runtime),
        });
    }

    // 隐藏时不构建界面快照。勿扰仍须处理到期项，以便入队时按原规则顺延。
    let paused = crate::commands::all_reminders_paused(conn)
        || crate::commands::setting_timestamp(conn, crate::commands::SYSTEM_PAUSED_AT_KEY)
            .is_some();
    let suppressed = paused || resolve_dnd_decision(conn, now, fullscreen).is_some();
    let reminders = if paused {
        Vec::new()
    } else {
        let cutoff = now.format("%Y-%m-%dT%H:%M:%S").to_string();
        crate::commands::read_scheduled_reminders(conn, Some(&cutoff))?
    };
    Ok(SchedulerTick {
        reminders,
        runtime: None,
        paused,
        suppressed,
    })
}

fn reminder_is_due(conn: &Connection, id: &str, now: DateTime<Utc>) -> bool {
    conn.query_row(
        "SELECT enabled = 1 AND next_trigger <= ?1 FROM reminders WHERE id = ?2",
        (now.format("%Y-%m-%dT%H:%M:%S").to_string(), id),
        |row| row.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

// 仅在概览读取失败时逐条核实到期项。某条记录字段异常时，其余提醒仍可继续派发。
fn fallback_due_reminders(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<Reminder>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id FROM reminders WHERE enabled = 1 AND next_trigger <= ?1 ORDER BY created_at",
        )
        .map_err(|error| error.to_string())?;
    let ids = stmt
        .query_map([now.format("%Y-%m-%dT%H:%M:%S").to_string()], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|error| error.to_string())?;
    Ok(ids
        .filter_map(Result::ok)
        .filter_map(|id| crate::commands::get_reminder_by_id(conn, &id).ok())
        .collect())
}

/// 定时器引擎
#[derive(Clone)]
pub struct Scheduler {
    app: AppHandle,
    running: Arc<AsyncMutex<bool>>,
    active_reminders: Arc<std::sync::Mutex<HashSet<String>>>,
    queue: Arc<std::sync::Mutex<NotificationQueue>>,
    next_notification_at: Arc<std::sync::Mutex<std::time::Instant>>,
}

impl Scheduler {
    pub(crate) fn refresh_power(&self) -> Result<(), String> {
        if self
            .app
            .try_state::<PowerMonitor>()
            .is_some_and(|power| !power.refresh())
        {
            return Err(crate::errors::code("unavailable"));
        }
        Ok(())
    }

    pub(crate) fn overview_queue(&self) -> QueueOverview {
        let queue = self.queue.lock().unwrap();
        QueueOverview {
            current: queue
                .current
                .as_ref()
                .filter(|_| queue.current_completed_until.is_none())
                .map(|item| item.reminder_id.clone()),
            pending: queue
                .pending
                .iter()
                .map(|item| item.reminder_id.clone())
                .collect(),
        }
    }

    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            running: Arc::new(AsyncMutex::new(false)),
            active_reminders: Arc::new(std::sync::Mutex::new(HashSet::new())),
            queue: Arc::new(std::sync::Mutex::new(NotificationQueue::default())),
            next_notification_at: Arc::new(std::sync::Mutex::new(std::time::Instant::now())),
        }
    }

    pub fn clear_active(&self, reminder_id: &str) {
        let mut active_reminders = self.active_reminders.lock().unwrap();
        active_reminders.remove(reminder_id);
    }

    pub fn is_current_notification(&self, reminder_id: &str, notification_id: &str) -> bool {
        self.queue
            .lock()
            .unwrap()
            .current
            .as_ref()
            .is_some_and(|current| current.matches(reminder_id, notification_id))
    }

    pub fn is_completed_notification(&self, reminder_id: &str, notification_id: &str) -> bool {
        let queue = self.queue.lock().unwrap();
        queue.current_completed_until.is_some()
            && queue
                .current
                .as_ref()
                .is_some_and(|current| current.matches(reminder_id, notification_id))
    }

    pub fn complete_notification(
        &self,
        conn: &Connection,
        reminder_id: &str,
        notification_id: &str,
    ) {
        let fullscreen = is_fullscreen_detection_enabled(conn) && is_foreground_window_fullscreen();
        let show_feedback = {
            let mut queue = self.queue.lock().unwrap();
            if !queue
                .current
                .as_ref()
                .is_some_and(|current| current.matches(reminder_id, notification_id))
                || queue.current_completed_until.is_some()
            {
                return;
            }
            let show = !fullscreen && !queue.current_hidden_for_fullscreen;
            queue.current_completed_until =
                Some(std::time::Instant::now() + Duration::from_millis(COMPLETION_FEEDBACK_MS));
            show
        };
        if !show_feedback {
            self.release_notification(reminder_id);
            return;
        }
        if let Some(window) = self.app.get_webview_window("notification") {
            let _ = window.emit(
                "notification:completed",
                NotificationPresentation {
                    notification_id: notification_id.into(),
                    reminder_id: reminder_id.into(),
                    visible: true,
                },
            );
        }
        let scheduler = self.clone();
        tauri::async_runtime::spawn(async move {
            sleep(Duration::from_millis(COMPLETION_FEEDBACK_MS)).await;
            scheduler.show_next_notification();
        });
    }

    pub fn clear_all_active(&self, conn: &Connection) -> Result<(), String> {
        crate::lifecycle::interrupt(conn, None, Utc::now())?;
        self.active_reminders.lock().unwrap().clear();
        let had_work = {
            let mut queue = self.queue.lock().unwrap();
            let had_work = queue.has_work();
            if had_work {
                queue.clear_current();
                queue.pending.clear();
                queue.revision += 1;
            }
            had_work
        };
        if had_work {
            self.hide_notification_window();
            self.emit_queue_state();
        }
        self.update_tray_state(conn);
        Ok(())
    }

    pub fn enqueue_notification(&self, data: NotificationData) -> Result<(), String> {
        self.refresh_power()?;
        let db = self.app.state::<Database>();
        let conn = db.connection()?;
        let now = Utc::now();
        // Revalidate under the same DB lock used by pause/edit/respond commands.
        // The run loop may have read this reminder before one of those commands.
        if crate::commands::all_reminders_paused(&conn)
            || crate::commands::setting_timestamp(&conn, crate::commands::SYSTEM_PAUSED_AT_KEY)
                .is_some()
            || !reminder_is_due(&conn, &data.reminder_id, now)
        {
            self.clear_active(&data.reminder_id);
            return Ok(());
        }
        if let Some(decision) = resolve_dnd_decision(&conn, now, is_foreground_window_fullscreen) {
            self.clear_active(&data.reminder_id);
            conn.execute(
                "UPDATE reminders SET next_trigger = ?1 WHERE id = ?2",
                (
                    decision
                        .next_trigger
                        .format("%Y-%m-%dT%H:%M:%S")
                        .to_string(),
                    &data.reminder_id,
                ),
            )
            .map_err(|error| error.to_string())?;
            drop(conn);
            let _ = self.app.emit("reminders:changed", ());
            return Ok(());
        }
        let _ = self.app.emit("reminder:triggered", &data);
        {
            let mut queue = self.queue.lock().unwrap();
            queue.pending.push_back(data);
            queue.revision += 1;
        }
        drop(conn);
        self.show_next_notification();
        self.emit_queue_state();
        Ok(())
    }

    pub fn drop_pending_reminders(&self, reminder_ids: &[String]) {
        if reminder_ids.is_empty() {
            return;
        }
        let ids: HashSet<&str> = reminder_ids.iter().map(String::as_str).collect();
        let removed_any = {
            let mut queue = self.queue.lock().unwrap();
            let before = queue.pending.len();
            queue
                .pending
                .retain(|item| !ids.contains(item.reminder_id.as_str()));
            let removed = queue.pending.len() != before;
            if removed {
                queue.revision += 1;
            }
            let current_id = queue.current.as_ref().map(|item| item.reminder_id.as_str());
            let mut active = self.active_reminders.lock().unwrap();
            for id in reminder_ids {
                if current_id != Some(id.as_str()) {
                    active.remove(id);
                }
            }
            removed
        };
        if removed_any {
            self.emit_queue_state();
        }
    }

    pub fn release_notification(&self, reminder_id: &str) -> bool {
        self.clear_active(reminder_id);

        let (removed_current, has_pending) = {
            let mut queue = self.queue.lock().unwrap();
            (queue.remove(reminder_id), !queue.pending.is_empty())
        };
        self.emit_queue_state();

        if removed_current {
            // Close on the native side before scheduling another instance.
            // A delayed webview hide request could otherwise hide its successor.
            self.hide_notification_window();
            *self.next_notification_at.lock().unwrap() =
                std::time::Instant::now() + Duration::from_millis(NEXT_NOTIFICATION_DELAY_MS);
        }
        if has_pending {
            self.schedule_next_notification();
        }
        removed_current
    }

    fn hide_notification_window(&self) {
        if let Some(window) = self.app.get_webview_window("notification") {
            if let Err(error) = window.hide() {
                crate::app_log::warn(format!("隐藏通知窗口失败：{error}"));
            }
        }
    }

    fn schedule_next_notification(&self) {
        let scheduler = self.clone();
        tauri::async_runtime::spawn(async move {
            sleep(Duration::from_millis(NEXT_NOTIFICATION_DELAY_MS)).await;
            scheduler.show_next_notification();
        });
    }

    fn show_next_notification(&self) {
        if !self.queue.lock().unwrap().has_work() {
            return;
        }
        // Native monitor/window getters can wait for the UI thread. Dispatch
        // there before acquiring the DB lock, so a tray command cannot deadlock
        // waiting for that lock while a worker waits for the UI thread.
        let scheduler = self.clone();
        if let Err(error) = self
            .app
            .run_on_main_thread(move || scheduler.dispatch_next_notification())
        {
            crate::app_log::error(format!("调度通知窗口失败：{error}"));
        }
    }

    fn dispatch_next_notification(&self) {
        if self.refresh_power().is_err() {
            return;
        }
        // Serialize dispatch with database mutations and other queue workers.
        let db = self.app.state::<Database>();
        let Ok(conn) = db.connection() else {
            return;
        };
        if self.queue.lock().unwrap().current.is_some() {
            self.sync_notification_presentation(&conn);
            return;
        }

        if std::time::Instant::now() < *self.next_notification_at.lock().unwrap() {
            return;
        }
        let system_paused = self
            .app
            .try_state::<PowerMonitor>()
            .map(|monitor| monitor.is_paused())
            .unwrap_or(false);
        if notifications_suppressed(
            &conn,
            Utc::now(),
            system_paused,
            is_foreground_window_fullscreen,
        ) {
            return;
        }

        loop {
            let next = {
                let mut queue = self.queue.lock().unwrap();
                let next = queue.pending.pop_front();
                if next.is_some() {
                    queue.revision += 1;
                }
                next
            };

            let Some(mut data) = next else {
                self.emit_queue_state();
                self.set_tray_state(false);
                break;
            };

            if !reminder_is_due(&conn, &data.reminder_id, Utc::now())
                || data.refresh_copy(&conn).is_err()
            {
                self.clear_active(&data.reminder_id);
                continue;
            }
            {
                let mut queue = self.queue.lock().unwrap();
                queue.revision += 1;
                queue.current = Some(NotificationIdentity {
                    reminder_id: data.reminder_id.clone(),
                    notification_id: data.notification_id.clone(),
                });
                queue.current_completed_until = None;
                queue.current_hidden_for_fullscreen = false;
            }

            if crate::lifecycle::shown(&conn, &data.reminder_id, &data.notification_id, Utc::now())
                .and_then(|_| self.show_notification(&data))
                .is_ok()
            {
                self.emit_queue_state();
                crate::set_tray_visual_state(&self.app, crate::TrayVisualState::Alert);
                break;
            }

            {
                let mut queue = self.queue.lock().unwrap();
                queue.clear_current();
                queue.revision += 1;
            }
            self.clear_active(&data.reminder_id);
            let _ = crate::lifecycle::interrupt(&conn, Some(&data.reminder_id), Utc::now());
            self.emit_queue_state();
        }
    }

    fn sync_notification_presentation(&self, conn: &Connection) {
        let fullscreen = is_fullscreen_detection_enabled(conn) && is_foreground_window_fullscreen();
        let (current, change) = {
            let queue = self.queue.lock().unwrap();
            (
                queue.current.clone(),
                queue.presentation_change(fullscreen, std::time::Instant::now()),
            )
        };
        let Some(current) = current else {
            return;
        };
        if change == PresentationChange::Close {
            self.release_notification(&current.reminder_id);
            return;
        }
        if change == PresentationChange::None {
            return;
        }
        let Some(window) = self.app.get_webview_window("notification") else {
            return;
        };
        let visible = change == PresentationChange::Show;
        let result = if visible {
            window.show().and_then(|_| window.set_always_on_top(true))
        } else {
            window.hide()
        };
        if let Err(error) = result {
            crate::app_log::warn(format!("更新通知显示状态失败，将重试：{error}"));
            return;
        }
        self.queue.lock().unwrap().current_hidden_for_fullscreen = !visible;
        let _ = window.emit(
            "notification:visibility",
            NotificationPresentation {
                notification_id: current.notification_id,
                reminder_id: current.reminder_id,
                visible,
            },
        );
    }

    fn update_tray_state(&self, conn: &Connection) {
        let suppressed = crate::commands::all_reminders_paused(conn)
            || crate::commands::setting_timestamp(conn, crate::commands::SYSTEM_PAUSED_AT_KEY)
                .is_some()
            || resolve_dnd_decision(conn, Utc::now(), is_foreground_window_fullscreen).is_some();
        self.set_tray_state(suppressed);
    }

    fn set_tray_state(&self, suppressed: bool) {
        if suppressed {
            crate::set_tray_visual_state(&self.app, crate::TrayVisualState::Muted);
        } else if self.queue.lock().unwrap().has_work() {
            crate::set_tray_visual_state(&self.app, crate::TrayVisualState::Alert);
        } else {
            crate::set_tray_visual_state(&self.app, crate::TrayVisualState::Idle);
        }
    }

    fn show_notification(&self, data: &NotificationData) -> Result<(), String> {
        let Some(notification_window) = self.app.get_webview_window("notification") else {
            return Err("通知窗口不存在".to_string());
        };

        let queue = self.queue.lock().unwrap();
        if !queue
            .current
            .as_ref()
            .is_some_and(|current| current.matches(&data.reminder_id, &data.notification_id))
        {
            return Err("通知已取消".into());
        }
        let state = queue.snapshot();
        drop(queue);
        let payload = NotificationData {
            queue_revision: state.queue_revision,
            pending_count: state.pending_count,
            ..data.clone()
        };

        notification_window
            .emit("notification:show", payload)
            .map_err(|e| e.to_string())?;

        let monitor = self
            .app
            .cursor_position()
            .ok()
            .and_then(|position| {
                self.app
                    .monitor_from_point(position.x, position.y)
                    .ok()
                    .flatten()
            })
            .or_else(|| self.app.primary_monitor().ok().flatten());

        let target_area = monitor.map(|monitor| {
            let work_area = monitor.work_area();
            (work_area.position, work_area.size, monitor.scale_factor())
        });
        let target_position = target_area.map(|(position, size, scale_factor)| {
            notification_window_position(
                position,
                size,
                scale_factor,
                notification_window_size(&notification_window),
            )
        });

        #[cfg(not(target_os = "linux"))]
        if let Some(position) = target_position {
            if let Err(error) =
                notification_window.set_position(tauri::Position::Physical(position))
            {
                crate::app_log::warn(format!("通知窗口定位失败：{error}"));
            }
        }

        notification_window.show().map_err(|e| e.to_string())?;
        notification_window
            .set_always_on_top(true)
            .map_err(|e| e.to_string())?;

        // GTK window managers may ignore positioning requests made before an
        // initially hidden window has been mapped. Position once immediately
        // after showing, then repeat shortly after the map event has settled.
        #[cfg(target_os = "linux")]
        if let Some(position) = target_position {
            if let Err(error) =
                notification_window.set_position(tauri::Position::Physical(position))
            {
                crate::app_log::warn(format!("通知窗口定位失败：{error}"));
            }

            let window = notification_window.clone();
            tauri::async_runtime::spawn(async move {
                sleep(Duration::from_millis(60)).await;
                let position = target_area
                    .map(|(origin, area, scale)| {
                        notification_window_position(
                            origin,
                            area,
                            scale,
                            notification_window_size(&window),
                        )
                    })
                    .unwrap_or(position);
                if let Err(error) = window.set_position(tauri::Position::Physical(position)) {
                    crate::app_log::warn(format!("通知窗口二次定位失败：{error}"));
                }
            });
        }

        Ok(())
    }

    fn emit_queue_state(&self) {
        let update = self.queue.lock().unwrap().take_update();
        if let Some(state) = update {
            let _ = self.app.emit("notification:queue-updated", state);
        }
    }

    fn finish_due_action(&self) {
        if self.queue.lock().unwrap().current.is_none() {
            return;
        }
        let db = self.app.state::<Database>();
        let Ok(conn) = db.connection() else {
            return;
        };
        if crate::commands::all_reminders_paused(&conn)
            || crate::commands::setting_timestamp(&conn, crate::commands::SYSTEM_PAUSED_AT_KEY)
                .is_some()
        {
            return;
        }
        let current = self.queue.lock().unwrap().current.clone();
        let Some(current) = current else {
            return;
        };
        if self.is_completed_notification(&current.reminder_id, &current.notification_id) {
            return;
        }
        let now = Utc::now();
        if let Ok(Some(progress)) = crate::lifecycle::progress(&conn, &current.notification_id, now)
        {
            if progress.remaining_seconds == 0 {
                if let Ok(reminder) =
                    crate::commands::get_reminder_by_id(&conn, &current.reminder_id)
                {
                    match crate::lifecycle::finish(
                        &conn,
                        &reminder,
                        &current.notification_id,
                        false,
                        now,
                    ) {
                        Ok(reset_ids) => {
                            self.drop_pending_reminders(&reset_ids);
                            self.complete_notification(
                                &conn,
                                &current.reminder_id,
                                &current.notification_id,
                            );
                            let _ = self.app.emit("reminders:changed", ());
                        }
                        Err(error) => {
                            crate::app_log::warn(format!("完成动作失败，将重试：{error}"))
                        }
                    }
                }
            }
        }
    }

    async fn run_loop(app: AppHandle, running: Arc<AsyncMutex<bool>>, scheduler: Scheduler) {
        let mut tick_interval = interval(Duration::from_secs(1));
        tick_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut read_failed = false;
        loop {
            tick_interval.tick().await;
            if !*running.lock().await {
                break;
            }
            if scheduler.refresh_power().is_err() {
                continue;
            }
            // 入队和派发时仍会复核电源、勿扰与到期时间。
            let db = app.state::<Database>();
            let visibility = app.state::<crate::MainVisibility>();
            let tick = db.connection().and_then(|conn| {
                read_tick(
                    &conn,
                    visibility.visible().then(|| scheduler.overview_queue()),
                    Utc::now(),
                    is_foreground_window_fullscreen,
                )
            });
            let reminders = match tick {
                Ok(tick) => {
                    read_failed = false;
                    if let Some(runtime) = tick.runtime {
                        let _ = app.emit("reminders:state", &runtime);
                    }
                    scheduler.set_tray_state(tick.suppressed);
                    if tick.paused {
                        continue;
                    }
                    tick.reminders
                }
                Err(error) => {
                    if !read_failed {
                        crate::app_log::warn(format!(
                            "读取提醒概览失败，逐条检查到期提醒并在下轮重试：{error}"
                        ));
                    }
                    read_failed = true;
                    let Ok(conn) = db.connection() else {
                        continue;
                    };
                    if crate::commands::all_reminders_paused(&conn)
                        || crate::commands::setting_timestamp(
                            &conn,
                            crate::commands::SYSTEM_PAUSED_AT_KEY,
                        )
                        .is_some()
                    {
                        continue;
                    }
                    let Ok(due) = fallback_due_reminders(&conn, Utc::now()) else {
                        continue;
                    };
                    due
                }
            };

            scheduler.finish_due_action();
            scheduler.show_next_notification();
            let now = Utc::now();
            for reminder in reminders {
                if !reminder.enabled
                    || reminder
                        .next_trigger
                        .as_deref()
                        .and_then(|value| crate::settings::timestamp(value).ok())
                        .is_none_or(|time| time > now)
                {
                    continue;
                }
                let id = reminder.id.clone();
                if !scheduler
                    .active_reminders
                    .lock()
                    .unwrap()
                    .insert(id.clone())
                {
                    continue;
                }
                let notification =
                    NotificationData::new(reminder, uuid::Uuid::new_v4().to_string());
                if let Err(error) = scheduler.enqueue_notification(notification) {
                    scheduler.clear_active(&id);
                    crate::app_log::warn(format!("提醒入队失败，将重试：{error}"));
                }
            }
        }
    }

    /// 启动定时器
    pub async fn start(&self) {
        let mut running = self.running.lock().await;
        if *running {
            return;
        }
        *running = true;
        drop(running);

        crate::app_log::info("定时器监督任务启动");

        let app = self.app.clone();
        let running = self.running.clone();
        let scheduler = self.clone();

        tokio::spawn(async move {
            loop {
                {
                    let r = running.lock().await;
                    if !*r {
                        break;
                    }
                }

                let worker_app = app.clone();
                let worker_running = running.clone();
                let worker_scheduler = scheduler.clone();

                let result = tokio::spawn(async move {
                    Self::run_loop(worker_app, worker_running, worker_scheduler).await;
                })
                .await;

                match result {
                    Ok(()) => {
                        let r = running.lock().await;
                        if *r {
                            crate::app_log::warn("定时器工作循环异常结束，准备重启");
                            drop(r);
                            sleep(Duration::from_secs(2)).await;
                            continue;
                        }
                        break;
                    }
                    Err(error) if error.is_panic() => {
                        crate::app_log::error(format!("定时器工作循环崩溃，准备重启：{error}"));
                        {
                            let db = app.state::<Database>();
                            scheduler.active_reminders.clear_poison();
                            scheduler.queue.clear_poison();
                            scheduler.next_notification_at.clear_poison();
                            let cleanup = db
                                .connection()
                                .and_then(|conn| scheduler.clear_all_active(&conn));
                            if let Err(error) = cleanup {
                                crate::app_log::error(format!("定时器异常后清理通知失败：{error}"));
                            }
                        }
                        sleep(Duration::from_secs(2)).await;
                    }
                    Err(error) => {
                        crate::app_log::error(format!("定时器工作循环退出：{error}"));
                        break;
                    }
                }
            }
        });
    }

    /// 停止定时器
    #[allow(dead_code)]
    pub async fn stop(&self) {
        let mut running = self.running.lock().await;
        *running = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_ticks_only_load_due_reminders_and_restore_the_complete_overview() {
        let db = Database::in_memory();
        let conn = db.connection().unwrap();
        conn.execute_batch(
            "INSERT INTO reminders (id, name, enabled, next_trigger, created_at, updated_at) VALUES
               ('later', '稍后', 1, '2027-01-01T01:02:00', '3', ''),
               ('off', '停用', 0, '2027-01-01T00:00:00', '4', ''),
               ('second', '第二个', 1, '2027-01-01T01:01:00', '2', ''),
               ('first', '第一个', 1, '2027-01-01T01:01:00', '1', '')",
        )
        .unwrap();
        let start = crate::settings::timestamp("2027-01-01T01:00:00").unwrap();
        for i in 0..60 {
            let tick =
                read_tick(&conn, None, start + ChronoDuration::seconds(i), || false).unwrap();
            assert!(tick.runtime.is_none() && tick.reminders.is_empty());
            assert!(!tick.paused && !tick.suppressed);
        }
        let now = start + ChronoDuration::minutes(1);
        let due = read_tick(&conn, None, now, || true).unwrap();
        assert!(due.suppressed && !due.paused && due.runtime.is_none());
        assert_eq!(
            due.reminders
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        let visible = read_tick(&conn, Some(QueueOverview::default()), now, || false).unwrap();
        assert!(visible.runtime.is_some());
        assert_eq!(visible.reminders.len(), 4);
    }

    #[test]
    fn paused_ticks_skip_dispatch_and_dnd_ticks_keep_due_items_without_probing_fullscreen() {
        let db = Database::in_memory();
        let conn = db.connection().unwrap();
        let now = crate::settings::timestamp("2027-01-01T01:00:00").unwrap();
        let unexpected = || panic!("已有抑制条件或已关闭全屏检测");
        conn.execute_batch(
            "INSERT INTO reminders (id, name, next_trigger, created_at, updated_at)
             VALUES ('due', '到期', '2027-01-01T01:00:00', '', '');
             INSERT INTO settings VALUES ('system_paused_at','2027-01-01T00:59:00'),
                                         ('temp_dnd_until','2027-01-01T01:30:00')",
        )
        .unwrap();
        let paused = read_tick(&conn, None, now, unexpected).unwrap();
        assert!(paused.paused && paused.suppressed && paused.reminders.is_empty());
        conn.execute("DELETE FROM settings WHERE key = 'system_paused_at'", [])
            .unwrap();
        let muted = read_tick(&conn, None, now, unexpected).unwrap();
        assert!(muted.suppressed && !muted.paused);
        assert_eq!(muted.reminders.len(), 1);
        conn.execute_batch(
            "DELETE FROM settings;
             INSERT INTO settings VALUES ('fullscreen_detection_enabled','false')",
        )
        .unwrap();
        for queue in [None, Some(QueueOverview::default())] {
            assert!(!read_tick(&conn, queue, now, unexpected).unwrap().suppressed);
        }
        conn.execute("UPDATE settings SET value = 'true'", [])
            .unwrap();
        let mut probes = 0;
        let tick = read_tick(&conn, None, now, || {
            probes += 1;
            true
        })
        .unwrap();
        assert!(tick.suppressed);
        assert_eq!(probes, 1);
    }

    #[test]
    fn idle_queue_emits_nothing_and_each_change_is_sent_once() {
        let mut queue = NotificationQueue::default();
        for _ in 0..60 {
            assert!(!queue.has_work());
            assert!(!queue.remove("absent"));
            assert!(queue.take_update().is_none());
        }
        queue.current = Some(NotificationIdentity {
            reminder_id: "drink".into(),
            notification_id: "one".into(),
        });
        queue.revision += 1;
        assert!(queue.has_work());
        assert_eq!(
            queue
                .take_update()
                .unwrap()
                .current_notification_id
                .as_deref(),
            Some("one")
        );
        assert!(queue.take_update().is_none());
        assert!(queue.remove("drink"));
        assert!(queue
            .take_update()
            .unwrap()
            .current_notification_id
            .is_none());
        assert!(queue.take_update().is_none());
    }

    #[test]
    fn late_window_recovers_only_the_live_instance_with_frozen_progress() {
        let db = Database::in_memory();
        let mut conn = db.conn.lock().unwrap();
        crate::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
        let now = crate::settings::timestamp("2026-12-26T10:00:00").unwrap();
        let reminder = crate::commands::get_reminder_by_id(&conn, "default-rest").unwrap();
        let mut queue = NotificationQueue {
            revision: 7,
            current: Some(NotificationIdentity {
                reminder_id: reminder.id.clone(),
                notification_id: "first".into(),
            }),
            ..Default::default()
        };
        crate::lifecycle::shown(&conn, &reminder.id, "first", now).unwrap();
        let original = queue.current_data(&conn, now).unwrap().unwrap();
        assert!(original.visible && !original.system_paused);
        assert_eq!(original.action_remaining_seconds, None);
        assert_eq!(original.notification_id, "first");
        assert_eq!(original.queue_revision, 7);
        crate::lifecycle::respond(&conn, &reminder, "first", "completed", None, now).unwrap();
        queue.current_hidden_for_fullscreen = true;
        conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('system_paused_at', '2026-12-26T10:00:05')", []).unwrap();
        let later = now + ChronoDuration::minutes(10);
        let restored = queue.current_data(&conn, later).unwrap().unwrap();
        assert!(!restored.visible && restored.system_paused);
        assert_eq!(
            restored.action_duration_seconds,
            reminder.action_duration_seconds
        );
        assert_eq!(
            restored.action_remaining_seconds,
            Some(reminder.action_duration_seconds - 5)
        );
        assert_eq!(restored.notification_id, original.notification_id);
        assert_eq!(restored.queue_revision, original.queue_revision);
        conn.execute("DELETE FROM settings WHERE key = 'system_paused_at'", [])
            .unwrap();
        assert!(queue.current_data(&conn, later).unwrap().is_none());
        crate::lifecycle::finish(&conn, &reminder, "first", false, later).unwrap();
        crate::lifecycle::shown(&conn, &reminder.id, "second", later).unwrap();
        assert!(queue.current_data(&conn, later).unwrap().is_none());
        queue.current.as_mut().unwrap().notification_id = "second".into();
        queue.current_completed_until = Some(std::time::Instant::now());
        assert!(queue.current_data(&conn, later).unwrap().is_none());
    }

    #[test]
    fn malformed_record_cannot_block_another_due_reminder() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        conn.execute_batch(
            "INSERT INTO reminders (id, name, interval_minutes, enabled, next_trigger, created_at, updated_at)
             VALUES ('malformed', '异常', 'broken', 1, '2026-12-26T09:00:00', '', ''),
                    ('valid', '正常', 10, 1, '2026-12-26T10:00:00', '', ''),
                    ('later', '未到期', 10, 1, '2026-12-26T11:00:00', '', ''),
                    ('disabled', '停用', 10, 0, '2026-12-26T09:00:00', '', '')"
        ).unwrap();
        let now = crate::settings::timestamp("2026-12-26T10:00:00").unwrap();
        let reminders = fallback_due_reminders(&conn, now).unwrap();
        assert_eq!(reminders.len(), 1);
        assert_eq!(reminders[0].id, "valid");
    }

    #[test]
    fn supervisor_rolls_back_an_abandoned_transaction_before_reusing_the_lock() {
        let db = Database::in_memory();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let conn = db.conn.lock().unwrap();
                conn.execute_batch(
                    "BEGIN; INSERT INTO settings (key, value) VALUES ('partial', '1');",
                )
                .unwrap();
                panic!("模拟工作线程在事务中异常退出");
            });
            assert!(worker.join().is_err());
        });
        assert!(db.conn.is_poisoned());
        let conn = db.connection().unwrap();
        assert!(conn.is_autocommit());
        assert!(!db.conn.is_poisoned());
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM settings WHERE key = 'partial'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        drop(conn);
        assert!(db.conn.lock().is_ok());
    }

    #[test]
    fn a_new_notification_for_the_same_reminder_rejects_the_old_response() {
        let current = NotificationIdentity {
            reminder_id: "drink".into(),
            notification_id: "after-resume".into(),
        };
        assert!(current.matches("drink", "after-resume"));
        assert!(!current.matches("drink", "before-pause"));
        assert!(!current.matches("rest", "after-resume"));
    }

    #[test]
    fn fullscreen_hides_and_restores_an_existing_notification_without_replacing_it() {
        let now = std::time::Instant::now();
        let mut queue = NotificationQueue {
            current: Some(NotificationIdentity {
                reminder_id: "rest".into(),
                notification_id: "running".into(),
            }),
            ..Default::default()
        };
        assert_eq!(
            queue.presentation_change(false, now),
            PresentationChange::None
        );
        assert_eq!(
            queue.presentation_change(true, now),
            PresentationChange::Hide
        );
        queue.current_hidden_for_fullscreen = true;
        assert_eq!(
            queue.presentation_change(true, now),
            PresentationChange::None
        );
        assert_eq!(
            queue.presentation_change(false, now),
            PresentationChange::Show
        );
        assert!(queue.current.as_ref().unwrap().matches("rest", "running"));
    }

    #[test]
    fn completion_expires_or_closes_silently_when_fullscreen_starts() {
        let now = std::time::Instant::now();
        let mut queue = NotificationQueue {
            current: Some(NotificationIdentity {
                reminder_id: "rest".into(),
                notification_id: "finished".into(),
            }),
            current_completed_until: Some(now + Duration::from_millis(COMPLETION_FEEDBACK_MS)),
            ..Default::default()
        };
        assert_eq!(
            queue.presentation_change(false, now),
            PresentationChange::None
        );
        assert_eq!(
            queue.presentation_change(true, now),
            PresentationChange::Close
        );
        assert_eq!(
            queue.presentation_change(false, now + Duration::from_secs(2)),
            PresentationChange::Close
        );
        queue.current_hidden_for_fullscreen = true;
        queue.clear_current();
        queue.current = Some(NotificationIdentity {
            reminder_id: "drink".into(),
            notification_id: "next".into(),
        });
        assert_eq!(
            queue.presentation_change(false, now + Duration::from_secs(2)),
            PresentationChange::None
        );
    }

    #[test]
    fn queued_notifications_recheck_fullscreen_and_lock_state() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        let now = Utc::now();
        assert!(!notifications_suppressed(&conn, now, false, || false));
        assert!(notifications_suppressed(&conn, now, false, || true));
        assert!(notifications_suppressed(&conn, now, true, || false));
        // Leaving fullscreen permits the queued reminder on the next tick.
        assert!(!notifications_suppressed(&conn, now, false, || false));
        conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('fullscreen_detection_enabled', 'false')", []).unwrap();
        assert!(!notifications_suppressed(&conn, now, false, || true));
    }

    #[test]
    fn queued_notifications_recheck_manual_and_timed_dnd() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        let now = Utc::now();
        crate::commands::pause_all_reminders(&conn).unwrap();
        assert!(notifications_suppressed(&conn, now, false, || panic!(
            "手动暂停时不应探测全屏"
        )));
        crate::commands::resume_all_reminders(&conn).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('temp_dnd_until', ?1)",
            [(now + ChronoDuration::minutes(30))
                .format("%Y-%m-%dT%H:%M:%S")
                .to_string()],
        )
        .unwrap();
        assert!(notifications_suppressed(&conn, now, false, || false));
        assert!(!notifications_suppressed(
            &conn,
            now + ChronoDuration::minutes(31),
            false,
            || false
        ));
        conn.execute("DELETE FROM settings WHERE key = 'temp_dnd_until'", [])
            .unwrap();
        let start = (Local::now() - ChronoDuration::hours(1))
            .format("%H:%M")
            .to_string();
        let end = (Local::now() + ChronoDuration::hours(1))
            .format("%H:%M")
            .to_string();
        for (key, value) in [
            ("dnd_enabled", "true"),
            ("dnd_start", start.as_str()),
            ("dnd_end", end.as_str()),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                (key, value),
            )
            .unwrap();
        }
        assert!(notifications_suppressed(&conn, now, false, || panic!(
            "定时勿扰时不应探测全屏"
        )));
    }

    #[test]
    fn dispatch_rejects_disabled_deleted_and_rescheduled_reminders() {
        let db = Database::in_memory();
        let conn = db.conn.lock().unwrap();
        let now = Utc::now();
        conn.execute("INSERT INTO reminders (id, name, reminder_type, icon, message, interval_minutes, enabled, next_trigger, created_at, updated_at) VALUES ('test', 'test', 'drink', '', '', 20, 1, '2000-01-01T00:00:00', '', '')", []).unwrap();
        assert!(reminder_is_due(&conn, "test", now));
        conn.execute("UPDATE reminders SET enabled = 0", [])
            .unwrap();
        assert!(!reminder_is_due(&conn, "test", now));
        conn.execute(
            "UPDATE reminders SET enabled = 1, next_trigger = '2999-01-01T00:00:00'",
            [],
        )
        .unwrap();
        assert!(!reminder_is_due(&conn, "test", now));
        conn.execute("DELETE FROM reminders", []).unwrap();
        assert!(!reminder_is_due(&conn, "test", now));
    }

    #[test]
    fn notification_position_uses_target_monitor_physical_coordinates() {
        let position = notification_window_position(
            tauri::PhysicalPosition::new(1920, 0),
            tauri::PhysicalSize::new(2560, 1400),
            1.5,
            tauri::LogicalSize::new(360.0, 224.0),
        );

        assert_eq!(position, tauri::PhysicalPosition::new(3910, 920));
    }

    #[test]
    fn queued_copy_uses_the_latest_language_without_changing_notification_identity() {
        let db = Database::in_memory();
        let mut conn = db.conn.lock().unwrap();
        crate::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
        let mut data = NotificationData {
            queue_revision: 5,
            action_remaining_seconds: None,
            visible: true,
            system_paused: false,
            notification_id: "already-queued".into(),
            reminder_id: "default-rest".into(),
            name: "old title".into(),
            message: "old message".into(),
            icon: "rest".into(),
            reminder_type: "rest".into(),
            break_duration_minutes: 5,
            break_notification_enabled: true,
            action_enabled: true,
            action_title: "old action".into(),
            action_title_is_default: false,
            action_message: "old action message".into(),
            action_duration_seconds: 300,
            action_completion_mode: "auto".into(),
            pending_count: 2,
        };
        crate::template::sync(&conn, "en-US").unwrap();
        data.refresh_copy(&conn).unwrap();
        let text = crate::reminder_template_text("en-US");
        assert_eq!(data.name, text.rest_name);
        assert_eq!(data.action_message, text.rest_action_message);
        assert!(data.action_title_is_default);
        assert_eq!(data.notification_id, "already-queued");
        assert_eq!(data.queue_revision, 5);
        assert_eq!(data.pending_count, 2);
        assert_eq!(data.action_duration_seconds, 300);
        conn.execute("UPDATE reminders SET action_title = 'Stretch', template_fields = '[]' WHERE id = 'default-rest'", []).unwrap();
        data.refresh_copy(&conn).unwrap();
        assert_eq!(data.action_title, "Stretch");
        assert!(!data.action_title_is_default);
    }

    #[test]
    fn resizing_keeps_the_bottom_right_anchor_on_negative_coordinate_monitors() {
        for (width, height) in [(400.0, 240.0), (400.0, 336.0), (340.0, 96.0)] {
            let position = notification_window_position(
                tauri::PhysicalPosition::new(-1920, -1080),
                tauri::PhysicalSize::new(1920, 1080),
                1.5,
                tauri::LogicalSize::new(width, height),
            );
            assert_eq!(position.x + (width * 1.5) as i32, -30);
            assert_eq!(position.y + (height * 1.5) as i32, -144);
        }
    }
}
