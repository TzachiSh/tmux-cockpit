//! The local store (#1020), each guarantee on a scratch root under TMPDIR, never
//! the developer's state. A row that needs a process-wide setting (umask,
//! RLIMIT_FSIZE) runs in a child of this binary, so it cannot touch the others.
mod fake;

use cockpit_tui::store::own_dir;

use std::os::unix::fs::{MetadataExt, PermissionsExt};

fn scratch(name: &str) -> fake::Scratch {
    fake::fixed_env();
    fake::Scratch::fresh(std::env::temp_dir().join(format!("store-{name}-{}", std::process::id())))
}

#[test]
fn own_dir_refuses_a_link_a_file_and_a_folder_others_can_enter() {
    let t = scratch("ownno");
    let (link, f, wide) = (t.join("link"), t.join("f"), t.join("wide"));
    let me = std::fs::metadata(&*t).unwrap().uid();
    own_dir(&t.join("real"), me).unwrap();
    let real = Err(format!(
        "{} is not a private folder: it belongs to uid {me}: pick another path",
        t.join("real").display()
    ));
    assert_eq!(own_dir(&t.join("real"), me + 1), real);
    std::os::unix::fs::symlink(t.join("real"), &link).unwrap();
    assert_eq!(
        own_dir(&link, me),
        Err(format!(
            "{} is not a private folder: it is a symbolic link: remove it or pick another path",
            link.display()
        ))
    );
    std::fs::write(&f, "").unwrap();
    assert_eq!(
        own_dir(&f, me),
        Err(format!(
            "{} is not a private folder: it is not a folder: remove it or pick another path",
            f.display()
        ))
    );
    std::fs::create_dir(&wide).unwrap();
    std::fs::set_permissions(&wide, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        own_dir(&wide, me),
        Err(format!("{} is not a private folder: it has mode 755: chmod 700 it", wide.display()))
    );
    let under = f.join("x");
    assert_eq!(
        own_dir(&under, me),
        Err(format!(
            "cannot make {}: {}",
            under.display(),
            std::io::Error::from_raw_os_error(libc::ENOTDIR)
        ))
    );
}
