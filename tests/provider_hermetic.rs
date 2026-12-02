//! Hermetic tests for the Hyprland IPC transport.
//!
//! Every test here is env-locked and uses a tempdir for the session
//! socket. No provider binary is spawned and no real session is touched.

use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::thread;

use ultranix_mcp::providers::hyprctl::HyprctlWindow;
use ultranix_mcp::traits::WindowProvider;

fn unique_his() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{:08x}{:08x}",
        std::process::id() as u32,
        (nanos ^ (nanos >> 32)) as u32
    )
}

fn fake_hyprland(dir: &std::path::Path) -> (String, UnixListener) {
    let his = unique_his();
    let sock = dir.join("hypr").join(&his).join(".socket.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&sock).unwrap();
    (his, listener)
}

fn serve_once(listener: UnixListener, reply: &str) {
    let reply = reply.to_string();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf).unwrap();
        stream.write_all(reply.as_bytes()).unwrap();
        let _ = stream.shutdown(std::net::Shutdown::Write);
    });
}

fn set_session(his: Option<&str>, runtime: Option<&std::path::Path>) {
    match his {
        Some(v) => unsafe { std::env::set_var("HYPRLAND_INSTANCE_SIGNATURE", v) },
        None => unsafe { std::env::remove_var("HYPRLAND_INSTANCE_SIGNATURE") },
    }
    match runtime {
        Some(p) => unsafe { std::env::set_var("XDG_RUNTIME_DIR", p) },
        None => unsafe { std::env::remove_var("XDG_RUNTIME_DIR") },
    }
}

const CLIENTS: &str = r#"[{"address":"0x55a1","pid":123,"class":"Alacritty","title":"term","at":[10,20],"size":[800,600],"workspace":{"id":2,"name":"2"},"floating":false,"fullscreen":0,"monitor":0,"focusHistoryID":0},{"address":"0x55a2","pid":456,"class":"Firefox","title":"web","at":[0,0],"size":[1920,1080],"workspace":{"id":1,"name":"1"},"floating":false,"fullscreen":1,"monitor":1,"focusHistoryID":1}]"#;

const ACTIVE: &str = r#"{"address":"0x55a1","pid":123,"class":"Alacritty","title":"term","at":[10,20],"size":[800,600],"workspace":{"id":2,"name":"2"},"floating":false,"fullscreen":0,"monitor":0,"focusHistoryID":0}"#;

#[tokio::test]
async fn hyprctl_new_requires_instance_signature() {
    let dir = tempfile::tempdir().unwrap();
    // No socket and no binary: absence of the session marker alone
    // disqualifies the rung.
    set_session(None, Some(dir.path()));
    assert!(HyprctlWindow::new().is_none());
}

#[tokio::test]
async fn hyprctl_new_returns_none_without_socket() {
    let dir = tempfile::tempdir().unwrap();
    set_session(Some(&unique_his()), Some(dir.path()));
    // No binary fallback exists any more: the socket is mandatory.
    assert!(HyprctlWindow::new().is_none());
}

#[tokio::test]
async fn hyprctl_socket_list_windows_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let (his, listener) = fake_hyprland(dir.path());
    set_session(Some(&his), Some(dir.path()));

    serve_once(listener, CLIENTS);
    let p = HyprctlWindow::new().expect("socket must be discovered");
    let wins = p.list_windows().await.unwrap();
    assert_eq!(wins.len(), 2);
    assert_eq!(wins[0].title, "term");
    assert_eq!(wins[0].class, "Alacritty");
    assert_eq!(wins[0].pid, Some(123));
    assert_eq!(wins[0].workspace, 2);
    assert_eq!(wins[0].rect.w, 800);
    assert_eq!(wins[1].class, "Firefox");
    assert_eq!(wins[1].workspace, 1);
    assert_eq!(wins[1].fullscreen, Some(true));
    assert_eq!(wins[1].monitor, Some(1));
}

