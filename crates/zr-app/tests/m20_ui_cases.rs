//! M20→M22 P1 冷启动光标残影——caret/带区取证入闸与 M22 兜底自证。
//!
//! 亲测链：v1（同 handle 重申）二红、v2（focus 后双趟+强擦）三红；earlier-round
//! 补充指纹「**残影随光标移动**」⇒ 定性再修正=活体第二画源（每帧重画），
//! 陈旧像素/陈旧度量两大前提同时作废（PM seq 136：攻击面③作废、v3 修链
//! 退役）。**定住常亮**经用户记事本对照=同样闪约 6 次后定住 ⇒ 结案为
//! Windows 11 blink-after-pause OS 行为；**记事本无残影**（PM seq 137）
//! ⇒ 残影=我方独有缺陷。**earlier-round裁决（PM seq 141）**：B 组（摘除输入法
//! 的诊断实例）残影仍在 ⇒ **①′ 证伪**，诊断钩子按其自身契约整体退役
//! （本文件同时移除诊断实例，生产日志 WARN 行零命中入闸）；用户实测残影
//! =竖向 **2px@150% 缩放**，与 ②′ 源码命中完全对号（client=font_px+8=35
//! < caret 带高 37 ⇒ 2px 尾巴悬出子窗客户区、我方无任何重绘路径触达）
//! ⇒ **②′ 坐实，转 M22 正式修复**：带区高度兜底 max(现值, 活体 caret 带高)。
//! 本闸自证：原生 caret 绑定与带高首召/二召**零分歧**断言；
//! `WM_APP_PROBE_BAND` 的 tail 从「只报数」**升级为硬断言=0**（首召/二召
//! 都测，兜底生效的机器侧半边）；IME 位组保留 bit0=1 绑定断言、bit2
//! （上下文挂接）降为信息位（输入法环境差异不断言）——观感终判=用户第 20
//! 轮冷启动首召残影**肉眼零发现**（中文输入法输入/候选窗位置为顺手位）。
//!
//! GATED：会真实召唤弹窗（零桌面接触纪律 ⇒ 只在 PM 声明的静默窗口里
//! `cargo test --release -p zr-app --test m20_ui_cases -- --ignored
//! --test-threads=1` 运行）。隔离：唯一 namespace + 临时 APPDATA + 独占
//! 热键段（F17）；不触碰用户实例、`Alt+E`、`%APPDATA%`。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    WM_KEYDOWN, WM_KEYUP,
};
use windows::core::PCWSTR;
use zr_win::single_instance::{
    INSTANCE_NS_ENV, WM_APP_IDENTIFY, WM_APP_IDENTIFY_REPLY, WM_APP_SHOW,
};
use zr_win::window::{
    WINDOW_CLASS_NAME, WM_APP_PROBE_BAND, WM_APP_PROBE_CARET, WM_APP_PROBE_IME,
    WM_APP_PROBE_VISIBLE,
};

struct ChildGuard {
    child: Child,
    exited: bool,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self {
            child,
            exited: false,
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("zerolaunch-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp root");
    dir
}

fn unique_namespace(root: &Path, suffix: &str) -> String {
    let base = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ns");
    format!("test-{base}-{suffix}")
}

/// M20/P1 needs the EXACT cold-start path: `show_on_startup = true` makes the
/// first summon the automatic post-creation one (posted WM_HOTKEY), which is
/// where the user saw the ghost — not a manual later toggle.
fn write_startup_config(appdata: &Path, hotkey: &str) {
    let dir = appdata.join("ZeroLaunch");
    std::fs::create_dir_all(&dir).expect("create appdata/ZeroLaunch");
    std::fs::write(
        dir.join("config.toml"),
        format!("[general]\nshow_on_startup = true\n\n[hotkey]\nbinding = \"{hotkey}\"\n"),
    )
    .expect("write config");
}

fn spawn_bare(exe: &str, appdata: &Path, namespace: &str) -> ChildGuard {
    let mut cmd = Command::new(exe);
    cmd.env("APPDATA", appdata)
        .env(INSTANCE_NS_ENV, namespace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .arg("--debug");
    ChildGuard::new(cmd.spawn().expect("spawn instance"))
}

fn identified_window(pid: u32) -> Option<HWND> {
    let mut after: Option<HWND> = None;
    for _ in 0..128 {
        let hwnd = match unsafe { FindWindowExW(None, after, WINDOW_CLASS_NAME, PCWSTR::null()) } {
            Ok(hwnd) if !hwnd.0.is_null() => hwnd,
            _ => break,
        };
        let mut window_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
        }
        if window_pid == pid {
            let mut reply: usize = 0;
            let ok = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    WM_APP_IDENTIFY,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    100,
                    Some(&mut reply),
                )
            };
            if ok.0 != 0 && reply == WM_APP_IDENTIFY_REPLY {
                return Some(hwnd);
            }
        }
        after = Some(hwnd);
    }
    None
}

