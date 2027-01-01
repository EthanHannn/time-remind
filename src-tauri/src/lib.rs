mod app_log;
mod commands;
mod db;
mod errors;
mod fullscreen;
#[cfg(any(target_os = "windows", test))]
mod installer;
mod lifecycle;
mod models;
pub mod power;
mod preview;
mod scheduler;
mod settings;
mod statistics;
mod template;

use chrono::{NaiveDateTime, Utc};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Runtime, WebviewWindow,
};

#[cfg(target_os = "windows")]
use tauri_plugin_autostart::ManagerExt as AutostartManagerExt;
#[cfg(target_os = "windows")]
use window_vibrancy::apply_mica;
#[cfg(target_os = "macos")]
use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
#[cfg(target_os = "windows")]
use windows::Win32::Globalization::GetUserDefaultLocaleName;

/// 应用窗口材质
fn apply_window_material<R: Runtime>(window: &WebviewWindow<R>) {
    #[cfg(target_os = "windows")]
    {
        let _ = apply_mica(window, None);
    }
    #[cfg(target_os = "macos")]
    {
        let _ = apply_vibrancy(
            window,
            NSVisualEffectMaterial::UnderWindowBackground,
            None,
            None,
        );
    }
}

use db::Database;
use power::PowerMonitor;
use scheduler::Scheduler;

const TRAY_ID: &str = "main-tray";
#[cfg(target_os = "windows")]
const AUTO_START_KEY: &str = "auto_start";
const LAST_BOOT_MARKER_KEY: &str = "last_boot_marker";

pub(crate) struct ReminderTemplateText {
    pub drink_name: &'static str,
    pub drink_message: &'static str,
    pub rest_name: &'static str,
    pub rest_message: &'static str,
    pub rest_action_title: &'static str,
    pub rest_action_message: &'static str,
    pub eye_name: &'static str,
    pub eye_message: &'static str,
    pub eye_action_title: &'static str,
    pub eye_action_message: &'static str,
    pub stand_name: &'static str,
    pub stand_message: &'static str,
    pub stand_action_title: &'static str,
    pub stand_action_message: &'static str,
}

pub(crate) struct DefaultReminderSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub reminder_type: &'static str,
    pub icon: &'static str,
    pub message: &'static str,
    pub interval_minutes: i64,
    pub break_duration_minutes: i64,
    pub break_notification_enabled: bool,
    pub action_enabled: bool,
    pub action_title: &'static str,
    pub action_message: &'static str,
    pub action_duration_seconds: i64,
    pub action_completion_mode: &'static str,
    pub default_enabled: bool,
}

pub(crate) fn normalize_reminder_mode(mode: &str) -> &'static str {
    match mode {
        "focus" => "focus",
        _ => "scientific",
    }
}

pub(crate) fn default_reminder_specs(mode: &str, language: &str) -> Vec<DefaultReminderSpec> {
    let text = reminder_template_text(language);
    let is_focus = normalize_reminder_mode(mode) == "focus";
    let drink_interval = if is_focus { 75 } else { 60 };
    let rest_interval = if is_focus { 60 } else { 50 };
    let rest_break_minutes = if is_focus { 5 } else { 3 };
    let eye_interval = if is_focus { 30 } else { 20 };
    let stand_interval = if is_focus { 90 } else { 60 };
    let stand_duration_seconds = if is_focus { 1200 } else { 900 };

    vec![
        DefaultReminderSpec {
            id: "default-drink",
            name: text.drink_name,
            reminder_type: "drink",
            icon: "drink",
            message: text.drink_message,
            interval_minutes: drink_interval,
            break_duration_minutes: 0,
            break_notification_enabled: false,
            action_enabled: false,
            action_title: "",
            action_message: "",
            action_duration_seconds: 0,
            action_completion_mode: "auto",
            default_enabled: true,
        },
        DefaultReminderSpec {
            id: "default-rest",
            name: text.rest_name,
            reminder_type: "rest",
            icon: "rest",
            message: text.rest_message,
            interval_minutes: rest_interval,
            break_duration_minutes: rest_break_minutes,
            break_notification_enabled: true,
            action_enabled: true,
            action_title: text.rest_action_title,
            action_message: text.rest_action_message,
            action_duration_seconds: rest_break_minutes * 60,
            action_completion_mode: "auto",
            default_enabled: true,
        },
        DefaultReminderSpec {
            id: "default-eye-care",
            name: text.eye_name,
            reminder_type: "eye_care",
            icon: "eye_care",
            message: text.eye_message,
            interval_minutes: eye_interval,
            break_duration_minutes: 0,
            break_notification_enabled: false,
            action_enabled: true,
            action_title: text.eye_action_title,
            action_message: text.eye_action_message,
            action_duration_seconds: 20,
            action_completion_mode: "auto",
            default_enabled: true,
        },
        DefaultReminderSpec {
            id: "default-stand",
            name: text.stand_name,
            reminder_type: "stand",
            icon: "stand",
            message: text.stand_message,
            interval_minutes: stand_interval,
            break_duration_minutes: 0,
            break_notification_enabled: false,
            action_enabled: true,
            action_title: text.stand_action_title,
            action_message: text.stand_action_message,
            action_duration_seconds: stand_duration_seconds,
            action_completion_mode: "auto",
            default_enabled: false,
        },
    ]
}

struct TrayMenuText {
    pause_all: &'static str,
    resume_all: &'static str,
    dnd_30: &'static str,
    dnd_60: &'static str,
    settings: &'static str,
    show: &'static str,
    quit: &'static str,
}

struct TrayMenuItems<R: Runtime> {
    pause_all: MenuItem<R>,
    resume_all: MenuItem<R>,
    dnd_30: MenuItem<R>,
    dnd_60: MenuItem<R>,
    settings: MenuItem<R>,
    show: MenuItem<R>,
    quit: MenuItem<R>,
}

#[cfg(target_os = "windows")]
fn system_locale_name() -> Option<String> {
    let mut buffer = [0u16; 85];
    let length = unsafe { GetUserDefaultLocaleName(&mut buffer) };
    if length <= 0 {
        return None;
    }

    let end = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    String::from_utf16(&buffer[..end]).ok()
}

#[cfg(not(target_os = "windows"))]
fn system_locale_name() -> Option<String> {
    sys_locale::get_locale()
}

fn match_template_language(value: &str) -> &'static str {
    let normalized = value
        .split(['.', '@'])
        .next()
        .unwrap_or(value)
        .replace('_', "-")
        .to_ascii_lowercase();

    if normalized.starts_with("zh-hant")
        || normalized == "zh-tw"
        || normalized == "zh-hk"
        || normalized == "zh-mo"
    {
        return "zh-TW";
    }
    if normalized.starts_with("zh") {
        return "zh-CN";
    }
    if normalized.starts_with("ja") {
        return "ja-JP";
    }
    if normalized.starts_with("ko") {
        return "ko-KR";
    }
    if normalized.starts_with("fr") {
        return "fr-FR";
    }
    if normalized.starts_with("de") {
        return "de-DE";
    }
    if normalized.starts_with("vi") {
        return "vi-VN";
    }
    if normalized.starts_with("th") {
        return "th-TH";
    }
    if normalized.starts_with("ms") {
        return "ms-MY";
    }
    if normalized.starts_with("km") {
        return "km-KH";
    }

    if normalized.split('-').next() == Some("es") {
        return "es-ES";
    }
    if normalized.split('-').next() == Some("pt") {
        return "pt-BR";
    }
    if normalized.split('-').next() == Some("id") {
        return "id-ID";
    }
    if normalized.split('-').next() == Some("it") {
        return "it-IT";
    }
    if normalized.split('-').next() == Some("ru") {
        return "ru-RU";
    }
    if normalized.split('-').next() == Some("tr") {
        return "tr-TR";
    }
    if normalized.split('-').next() == Some("ar") {
        return "ar";
    }
    if normalized.split('-').next() == Some("hi") {
        return "hi-IN";
    }

    "en-US"
}

fn current_ui_language(db: &Database) -> String {
    let conn = db.conn.lock().unwrap();
    conn.query_row(
        "SELECT value FROM settings WHERE key = 'language'",
        [],
        |row| row.get::<_, String>(0),
    )
    .unwrap_or_else(|_| "en-US".to_string())
}

