// Only the bundled vocabulary and typed numbers can reach the log file.
// The webview is not a trusted source of paths, messages or arbitrary labels.
use crate::log_store;
use serde::Deserialize;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicU32, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

static LABELS: LazyLock<Option<Value>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../src/diagnosticEvents.json")).ok());

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Details {
    channel: Option<u16>,
    attempt: Option<u32>,
    trace: Option<u32>,
    elapsed_ms: Option<u32>,
    step: Option<String>,
    reason: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    #[cfg(any(target_os = "macos", windows, test))]
    #[serde(skip)]
    timing: Option<Box<MouseTiming>>,
}

// One fixed histogram per stage. No event contents, raw timestamps or
// per-packet allocations. Quantiles use bucket upper bounds in microseconds.
#[cfg(any(target_os = "macos", windows, test))]
#[derive(Default)]
pub(crate) struct Latency {
    counts: [u64; 32],
    total: u64,
    max_us: u64,
}

#[cfg(any(target_os = "macos", windows, test))]
impl Latency {
    const EDGES: [u64; 31] = [
        100, 250, 500, 1000, 2000, 3000, 4000, 5000, 6000, 7000, 8000, 9000, 10000, 11000, 12000,
        13000, 14000, 15000, 16000, 18000, 20000, 24000, 28000, 32000, 36000, 40000, 48000, 64000,
        80000, 100000, 150000,
    ];

    pub(crate) fn observe(&mut self, elapsed: std::time::Duration) {
        let us = elapsed.as_nanos().div_ceil(1000) as u64;
        self.counts[Self::EDGES.partition_point(|&edge| edge < us)] += 1;
        self.total += 1;
        self.max_us = self.max_us.max(us);
    }

    fn quantile_ms(&self, percent: u64) -> f64 {
        let rank = (self.total * percent).div_ceil(100);
        let mut sum = 0;
        for (&edge, count) in Self::EDGES.iter().zip(self.counts) {
            sum += count;
            if sum >= rank {
                return edge.min(self.max_us).div_ceil(10) as f64 / 100.;
            }
        }
        self.max_us.div_ceil(10) as f64 / 100.
    }
}

#[cfg(any(target_os = "macos", windows, test))]
#[derive(Default)]
pub(crate) struct MouseTiming {
    pub native_gap: Latency,
    pub panel_gap: Latency,
    pub send_queue: Latency,
    pub round_trip: Latency,
    pub receive_queue: Latency,
    pub injection: Latency,
    pub failures: u64,
    pub streaming: bool,
    pub entered_active: Option<bool>,
    pub mouse_tap: Option<bool>,
    pub pinned: Option<bool>,
    pub panel_polls: u64,
    pub foreground: bool,
    pub background: bool,
    pub qos_failures: u64,
    pub permissions: Option<(bool, bool)>,
    pub native: u64,
    pub panel: u64,
    pub warps: u64,
    pub tap_timeouts: u64,
    pub tap_disabled: u64,
    pub deliveries: u64,
    pub slow_delivery: u64,
    pub longest_delivery: std::time::Duration,
    pub intervals: u64,
    pub slow_intervals: u64,
    pub dequeued: u64,
    pub slow_queue: u64,
    pub longest_queue: std::time::Duration,
    pub merged_motion: u64,
    pub requests: u64,
    pub slow_requests: u64,
    pub total: std::time::Duration,
    pub longest: std::time::Duration,
}

#[cfg(any(target_os = "macos", windows, test))]
impl MouseTiming {
    #[cfg(windows)]
    pub(crate) fn received(&self) -> bool {
        self.receive_queue.total > 0
    }

    pub(crate) fn record(self, dir: &Path) {
        let _ = append(
            dir,
            "mouse_timing",
            "stop",
            &Details {
                timing: Some(Box::new(self)),
                ..Default::default()
            },
        );
    }
}

fn label(group: &str, code: &str) -> Option<&'static str> {
    LABELS.as_ref()?.get(group)?.get(code)?.as_str()
}

