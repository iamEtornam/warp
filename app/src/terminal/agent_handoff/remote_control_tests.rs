use super::*;

#[test]
fn running_when_pid_is_alive() {
    let contents = r#"{"pid":16359,"processStartTime":"2026-12-01T10:00:00Z"}"#;
    assert!(daemon_running(contents, |pid| pid == 16359));
}

#[test]
fn off_when_pid_is_dead() {
    let contents = r#"{"pid":16359}"#;
    assert!(!daemon_running(contents, |_| false));
}

#[test]
fn off_when_pid_is_zero() {
    assert!(!daemon_running(r#"{"pid":0}"#, |_| true));
}

#[test]
fn off_when_pid_field_is_missing() {
    assert!(!daemon_running(r#"{"processStartTime":"x"}"#, |_| true));
}

#[test]
fn off_when_pid_is_not_a_number() {
    assert!(!daemon_running(r#"{"pid":"16359"}"#, |_| true));
    assert!(!daemon_running(r#"{"pid":-4}"#, |_| true));
    assert!(!daemon_running(r#"{"pid":99999999999}"#, |_| true));
}

#[test]
fn off_when_file_is_garbage() {
    assert!(!daemon_running("not json", |_| true));
    assert!(!daemon_running("", |_| true));
}

#[cfg(unix)]
#[test]
fn own_process_is_alive() {
    assert!(process_is_alive(std::process::id()));
}