fn tray_menu_text(language: &str) -> TrayMenuText {
    match match_template_language(language) {
        "zh-CN" => TrayMenuText {
            pause_all: "全部暂停",
            resume_all: "全部恢复",
            dnd_30: "免打扰 30 分钟",
            dnd_60: "免打扰 60 分钟",
            settings: "设置",
            show: "显示窗口",
            quit: "退出",
        },
        "zh-TW" => TrayMenuText {
            pause_all: "全部暫停",
            resume_all: "全部恢復",
            dnd_30: "勿擾 30 分鐘",
            dnd_60: "勿擾 60 分鐘",
            settings: "設定",
            show: "顯示視窗",
            quit: "結束",
        },
        "ja-JP" => TrayMenuText {
            pause_all: "すべて一時停止",
            resume_all: "すべて再開",
            dnd_30: "30分通知しない",
            dnd_60: "60分通知しない",
            settings: "設定",
            show: "ウィンドウを表示",
            quit: "終了",
        },
        "ko-KR" => TrayMenuText {
            pause_all: "모두 일시 중지",
            resume_all: "모두 다시 시작",
            dnd_30: "30분 방해 금지",
            dnd_60: "60분 방해 금지",
            settings: "설정",
            show: "창 표시",
            quit: "종료",
        },
        "fr-FR" => TrayMenuText {
            pause_all: "Tout suspendre",
            resume_all: "Tout reprendre",
            dnd_30: "Ne pas déranger 30 min",
            dnd_60: "Ne pas déranger 60 min",
            settings: "Paramètres",
            show: "Afficher la fenêtre",
            quit: "Quitter",
        },
        "de-DE" => TrayMenuText {
            pause_all: "Alle pausieren",
            resume_all: "Alle fortsetzen",
            dnd_30: "30 Min. nicht stören",
            dnd_60: "60 Min. nicht stören",
            settings: "Einstellungen",
            show: "Fenster anzeigen",
            quit: "Beenden",
        },
        "vi-VN" => TrayMenuText {
            pause_all: "Tạm dừng tất cả",
            resume_all: "Tiếp tục tất cả",
            dnd_30: "Không làm phiền 30 phút",
            dnd_60: "Không làm phiền 60 phút",
            settings: "Cài đặt",
            show: "Hiện cửa sổ",
            quit: "Thoát",
        },
        "th-TH" => TrayMenuText {
            pause_all: "หยุดทั้งหมดชั่วคราว",
            resume_all: "ทำงานต่อทั้งหมด",
            dnd_30: "ห้ามรบกวน 30 นาที",
            dnd_60: "ห้ามรบกวน 60 นาที",
            settings: "ตั้งค่า",
            show: "แสดงหน้าต่าง",
            quit: "ออก",
        },
        "ms-MY" => TrayMenuText {
            pause_all: "Jeda semua",
            resume_all: "Sambung semua",
            dnd_30: "Jangan Ganggu 30 minit",
            dnd_60: "Jangan Ganggu 60 minit",
            settings: "Tetapan",
            show: "Tunjukkan tetingkap",
            quit: "Keluar",
        },
        "km-KH" => TrayMenuText {
            pause_all: "ផ្អាកទាំងអស់",
            resume_all: "បន្តទាំងអស់",
            dnd_30: "កុំរំខាន 30 នាទី",
            dnd_60: "កុំរំខាន 60 នាទី",
            settings: "ការកំណត់",
            show: "បង្ហាញបង្អួច",
            quit: "ចាកចេញ",
        },
        "es-ES" => TrayMenuText {
            pause_all: "Pausar todo",
            resume_all: "Reanudar todo",
            dnd_30: "No molestar durante 30 min",
            dnd_60: "No molestar durante 60 min",
            show: "Mostrar ventana",
            quit: "Salir",
            settings: "Configuración",
        },
        "pt-BR" => TrayMenuText {
            pause_all: "Pausar tudo",
            resume_all: "Retomar tudo",
            dnd_30: "Não perturbar por 30 min",
            dnd_60: "Não perturbar por 60 min",
            show: "Mostrar janela",
            quit: "Sair",
            settings: "Configurações",
        },
        "id-ID" => TrayMenuText {
            pause_all: "Jeda semua",
            resume_all: "Lanjutkan semua",
            dnd_30: "Jangan ganggu selama 30 menit",
            dnd_60: "Jangan ganggu selama 60 menit",
            show: "Tampilkan jendela",
            quit: "Keluar",
            settings: "Pengaturan",
        },
        "it-IT" => TrayMenuText {
            pause_all: "Sospendi tutto",
            resume_all: "Riprendi tutto",
            dnd_30: "Non disturbare per 30 min",
            dnd_60: "Non disturbare per 60 min",
            show: "Mostra finestra",
            quit: "Esci",
            settings: "Impostazioni",
        },
        "ru-RU" => TrayMenuText {
            pause_all: "Приостановить всё",
            resume_all: "Возобновить всё",
            dnd_30: "Не беспокоить 30 мин",
            dnd_60: "Не беспокоить 60 мин",
            show: "Показать окно",
            quit: "Выход",
            settings: "Настройки",
        },
        "tr-TR" => TrayMenuText {
            pause_all: "Tümünü duraklat",
            resume_all: "Tümünü sürdür",
            dnd_30: "30 dakika rahatsız etme",
            dnd_60: "60 dakika rahatsız etme",
            show: "Pencereyi göster",
            quit: "Çıkış",
            settings: "Ayarlar",
        },
        "ar" => TrayMenuText {
            pause_all: "إيقاف الكل مؤقتًا",
            resume_all: "استئناف الكل",
            dnd_30: "عدم الإزعاج لمدة 30 دقيقة",
            dnd_60: "عدم الإزعاج لمدة 60 دقيقة",
            show: "إظهار النافذة",
            quit: "خروج",
            settings: "الإعدادات",
        },
        "hi-IN" => TrayMenuText {
            pause_all: "सभी रोकें",
            resume_all: "सभी फिर शुरू करें",
            dnd_30: "30 मिनट परेशान न करें",
            dnd_60: "60 मिनट परेशान न करें",
            show: "विंडो दिखाएँ",
            quit: "बाहर निकलें",
            settings: "सेटिंग्स",
        },
        _ => TrayMenuText {
            pause_all: "Pause all",
            resume_all: "Resume all",
            dnd_30: "Do not disturb 30 min",
            dnd_60: "Do not disturb 60 min",
            settings: "Settings",
            show: "Show window",
            quit: "Quit",
        },
    }
}

fn installer_language_marker(app: &AppHandle) -> Option<String> {
    let marker_path = app
        .path()
        .app_data_dir()
        .ok()?
        .join("installer-language.txt");

    std::fs::read_to_string(marker_path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

// 此时无法从数据库读取用户偏好，使用安装或系统语言。
fn database_error_message(language: &str) -> &'static str {
    match language {
        "zh-CN" => "无法打开提醒数据库。请关闭占用数据库的程序，检查目录权限和磁盘空间，然后重新启动应用。",
        "zh-TW" => "無法開啟提醒資料庫。請關閉占用資料庫的程式，檢查目錄權限和磁碟空間，然後重新啟動應用程式。",
        "ja-JP" => "リマインダーのデータベースを開けません。使用中の他のプログラムを閉じ、フォルダーのアクセス権とディスクの空き容量を確認してから、アプリを再起動してください。",
        "ko-KR" => "알림 데이터베이스를 열 수 없습니다. 사용 중인 다른 프로그램을 닫고 폴더 권한과 디스크 여유 공간을 확인한 후 앱을 다시 시작하세요.",
        "fr-FR" => "Impossible d’ouvrir la base de rappels. Fermez les programmes qui l’utilisent, vérifiez les droits d’accès au dossier et l’espace disque, puis relancez l’application.",
        "de-DE" => "Die Erinnerungsdatenbank lässt sich nicht öffnen. Schließen Sie andere Programme, die darauf zugreifen, prüfen Sie Ordnerrechte und Speicherplatz und starten Sie die App erneut.",
        "vi-VN" => "Không thể mở cơ sở dữ liệu lời nhắc. Hãy đóng các chương trình đang sử dụng cơ sở dữ liệu, kiểm tra quyền thư mục và dung lượng ổ đĩa rồi khởi động lại ứng dụng.",
        "th-TH" => "เปิดฐานข้อมูลการเตือนความจำไม่ได้ โปรดปิดโปรแกรมที่ใช้งานฐานข้อมูล ตรวจสอบสิทธิ์ของโฟลเดอร์และพื้นที่ว่างในดิสก์ แล้วเปิดแอปใหม่",
        "ms-MY" => "Pangkalan data peringatan tidak dapat dibuka. Tutup program yang menggunakannya, semak kebenaran folder dan ruang cakera, kemudian mulakan semula aplikasi.",
        "km-KH" => "មិនអាចបើកមូលដ្ឋានទិន្នន័យរំលឹកបានទេ។ បិទកម្មវិធីដែលកំពុងប្រើវា ពិនិត្យសិទ្ធិថត និងទំហំថាសទំនេរ រួចបើកកម្មវិធីឡើងវិញ។",
        "es-ES" => "No se puede abrir la base de datos de recordatorios. Cierra los programas que la usan, comprueba los permisos de la carpeta y el espacio en disco y reinicia la aplicación.",
        "pt-BR" => "Não foi possível abrir o banco de dados de lembretes. Feche os programas que o utilizam, verifique as permissões da pasta e o espaço em disco e reinicie o aplicativo.",
        "id-ID" => "Basis data pengingat tidak dapat dibuka. Tutup program yang menggunakannya, periksa izin folder dan ruang disk, lalu mulai ulang aplikasi.",
        "it-IT" => "Impossibile aprire il database dei promemoria. Chiudi i programmi che lo utilizzano, verifica i permessi della cartella e lo spazio su disco, quindi riavvia l’app.",
        "ru-RU" => "Не удалось открыть базу напоминаний. Закройте программы, которые её используют, проверьте права доступа к папке и свободное место на диске и перезапустите приложение.",
        "tr-TR" => "Hatırlatıcı veritabanı açılamadı. Veritabanını kullanan programları kapatın, klasör izinlerini ve boş disk alanını kontrol edip uygulamayı yeniden başlatın.",
        "ar" => "تعذّر فتح قاعدة بيانات التذكيرات. أغلق البرامج التي تستخدمها وتحقّق من أذونات المجلد والمساحة المتاحة على القرص، ثم أعد تشغيل التطبيق.",
        "hi-IN" => "रिमाइंडर डेटाबेस नहीं खुल सका। इसका उपयोग कर रहे प्रोग्राम बंद करें, फ़ोल्डर की अनुमतियाँ और डिस्क में खाली जगह जाँचें और फिर ऐप दोबारा शुरू करें।",
        _ => "Could not open the reminder database. Close other programs using it, check folder permissions and free disk space, then restart the app.",
    }
}

fn default_template_language(app: &AppHandle) -> &'static str {
    if let Some(language) = installer_language_marker(app) {
        return match_template_language(&language);
    }

    system_locale_name()
        .as_deref()
        .map(match_template_language)
        .unwrap_or("en-US")
}