fn format_entry(event: &str, state: &str, details: &Details) -> Option<String> {
    let name = ["commands", "monitors", "events"]
        .iter()
        .find_map(|group| label(group, event))?;
    let status = label("states", state)?;
    let level = match state {
        "error"
        | "加载超时"
        | "无法读取视频流"
        | "音频解码失败"
        | "视频解码失败"
        | "打开视频失败"
        | "渲染器初始化失败" => "错误",
        "partial" | "retry" | "paused" | "unconfirmed" | "deferred" | "timedOut" | "blocked"
        | "unavailable" => "警告",
        _ => "操作",
    };
    let mut parts = vec![format!("[{level}] {name}")];
    if event == "camera_playback" {
        let channel = details.channel.filter(|n| (1..=256).contains(n))?;
        parts.push(format!("画面 {channel}"));
        if let Some(attempt) = details.attempt.filter(|n| *n > 0) {
            parts.push(format!("第 {attempt} 次重连"));
        }
    }
    if let Some(step) = &details.step {
        let group = if event == "browser_cleanup" {
            "browserCleanup"
        } else {
            "steps"
        };
        parts.push(label(group, step)?.to_owned());
    }
    parts.push(status.to_owned());
    if event == "mouse_timing" {
        #[cfg(not(any(target_os = "macos", windows, test)))]
        return None;
        #[cfg(any(target_os = "macos", windows, test))]
        {
            let s = details.timing.as_ref()?;
            if let Some(active) = s.entered_active {
                parts.push(
                    if active {
                        "进入时本应用在前台"
                    } else {
                        "进入时其他应用在前台"
                    }
                    .into(),
                );
            }
            match (s.foreground, s.background) {
                (true, true) => parts.push("控制时前后台切换".into()),
                (true, false) => parts.push("控制时本应用在前台".into()),
                (false, true) => parts.push("控制时本应用在后台".into()),
                _ => {}
            }
            if let Some((accessibility, monitoring)) = s.permissions {
                let grant = |ok| {
                    if ok {
                        "已授权"
                    } else {
                        "未检测到授权"
                    }
                };
                parts.push(format!(
                    "辅助功能{}，输入监控{}",
                    grant(accessibility),
                    grant(monitoring)
                ));
            }
            if s.qos_failures > 0 {
                parts.push(format!("交互优先级设置失败 {} 次", s.qos_failures));
            }
            if s.receive_queue.total > 0 {
                parts.push(format!(
                    "接收 {} 包，执行 {} 包，执行失败或受阻 {} 包",
                    s.receive_queue.total, s.injection.total, s.failures
                ));
            } else {
                parts.push(format!(
                    "原生位移 {}，面板位移 {}，回中 {}",
                    s.native, s.panel, s.warps
                ));
                if s.streaming {
                    parts.push("有序输入流".into());
                }
            }
            if let Some(active) = s.mouse_tap {
                parts.push(
                    if active {
                        "原生鼠标监听已建立"
                    } else {
                        "原生鼠标监听未建立"
                    }
                    .into(),
                );
            }
            if s.panel > 0 {
                parts.push(format!(
                    "面板事件 {}，位置补采 {}",
                    s.panel.saturating_sub(s.panel_polls),
                    s.panel_polls
                ));
            }
            if let Some(pinned) = s.pinned {
                parts.push(
                    if pinned {
                        "面板光标已固定"
                    } else {
                        "面板光标未固定"
                    }
                    .into(),
                );
            }
            if s.native == 0 && s.panel > 0 {
                parts.push("仅面板采集，请检查 Mac 的辅助功能和输入监控权限".into());
            }
            if s.tap_timeouts > 0 || s.tap_disabled > 0 {
                parts.push(format!(
                    "原生事件监听超时 {} 次，停用 {} 次",
                    s.tap_timeouts, s.tap_disabled
                ));
            }
            if s.deliveries > 0 {
                parts.push(format!(
                    "系统事件投递超过 16 ms {}/{}，最长 {} ms",
                    s.slow_delivery,
                    s.deliveries,
                    s.longest_delivery.as_millis()
                ));
            }
            if s.intervals > 0 {
                parts.push(format!(
                    "连续位移采集间隔超过 16 ms {}/{}",
                    s.slow_intervals, s.intervals
                ));
            }
            if s.dequeued > 0 {
                parts.push(format!(
                    "等待发送超过 16 ms {}/{}，最长 {} ms，合并纯移动 {} 次",
                    s.slow_queue,
                    s.dequeued,
                    s.longest_queue.as_millis(),
                    s.merged_motion
                ));
            }
            for (stage, latency) in [
                ("原生采集间隔", &s.native_gap),
                ("面板采集间隔", &s.panel_gap),
                ("发送排队", &s.send_queue),
                ("确认往返", &s.round_trip),
                ("接收排队", &s.receive_queue),
                ("输入执行", &s.injection),
            ] {
                if latency.total > 0 {
                    parts.push(format!(
                        "{stage} P50/P95/P99 上限 {:.2}/{:.2}/{:.2} ms",
                        latency.quantile_ms(50),
                        latency.quantile_ms(95),
                        latency.quantile_ms(99)
                    ));
                }
            }
            if s.requests > 0 {
                parts.push(format!(
                    "请求往返超过 16 ms {}/{}，平均 {:.1} ms，最长 {} ms",
                    s.slow_requests,
                    s.requests,
                    s.total.as_secs_f64() * 1000.0 / s.requests as f64,
                    s.longest.as_millis()
                ));
            }
        }
    }
    if let Some(code) = &details.reason {
        parts.push(label("reasons", code)?.to_owned());
    }
    if let Some(ms) = details.elapsed_ms {
        parts.push(format!("{ms} ms"));
    }
    if let Some(id) = details.trace {
        parts.push(format!("#{id}"));
    }
    if let (Some(line), Some(column)) = (details.line, details.column) {
        parts.push(format!("JS {line}:{column}"));
    }
    if event == "startup" {
        parts.push(format!(
            "v{} {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH
        ));
        #[cfg(windows)]
        parts.push(crate::windows_admin::launch_description());
    }
    if matches!(event, "startup" | "mouse_timing")
        && let Some(build) = option_env!("GITHUB_RUN_NUMBER").and_then(|n| n.parse::<u64>().ok())
    {
        parts.push(format!("构建 {build}"));
    }
    // event has already been matched against an exact key above.
    Some(format!("{} [{}]", parts.join(" · "), event))
}

