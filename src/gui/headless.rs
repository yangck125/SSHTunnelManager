//! Headless preview mode: serve the UI and wait for Ctrl+C or a quit request.

use super::{OnExit, Options};
use crate::server::Hooks;
use std::sync::Arc;
use std::sync::mpsc;

pub struct Gui {
    quit_tx: mpsc::SyncSender<()>,
    quit_rx: mpsc::Receiver<()>,
}

impl Gui {
    pub fn new() -> Gui {
        let (quit_tx, quit_rx) = mpsc::sync_channel(1);
        Gui { quit_tx, quit_rx }
    }

    pub fn hooks(&self) -> Hooks {
        let tx = self.quit_tx.clone();
        Hooks {
            on_quit: Some(Arc::new(move || {
                let _ = tx.try_send(());
            })),
            ..Default::default()
        }
    }

    pub fn run(self, opts: Options, mut on_exit: OnExit) {
        println!("SSH Tunnel Manager Preview URL: {}", opts.url);
        let tx = self.quit_tx.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
            if let Ok(rt) = rt {
                rt.block_on(async {
                    #[cfg(unix)]
                    {
                        use tokio::signal::unix::{SignalKind, signal};
                        let mut term = signal(SignalKind::terminate()).ok();
                        tokio::select! {
                            _ = tokio::signal::ctrl_c() => {}
                            _ = async { if let Some(t) = term.as_mut() { t.recv().await; } else { std::future::pending::<()>().await } } => {}
                        }
                    }
                    #[cfg(not(unix))]
                    let _ = tokio::signal::ctrl_c().await;
                });
            }
            let _ = tx.try_send(());
        });
        let _ = self.quit_rx.recv();
        let _ = opts.manager;
        on_exit();
    }
}