pub(crate) fn reminder_template_text(language: &str) -> ReminderTemplateText {
    match language {
        "zh-CN" => ReminderTemplateText {
            drink_name: "喝水提醒",
            drink_message: "喝点水，放松一下。",
            rest_name: "休息提醒",
            rest_message: "起来活动舒展一下，离开屏幕放松片刻。",
            rest_action_title: "开始休息",
            rest_action_message: "倒计时结束后再进入下一轮。",
            eye_name: "护眼提醒",
            eye_message: "看向远处 20 秒，让眼睛放松一下。",
            eye_action_title: "护眼提醒",
            eye_action_message: "看向远处 20 秒，让眼睛放松一下。",
            stand_name: "站立办公",
            stand_message: "升起桌面，切换为站立办公，避免久坐。",
            stand_action_title: "开始站立",
            stand_action_message: "站立倒计时结束后提醒你坐回。",
        },
        "zh-TW" => ReminderTemplateText {
            drink_name: "喝水提醒",
            drink_message: "喝點水，放鬆一下。",
            rest_name: "休息提醒",
            rest_message: "起來活動舒展一下，離開螢幕放鬆片刻。",
            rest_action_title: "開始休息",
            rest_action_message: "倒數結束後再進入下一輪。",
            eye_name: "護眼提醒",
            eye_message: "看向遠處 20 秒，讓眼睛放鬆一下。",
            eye_action_title: "護眼提醒",
            eye_action_message: "看向遠處 20 秒，讓眼睛放鬆一下。",
            stand_name: "站立辦公",
            stand_message: "升起桌面，切換為站立辦公，避免久坐。",
            stand_action_title: "開始站立",
            stand_action_message: "站立倒數結束後提醒你坐回。",
        },
        "ja-JP" => ReminderTemplateText {
            drink_name: "水分補給リマインダー",
            drink_message: "水を飲んで少し休みましょう。",
            rest_name: "休憩リマインダー",
            rest_message: "立ち上がって体を伸ばし、画面から少し離れましょう。",
            rest_action_title: "休憩開始",
            rest_action_message: "カウントダウン後に次のラウンドへ進みます。",
            eye_name: "目の休憩リマインダー",
            eye_message: "20秒間遠くを見て目を休めましょう。",
            eye_action_title: "目の休憩リマインダー",
            eye_action_message: "20秒間遠くを見て目を休めましょう。",
            stand_name: "スタンディング作業",
            stand_message: "デスクを上げて立ち姿勢で作業し、座りすぎを防ぎましょう。",
            stand_action_title: "立ち作業を開始",
            stand_action_message: "カウントダウン後に座るタイミングをお知らせします。",
        },
        "ko-KR" => ReminderTemplateText {
            drink_name: "물 마시기 알림",
            drink_message: "물을 마시고 잠시 쉬세요.",
            rest_name: "휴식 알림",
            rest_message: "일어나 몸을 풀고 화면에서 잠시 눈을 떼세요.",
            rest_action_title: "휴식 시작",
            rest_action_message: "카운트다운 후 다음 라운드로 이동합니다.",
            eye_name: "눈 휴식 알림",
            eye_message: "20초 동안 멀리 바라보며 눈을 쉬게 해 주세요.",
            eye_action_title: "눈 휴식 알림",
            eye_action_message: "20초 동안 멀리 바라보며 눈을 쉬게 해 주세요.",
            stand_name: "스탠딩 업무",
            stand_message: "책상을 올려 서서 작업하며 오래 앉아 있는 시간을 줄이세요.",
            stand_action_title: "서서 일하기",
            stand_action_message: "카운트다운이 끝나면 다시 앉을 시간을 알려 드립니다.",
        },
        "fr-FR" => ReminderTemplateText {
            drink_name: "Rappel hydratation",
            drink_message: "Buvez un peu d’eau et détendez-vous.",
            rest_name: "Rappel de pause",
            rest_message: "Levez-vous, étirez-vous et éloignez-vous de l’écran un instant.",
            rest_action_title: "Commencer la pause",
            rest_action_message: "Le prochain cycle commence après le compte à rebours.",
            eye_name: "Rappel pour les yeux",
            eye_message: "Regardez au loin pour reposer vos yeux.",
            eye_action_title: "Rappel pour les yeux",
            eye_action_message: "Regardez au loin pour reposer vos yeux.",
            stand_name: "Travail debout",
            stand_message: "Relevez votre bureau pour travailler debout et éviter de rester assis.",
            stand_action_title: "Passer debout",
            stand_action_message:
                "Un rappel vous indiquera quand vous rasseoir après le compte à rebours.",
        },
        "de-DE" => ReminderTemplateText {
            drink_name: "Trinkerinnerung",
            drink_message: "Trinken Sie etwas Wasser und entspannen Sie sich.",
            rest_name: "Pausenerinnerung",
            rest_message:
                "Stehen Sie auf, dehnen Sie sich und treten Sie kurz vom Bildschirm zurück.",
            rest_action_title: "Pause starten",
            rest_action_message: "Die nächste Runde beginnt nach dem Countdown.",
            eye_name: "Augenpause",
            eye_message: "Lassen Sie Ihre Augen in die Ferne schauen.",
            eye_action_title: "Augenpause",
            eye_action_message: "Lassen Sie Ihre Augen in die Ferne schauen.",
            stand_name: "Steharbeit",
            stand_message:
                "Fahren Sie den Schreibtisch hoch und arbeiten Sie eine Weile im Stehen.",
            stand_action_title: "Jetzt stehen",
            stand_action_message: "Nach dem Countdown können Sie sich wieder hinsetzen.",
        },
        "vi-VN" => ReminderTemplateText {
            drink_name: "Nhắc uống nước",
            drink_message: "Uống chút nước và thư giãn.",
            rest_name: "Nhắc nghỉ ngơi",
            rest_message: "Đứng dậy vươn vai và rời màn hình một lát.",
            rest_action_title: "Bắt đầu nghỉ",
            rest_action_message: "Vòng tiếp theo bắt đầu sau đếm ngược.",
            eye_name: "Nhắc nghỉ mắt",
            eye_message: "Hãy để mắt nhìn xa một chút.",
            eye_action_title: "Nhắc nghỉ mắt",
            eye_action_message: "Hãy để mắt nhìn xa một chút.",
            stand_name: "Làm việc đứng",
            stand_message: "Nâng bàn lên và đứng làm việc để tránh ngồi lâu.",
            stand_action_title: "Bắt đầu đứng",
            stand_action_message: "Bạn sẽ được nhắc ngồi lại sau khi hết đếm ngược.",
        },
        "th-TH" => ReminderTemplateText {
            drink_name: "เตือนดื่มน้ำ",
            drink_message: "ดื่มน้ำสักหน่อยและผ่อนคลาย",
            rest_name: "เตือนพัก",
            rest_message: "ลุกขึ้นยืดเส้นยืดสายและพักจากหน้าจอสักครู่",
            rest_action_title: "เริ่มพัก",
            rest_action_message: "รอบถัดไปจะเริ่มหลังนับถอยหลัง",
            eye_name: "เตือนพักสายตา",
            eye_message: "พักสายตาด้วยการมองไกล",
            eye_action_title: "เตือนพักสายตา",
            eye_action_message: "พักสายตาด้วยการมองไกล",
            stand_name: "ยืนทำงาน",
            stand_message: "ปรับโต๊ะขึ้นแล้วยืนทำงานเพื่อลดการนั่งนาน",
            stand_action_title: "เริ่มยืน",
            stand_action_message: "เมื่อครบเวลานับถอยหลังสามารถกลับมานั่งได้",
        },
        "ms-MY" => ReminderTemplateText {
            drink_name: "Peringatan minum",
            drink_message: "Minum sedikit air dan berehat.",
            rest_name: "Peringatan rehat",
            rest_message: "Bangun, regangkan badan dan jauhi skrin seketika.",
            rest_action_title: "Mula Rehat",
            rest_action_message: "Pusingan seterusnya bermula selepas kiraan.",
            eye_name: "Peringatan mata",
            eye_message: "Biarkan mata memandang jauh.",
            eye_action_title: "Peringatan mata",
            eye_action_message: "Biarkan mata memandang jauh.",
            stand_name: "Kerja berdiri",
            stand_message:
                "Naikkan meja dan bekerja sambil berdiri untuk elakkan duduk terlalu lama.",
            stand_action_title: "Mula berdiri",
            stand_action_message: "Anda akan diingatkan untuk duduk semula selepas kiraan tamat.",
        },
        "km-KH" => ReminderTemplateText {
            drink_name: "រំលឹកផឹកទឹក",
            drink_message: "ផឹកទឹកបន្តិច ហើយសម្រាក។",
            rest_name: "រំលឹកសម្រាក",
            rest_message: "ក្រោកឡើង លាតសន្ធឹងខ្លួន ហើយសម្រាកពីអេក្រង់មួយភ្លែត។",
            rest_action_title: "ចាប់ផ្តើមសម្រាក",
            rest_action_message: "វគ្គបន្ទាប់ចាប់ផ្តើមបន្ទាប់ពីរាប់ថយក្រោយ។",
            eye_name: "រំលឹកសម្រាកភ្នែក",
            eye_message: "ឱ្យភ្នែកមើលទៅឆ្ងាយបន្តិច។",
            eye_action_title: "រំលឹកសម្រាកភ្នែក",
            eye_action_message: "ឱ្យភ្នែកមើលទៅឆ្ងាយបន្តិច។",
            stand_name: "ឈរធ្វើការ",
            stand_message: "លើកតុឡើង ហើយឈរធ្វើការដើម្បីជៀសវាងការអង្គុយយូរ។",
            stand_action_title: "ចាប់ផ្តើមឈរ",
            stand_action_message: "អ្នកអាចអង្គុយវិញបន្ទាប់ពីការរាប់ថយក្រោយបញ្ចប់។",
        },
        "es-ES" => ReminderTemplateText {
            drink_name: "Recordatorio de agua",
            drink_message: "Toma un poco de agua y relájate.",
            rest_name: "Recordatorio de descanso",
            rest_message: "Levántate, estírate y aléjate un momento de la pantalla.",
            rest_action_title: "Iniciar descanso",
            rest_action_message: "El siguiente ciclo comienza al terminar la cuenta atrás.",
            eye_name: "Descanso visual",
            eye_message: "Mira a unos 6 metros de distancia durante 20 segundos.",
            eye_action_title: "Descanso visual",
            eye_action_message: "Mira a unos 6 metros de distancia durante 20 segundos.",
            stand_name: "Trabajar de pie",
            stand_message:
                "Sube el escritorio y trabaja de pie para evitar estar sentado demasiado tiempo.",
            stand_action_title: "Empezar de pie",
            stand_action_message:
                "Te avisaremos para volver a sentarte al terminar la cuenta atrás.",
        },
        "pt-BR" => ReminderTemplateText {
            drink_name: "Lembrete de água",
            drink_message: "Tome um pouco de água e relaxe.",
            rest_name: "Lembrete de descanso",
            rest_message: "Levante-se, alongue-se e afaste-se da tela por um momento.",
            rest_action_title: "Iniciar descanso",
            rest_action_message: "O próximo ciclo começa após a contagem regressiva.",
            eye_name: "Descanso visual",
            eye_message: "Olhe a 6 metros de distância por 20 segundos.",
            eye_action_title: "Descanso visual",
            eye_action_message: "Olhe a 6 metros de distância por 20 segundos.",
            stand_name: "Trabalhar em pé",
            stand_message:
                "Eleve a mesa e trabalhe em pé para evitar ficar sentado por muito tempo.",
            stand_action_title: "Ficar em pé",
            stand_action_message:
                "Você pode se sentar novamente quando a contagem regressiva terminar.",
        },
        "id-ID" => ReminderTemplateText {
            drink_name: "Pengingat minum air",
            drink_message: "Minumlah air dan bersantai.",
            rest_name: "Pengingat istirahat",
            rest_message: "Berdiri, regangkan tubuh, dan menjauhlah sejenak dari layar.",
            rest_action_title: "Mulai Istirahat",
            rest_action_message: "Siklus berikutnya dimulai setelah hitung mundur selesai.",
            eye_name: "Pengingat perawatan mata",
            eye_message: "Lihat objek sejauh sekitar 6 meter selama 20 detik.",
            eye_action_title: "Pengingat perawatan mata",
            eye_action_message: "Lihat objek sejauh sekitar 6 meter selama 20 detik.",
            stand_name: "Bekerja berdiri",
            stand_message: "Naikkan meja dan bekerja sambil berdiri agar tidak terlalu lama duduk.",
            stand_action_title: "Mulai berdiri",
            stand_action_message:
                "Anda akan diingatkan untuk duduk kembali setelah hitung mundur selesai.",
        },
        "it-IT" => ReminderTemplateText {
            drink_name: "Promemoria per bere",
            drink_message: "Bevi un po' d'acqua e rilassati.",
            rest_name: "Promemoria di riposo",
            rest_message: "Alzati, fai stretching e allontanati dallo schermo per un momento.",
            rest_action_title: "Inizia il riposo",
            rest_action_message: "Il ciclo successivo inizia al termine del conto alla rovescia.",
            eye_name: "Promemoria per la cura degli occhi",
            eye_message: "Guarda a circa 6 metri di distanza per 20 secondi.",
            eye_action_title: "Promemoria per la cura degli occhi",
            eye_action_message: "Guarda a circa 6 metri di distanza per 20 secondi.",
            stand_name: "Lavoro in piedi",
            stand_message:
                "Alza la scrivania e lavora in piedi per evitare di restare seduto a lungo.",
            stand_action_title: "Alzati ora",
            stand_action_message: "Potrai sederti di nuovo al termine del conto alla rovescia.",
        },
        "ru-RU" => ReminderTemplateText {
            drink_name: "Напоминание пить воду",
            drink_message: "Выпейте воды и расслабьтесь.",
            rest_name: "Напоминание об отдыхе",
            rest_message: "Встаньте, разомнитесь и ненадолго отойдите от экрана.",
            rest_action_title: "Начать отдых",
            rest_action_message: "Следующий цикл начнётся после обратного отсчёта.",
            eye_name: "Отдых для глаз",
            eye_message: "Смотрите на объект примерно в 6 метрах от вас в течение 20 секунд.",
            eye_action_title: "Отдых для глаз",
            eye_action_message:
                "Смотрите на объект примерно в 6 метрах от вас в течение 20 секунд.",
            stand_name: "Работа стоя",
            stand_message: "Поднимите стол и поработайте стоя, чтобы не засиживаться.",
            stand_action_title: "Встать за стол",
            stand_action_message: "После окончания отсчёта можно снова сесть.",
        },
        "tr-TR" => ReminderTemplateText {
            drink_name: "Su içme hatırlatıcısı",
            drink_message: "Biraz su iç ve rahatla.",
            rest_name: "Dinlenme hatırlatıcısı",
            rest_message: "Ayağa kalkın, esneyin ve ekrandan kısa bir süre uzaklaşın.",
            rest_action_title: "Dinlenmeye Başla",
            rest_action_message: "Geri sayım bitince sonraki döngü başlar.",
            eye_name: "Göz bakımı hatırlatıcısı",
            eye_message: "20 saniye boyunca yaklaşık 6 metre uzağa bakın.",
            eye_action_title: "Göz bakımı hatırlatıcısı",
            eye_action_message: "20 saniye boyunca yaklaşık 6 metre uzağa bakın.",
            stand_name: "Ayakta çalışma",
            stand_message: "Masayı yükseltin ve uzun süre oturmamak için ayakta çalışın.",
            stand_action_title: "Ayakta Başla",
            stand_action_message: "Geri sayım bitince tekrar oturabilirsiniz.",
        },
        "ar" => ReminderTemplateText {
            drink_name: "تذكير بشرب الماء",
            drink_message: "تناول بعض الماء واسترخي.",
            rest_name: "تذكير بالراحة",
            rest_message: "قف وتمدد وابتعد عن الشاشة للحظات.",
            rest_action_title: "ابدأ الراحة",
            rest_action_message: "تبدأ الدورة التالية بعد انتهاء العد التنازلي.",
            eye_name: "تذكير بإراحة العينين",
            eye_message: "انظر إلى شيء يبعد نحو 6 أمتار لمدة 20 ثانية.",
            eye_action_title: "تذكير بإراحة العينين",
            eye_action_message: "انظر إلى شيء يبعد نحو 6 أمتار لمدة 20 ثانية.",
            stand_name: "العمل واقفًا",
            stand_message: "ارفع مكتبك واعمل واقفًا لتجنب الجلوس الطويل.",
            stand_action_title: "ابدأ الوقوف",
            stand_action_message: "يمكنك الجلوس مجددًا بعد انتهاء العد التنازلي.",
        },
        "hi-IN" => ReminderTemplateText {
            drink_name: "पानी पीने का अनुस्मारक",
            drink_message: "थोड़ा पानी पियें और आराम करें।",
            rest_name: "आराम का अनुस्मारक",
            rest_message: "उठें, शरीर को स्ट्रेच करें और थोड़ी देर स्क्रीन से दूर रहें।",
            rest_action_title: "विश्राम प्रारंभ करें",
            rest_action_message: "उल्टी गिनती समाप्त होने पर अगला चक्र शुरू होगा।",
            eye_name: "नेत्र देखभाल अनुस्मारक",
            eye_message: "लगभग 6 मीटर दूर किसी चीज़ को 20 सेकंड तक देखें।",
            eye_action_title: "नेत्र देखभाल अनुस्मारक",
            eye_action_message: "लगभग 6 मीटर दूर किसी चीज़ को 20 सेकंड तक देखें।",
            stand_name: "खड़े होकर काम करें",
            stand_message: "लंबे समय तक बैठने से बचने के लिए डेस्क ऊपर करें और खड़े होकर काम करें।",
            stand_action_title: "खड़े होना शुरू करें",
            stand_action_message: "उल्टी गिनती समाप्त होने पर आप फिर से बैठ सकते हैं।",
        },
        _ => ReminderTemplateText {
            drink_name: "Drink reminder",
            drink_message: "Have some water and relax.",
            rest_name: "Rest reminder",
            rest_message: "Stand up, stretch, and step away from the screen.",
            rest_action_title: "Start Rest",
            rest_action_message: "The next round starts after the countdown.",
            eye_name: "Eye care reminder",
            eye_message: "Look 20 feet away for 20 seconds.",
            eye_action_title: "Eye care reminder",
            eye_action_message: "Look 20 feet away for 20 seconds.",
            stand_name: "Standing desk",
            stand_message: "Raise your desk and switch to standing posture.",
            stand_action_title: "Start Standing",
            stand_action_message: "You'll be reminded to sit back down after the countdown.",
        },
    }
}

