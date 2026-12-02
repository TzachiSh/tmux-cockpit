//! `Theme::load` reads the plugin's palette roles, and the light set when the
//! server's `theme` option says `light` or, under `detect`, when the client
//! reports a light theme (#240), through a fake tmux.
mod fake;

use cockpit_tui::theme::Theme;
use ratatui::style::Color;

/// `Theme::load` through a fake tmux that prints `options` and then runs `then` in sh,
/// and what the load wrote to the log (`COCKPIT_LOG`).
fn run(options: &str, then: &str) -> (Theme, String) {
    let held = fake::env_lock();
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-theme-{}", std::process::id())));
    let out = dir.join("options");
    std::fs::write(&out, options).unwrap();
    let bin = dir.join("tmux");
    fake::write_exec(&bin, &format!("#!/bin/sh\ncat '{}'\n{then}", out.display()));
    let log = dir.join("log");
    // SAFETY: every test here takes fake's environment lock first, so no other thread reads these.
    unsafe {
        fake::remove_var(&held, "NO_COLOR");
        fake::set_var(&held, "COCKPIT_TMUX", &bin);
        fake::set_var(&held, "COCKPIT_LOG", &log);
    }
    let th = Theme::load();
    unsafe {
        fake::remove_var(&held, "COCKPIT_TMUX");
        fake::remove_var(&held, "COCKPIT_LOG");
    }
    (th, std::fs::read_to_string(&log).unwrap_or_default())
}

fn load(options: &str) -> Theme {
    run(options, "").0
}

#[test]
fn the_dark_set_reads_the_role_options() {
    let th = load("@thm_needs \"#010203\"\n@thm_needs_light \"#040506\"\ntheme detect\n");
    assert_eq!(th.needs, Color::Rgb(1, 2, 3));
    // An unset role takes the shipped dark default.
    assert_eq!(th.value, Color::Rgb(0xe6, 0xe4, 0xdf));
}

#[test]
fn theme_light_reads_the_light_set() {
    let th = load("@thm_needs \"#010203\"\n@thm_needs_light \"#040506\"\ntheme light\n");
    assert_eq!(th.needs, Color::Rgb(4, 5, 6));
    assert_eq!(th.value, Color::Rgb(0x1b, 0x1e, 0x24));
}

#[test]
fn faint_is_its_own_role_and_meta_stays_dim() {
    let th = load("@thm_faint \"#0a0b0c\"\ntheme detect\n");
    assert_eq!(th.faint, Color::Rgb(10, 11, 12));
    // meta and label carry text, so they stay on dim (4.5:1).
    assert_eq!(th.meta, Color::Rgb(0x90, 0x97, 0xa3));
    assert_eq!(th.label, Color::Rgb(0x90, 0x97, 0xa3));
    let f = Theme::fixed();
    assert_ne!(f.faint, f.label);
}

#[test]
fn sel_reads_its_option_and_its_light_twin() {
    let th = load("@thm_sel \"#0d0e0f\"\n@thm_sel_light \"#101112\"\ntheme detect\n");
    assert_eq!(th.sel, Color::Rgb(13, 14, 15));
    let th = load("@thm_sel \"#0d0e0f\"\n@thm_sel_light \"#101112\"\ntheme light\n");
    assert_eq!(th.sel, Color::Rgb(16, 17, 18));
    // statusbar.conf's defaults, and nothing at all without colour
    assert_eq!(Theme::fixed().sel, Color::Rgb(0x3a, 0x42, 0x52));
    assert_eq!(Theme::no_color().sel, Color::Reset);
}

// #240: the light set follows the popup's client under `detect`.
const OPTS: &str = "@thm_needs \"#010203\"\n@thm_needs_light \"#040506\"\n";
const DARK: Color = Color::Rgb(1, 2, 3);
const LIGHT: Color = Color::Rgb(4, 5, 6);

#[test]
fn detect_follows_the_client_theme() {
    assert_eq!(load(&format!("{OPTS}theme detect\nclient_theme=light\n")).needs, LIGHT);
    assert_eq!(load(&format!("{OPTS}theme detect\nclient_theme=dark\n")).needs, DARK);
    // No theme line is detect, tmux's default.
    assert_eq!(load(&format!("{OPTS}client_theme=light\n")).needs, LIGHT);
}

#[test]
fn an_unknown_client_theme_is_dark() {
    // Empty until the terminal sends a mode 2031 or DSR 996 report.
    assert_eq!(load(&format!("{OPTS}theme detect\nclient_theme=\n")).needs, DARK);
    // An older tmux that prints no client_theme line at all.
    assert_eq!(load(&format!("{OPTS}theme detect\n")).needs, DARK);
}

#[test]
fn the_theme_option_overrides_the_client() {
    assert_eq!(load(&format!("{OPTS}theme dark\nclient_theme=light\n")).needs, DARK);
    assert_eq!(load(&format!("{OPTS}theme light\nclient_theme=dark\n")).needs, LIGHT);
    // terminal is the opt-out: the dark set, as before #240.
    assert_eq!(load(&format!("{OPTS}theme terminal\nclient_theme=light\n")).needs, DARK);
}

#[test]
fn no_color_ignores_a_light_client() {
    let held = fake::env_lock();
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-theme-nc-{}", std::process::id())));
    let log = dir.join("log");
    // SAFETY: the lock is held, so no other test thread reads these.
    unsafe {
        fake::set_var(&held, "NO_COLOR", "1");
        fake::set_var(&held, "COCKPIT_TMUX", "/nonexistent/tmux");
        fake::set_var(&held, "COCKPIT_LOG", &log);
    }
    let th = Theme::load();
    unsafe {
        fake::remove_var(&held, "NO_COLOR");
        fake::remove_var(&held, "COCKPIT_TMUX");
        fake::remove_var(&held, "COCKPIT_LOG");
    }
    assert_eq!(th.needs, Color::Reset);
    // no tmux read, so no failed read is logged (#1854)
    assert_eq!(std::fs::read_to_string(&log).unwrap_or_default(), "");
}

#[test]
fn a_failed_client_theme_read_keeps_the_roles() {
    // tmux prints what ran before the failing command, then exits 1.
    let fails = "case \"$*\" in *display-message*) exit 1 ;; esac\n";
    let (th, log) = run(&format!("{OPTS}theme detect\n"), fails);
    // the roles were read, so no failed read is logged (#1854)
    assert_eq!((th.needs, log.as_str()), (DARK, ""));
}

/// #1854: a read tmux answers logs nothing.
#[test]
fn a_theme_read_tmux_answers_logs_nothing() {
    let (th, log) = run(&format!("{OPTS}theme detect\nclient_theme=light\n"), "");
    assert_eq!((th.needs, log.as_str()), (LIGHT, ""));
}

/// #1854: when tmux answers neither read, with the client part or without it, every role
/// takes its shipped dark colour, never one the failed calls printed, and the log says so
/// once.
#[test]
fn a_theme_read_tmux_never_answers_draws_the_shipped_colours_and_logs_once() {
    let (th, log) = run(&format!("{OPTS}theme light\n"), "exit 1\n");
    let shipped = Theme::fixed();
    assert!(Theme { g: shipped.g, ..th } == shipped, "not the shipped dark colours");
    let line = " tmux gave no theme options: tmux exited 1; the shipped colours are in use";
    assert_eq!(log.lines().filter(|l| l.ends_with(line)).count(), 1, "{log:?}");
}
