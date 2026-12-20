//! Owns one mpv core and serialises control calls on a worker thread.
//! The GTK thread only calls `render` on the GL context.

use nuvio_player::mpv::MpvApi;
use nuvio_player::{LoadRequest, Player, PlayerCommand, SnapshotSink};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

enum Control {
    Command(PlayerCommand),
    Load(LoadRequest),
    Stop,
}

pub struct PlayerSession {
    player: Arc<Player>,
    tx: Sender<Control>,
    worker: Option<JoinHandle<()>>,
}

impl PlayerSession {
    pub fn open(
        api: Arc<MpvApi>,
        session: u64,
        request: &LoadRequest,
        sink: SnapshotSink,
    ) -> Result<Self, String> {
        let player = Arc::new(
            Player::open_headless(api, session, request, sink).map_err(|e| e.to_string())?,
        );
        let (tx, rx) = mpsc::channel();
        let worker_player = player.clone();
        let worker = std::thread::Builder::new()
            .name("nuvio-gtk-control".into())
            .spawn(move || {
                while let Ok(message) = rx.recv() {
                    match message {
                        Control::Command(command) => {
                            if let Err(error) = worker_player.execute(&command) {
                                eprintln!("[gtk4] player command: {error}");
                            }
                        }
                        Control::Load(request) => {
                            if let Err(error) = worker_player.load(&request) {
                                eprintln!("[gtk4] load: {error}");
                            }
                        }
                        Control::Stop => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(Self {
            player,
            tx,
            worker: Some(worker),
        })
    }

    pub fn player(&self) -> &Arc<Player> {
        &self.player
    }

    pub fn send(&self, command: PlayerCommand) {
        let _ = self.tx.send(Control::Command(command));
    }

    pub fn load(&self, request: LoadRequest) {
        let _ = self.tx.send(Control::Load(request));
    }

    /// Detach the GL render context BEFORE calling this.
    pub fn shutdown(mut self) {
        let _ = self.tx.send(Control::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // `player` drops here; the mpv core is destroyed on this thread.
    }
}