fn show_main_window<R: Runtime>(app: &AppHandle<R>) -> Option<WebviewWindow<R>> {
    let window = app.get_webview_window("main")?;
    window.show().ok()?;
    let _ = window.unminimize();
    let _ = window.set_focus();
    set_main_visible(app, true);
    Some(window)
}

// 由窗口事件更新可见性，避免后台调度线程持锁等待原生窗口响应。
#[derive(Default)]
struct MainVisibility(std::sync::atomic::AtomicBool);

impl MainVisibility {
    fn visible(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn became_visible(&self, visible: bool) -> bool {
        let previous = self.0.swap(visible, std::sync::atomic::Ordering::Relaxed);
        visible && !previous
    }
}

fn set_main_visible<R: Runtime>(app: &AppHandle<R>, visible: bool) {
    if app.state::<MainVisibility>().became_visible(visible) {
        let _ = app.emit("main:shown", ());
    }
}

#[tauri::command]
fn hide_main_window(window: tauri::Window) -> Result<(), String> {
    if window.label() != "main" {
        return Err(errors::code("unavailable"));
    }
    window.hide().map_err(|error| error.to_string())?;
    set_main_visible(window.app_handle(), false);
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TrayVisualState {
    Idle,
    Alert,
    Muted,
}

// 编译期解码三种图标，常驻时仅在显示状态变化后提交原生更新。
impl TrayVisualState {
    fn icon(self) -> Image<'static> {
        match self {
            Self::Idle => tauri::include_image!("./icons/tray-idle.png"),
            Self::Alert => tauri::include_image!("./icons/tray-alert.png"),
            Self::Muted => tauri::include_image!("./icons/tray-muted.png"),
        }
    }
}

#[derive(Default)]
struct TrayUpdates(std::sync::Mutex<Option<TrayVisualState>>);

impl TrayUpdates {
    fn request(&self, state: TrayVisualState) -> bool {
        self.0.lock().unwrap().replace(state) != Some(state)
    }

