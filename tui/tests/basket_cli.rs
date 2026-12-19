//! `cockpit-tui basket add <pane> <file>` (#365 child 5): what tmux-open-path
//! runs for the browser's alt-a. The refusals here need no tmux.
use cockpit_tui::basket;

fn cli(a: &[&str]) -> (i32, String) {
    basket::cli(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

#[test]
fn anything_but_add_a_pane_and_a_file_is_usage() {
    for a in [&[][..], &["add"], &["add", "%1"], &["rm", "%1", "/x"], &["add", "%1", "/x", "y"]] {
        let (code, line) = cli(a);
        assert_eq!(code, 2, "{a:?}: {line}");
        assert!(line.contains("usage"), "{a:?}: {line}");
    }
}

#[test]
fn a_folder_or_a_missing_file_is_refused_before_tmux() {
    let d = std::env::temp_dir();
    let d = d.display().to_string();
    let (code, line) = cli(&["add", "%1", &d]);
    assert_eq!((code, line.contains("not a file")), (1, true), "{line}");
    let (code, line) = cli(&["add", "%1", "/no/such/file.rs"]);
    assert_eq!((code, line.contains("no such path")), (1, true), "{line}");
}

/// #2564: the refusal is the one pane-id shape, the value with each ASCII control character a
/// space and the clause that says the basket was not touched.
#[test]
fn a_bad_pane_is_refused() {
    // a file of its own, made and removed here (review-510)
    let f = std::env::temp_dir().join(format!("cockpit-basket-cli-{}.rs", std::process::id()));
    std::fs::write(&f, "x\n").unwrap();
    let file = f.display().to_string();
    let x = cli(&["add", "x", &file]);
    let nl = cli(&["add", "%1\nx", &file]);
    let _ = std::fs::remove_file(&f);
    assert_eq!(x, (1, "x is no pane id, so the basket was not touched".to_string()), "pane x");
    assert_eq!(
        nl,
        (1, "%1 x is no pane id, so the basket was not touched".to_string()),
        "pane %1 newline x"
    );
}
