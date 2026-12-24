//! `common::private_dir` hands its caller the guard of a directory that goes with the test.

use crate::common;

use std::path::Path;

#[test]
fn a_private_directory_is_deleted_with_its_guard() {
    let dir = common::private_dir("guard");
    let path = AsRef::<Path>::as_ref(&dir).to_owned();
    std::fs::write(path.join("script"), "#!/bin/sh\n").unwrap();
    assert!(path.join("script").exists());
    drop(dir);
    assert!(!path.exists(), "{} outlived its guard", path.display());
}

#[cfg(unix)]
#[test]
fn the_directory_of_the_wrapped_interpreter_is_deleted_with_its_guard() {
    let (options, dir) = common::wrapped_rst(2);
    let interpreter = options.interpreter.unwrap();
    assert!(interpreter.exists());
    drop(dir);
    assert!(
        !interpreter.exists(),
        "{} outlived its guard",
        interpreter.display()
    );
}

#[cfg(unix)]
#[test]
fn writing_the_wrapped_interpreter_waits_for_launching_processes() {
    use std::sync::mpsc;
    use std::time::Duration;

    let launching = common::process_launching();
    let (done_tx, done_rx) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        drop(common::wrapped_rst(2));
        done_tx.send(()).unwrap();
    });
    assert!(
        done_rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "the interpreter was written while a process could be launching"
    );
    drop(launching);
    done_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("the write went ahead once launches ended");
    writer.join().unwrap();
}