    fn retry(&self, state: TrayVisualState) {
        let mut current = self.0.lock().unwrap();
        if *current == Some(state) {
            *current = None;
        }
    }
}

pub(crate) fn set_tray_visual_state<R: Runtime>(app: &AppHandle<R>, state: TrayVisualState) {
    let Some(updates) = app.try_state::<TrayUpdates>() else {
        return;
    };
    if !updates.request(state) {
        return;
    }
    // 原生调用只在主线程执行，后台调度器不能持有数据库锁等待主线程。
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || {
        let updates = handle.state::<TrayUpdates>();
        if *updates.0.lock().unwrap() != Some(state) {
            return;
        }
        let Some(tray) = handle.tray_by_id(TRAY_ID) else {
            updates.retry(state);
            return;
        };
        if let Err(error) = tray.set_icon(Some(state.icon())) {
            updates.retry(state);
            app_log::warn(format!("更新托盘图标失败：{error}"));
        }
    }) {
        updates.retry(state);
        app_log::warn(format!("调度托盘图标更新失败：{error}"));
    }
}

pub(crate) fn refresh_tray_menu_text<R: Runtime>(app: &AppHandle<R>, language: &str) {
    let Some(items) = app.try_state::<TrayMenuItems<R>>() else {
        return;
    };
    let text = tray_menu_text(language);

    let _ = items.pause_all.set_text(text.pause_all);
    let _ = items.resume_all.set_text(text.resume_all);
    let _ = items.dnd_30.set_text(text.dnd_30);
    let _ = items.dnd_60.set_text(text.dnd_60);
    let _ = items.settings.set_text(text.settings);
    let _ = items.show.set_text(text.show);
    let _ = items.quit.set_text(text.quit);
}

// 只统计启用项，同一间隔出现多次时排除自身后仍参与错峰。
pub(crate) struct EnabledIntervals(std::collections::HashMap<i64, usize>);

impl EnabledIntervals {
    pub(crate) fn new(intervals: impl Iterator<Item = i64>) -> Self {
        let mut counts = std::collections::HashMap::new();
        for interval in intervals.filter(|n| *n > 0) {
            *counts.entry(interval).or_default() += 1;
        }
        Self(counts)
    }

    pub(crate) fn delay(&self, reminder_type: &str, interval_minutes: i64) -> i64 {
        if !matches!(
            (reminder_type, interval_minutes),
            ("drink", 20..) | ("stand", 30..)
        ) {
            return interval_minutes;
        }
        let others = || {
            self.0
                .iter()
                .filter_map(|(&n, &count)| (n != interval_minutes || count > 1).then_some(n))
        };
        if !others().any(|n| interval_minutes % n == 0 || n % interval_minutes == 0) {
            return interval_minutes;
        }
        match reminder_type {
            "drink" if interval_minutes >= 20 => {
                let half = interval_minutes / 2;
                if !others().any(|other| half % other == 0) {
                    return half;
                }
                let quarter = (interval_minutes / 4).max(1);
                if !others().any(|other| quarter % other == 0) {
                    return quarter;
                }
                half
            }
            "stand" if interval_minutes >= 30 => {
                for delta in [10, 5, 15] {
                    let candidate = interval_minutes - delta;
                    if candidate > 0 && !others().any(|other| candidate % other == 0) {
                        return candidate;
                    }
                }
                let half = interval_minutes / 2;
                if !others().any(|other| half % other == 0) {
                    return half;
                }
                interval_minutes
            }
            _ => interval_minutes,
        }
    }
}