fn wait_until<T>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn send_probe(hwnd: HWND, msg: u32) -> usize {
    let mut reply: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut reply),
        )
    };
    assert!(ok.0 != 0, "probe {msg} timed out");
    reply
}

fn wait_visible(hwnd: HWND, timeout: Duration, what: &str) {
    assert!(
        wait_until(timeout, || (send_probe(hwnd, WM_APP_PROBE_VISIBLE) == 1)
            .then_some(()))
        .is_some(),
        "popup never became visible ({what})"
    );
}

fn hide_and_wait(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(
            Some(hwnd),
            WM_KEYDOWN,
            WPARAM(VK_ESCAPE.0 as usize),
            LPARAM(0),
        );
        let _ = PostMessageW(
            Some(hwnd),
            WM_KEYUP,
            WPARAM(VK_ESCAPE.0 as usize),
            LPARAM(0),
        );
    }
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if send_probe(hwnd, WM_APP_PROBE_VISIBLE) == 0 {
            break;
        }
        assert!(Instant::now() < until, "popup never hid after Escape");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn post_show(hwnd: HWND) {
    unsafe {
        PostMessageW(Some(hwnd), WM_APP_SHOW, WPARAM(0), LPARAM(0)).expect("post WM_APP_SHOW");
    }
}

