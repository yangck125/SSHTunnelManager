use super::*;
use crate::process::ProcessResult;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{Notify, mpsc};

/// A fake tunnel process. `release` gates how long a stop takes (to model port draining).
struct FakeInner {
    ready: watch::Sender<bool>,
    done: watch::Sender<Option<ProcessResult>>,
    result: ProcessResult,
    listener: Mutex<Option<std::net::TcpListener>>,
    release: watch::Receiver<bool>,
    stopping: Notify,
    stop_requested: std::sync::atomic::AtomicBool,
}

#[derive(Clone)]
struct Fake(Arc<FakeInner>);

impl Fake {
    fn new(auto_ready: bool, exit_after: Option<Duration>, result: ProcessResult) -> Fake {
        let (_, release) = watch::channel(true);
        Self::with_gate(auto_ready, exit_after, result, None, release)
    }

    fn with_gate(
        auto_ready: bool,
        exit_after: Option<Duration>,
        result: ProcessResult,
        listener: Option<std::net::TcpListener>,
        release: watch::Receiver<bool>,
    ) -> Fake {
        let fake = Fake(Arc::new(FakeInner {
            ready: watch::channel(auto_ready).0,
            done: watch::channel(None).0,
            result,
            listener: Mutex::new(listener),
            release,
            stopping: Notify::new(),
            stop_requested: Default::default(),
        }));
        if let Some(after) = exit_after {
            let f = fake.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                f.0.done.send_if_modified(|d| {
                    if d.is_none() {
                        *d = Some(f.0.result.clone());
                        true
                    } else {
                        false
                    }
                });
            });
        }
        fake
    }
}

impl TunnelProcess for Fake {
    fn identity(&self) -> ProcessIdentity {
        ProcessIdentity::default()
    }
    fn ready(&self) -> watch::Receiver<bool> {
        self.0.ready.subscribe()
    }
    fn done(&self) -> watch::Receiver<Option<ProcessResult>> {
        self.0.done.subscribe()
    }
    fn request_stop(&self) {
        if self.0.stop_requested.swap(true, Ordering::SeqCst) {
            return;
        }
        let f = self.0.clone();
        tokio::spawn(async move {
            f.stopping.notify_one();
            let mut release = f.release.clone();
            let _ = release.wait_for(|r| *r).await;
            f.listener.lock().unwrap().take();
            let mut res = f.result.clone();
            res.stopped = true;
            f.done.send_if_modified(|d| {
                if d.is_none() {
                    *d = Some(res);
                    true
                } else {
                    false
                }
            });
        });
    }
}

