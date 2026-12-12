use super::*;
use std::sync::mpsc;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/sample-project")
        .canonicalize()
        .unwrap()
}

#[test]
fn cancelled_waiters_wake_before_worker_finishes_and_cannot_remove_next_generation() {
    let pm = ProjectManager::new();
    let root = root();
    let (release, blocked) = mpsc::channel();
    let (done, worker) = mpsc::channel();
    let first = pm.jobs.start(&pm, root.clone(), move |_, progress| {
        blocked.recv().unwrap();
        assert!(progress.check_cancelled().is_err());
        done.send(()).unwrap();
        Err(ToolError::new("old failure"))
    });
    let other = pm.begin_mount(&root, true, true).unwrap();
    assert!(Arc::ptr_eq(&first.job, &other.job));
    let old = Arc::clone(&first.job);
    std::thread::scope(|threads| {
        let waiter = threads.spawn(move || first.wait(Duration::from_secs(5)));
        pm.unmount(&root).unwrap();
        assert!(pm.mounting().is_empty());
        assert!(pm.list().is_empty());
        assert!(waiter
            .join()
            .unwrap()
            .err()
            .unwrap()
            .message
            .contains("cancelled"));
    });
    let second = pm.begin_mount(&root, false, false).unwrap();
    release.send(()).unwrap();
    worker.recv_timeout(Duration::from_secs(5)).unwrap();
    // Force a late completion at a known point, including after the next start.
    old.complete(Err(ToolError::new("late result")));
    assert!(other
        .wait(Duration::ZERO)
        .err()
        .unwrap()
        .message
        .contains("cancelled"));
    assert_eq!(pm.mounting().len(), 1);
    assert!(matches!(
        second.wait(Duration::from_secs(5)),
        Ok(MountOutcome::Mounted(_))
    ));
    assert!(pm.mounting().is_empty());
    assert_eq!(pm.list().len(), 1);
}

#[test]
fn unclaimed_result_is_released_without_polling_again() {
    let pm = ProjectManager::new();
    let root = root();
    let ticket = pm.begin_mount(&root, false, true).unwrap();
    let state = ticket.job.state.lock().unwrap();
    let (state, _) = ticket
        .job
        .changed
        .wait_timeout_while(state, Duration::from_secs(5), |s| {
            matches!(s, State::Running)
        })
        .unwrap();
    assert!(matches!(*state, State::Ready(_)));
    drop(state);
    let job = Arc::clone(&ticket.job);
    drop(ticket);
    pm.unmount(&root).unwrap();
    assert!(pm.mounting().is_empty());
    assert!(pm.list().is_empty());
    assert!(matches!(*job.state.lock().unwrap(), State::Done(Err(_))));
    assert!(pm.unmount(&root).is_err());
    assert_eq!(
        pm.mount_with_auto_sync(&root, false, false).unwrap().files,
        6
    );
}

#[test]
fn multiple_waiters_receive_the_same_report_and_worker_panics_do_not_stick() {
    let pm = ProjectManager::new();
    let root = root();
    let failed = pm
        .jobs
        .start(&pm, root.clone(), |_, _| panic!("test worker"));
    assert!(failed
        .wait(Duration::from_secs(5))
        .err()
        .unwrap()
        .message
        .contains("panicked"));
    assert!(pm.mounting().is_empty());
    let first = pm.begin_mount(&root, false, false).unwrap();
    let second = pm.begin_mount(&root, true, true).unwrap();
    let report = |ticket: MountTicket<'_>| match ticket.wait(Duration::from_secs(5)).unwrap() {
        MountOutcome::Mounted(report) => report,
        _ => panic!("mount did not finish"),
    };
    assert_eq!(report(first), report(second));
    assert_eq!(pm.list().len(), 1);
    assert!(pm.mounting().is_empty());
}
