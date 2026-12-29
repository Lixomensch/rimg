use std::{
    sync::mpsc::{SyncSender, TrySendError},
    time::{Duration, Instant},
};

use crate::files::GifFrame;

pub(super) struct GifPlayback {
    pub id: u64,
    pub frame: GifFrame,
    next: Option<GifFrame>,
    advance: Option<SyncSender<()>>,
    deadline: Option<Instant>,
    paused: bool,
    limited: bool,
}

impl GifPlayback {
    pub fn new(
        id: u64,
        frame: GifFrame,
        advance: Option<SyncSender<()>>,
        limited: bool,
        now: Instant,
    ) -> Self {
        let deadline = advance.as_ref().map(|_| now + frame.delay);
        let mut gif = Self {
            id,
            frame,
            next: None,
            advance,
            deadline,
            paused: false,
            limited,
        };
        gif.request_frame();
        gif
    }

    fn request_frame(&mut self) {
        if let Some(sender) = &self.advance
            && let Err(TrySendError::Disconnected(_)) = sender.try_send(())
        {
            self.stop();
        }
    }

    fn stop(&mut self) {
        self.advance = None;
        self.deadline = None;
    }

    pub fn receive(&mut self, frame: Option<GifFrame>) {
        if let Some(frame) = frame {
            self.next = Some(frame);
        } else {
            self.stop();
        }
    }

    pub fn controls_visible(&self) -> bool {
        self.advance.is_some()
    }

    pub fn button_label(&self) -> &'static str {
        if self.paused { "Play" } else { "Pause" }
    }

    pub fn status(&self) -> &'static str {
        if self.limited {
            "GIF · View only · Playback size limit"
        } else {
            "GIF · View only"
        }
    }

    pub fn toggle(&mut self, now: Instant) {
        if self.controls_visible() {
            self.paused = !self.paused;
            self.deadline = (!self.paused).then_some(now + self.frame.delay);
        }
    }

    pub fn advance_if_due(&mut self, now: Instant) -> bool {
        if !self.deadline.is_some_and(|deadline| now >= deadline) {
            return false;
        }
        let Some(next) = self.next.take() else {
            return false;
        };
        self.frame = next;
        self.deadline = Some(now + self.frame.delay);
        self.request_frame();
        true
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        // A worker event supplies a late frame. Do not spin while waiting for it.
        self.next.as_ref()?;
        self.deadline
    }
}

pub(super) struct LoadedGif {
    pub id: u64,
    pub delay: Duration,
    pub transparent: bool,
    pub advance: Option<SyncSender<()>>,
    pub limited: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Pixels, Size};
    use std::sync::mpsc::sync_channel;

    #[test]
    fn playback_waits_for_the_worker_and_pause_does_not_consume_a_new_frame() {
        let (sender, receiver) = sync_channel(1);
        let start = Instant::now();
        let delay = Duration::from_millis(40);
        let frame = |value| GifFrame {
            pixels: Pixels::new(Size::checked(1, 1).unwrap(), vec![value; 4]).unwrap(),
            delay,
            transparent: value != 255,
        };
        let mut playback = GifPlayback::new(1, frame(0), Some(sender), false, start);
        assert!(receiver.try_recv().is_ok());
        assert!(playback.next_deadline().is_none());
        assert!(!playback.advance_if_due(start + delay));
        playback.receive(Some(frame(1)));
        assert_eq!(playback.next_deadline(), Some(start + delay));
        playback.toggle(start);
        assert!(!playback.advance_if_due(start + delay));
        assert_eq!(playback.frame.pixels.rgba[0], 0);
        playback.toggle(start + delay);
        assert!(playback.advance_if_due(start + delay * 2));
        assert_eq!(playback.frame.pixels.rgba[0], 1);
        assert!(receiver.try_recv().is_ok());
        playback.receive(None);
        assert!(!playback.controls_visible());
        assert!(playback.next_deadline().is_none());
    }
}