fn initialize_default_reminders(
    conn: &mut rusqlite::Connection,
    language: &str,
) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let language = template::ensure_language(&tx, language)?;
    template::sync(&tx, &language)?;
    let initialized: String = tx.query_row(
        "SELECT value FROM app_metadata WHERE key = 'defaults_initialized'",
        [],
        |row| row.get(0),
    )?;
    if initialized == "true" {
        return tx.commit();
    }
    let now = chrono::Utc::now();
    let mode = "scientific";
    tx.execute(
        "INSERT OR IGNORE INTO settings (key, value) VALUES ('reminder_mode', ?1)",
        [mode],
    )?;
    let specs = default_reminder_specs(mode, &language);
    let intervals = EnabledIntervals::new(
        specs
            .iter()
            .filter(|s| s.default_enabled)
            .map(|s| s.interval_minutes),
    );
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();

    for spec in specs {
        let next_trigger = if spec.default_enabled {
            let initial_delay = intervals.delay(spec.reminder_type, spec.interval_minutes);
            Some(
                (now + chrono::Duration::minutes(initial_delay))
                    .format("%Y-%m-%dT%H:%M:%S")
                    .to_string(),
            )
        } else {
            None
        };

        tx.execute(
            "INSERT INTO reminders (id, name, reminder_type, icon, message, interval_minutes, break_duration_minutes, break_notification_enabled, action_enabled, action_title, action_message, action_duration_seconds, action_completion_mode, enabled, next_trigger, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            rusqlite::params![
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
                i32::from(spec.default_enabled),
                next_trigger,
                &now_str,
                &now_str,
            ],
        )?;
    }

    template::sync(&tx, &language)?;
    tx.execute(
        "UPDATE app_metadata SET value = 'true' WHERE key = 'defaults_initialized'",
        [],
    )?;
    tx.commit()
}