// The event channel also carries download URLs and cookies. Only accept
// fixed cleanup codes, never a free-form message or a site name.
pub(crate) fn browser_cleanup(dir: Option<&Path>, step: &str, state: &str) {
    if let Some(dir) = dir {
        let _ = append(
            dir,
            "browser_cleanup",
            state,
            &Details {
                step: Some(step.into()),
                ..Default::default()
            },
        );
    }
}

pub(crate) fn append(
    dir: &Path,
    event: &str,
    state: &str,
    details: &Details,
) -> Result<(), String> {
    let entry = format_entry(event, state, details).ok_or("未知日志字段")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    log_store::append(dir, &format!("{now} {} {entry}", std::env::consts::OS))
        .map_err(|_| "日志写入失败".to_owned())
}

// WorkManager can run before Tauri starts. Coalesce failures within each
// stage so an unreachable cloud cannot fill the log once per file.
#[cfg(any(target_os = "android", test))]
pub(crate) fn worker_failure(root: &Path, op: &str) {
    use std::{collections::HashMap, sync::Mutex};
    static LAST: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);
    if !matches!(
        op,
        "refresh" | "list" | "upload" | "renew" | "plan" | "mirror"
    ) {
        return;
    }
    if let Ok(mut last) = LAST.lock() {
        if last.get(op).is_some_and(|t| t.elapsed().as_secs() < 60) {
            return;
        }
        last.insert(op.to_owned(), Instant::now());
    }
    let _ = append(
        &root.join("logs"),
        "album_worker",
        "error",
        &Details {
            step: Some(op.into()),
            ..Default::default()
        },
    );
}

// A browser download outlives its invoking page. Track the actual transfer and
// system save even when the user never reopens the downloads panel.
#[derive(Clone)]
pub(crate) struct DownloadTrace {
    dir: Option<PathBuf>,
    id: u32,
    start: Instant,
}

