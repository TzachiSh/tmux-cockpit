//! The canary of #1132 and #2170: the gate's clippy must refuse each call below, one per path in
//! tui/clippy.toml: the raw environment writes, and the ratatui functions that reach the print of
//! ratatui's restore. If one builds, the lint is off for it. Built only by
//! tests/tui-clippy-canary.sh, with the clippy-canary feature, and never run, so the ratatui calls
//! take no terminal.
fn main() {
    // SAFETY: never run; clippy is to refuse every call before it builds.
    unsafe {
        std::env::set_var("COCKPIT_CANARY", "1");
        std::env::remove_var("COCKPIT_CANARY");
        libc::setenv(c"COCKPIT_CANARY".as_ptr(), c"1".as_ptr(), 1);
        libc::unsetenv(c"COCKPIT_CANARY".as_ptr());
        libc::putenv(std::ptr::null_mut());
        libc::clearenv();
    }
    ratatui::restore();
    let _: fn() = ratatui::restore;
    ratatui::run(|_| ());
    ratatui::init();
    let _ = ratatui::try_init();
    ratatui::init_with_options(ratatui::TerminalOptions::default());
    let _ = ratatui::try_init_with_options(ratatui::TerminalOptions::default());
}