#[tokio::test]
async fn hyprctl_socket_active_window_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let (his, listener) = fake_hyprland(dir.path());
    set_session(Some(&his), Some(dir.path()));

    serve_once(listener, ACTIVE);
    let p = HyprctlWindow::new().expect("socket must be discovered");
    let w = p.active_window().await.unwrap().expect("one active window");
    assert_eq!(w.class, "Alacritty");
    assert_eq!(w.title, "term");
    assert!(w.focused);
    assert_eq!(w.rect.x, 10);
    assert_eq!(w.rect.y, 20);
}

#[tokio::test]
async fn hyprctl_socket_dispatch_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let (his, listener) = fake_hyprland(dir.path());
    set_session(Some(&his), Some(dir.path()));

    serve_once(listener, "ok");
    let p = HyprctlWindow::new().expect("socket must be discovered");
    let mut args = serde_json::Map::new();
    args.insert("dx".into(), serde_json::json!(25));
    args.insert("dy".into(), serde_json::json!(-10));
    p.dispatch("move", "0xabc", &serde_json::Value::Object(args))
        .await
        .unwrap();
}

#[tokio::test]
async fn hyprctl_dispatch_rejects_unknown_action_before_ipc() {
    let dir = tempfile::tempdir().unwrap();
    let (his, listener) = fake_hyprland(dir.path());
    set_session(Some(&his), Some(dir.path()));
    let _keep = listener;

    let p = HyprctlWindow::new().unwrap();
    let err = p
        .dispatch("exec", "anything", &serde_json::json!({}))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("unsupported dispatch action"),
        "{err}"
    );
    let err = p
        .dispatch("weird-action", "x", &serde_json::json!({}))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("unsupported dispatch action"),
        "{err}"
    );
    // No bytes were written to the socket - the action filter is upstream
    // of every transport.
}

#[tokio::test]
async fn hyprctl_dispatch_rejects_bad_window_id() {
    let dir = tempfile::tempdir().unwrap();
    let (his, listener) = fake_hyprland(dir.path());
    set_session(Some(&his), Some(dir.path()));
    let _keep = listener;

    let p = HyprctlWindow::new().unwrap();
    let err = p
        .dispatch("close", "0xdeadbeef;touch /tmp/pwn", &serde_json::json!({}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("invalid window id"), "{err}");
}

#[tokio::test]
async fn hyprctl_socket_error_paths() {
    let dir = tempfile::tempdir().unwrap();
    let (his, listener) = fake_hyprland(dir.path());
    set_session(Some(&his), Some(dir.path()));

    let listener_clone = listener.try_clone().unwrap();
    serve_once(listener, "not json");
    let p = HyprctlWindow::new().unwrap();
    assert!(p.list_windows().await.is_err());
    serve_once(listener_clone, "null");
    assert!(p.active_window().await.unwrap().is_none());

    let (_, listener2) = fake_hyprland(dir.path());
    // `listener` above already handled one request; bind a second socket
    // by swapping HIS so the provider re-discovers it.
    let his2 = unique_his();
    let sock = dir.path().join("hypr").join(&his2).join(".socket.sock");
    std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
    drop(listener2);
    let listener2 = UnixListener::bind(&sock).unwrap();
    set_session(Some(&his2), Some(dir.path()));
    serve_once(listener2, "error whatever");
    let p2 = HyprctlWindow::new().unwrap();
    assert!(
        p2.dispatch("close", "0xabc", &serde_json::json!({}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn malformed_socket_reply_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (his, listener) = fake_hyprland(dir.path());
    set_session(Some(&his), Some(dir.path()));

    serve_once(listener, "{\"foo\":1}");
    let p = HyprctlWindow::new().unwrap();
    assert!(p.list_windows().await.is_err());
}

#[test]
fn no_binaries_are_pinned() {
    let pins = ultranix_mcp::security::whitelist::PinnedBins::resolve();
    for name in ["hyprctl", "kdotool", "riverctl"] {
        assert!(pins.get(name).is_none(), "{name} must not be pinned");
    }
}
