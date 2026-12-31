//! WHAT: Pure unit tests for cross-OS media player command planning (`vlc`, `mpv`, `iina`, default).
//! WHY:  Ensures zero shell interpolation and proper media-only header flags on live streams.
//! FLOW: `PlayerKind` + target + optional media headers -> `PlayerPlan` assertions.

use app_domain::player::{build_player_plan, PlayerKind};

#[test]
fn vlc_passes_media_headers_for_http_url_only() {
    let live = build_player_plan(
        PlayerKind::Vlc,
        "https://cdn.example.test/stream.m3u8?a=1&b=2",
        Some("CustomMediaUA/2.0"),
        Some("https://ref.example.test/"),
        "windows",
    );
    assert_eq!(live.program, "vlc");
    assert!(live
        .args
        .contains(&"--http-user-agent=CustomMediaUA/2.0".to_owned()));
    assert!(live
        .args
        .contains(&"--http-referrer=https://ref.example.test/".to_owned()));
    assert_eq!(
        live.args.last().map(String::as_str),
        Some("https://cdn.example.test/stream.m3u8?a=1&b=2")
    );

    let local = build_player_plan(
        PlayerKind::Vlc,
        r"D:\Movies\Sample.mp4",
        Some("CustomMediaUA/2.0"),
        Some("https://ref.example.test/"),
        "windows",
    );
    assert_eq!(local.args, vec![r"D:\Movies\Sample.mp4".to_owned()]);
}

#[test]
fn mpv_and_iina_and_system_default_build_safe_argv_plans() {
    let mpv = build_player_plan(
        PlayerKind::Mpv,
        "http://cdn.example.test/movie.mp4",
        Some("UA/1"),
        Some("http://ref.example.test"),
        "linux",
    );
    assert_eq!(mpv.program, "mpv");
    assert!(mpv.args.contains(&"--user-agent=UA/1".to_owned()));
    assert!(mpv
        .args
        .contains(&"--referrer=http://ref.example.test".to_owned()));

    let iina = build_player_plan(
        PlayerKind::Iina,
        "https://cdn.example.test/v.mp4",
        None,
        None,
        "macos",
    );
    assert_eq!(iina.program, "open");
    assert_eq!(
        iina.args,
        vec!["-a", "IINA", "https://cdn.example.test/v.mp4"]
    );

    let win_def = build_player_plan(
        PlayerKind::SystemDefault,
        "https://cdn.example.test/v.mp4?a=1&b=2",
        None,
        None,
        "windows",
    );
    assert_eq!(win_def.program, "explorer.exe");
    assert_eq!(win_def.args, vec!["https://cdn.example.test/v.mp4?a=1&b=2"]);
    assert!(!win_def.program.eq_ignore_ascii_case("cmd"));

    let mac_def = build_player_plan(PlayerKind::SystemDefault, "/tmp/v.mp4", None, None, "macos");
    assert_eq!(mac_def.program, "open");
    assert_eq!(mac_def.args, vec!["/tmp/v.mp4"]);

    let lin_def = build_player_plan(PlayerKind::SystemDefault, "/tmp/v.mp4", None, None, "linux");
    assert_eq!(lin_def.program, "xdg-open");
    assert_eq!(lin_def.args, vec!["/tmp/v.mp4"]);
}

#[test]
fn rejects_non_http_and_unsafe_control_targets() {
    assert!(app_domain::player::validate_play_target("javascript:alert(1)").is_err());
    assert!(app_domain::player::validate_play_target("file:///etc/passwd").is_err());
    assert!(app_domain::player::validate_play_target("https://ok.example.test/v.mp4").is_ok());
    assert!(app_domain::player::validate_play_target(r"D:\Movies\Film.mp4").is_ok());
    assert!(app_domain::player::validate_play_target("/Users/demo/Film.mkv").is_ok());
}

#[test]
fn players_attach_external_subtitle_flags_safely() {
    use app_domain::player::build_player_plan_with_subs;

    let s1 = std::env::temp_dir().join("eng.srt");
    let s2 = std::env::temp_dir().join("hin.vtt");

    let vlc_one = build_player_plan_with_subs(
        PlayerKind::Vlc,
        "https://cdn.example.test/stream.m3u8",
        None,
        None,
        std::slice::from_ref(&s1),
        "windows",
    );
    assert!(vlc_one
        .args
        .contains(&format!("--sub-file={}", s1.display())));
    assert!(!vlc_one.args.iter().any(|a| a.starts_with("--input-slave=")));

    let vlc_two = build_player_plan_with_subs(
        PlayerKind::Vlc,
        "https://cdn.example.test/stream.m3u8",
        None,
        None,
        &[s1.clone(), s2.clone()],
        "windows",
    );
    assert!(vlc_two
        .args
        .contains(&format!("--sub-file={}", s1.display())));
    assert!(vlc_two.args.iter().any(|a| a.starts_with("--input-slave=")));

    let mpv = build_player_plan_with_subs(
        PlayerKind::Mpv,
        "https://cdn.example.test/stream.m3u8",
        None,
        None,
        &[s1.clone(), s2.clone()],
        "linux",
    );
    assert_eq!(
        mpv.args
            .iter()
            .filter(|a| a.starts_with("--sub-file="))
            .count(),
        2
    );

    let iina = build_player_plan_with_subs(
        PlayerKind::Iina,
        "https://cdn.example.test/stream.m3u8",
        None,
        None,
        &[s1.clone(), s2.clone()],
        "macos",
    );
    assert!(iina.args.iter().any(|a| a == "--args"));
    assert!(iina.args.iter().any(|a| a.starts_with("--mpv-sub-files=")));

    let def = build_player_plan_with_subs(
        PlayerKind::SystemDefault,
        "https://cdn.example.test/stream.m3u8",
        None,
        None,
        &[s1],
        "windows",
    );
    assert_eq!(def.args, vec!["https://cdn.example.test/stream.m3u8"]);
}
