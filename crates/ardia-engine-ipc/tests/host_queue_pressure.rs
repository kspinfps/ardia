use std::time::{Duration, Instant};

use ardia_engine_ipc::{
    Command, EngineEpoch, EngineEvent, EngineHost, EngineLaunch, HostConfig, Stamped,
    SupervisorConfig,
};

const HANG_TIMEOUT_MS: u64 = 150;
const SETTLE: Duration = Duration::from_millis(5);
const DEADLINE: Duration = Duration::from_secs(10);

fn config() -> HostConfig {
    HostConfig {
        supervisor: SupervisorConfig {
            heartbeat_interval_ms: 20,
            hang_timeout_ms: HANG_TIMEOUT_MS,
            startup_timeout_ms: 5_000,
            shutdown_grace_ms: 500,
            backoff_base_ms: 10,
            backoff_max_ms: 50,
            stable_after_ms: 60_000,
            max_consecutive_restarts: 4,
        },
        command_capacity: 16,
        event_capacity: 1,
        writer_capacity: 4,
        poll_interval: Duration::from_millis(1),
    }
}

fn start() -> (EngineHost, ardia_engine_ipc::EngineClient) {
    let started = EngineHost::start(
        EngineLaunch::new(env!("CARGO_BIN_EXE_ardia-engine-stub")),
        config(),
    );
    assert!(
        started.is_ok(),
        "the engine host did not start: {:?}",
        started.as_ref().err()
    );
    let Ok(pair) = started else {
        unreachable!("checked above")
    };
    pair
}

fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    let begin = Instant::now();
    while begin.elapsed() < DEADLINE {
        if done() {
            return true;
        }
        std::thread::sleep(SETTLE);
    }
    false
}

fn navigate(tab: u64) -> Command {
    Command::Navigate {
        tab,
        url: format!("https://ardia.dev/{tab}"),
    }
}

#[test]
fn a_ui_that_stops_polling_is_not_mistaken_for_a_hung_engine() {
    let (host, mut client) = start();
    assert!(wait_until(|| host.engine_pid().is_some()));
    let pid = host.engine_pid();
    for tab in 1..=5 {
        assert!(client.submit_command(navigate(tab)).is_ok());
    }
    std::thread::sleep(Duration::from_millis(HANG_TIMEOUT_MS * 4));
    assert_eq!(
        host.total_restarts(),
        0,
        "the engine was restarted while only the UI had stopped polling"
    );
    assert_eq!(host.engine_pid(), pid);

    let mut events: Vec<Stamped<EngineEvent>> = Vec::new();
    let committed = |events: &[Stamped<EngineEvent>]| {
        events
            .iter()
            .filter(|event| matches!(event.value, EngineEvent::NavigationCommitted { .. }))
            .count()
    };
    assert!(wait_until(|| {
        client.poll_events(&mut events, 64);
        committed(&events) == 5
    }));
    assert!(events.iter().all(|event| event.epoch == EngineEpoch(1)));
}

#[test]
fn shutdown_frees_a_reader_waiting_on_a_ui_that_never_polls() {
    let (host, mut client) = start();
    assert!(wait_until(|| host.engine_pid().is_some()));
    for tab in 1..=5 {
        assert!(client.submit_command(navigate(tab)).is_ok());
    }
    std::thread::sleep(Duration::from_millis(100));
    let io_threads = host.io_threads();
    assert!(io_threads.live() > 0);
    host.shutdown();
    assert!(
        wait_until(|| io_threads.live() == 0),
        "{} engine I/O threads outlived the host they belonged to",
        io_threads.live()
    );
    let mut events = Vec::new();
    assert!(wait_until(|| client.poll_events(&mut events, 64).host_gone));
}

#[test]
fn each_tab_keeps_its_own_surface_when_several_arrive_before_a_poll() {
    let (host, mut client) = start();
    assert!(wait_until(|| host.engine_pid().is_some()));
    for tab in [1, 2] {
        assert!(
            client
                .submit_command(Command::Resize {
                    tab,
                    width: 640 * tab as u32,
                    height: 480,
                    scale_bits: 2.0f32.to_bits(),
                })
                .is_ok()
        );
    }
    let mut events = Vec::new();
    assert!(wait_until(|| {
        client.poll_events(&mut events, 64);
        client.latest_surface_frame(1).is_some() && client.latest_surface_frame(2).is_some()
    }));
    assert_eq!(
        client
            .latest_surface_frame(1)
            .map(|frame| frame.handle.size()),
        Some((640, 480))
    );
    assert_eq!(
        client
            .latest_surface_frame(2)
            .map(|frame| frame.handle.size()),
        Some((1280, 480))
    );
    assert!(client.submit_command(Command::Close { tab: 1 }).is_ok());
    assert_eq!(client.latest_surface_frame(1), None);
    drop(host);
}

#[cfg(unix)]
#[test]
fn a_restart_notice_survives_a_full_event_queue() {
    let (host, mut client) = start();
    assert!(wait_until(|| host.engine_pid().is_some()));
    for tab in 1..=3 {
        assert!(client.submit_command(navigate(tab)).is_ok());
    }
    std::thread::sleep(Duration::from_millis(50));
    let first = host.engine_pid();
    let killed = first
        .and_then(|pid| libc::pid_t::try_from(pid).ok())
        .is_some_and(|pid| unsafe { libc::kill(pid, libc::SIGKILL) } == 0);
    assert!(killed, "could not kill the first engine");
    assert!(wait_until(
        || host.total_restarts() == 1 && host.engine_pid().is_some_and(|pid| Some(pid) != first)
    ));
    std::thread::sleep(Duration::from_millis(50));

    let mut events: Vec<Stamped<EngineEvent>> = Vec::new();
    assert!(wait_until(|| {
        client.poll_events(&mut events, 64);
        events
            .iter()
            .any(|event| event.epoch == EngineEpoch(2) && event.value == EngineEvent::Ready)
    }));
    let started = events.iter().position(|event| {
        event.epoch == EngineEpoch(2)
            && event.value
                == EngineEvent::Started {
                    replacing: Some(ardia_engine_ipc::LossReason::Crashed),
                }
    });
    let ready = events
        .iter()
        .position(|event| event.epoch == EngineEpoch(2) && event.value == EngineEvent::Ready);
    assert!(
        started.is_some(),
        "the restart notice was lost; the UI saw {events:?}"
    );
    assert!(
        started < ready,
        "the restart notice arrived after the new engine's Ready: {events:?}"
    );
}