fn store(tag: &str) -> Store {
    Store::new(crate::config::temp_dir(tag)).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_releases_ports_and_restart_restores_enabled_tunnels() {
    let dir = crate::config::temp_dir("shutdown");
    let (release_tx, release_rx) = watch::channel(false);
    let (started_tx, mut started_rx) = mpsc::unbounded_channel::<(Fake, std::net::SocketAddr)>();
    let factory: Factory = Arc::new(move |cmd, _, _, _| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let addr = listener.local_addr().unwrap();
        let gate = if cmd.destination == "second" { watch::channel(true).1 } else { release_rx.clone() };
        let fake = Fake::with_gate(true, None, ProcessResult::default(), Some(listener), gate);
        started_tx.send((fake.clone(), addr)).unwrap();
        Ok(Box::new(fake) as Box<dyn TunnelProcess>)
    });
    let mgr = Manager::with_options(Store::new(&dir).unwrap(), None, Timing::default(), factory, "test", Handle::current());
    mgr.start().unwrap();

    let start = |name: &str| {
        let id = mgr.save(&format!("ssh -N -D 1080 {name}"), name, None, Some(true)).unwrap();
        (id, ())
    };
    let (first_id, _) = start("first");
    let (first, first_addr) = tokio::time::timeout(Duration::from_secs(3), started_rx.recv()).await.unwrap().unwrap();
    start("second");
    let (second, second_addr) = tokio::time::timeout(Duration::from_secs(3), started_rx.recv()).await.unwrap().unwrap();

    mgr.set_enabled(&first_id, false).unwrap();
    let shutdown = {
        let mgr = mgr.clone();
        tokio::spawn(async move { mgr.shutdown().await })
    };
    for fake in [&first, &second] {
        tokio::time::timeout(Duration::from_secs(3), fake.0.stopping.notified()).await.expect("stop requested");
    }
    let mut second_done = second.done();
    wait_done(&mut second_done).await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(!shutdown.is_finished(), "shutdown returned before the detached worker released its port");
    release_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(3), shutdown).await.unwrap().unwrap();

    for addr in [first_addr, second_addr] {
        std::net::TcpListener::bind(addr).expect("port released after shutdown");
    }
    let saved = Store::new(&dir).unwrap().load_tunnels().unwrap();
    assert_eq!(saved.len(), 2);
    assert!(!saved[0].enabled && saved[1].enabled);

    let launches = Arc::new(Mutex::new(Vec::new()));
    let record = launches.clone();
    let restarted = Manager::with_options(
        Store::new(&dir).unwrap(),
        None,
        Timing::default(),
        Arc::new(move |cmd, _, _, _| {
            record.lock().unwrap().push(cmd.destination.clone());
            Ok(Box::new(Fake::new(true, None, ProcessResult::default())) as Box<dyn TunnelProcess>)
        }),
        "test",
        Handle::current(),
    );
    restarted.start().unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    restarted.shutdown().await;
    assert_eq!(*launches.lock().unwrap(), vec!["second".to_string()]);
    let _ = std::fs::remove_dir_all(dir);
}

