use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use regex::Regex;

use crate::types::GameLogEntry;

pub fn is_game_started_line(message: &str) -> bool {
    static SOUND_STARTED: OnceLock<Regex> = OnceLock::new();
    static SOUND_ERROR: OnceLock<Regex> = OnceLock::new();

    let re1 = SOUND_STARTED
        .get_or_init(|| Regex::new(r"^\[[^\]]*\] \[[^\]]*\]: Sound engine started\s*$").unwrap());
    let re2 = SOUND_ERROR.get_or_init(|| {
        Regex::new(r"^\[[^\]]*\] \[[^\]]*\]: Error starting SoundSystem\b").unwrap()
    });

    re1.is_match(message) || re2.is_match(message)
}

pub struct GameStartWatcher {
    started: AtomicBool,
    on_started: Box<dyn Fn() + Send + Sync>,
}

impl GameStartWatcher {
    pub fn new<F>(on_started: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        Self {
            started: AtomicBool::new(false),
            on_started: Box::new(on_started),
        }
    }

    pub fn on_entry(&self, entry: &GameLogEntry) {
        if self.started.load(Ordering::Acquire) || !is_game_started_line(&entry.message) {
            return;
        }
        if self
            .started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            (self.on_started)();
        }
    }
}