impl DownloadTrace {
    pub(crate) fn new(dir: Option<PathBuf>) -> Self {
        static NEXT: LazyLock<AtomicU32> = LazyLock::new(|| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            AtomicU32::new((now.as_millis() as u32) | (1 << 31))
        });
        Self {
            dir,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            start: Instant::now(),
        }
    }

    pub(crate) fn log(&self, state: &str, step: &str, reason: Option<&str>) {
        if let Some(dir) = &self.dir {
            let _ = append(
                dir,
                "browser_download",
                state,
                &Details {
                    step: Some(step.to_owned()),
                    reason: reason.map(str::to_owned),
                    trace: Some(self.id),
                    elapsed_ms: Some(self.start.elapsed().as_millis().min(u32::MAX.into()) as u32),
                    ..Default::default()
                },
            );
        }
    }

    pub(crate) fn failed(&self, saving: bool, error: &str) {
        let (step, reason) = if error.contains("校验") || error.contains("ZIP") {
            ("verify", "verify")
        } else if saving
            || ["目录", "写入", "临时文件", "保存下载", "重置下载"]
                .iter()
                .any(|s| error.contains(s))
        {
            ("save", "storage")
        } else if error.contains("超时") {
            ("transfer", "timeout")
        } else if error.contains("频率") {
            ("transfer", "rate")
        } else if error.contains("找不到") {
            ("transfer", "missing")
        } else if error.contains("登录") || error.contains("权限") || error.contains("过期") {
            ("transfer", "auth")
        } else if error.contains("网络") || error.contains("连接") || error.contains("中断") {
            ("transfer", "network")
        } else {
            ("transfer", "unknown")
        };
        self.log("error", step, Some(reason));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_reports_only_local_queue_and_injection_histograms() {
        let mut stats = MouseTiming::default();
        for i in 1..=100 {
            stats
                .receive_queue
                .observe(std::time::Duration::from_millis(i));
            stats
                .injection
                .observe(std::time::Duration::from_micros(120));
        }
        stats.failures = 2;
        let line = format_entry(
            "mouse_timing",
            "stop",
            &Details {
                timing: Some(Box::new(stats)),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(line.contains("接收 100 包，执行 100 包，执行失败或受阻 2 包"));
        assert!(line.contains("接收排队 P50/P95/P99 上限 64.00/100.00/100.00 ms"));
        assert!(line.contains("输入执行 P50/P95/P99 上限 0.12/0.12/0.12 ms"));
        assert!(!line.contains("原生位移"));
    }

    #[test]
    fn only_native_session_totals_can_reach_the_mouse_timing_log() {
        assert!(serde_json::from_str::<Details>(r#"{"timing":{"native":42}}"#).is_err());
        assert!(format_entry("mouse_timing", "stop", &Details::default()).is_none());
        let dir = std::env::temp_dir().join(format!("ab-log-motion-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        MouseTiming {
            background: true,
            permissions: Some((true, false)),
            qos_failures: 1,
            native: 42,
            panel: 1,
            tap_timeouts: 2,
            tap_disabled: 1,
            deliveries: 42,
            slow_delivery: 1,
            longest_delivery: std::time::Duration::from_millis(123),
            intervals: 40,
            slow_intervals: 2,
            dequeued: 3,
            slow_queue: 2,
            longest_queue: std::time::Duration::from_millis(38),
            merged_motion: 6,
            requests: 3,
            slow_requests: 1,
            total: std::time::Duration::from_millis(39),
            longest: std::time::Duration::from_millis(24),
            ..Default::default()
        }
        .record(&dir);
        let lines = log_store::page(&dir, 0).unwrap().0;
        assert_eq!(lines.lines().count(), 1);
        assert!(lines.contains("原生位移 42，面板位移 1"));
        assert!(
            lines.contains("后台 · 辅助功能已授权，输入监控未检测到授权 · 交互优先级设置失败 1 次")
        );
        assert!(lines.contains("原生事件监听超时 2 次，停用 1 次"));
        assert!(lines.contains("系统事件投递超过 16 ms 1/42，最长 123 ms"));
        assert!(lines.contains("采集间隔超过 16 ms 2/40"));
        assert!(lines.contains("等待发送超过 16 ms 2/3，最长 38 ms，合并纯移动 6 次"));
        assert!(lines.contains("请求往返超过 16 ms 1/3，平均 13.0 ms，最长 24 ms"));
        let startup = format_entry("startup", "ok", &Details::default()).unwrap();
        if let Some((_, build)) = startup.split_once("构建 ") {
            let number = build.split_whitespace().next().unwrap();
            assert!(lines.contains(&format!("构建 {number} [mouse_timing]")));
        } else {
            assert!(lines.contains("最长 24 ms [mouse_timing]"));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn panel_log_distinguishes_entry_focus_from_control_and_mouse_tap_status() {
        let details = Details {
            timing: Some(Box::new(MouseTiming {
                entered_active: Some(false),
                foreground: true,
                panel: 145,
                panel_polls: 2,
                mouse_tap: Some(false),
                pinned: Some(true),
                ..Default::default()
            })),
            ..Default::default()
        };
        let line = format_entry("mouse_timing", "stop", &details).unwrap();
        assert!(line.contains("进入时其他应用在前台 · 控制时本应用在前台"));
        assert!(line.contains("原生鼠标监听未建立"));
        assert!(line.contains("面板事件 143，位置补采 2"));
        assert!(line.contains("面板光标已固定"));
    }

    #[test]
    fn only_panel_motion_without_native_samples_suggests_checking_permissions() {
        for (native, panel, hint) in [(0, 0, false), (1, 0, false), (0, 1, true), (1, 1, false)] {
            let details = Details {
                timing: Some(Box::new(MouseTiming {
                    native,
                    panel,
                    ..Default::default()
                })),
                ..Default::default()
            };
            let line = format_entry("mouse_timing", "stop", &details).unwrap();
            assert_eq!(line.contains("辅助功能和输入监控权限"), hint);
            assert!(!line.contains("16 ms"));
        }
    }

    #[test]
    fn cleanup_distinguishes_requests_from_verified_results_and_rejects_raw_input() {
        let root = std::env::temp_dir().join(format!("ab-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (step, state) in [
            ("desktop", "requested"),
            ("cookies", "verified"),
            ("indexedDB", "blocked"),
            ("https://private/", "ok"),
            ("cookies", "private"),
            ("open", "ok"),
        ] {
            browser_cleanup(Some(&root), step, state);
        }
        let lines = log_store::page(&root, 0).unwrap().0;
        assert_eq!(lines.lines().count(), 3);
        assert!(lines.contains("已提交清理请求"));
        assert!(lines.contains("Cookie（含 HttpOnly） · 复查未发现残留"));
        assert!(lines.contains("[警告] 浏览器退出清理 · 当前网页 IndexedDB · 数据库被占用"));
        assert!(!lines.contains("private"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn worker_records_only_known_stages_once_per_minute() {
        let root = std::env::temp_dir().join(format!("ab-log-worker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for op in ["upload", "upload", "private", "refresh"] {
            worker_failure(&root, op);
        }
        let lines = log_store::page(&root.join("logs"), 0).unwrap().0;
        assert_eq!(lines.lines().count(), 2);
        assert!(lines.contains("上传文件 · 失败"));
        assert!(lines.contains("刷新令牌 · 失败"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn camera_logs_identify_a_channel_without_retaining_endpoints() {
        let mut details = Details {
            channel: Some(2),
            attempt: Some(3),
            step: Some("cameraLive".into()),
            reason: Some("rtspRead".into()),
            elapsed_ms: Some(5010),
            ..Default::default()
        };
        assert_eq!(
            format_entry("camera_playback", "retry", &details).unwrap(),
            "[警告] 摄像头播放 · 画面 2 · 第 3 次重连 · 持续播放 · 等待重试 · RTSP 传输异常 · 5010 ms [camera_playback]"
        );
        details.channel = Some(257);
        assert!(format_entry("camera_playback", "ok", &details).is_none());
        assert!(serde_json::from_str::<Details>(r#"{"channel":"rtsp://camera"}"#).is_err());
    }

    #[test]
    fn rejects_free_text_and_forged_context() {
        let secret = "https://private/\nforged";
        for (event, state, step, reason) in [
            (secret, "ok", "edge", "focus"),
            ("cross_screen", secret, "edge", "focus"),
            ("cross_screen", "ok", secret, "focus"),
            ("cross_screen", "ok", "edge", secret),
        ] {
            let details = Details {
                step: Some(step.into()),
                reason: Some(reason.into()),
                ..Default::default()
            };
            assert!(format_entry(event, state, &details).is_none());
        }
        assert!(serde_json::from_str::<Details>(r#"{"message":"private"}"#).is_err());
        assert!(serde_json::from_str::<Details>(r#"{"trace":"private"}"#).is_err());
    }

    #[test]
    fn formats_timed_steps_and_background_failures_without_input_data() {
        let details = serde_json::from_str(
            r#"{"trace":4,"elapsedMs":51,"step":"handshake","reason":"timeout"}"#,
        )
        .unwrap();
        assert_eq!(
            format_entry("cross_screen", "error", &details).unwrap(),
            "[错误] 鼠标跨屏 · 对端握手 · 失败 · 超时 · 51 ms · #4 [cross_screen]"
        );
        assert!(
            format_entry("startup", "ok", &Details::default())
                .unwrap()
                .contains(env!("CARGO_PKG_VERSION"))
        );
        let dir = std::env::temp_dir().join(format!("ab-log-download-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let trace = DownloadTrace::new(Some(dir.clone()));
        trace.log("start", "transfer", None);
        trace.failed(false, "网络超时 https://private");
        trace.failed(true, "下载目录 /private");
        trace.failed(false, "ZIP 校验失败 /private");
        let lines = log_store::page(&dir, 0).unwrap().0;
        assert_eq!(lines.matches(&format!("#{} ", trace.id)).count(), 4);
        assert!(lines.contains("传输 · 失败 · 超时"));
        assert!(lines.contains("保存 · 失败 · 读写文件失败"));
        assert!(lines.contains("校验 · 失败 · 完整性或签名校验失败"));
        assert!(!lines.contains("private"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