fn quit_instance(exe: &str, appdata: &Path, namespace: &str) {
    let status: ExitStatus = Command::new(exe)
        .args(["--quit"])
        .env("APPDATA", appdata)
        .env(INSTANCE_NS_ENV, namespace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run --quit");
    assert!(status.success(), "--quit must exit 0: {status:?}");
}

fn read_log(appdata: &Path) -> String {
    let log = appdata
        .join("ZeroLaunch")
        .join("logs")
        .join("zerolaunch.log");
    std::fs::read_to_string(&log).unwrap_or_default()
}

/// caret 探针返回 (caret_h, font_px)；caret 未绑定/非本 EDIT 时 caret_h=0（诚实零）。
fn probe_caret(hwnd: HWND) -> (usize, usize) {
    let reply = send_probe(hwnd, WM_APP_PROBE_CARET);
    (reply & 0xFFFF, reply >> 16)
}

/// ①′ IME 取证探针：bit0=原生 caret 绑定本 EDIT、bit1=flags&0x2（winuser 非公开
/// blink-control 别名；自有 GUI 线程不走 move/size 循环，公共表的 INMOVESIZE 义位在此不可达）、
/// bit2=ImmGetContext 命中（IME 上下文挂接中）。
fn probe_ime(hwnd: HWND) -> usize {
    send_probe(hwnd, WM_APP_PROBE_IME)
}

/// ②′ 带区探针：返回 (EDIT 活体客户高, 绑定态 caret 带高)。**M22 转正**：
/// 带区兜底后 tail（后者超出前者）必须=0——首召/二召都硬断言；earlier-round
/// 用户实测竖向 2px@150% 即兜底前的 tail 值，此断言是该缺陷的回归哨兵。
fn probe_band(hwnd: HWND) -> (usize, usize) {
    let reply = send_probe(hwnd, WM_APP_PROBE_BAND);
    (reply & 0xFFFF, reply >> 16)
}

#[test]
#[ignore = "windowed suite: run only in a PM-declared silent window (--ignored)"]
fn m20p1_cold_first_summon_caret_metrics_self_proof() {
    let exe = env!("CARGO_BIN_EXE_zerolaunch");
    let root = temp_root("m20p1");
    let data = root.join("appdata");
    std::fs::create_dir_all(&data).expect("temp appdata");
    write_startup_config(&data, "ctrl+alt+shift+F17");
    let ns = unique_namespace(&root, "p1");

    let inst = spawn_bare(exe, &data, &ns);
    let pid = inst.child.id();
    let hwnd = wait_until(Duration::from_secs(10), || identified_window(pid))
        .expect("window must register");
    // ① 首召 = show_on_startup 自动召唤（与用户现场同路径），等可见。
    wait_visible(hwnd, Duration::from_secs(12), "first (auto) summon");
    // ② caret 绑定等待（blink 与 focus 落地需要一拍）。
    let (caret_h, font_px) = wait_until(Duration::from_secs(6), || {
        let (h, f) = probe_caret(hwnd);
        (h > 0).then_some((h, f))
    })
    .expect("caret must bind to the EDIT (0 = unbound, honest failure)");
    let ime1 = probe_ime(hwnd);
    let (band_client1, band_caret1) = probe_band(hwnd);
    println!("M20P1PROBE first caret_h={caret_h} font_px={font_px} ime_bits={ime1}");
    println!(
        "M20P1PROBE band first client_h={band_client1} caret_h={band_caret1} tail={}",
        band_caret1.saturating_sub(band_client1)
    );
    assert_eq!(
        band_caret1, caret_h,
        "band probe caret height must agree with the caret probe (same source)"
    );
    assert!(band_client1 > 0, "EDIT must have a live client box");
    // ③ M22 转正断言：尾巴必须收进客户区（灭相位擦除矩形自然覆盖）。
    assert!(
        band_caret1 <= band_client1,
        "M22 band fallback: FIRST summon tail must be 0 (client={band_client1} < caret={band_caret1})"
    );
    assert_eq!(
        ime1 & 1,
        1,
        "probe agreement: native caret bound (both probes)"
    );
    // ④ em 绝对比对作废（caret=tmHeight+外行距>em 属设计，首跑实录 37 vs 27）；
    // 保留 sanity 区间。
    assert!(
        (font_px..font_px * 2).contains(&caret_h),
        "P1: caret band out of sane range vs font (caret_h={caret_h} font_px={font_px})"
    );

    // ⑤ Esc 隐藏 → 二次召唤（用户 F3 锚：再召闪炼期无残影）：
    // **原生带高二召一致 = 陈旧度量假设退场**（分歧即红）。
    hide_and_wait(hwnd);
    post_show(hwnd);
    wait_visible(hwnd, Duration::from_secs(10), "second summon");
    let (caret_h2, font_px2) = probe_caret(hwnd);
    let ime2 = probe_ime(hwnd);
    let (band_client2, band_caret2) = probe_band(hwnd);
    println!(
        "M20P1PROBE second caret_h={caret_h2} font_px={font_px2} ime_bits={ime2} \
         band client_h={band_client2} caret_h={band_caret2} tail={}",
        band_caret2.saturating_sub(band_client2)
    );
    assert!(caret_h2 > 0, "second summon must bind the caret too");
    assert!(
        band_caret2 <= band_client2,
        "M22 band fallback: RE-SUMMON tail must be 0 (client={band_client2} < caret={band_caret2})"
    );
    assert_eq!(
        font_px2, font_px,
        "font metrics must not drift between summons"
    );
    assert!(
        caret_h.abs_diff(caret_h2) <= 2,
        "P1 stale-metrics fingerprint: FIRST summon caret band {caret_h}px diverges from the clean re-summon band {caret_h2}px"
    );
    let log = read_log(&data);
    // stage-III：v2/v3 修链已整体退役——生产日志必须零命中旧两行（残留=没退净）。
    assert_eq!(
        log.matches("first-show caret").count(),
        0,
        "retired chain still logging"
    );
    // M22：①′ 诊断钩子已按契约移除——WARN 行零命中（残留=没退净）。
    assert_eq!(
        log.matches("diagnostic: IME detached").count(),
        0,
        "retired ①′ diagnostic hook still logging"
    );
    quit_instance(exe, &data, &ns);
    let _ = std::fs::remove_dir_all(&root);
}