async fn wait_until(mgr: &Manager, what: impl Fn(&Snapshot) -> bool) -> bool {
    for _ in 0..100 {
        if what(&mgr.snapshot()) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lifecycle_reconnect_sleep_and_delete() {
    let launches = Arc::new(AtomicUsize::new(0));
    let counter = launches.clone();
    let factory: Factory = Arc::new(move |_, _, _, _| {
        let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
        let fake = if n == 1 {
            // First attempt fails quickly with an auth error.
            Fake::new(
                false,
                Some(Duration::from_millis(10)),
                ProcessResult { exit_code: 255, diagnostic: "SSH 认证失败，请检查密钥或 ssh-agent".to_string().into(), ..Default::default() },
            )
        } else {
            Fake::new(true, None, ProcessResult::default())
        };
        Ok(Box::new(fake) as Box<dyn TunnelProcess>)
    });
    let timing = Timing {
        startup_timeout: Duration::from_millis(500),
        stop_grace: Duration::from_millis(100),
        retry_schedule: vec![Duration::from_millis(30)],
        stable_duration: Duration::from_millis(200),
    };
    let mgr = Manager::with_options(store("lifecycle"), None, timing, factory, "test", Handle::current());
    mgr.start().unwrap();
    let mut changes = mgr.subscribe();

    let id = mgr.save("ssh -N -L 8080:localhost:80 user@host", "Web", None, Some(true)).unwrap();
    assert!(wait_until(&mgr, |s| s.connected_count == 1).await, "connects after one retry");
    assert_eq!(launches.load(Ordering::SeqCst), 2);
    assert!(changes.has_changed().unwrap());
    changes.mark_unchanged();

    mgr.set_sleeping(true);
    assert!(wait_until(&mgr, |s| s.connected_count == 0 && s.tunnels[0].status.message.as_str() == "系统休眠中").await);
    mgr.set_sleeping(false);
    assert!(wait_until(&mgr, |s| s.connected_count == 1).await, "reconnects after wake");

    mgr.reconnect(&id).unwrap();
    assert!(wait_until(&mgr, |s| s.connected_count == 1).await);
    assert_eq!(launches.load(Ordering::SeqCst), 4);

    // Changing the command restarts the worker with the new arguments.
    mgr.save("ssh -N -L 8081:localhost:80 user@host", "Web", Some(&id), None).unwrap();
    assert!(wait_until(&mgr, |s| s.connected_count == 1 && s.tunnels[0].command.contains("8081")).await);
    assert_eq!(launches.load(Ordering::SeqCst), 5);

    mgr.delete(&id).unwrap();
    assert!(mgr.snapshot().tunnels.is_empty());
    mgr.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_timeout_and_spawn_failures_back_off() {
    let factory: Factory = Arc::new(|cmd, _, _, _| {
        if cmd.destination == "broken" {
            return Err("boom".into());
        }
        Ok(Box::new(Fake::new(false, None, ProcessResult::default())) as Box<dyn TunnelProcess>)
    });
    let timing = Timing {
        startup_timeout: Duration::from_millis(50),
        stop_grace: Duration::from_millis(10),
        retry_schedule: vec![Duration::from_secs(60)],
        stable_duration: Duration::from_millis(200),
    };
    let mgr = Manager::with_options(store("timeout"), None, timing, factory, "test", Handle::current());
    mgr.start().unwrap();
    mgr.save("ssh -N -D 1080 slow", "", None, Some(true)).unwrap();
    mgr.save("ssh -N -D 1081 broken", "", None, Some(true)).unwrap();
    assert!(
        wait_until(&mgr, |s| {
            s.tunnels[0].status.message.as_str() == "SSH 连接超时 · 自动重试中"
                && s.tunnels[1].status.message.as_str() == "无法启动 SSH：boom · 自动重试中"
                && s.tunnels[1].log_count == 1
        })
        .await,
        "{:?}",
        mgr.snapshot().tunnels.iter().map(|t| &t.status).collect::<Vec<_>>()
    );
    mgr.disconnect_all().unwrap();
    assert!(wait_until(&mgr, |s| s.tunnels.iter().all(|t| t.status.phase == Phase::Stopped)).await);
    mgr.shutdown().await;
}

#[tokio::test]
async fn move_import_export_and_offline_state() {
    let factory: Factory = Arc::new(|_, _, _, _| Ok(Box::new(Fake::new(true, None, ProcessResult::default())) as Box<dyn TunnelProcess>));
    let mgr = Manager::with_options(store("move"), None, Timing::default(), factory, "test", Handle::current());
    mgr.start().unwrap();
    let a = mgr.save("ssh -N -D 1 a", "", None, None).unwrap();
    let b = mgr.save("ssh -N -D 2 b", "", None, None).unwrap();
    let c = mgr.save("ssh -N -D 3 c", "", None, None).unwrap();
    let order = |m: &Manager| m.snapshot().tunnels.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
    mgr.move_tunnel(&a, &c, true).unwrap();
    assert_eq!(order(&mgr), vec![b.clone(), c.clone(), a.clone()]);
    mgr.move_tunnel(&a, &b, false).unwrap();
    assert_eq!(order(&mgr), vec![a.clone(), b.clone(), c.clone()]);

    let exported = mgr.export_tunnels().unwrap();
    assert_eq!(mgr.import_tunnels(&exported, false).unwrap(), 3);
    let snap = mgr.snapshot();
    assert_eq!(snap.tunnels.len(), 6);
    let ids: std::collections::HashSet<_> = snap.tunnels.iter().map(|t| &t.id).collect();
    assert_eq!(ids.len(), 6, "imported duplicates get fresh ids");
    assert_eq!(mgr.import_tunnels(&exported, true).unwrap(), 3);
    assert_eq!(mgr.snapshot().tunnels.len(), 3);

    mgr.set_online(false);
    mgr.set_enabled(&a, true).unwrap();
    let snap = mgr.snapshot();
    assert_eq!(snap.tunnels[0].status.message.as_str(), "等待网络恢复");
    assert!(!snap.online);
    assert_eq!(snap.active_count, 1);
    mgr.shutdown().await;
}