// 系统重启时统一错峰，同次开机只修复缺失或已过期的到期时间。
fn repair_reminder_schedule(conn: &rusqlite::Connection, rebooted: bool) -> rusqlite::Result<()> {
    let now = Utc::now();
    let now_str = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let mut stmt = conn.prepare(
        "SELECT id, reminder_type, interval_minutes, next_trigger FROM reminders WHERE enabled = 1",
    )?;
    let reminders = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?
        .filter_map(db::readable_row)
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let intervals = rebooted.then(|| EnabledIntervals::new(reminders.iter().map(|r| r.2)));
    let mut update =
        conn.prepare("UPDATE reminders SET next_trigger = ?1, updated_at = ?2 WHERE id = ?3")?;
    for (id, kind, interval, next) in reminders {
        let delay = if let Some(intervals) = &intervals {
            intervals.delay(&kind, interval)
        } else if next
            .as_deref()
            .and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok())
            .is_some_and(|t| t.and_utc() > now)
        {
            continue;
        } else {
            interval
        };
        let Some(due) = chrono::Duration::try_minutes(delay)
            .filter(|delta| *delta > chrono::Duration::zero())
            .and_then(|delta| now.checked_add_signed(delta))
        else {
            app_log::warn("跳过间隔异常的提醒，保留原始排程");
            continue;
        };
        update.execute((due.format("%Y-%m-%dT%H:%M:%S").to_string(), &now_str, id))?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn current_boot_marker() -> Option<String> {
    use windows::Win32::System::SystemInformation::GetTickCount64;

    let uptime_ms = unsafe { GetTickCount64() };
    let uptime_ms = i64::try_from(uptime_ms).ok()?;
    let boot_time = Utc::now() - chrono::Duration::milliseconds(uptime_ms);
    Some(boot_time.format("%Y-%m-%dT%H:%M:%S").to_string())
}

#[cfg(not(target_os = "windows"))]
fn current_boot_marker() -> Option<String> {
    None
}

fn reconcile_schedule_for_boot(
    db: &Database,
    current_marker: Option<String>,
) -> Result<(), String> {
    use rusqlite::OptionalExtension;
    let mut conn = db.connection()?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    // 本进程重新探测系统锁定状态。失败时整组回滚，不能提前记为已完成重排。
    tx.execute(
        "DELETE FROM settings WHERE key = ?1",
        [commands::SYSTEM_PAUSED_AT_KEY],
    )
    .map_err(|e| e.to_string())?;
    let read = |key: &str| {
        tx.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .map_err(|e| e.to_string())
    };
    let previous = read(LAST_BOOT_MARKER_KEY)?;
    let rebooted = previous
        .as_ref()
        .zip(current_marker.as_ref())
        .is_some_and(|(a, b)| a != b);
    // 暂停期间保持原来的冻结基准，恢复时只补偿一次。
    if read(commands::ALL_REMINDERS_PAUSED_KEY)?.as_deref() != Some("true") {
        repair_reminder_schedule(&tx, rebooted).map_err(|e| e.to_string())?;
    }
    if let Some(marker) = current_marker.filter(|s| Some(s) != previous.as_ref()) {
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            (LAST_BOOT_MARKER_KEY, marker),
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
fn restore_autostart_preference(app: &AppHandle, db: &Database) {
    let should_restore = {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [AUTO_START_KEY],
            |row| row.get::<_, String>(0),
        )
        .map(|value| value == "true")
        .unwrap_or(false)
    };

    if !should_restore {
        return;
    }

    let autostart = app.autolaunch();
    match autostart.is_enabled() {
        Ok(true) => {}
        Ok(false) => match autostart.enable() {
            Ok(()) => app_log::info("开机自启注册已恢复"),
            Err(error) => app_log::warn(format!("开机自启注册恢复失败：{error}")),
        },
        Err(error) => app_log::warn(format!("读取开机自启状态失败：{error}")),
    }
}

#[cfg(not(target_os = "windows"))]
fn restore_autostart_preference(_app: &AppHandle, _db: &Database) {}

#[cfg(any(target_os = "linux", test))]
fn should_use_xwayland_fallback(
    wayland_session: bool,
    xwayland_available: bool,
    backend_already_selected: bool,
) -> bool {
    wayland_session && xwayland_available && !backend_already_selected
}

#[cfg(target_os = "linux")]
fn configure_linux_display_backend() -> bool {
    let has_value = |key: &str| {
        std::env::var_os(key)
            .map(|value| !value.is_empty())
            .unwrap_or(false)
    };
    let wayland_session = std::env::var("XDG_SESSION_TYPE")
        .map(|value| value.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || has_value("WAYLAND_DISPLAY");
    let xwayland_available = has_value("DISPLAY");
    let backend_already_selected = has_value("GDK_BACKEND");

    if should_use_xwayland_fallback(
        wayland_session,
        xwayland_available,
        backend_already_selected,
    ) {
        // GNOME Wayland does not support layer-shell and does not allow normal
        // top-level windows to choose their position. XWayland preserves the
        // custom interactive notification while allowing bottom-right placement.
        std::env::set_var("GDK_BACKEND", "x11");
        return true;
    }

    false
}

#[cfg(not(target_os = "linux"))]
fn configure_linux_display_backend() -> bool {
    false
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let using_xwayland_fallback = configure_linux_display_backend();
    app_log::install_panic_hook();

    tauri::Builder::default()
        .manage(MainVisibility::default())
        .manage(preview::PreviewState::default())
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            let is_autostart = args.iter().any(|arg| arg == "--autostart");
            if !is_autostart {
                show_main_window(app);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .setup(move |app| {
            app_log::init(app.handle());
            app_log::info("应用启动");
            if using_xwayland_fallback {
                app_log::info("检测到 Wayland 会话，已使用 XWayland 以支持通知窗口定位");
            }

            // 应用窗口材质
            if let Some(main_window) = app.get_webview_window("main") {
                apply_window_material(&main_window);
            }

            // 初始化数据库
            let db = match Database::init(app.handle()).and_then(|db| {
                let mut conn = db.connection()?;
                lifecycle::interrupt(&conn, None, Utc::now())?;
                initialize_default_reminders(&mut conn, default_template_language(app.handle()))?;
                drop(conn);
                reconcile_schedule_for_boot(&db, current_boot_marker())?;
                Ok(db)
            }) {
                Ok(db) => db,
                Err(err) => {
                    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                    app_log::error(format!("数据库初始化失败：{err}"));
                    let handle = app.handle().clone();
                    let message = database_error_message(default_template_language(&handle));
                    app.dialog()
                        .message(message)
                        .title("Time Remind")
                        .kind(MessageDialogKind::Error)
                        .show(move |_| handle.exit(1));
                    return Ok(());
                }
            };
            #[cfg(target_os = "windows")]
            installer::apply_startup_options(app.handle(), &db);
            restore_autostart_preference(app.handle(), &db);
            let tray_language = current_ui_language(&db);
            app.manage(db);

            // 首次调度前就能检查锁屏和唤醒状态。
            app.manage(PowerMonitor::new(app.handle().clone()));
            let scheduler = Scheduler::new(app.handle().clone());
            app.manage(scheduler);
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<Scheduler>();
                state.start().await;
            });

            // 启动电源监听器
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<PowerMonitor>();
                state.start().await;
            });

            // 创建托盘菜单
            let tray_text = tray_menu_text(&tray_language);
            let pause_item =
                MenuItem::with_id(app, "pause_all", tray_text.pause_all, true, None::<&str>)?;
            let resume_item =
                MenuItem::with_id(app, "resume_all", tray_text.resume_all, true, None::<&str>)?;
            let dnd_30 = MenuItem::with_id(app, "dnd_30", tray_text.dnd_30, true, None::<&str>)?;
            let dnd_60 = MenuItem::with_id(app, "dnd_60", tray_text.dnd_60, true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let settings_item =
                MenuItem::with_id(app, "settings", tray_text.settings, true, None::<&str>)?;
            let show_item = MenuItem::with_id(app, "show", tray_text.show, true, None::<&str>)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let quit_item = MenuItem::with_id(app, "quit", tray_text.quit, true, None::<&str>)?;

            let menu = Menu::with_items(
                app,
                &[
                    &pause_item,
                    &resume_item,
                    &dnd_30,
                    &dnd_60,
                    &sep1,
                    &settings_item,
                    &show_item,
                    &sep2,
                    &quit_item,
                ],
            )?;
            app.manage(TrayMenuItems {
                pause_all: pause_item.clone(),
                resume_all: resume_item.clone(),
                dnd_30: dnd_30.clone(),
                dnd_60: dnd_60.clone(),
                settings: settings_item.clone(),
                show: show_item.clone(),
                quit: quit_item.clone(),
            });

            // 创建系统托盘
            let _tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&menu)
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "show" | "settings" => {
                        if let Some(window) = show_main_window(app) {
                            if event.id.as_ref() == "settings" {
                                let _ = window.emit("navigate", "settings");
                            }
                        }
                    }
                    "pause_all" | "resume_all" | "dnd_30" | "dnd_60" => {
                        // 托盘和主窗口共用同一套暂停、清队列及刷新逻辑。
                        let db = app.state::<Database>();
                        let scheduler = app.state::<Scheduler>();
                        let result = match event.id.as_ref() {
                            "dnd_30" => commands::set_temp_dnd(app.clone(), db, scheduler, 30),
                            "dnd_60" => commands::set_temp_dnd(app.clone(), db, scheduler, 60),
                            id => commands::toggle_all_reminders(
                                app.clone(),
                                db,
                                scheduler,
                                id == "resume_all",
                            ),
                        };
                        if let Err(error) = result {
                            app_log::error(format!("操作托盘提醒失败：{error}"));
                        }
                    }
                    "quit" => {
                        let db = app.state::<Database>();
                        if let Err(error) = db
                            .connection()
                            .and_then(|conn| lifecycle::interrupt(&conn, None, Utc::now()))
                        {
                            app_log::error(format!("退出时中断提醒失败：{error}"));
                        }
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        show_main_window(app);
                    }
                })
                .build(app)?;

            app.manage(TrayUpdates::default());

            // 静默启动：仅开机自启且用户开启静默启动时，不显示主窗口
            let is_autostart = std::env::args().any(|a| a == "--autostart");
            let should_show = if is_autostart {
                let db = app.state::<Database>();
                let silent = db
                    .conn
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT value FROM settings WHERE key = 'silent_start'",
                        [],
                        |row| row.get::<_, String>(0),
                    )
                    .map(|v| v == "true")
                    .unwrap_or(false);
                !silent
            } else {
                true
            };

            if should_show {
                show_main_window(app.handle());
            }

            let all_paused = {
                let db = app.state::<Database>();
                let conn = db.conn.lock().unwrap();
                commands::all_reminders_paused(&conn)
            };
            set_tray_visual_state(
                &app.handle().clone(),
                if all_paused {
                    TrayVisualState::Muted
                } else {
                    TrayVisualState::Idle
                },
            );

            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if window.hide().is_ok() && window.label() == "main" {
                    set_main_visible(window.app_handle(), false);
                }
            }
            tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Focused(_)
                if window.label() == "main" =>
            {
                let visible =
                    window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false);
                set_main_visible(window.app_handle(), visible);
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            hide_main_window,
            preview::preview_notification,
            preview::get_notification_preview,
            commands::get_reminders,
            commands::get_reminder_overview,
            commands::create_reminder,
            commands::update_reminder,
            commands::delete_reminder,
            commands::toggle_reminder,
            commands::respond_reminder,
            commands::postpone_reminder,
            scheduler::resize_notification_window,
            scheduler::get_current_notification,
            commands::release_notification,
            commands::get_action_progress,
            statistics::get_daily_stats,
            statistics::get_statistics,
            statistics::get_trend_stats,
            statistics::get_streak_stats,
            commands::save_setting,
            commands::save_settings,
            commands::get_setting,
            commands::get_all_settings,
            commands::get_platform_capabilities,
            commands::export_data,
            commands::import_data,
            commands::toggle_all_reminders,
            commands::set_temp_dnd,
            commands::get_last_triggered,
            commands::apply_reminder_mode,
            commands::set_standing_reminder_enabled,
            commands::reset_default_reminders,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::should_use_xwayland_fallback;
    use super::{reconcile_schedule_for_boot, Database, LAST_BOOT_MARKER_KEY};
    use chrono::{Duration, NaiveDateTime, Utc};

    #[test]
    fn main_window_requests_one_refresh_per_restore() {
        let state = super::MainVisibility::default();
        assert!(!state.visible());
        for _ in 0..3 {
            assert!(state.became_visible(true));
            assert!(state.visible());
            assert!(!state.became_visible(true));
            assert!(!state.became_visible(false));
            assert!(!state.visible());
            assert!(!state.became_visible(false));
        }
    }

    #[test]
    fn tray_updates_are_deduplicated_and_retry_failed_states() {
        use super::TrayVisualState::*;
        let updates = super::TrayUpdates::default();
        assert_eq!((0..60).filter(|_| updates.request(Idle)).count(), 1);
        assert!(updates.request(Alert));
        assert!(updates.request(Muted));
        updates.retry(Alert);
        assert!(!updates.request(Muted));
        updates.retry(Muted);
        assert!(updates.request(Muted));
        for state in [Idle, Alert, Muted] {
            assert!(state.icon().width() > 0);
        }
    }

    #[test]
    fn default_reminders_use_staggered_scientific_schedule() {
        let db = Database::in_memory();
        let mut conn = db.conn.lock().unwrap();
        super::initialize_default_reminders(&mut conn, "zh-CN").unwrap();

        let drink = crate::commands::get_reminder_by_id(&conn, "default-drink").unwrap();
        let rest = crate::commands::get_reminder_by_id(&conn, "default-rest").unwrap();
        let eye = crate::commands::get_reminder_by_id(&conn, "default-eye-care").unwrap();
        let stand = crate::commands::get_reminder_by_id(&conn, "default-stand").unwrap();

        assert_eq!(drink.interval_minutes, 60);
        assert!(drink.enabled);
        assert_eq!(rest.interval_minutes, 50);
        assert_eq!(rest.break_duration_minutes, 3);
        assert_eq!(rest.action_duration_seconds, 180);
        assert_eq!(rest.message, "起来活动舒展一下，离开屏幕放松片刻。");
        assert!(rest.enabled);
        assert_eq!(eye.interval_minutes, 20);
        assert_eq!(eye.action_duration_seconds, 20);
        assert!(eye.enabled);
        assert_eq!(stand.interval_minutes, 60);
        assert_eq!(stand.action_duration_seconds, 900);
        assert!(!stand.enabled);
        assert!(stand.next_trigger.is_none());

        let delay_minutes = |r: &crate::models::Reminder| {
            let created = NaiveDateTime::parse_from_str(&r.created_at, "%Y-%m-%dT%H:%M:%S")
                .unwrap()
                .and_utc();
            let next = NaiveDateTime::parse_from_str(
                r.next_trigger.as_deref().unwrap(),
                "%Y-%m-%dT%H:%M:%S",
            )
            .unwrap()
            .and_utc();
            (next - created).num_minutes()
        };
        assert_eq!(delay_minutes(&drink), 30);
        assert_eq!(delay_minutes(&rest), 50);
        assert_eq!(delay_minutes(&eye), 20);
    }

    #[test]
    fn initial_delay_staggers_drink_only_when_aligned_with_other_reminders() {
        for (kind, interval, enabled, expected) in [
            ("drink", 60, vec![60, 50, 20], 30),
            ("drink", 60, vec![60], 60),
            ("drink", 60, vec![60, 60], 30),
            ("drink", 60, vec![60, 30], 15),
            ("drink", 45, vec![45, 20], 45),
            ("stand", 60, vec![60, 50, 20, 60], 55),
            ("stand", 90, vec![75, 60, 30, 90], 80),
            ("custom", 60, vec![60, 60], 60),
        ] {
            assert_eq!(
                super::EnabledIntervals::new(enabled.into_iter()).delay(kind, interval),
                expected
            );
        }
    }

    #[test]
    fn malformed_legacy_and_current_rows_do_not_block_startup() {
        for marker in ["old", "new"] {
            let db = Database::in_memory();
            {
                let mut conn = db.connection().unwrap();
                conn.execute_batch("
                    INSERT INTO settings VALUES ('last_boot_marker','old');
                    UPDATE app_metadata SET value='true' WHERE key='defaults_initialized';
                    INSERT INTO reminders (id,name,interval_minutes,created_at,updated_at,template_fields) VALUES
                        ('bad-old','old','broken','','',NULL),
                        ('bad-new','new','broken','','','[]'),
                        ('good','good',20,'','',NULL);
                ").unwrap();
                super::initialize_default_reminders(&mut conn, "en-US").unwrap();
            }
            reconcile_schedule_for_boot(&db, Some(marker.into())).unwrap();
            let conn = db.connection().unwrap();
            let updated: String = conn
                .query_row(
                    "SELECT id FROM reminders WHERE next_trigger IS NOT NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(updated, "good");
            let untouched:i64=conn.query_row("SELECT COUNT(*) FROM reminders WHERE interval_minutes='broken' AND next_trigger IS NULL",[],|r|r.get(0)).unwrap();
            assert_eq!(untouched, 2);
        }
    }

    #[test]
    fn failed_boot_marker_rolls_back_schedule_before_retry() {
        let db = Database::in_memory();
        db.connection().unwrap().execute_batch("
            INSERT INTO reminders (id,name,created_at,updated_at) VALUES ('a','a','',''),('b','b','','');
            INSERT INTO settings VALUES ('last_boot_marker','old'),('system_paused_at','2026-12-01T00:00:00');
            CREATE TRIGGER block_marker BEFORE INSERT ON settings WHEN new.key='last_boot_marker' BEGIN SELECT RAISE(ABORT,'busy'); END;
        ").unwrap();
        let count = || {
            db.connection()
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM reminders WHERE next_trigger IS NOT NULL",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
        };
        assert!(reconcile_schedule_for_boot(&db, Some("new".into())).is_err());
        assert_eq!(count(), 0);
        {
            let conn = db.connection().unwrap();
            assert_eq!(
                crate::settings::read_value(&conn, LAST_BOOT_MARKER_KEY).as_deref(),
                Some("old")
            );
            assert!(crate::commands::setting_timestamp(
                &conn,
                crate::commands::SYSTEM_PAUSED_AT_KEY
            )
            .is_some());
            conn.execute_batch("DROP TRIGGER block_marker").unwrap();
        }
        reconcile_schedule_for_boot(&db, Some("new".into())).unwrap();
        assert_eq!(count(), 2);
        assert_eq!(
            crate::settings::read_value(&db.connection().unwrap(), LAST_BOOT_MARKER_KEY).as_deref(),
            Some("new")
        );
    }

    #[test]
    fn defaults_are_initialized_once_and_never_rewrite_user_choices() {
        let db = Database::in_memory();
        let mut conn = db.conn.lock().unwrap();
        super::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
        conn.execute("UPDATE reminders SET interval_minutes = 45, action_enabled = 0, action_duration_seconds = 0", []).unwrap();
        super::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
        let unchanged: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reminders WHERE interval_minutes = 45 AND action_enabled = 0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unchanged, 4);
        conn.execute("DELETE FROM reminders", []).unwrap();
        super::initialize_default_reminders(&mut conn, "zh-CN").unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM reminders", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn new_locales_cover_native_menus_and_default_reminders() {
        for (system_locale, locale, json) in [
            (
                "es-MX",
                "es-ES",
                include_str!("../../src/i18n/locales/es-ES.json"),
            ),
            (
                "pt-PT",
                "pt-BR",
                include_str!("../../src/i18n/locales/pt-BR.json"),
            ),
            (
                "id",
                "id-ID",
                include_str!("../../src/i18n/locales/id-ID.json"),
            ),
            (
                "it",
                "it-IT",
                include_str!("../../src/i18n/locales/it-IT.json"),
            ),
            (
                "ru",
                "ru-RU",
                include_str!("../../src/i18n/locales/ru-RU.json"),
            ),
            (
                "tr",
                "tr-TR",
                include_str!("../../src/i18n/locales/tr-TR.json"),
            ),
            (
                "ar-SA",
                "ar",
                include_str!("../../src/i18n/locales/ar.json"),
            ),
            (
                "hi",
                "hi-IN",
                include_str!("../../src/i18n/locales/hi-IN.json"),
            ),
        ] {
            assert_eq!(super::match_template_language(system_locale), locale);
            let messages: serde_json::Value = serde_json::from_str(json).unwrap();
            let tray = super::tray_menu_text(system_locale);
            assert_eq!(
                tray.settings,
                messages["settings"]["title"].as_str().unwrap()
            );
            assert_ne!(tray.quit, "Quit");
            let reminder = super::reminder_template_text(locale);
            assert_eq!(
                reminder.drink_name,
                messages["reminderTypes"]["drink"]["defaultName"]
                    .as_str()
                    .unwrap()
            );
            assert_eq!(
                reminder.eye_message,
                messages["reminderTypes"]["eyeCare"]["shortMessage"]
                    .as_str()
                    .unwrap()
            );
        }
    }

    #[test]
    fn paused_schedule_survives_app_and_system_restarts() {
        for marker in [
            None,
            Some("same-boot".to_string()),
            Some("new-boot".to_string()),
        ] {
            let db = Database::in_memory();
            let now = Utc::now();
            let paused_at = now - Duration::hours(1);
            let original_next = (paused_at + Duration::minutes(5))
                .format("%Y-%m-%dT%H:%M:%S")
                .to_string();
            {
                let conn = db.conn.lock().unwrap();
                conn.execute("INSERT INTO reminders (id, name, reminder_type, icon, message, interval_minutes, enabled, next_trigger, created_at, updated_at) VALUES ('test', 'test', 'drink', '', '', 20, 1, ?1, '', '')", [&original_next]).unwrap();
                crate::commands::pause_all_reminders(&conn).unwrap();
                conn.execute(
                    "UPDATE settings SET value = ?1 WHERE key = 'all_reminders_paused_at'",
                    [paused_at.format("%Y-%m-%dT%H:%M:%S").to_string()],
                )
                .unwrap();
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, 'same-boot')",
                    [LAST_BOOT_MARKER_KEY],
                )
                .unwrap();
            }

            reconcile_schedule_for_boot(&db, marker.clone()).unwrap();
            // Repeated starts during the same pause must also be harmless.
            reconcile_schedule_for_boot(&db, marker).unwrap();

            let conn = db.conn.lock().unwrap();
            let next: String = conn
                .query_row(
                    "SELECT next_trigger FROM reminders WHERE id = 'test'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(next, original_next);
            crate::commands::resume_all_reminders(&conn).unwrap();
            let next: String = conn
                .query_row(
                    "SELECT next_trigger FROM reminders WHERE id = 'test'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let remaining = (NaiveDateTime::parse_from_str(&next, "%Y-%m-%dT%H:%M:%S")
                .unwrap()
                .and_utc()
                - Utc::now())
            .num_seconds();
            assert!((298..=300).contains(&remaining), "remaining = {remaining}");
        }
    }

    #[test]
    fn uses_xwayland_when_wayland_cannot_position_custom_windows() {
        assert!(should_use_xwayland_fallback(true, true, false));
    }

    #[test]
    fn respects_an_explicit_gdk_backend() {
        assert!(!should_use_xwayland_fallback(true, true, true));
    }

    #[test]
    fn keeps_native_backend_without_xwayland() {
        assert!(!should_use_xwayland_fallback(true, false, false));
        assert!(!should_use_xwayland_fallback(false, true, false));
    }
}
