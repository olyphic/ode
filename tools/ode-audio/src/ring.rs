use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

pub const RATE: u64 = 48_000;
pub const CAPACITY: usize = 65_536;

/// One producer (decode/control thread), one consumer (device callback).
/// The callback allocates nothing and never waits for the producer.
pub struct Ring {
    samples: Box<[[AtomicU32; 2]]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    epoch: AtomicU64,
    reset_index: AtomicUsize,
    base_ms: AtomicU64,
    pub playing: AtomicBool,
    pub muted: AtomicBool,
    pub failed: AtomicBool,
    pub underflows: AtomicU64,
    pub output_xruns: AtomicU64,
    consumed: AtomicU64,
    consumed_epoch: AtomicU64,
}

impl Ring {
    pub fn new() -> Self {
        Self {
            samples: (0..CAPACITY).map(|_| [AtomicU32::new(0), AtomicU32::new(0)]).collect(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            epoch: AtomicU64::new(0),
            reset_index: AtomicUsize::new(0),
            base_ms: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            underflows: AtomicU64::new(0),
            output_xruns: AtomicU64::new(0),
            consumed: AtomicU64::new(0),
            consumed_epoch: AtomicU64::new(0),
        }
    }

    pub fn buffered(&self) -> usize {
        self.head
            .load(Ordering::Acquire)
            .wrapping_sub(self.tail.load(Ordering::Acquire))
            .min(CAPACITY)
    }

    pub fn free(&self) -> usize {
        CAPACITY - self.buffered()
    }

    pub fn push(&self, input: &[f32]) {
        assert!(input.len().is_multiple_of(2));
        assert!(input.len() / 2 <= self.free());
        let head = self.head.load(Ordering::Relaxed);
        for (offset, frame) in input.chunks_exact(2).enumerate() {
            let slot = &self.samples[head.wrapping_add(offset) & (CAPACITY - 1)];
            slot[0].store(frame[0].to_bits(), Ordering::Relaxed);
            slot[1].store(frame[1].to_bits(), Ordering::Relaxed);
        }
        self.head.store(head.wrapping_add(input.len() / 2), Ordering::Release);
    }

    /// Control thread pauses playback before publishing a seek/reset.
    pub fn reset(&self, position_ms: u64) {
        self.reset_index
            .store(self.head.load(Ordering::Acquire), Ordering::Relaxed);
        self.base_ms.store(position_ms, Ordering::Relaxed);
        self.epoch.fetch_add(1, Ordering::Release);
    }

    pub fn progress(&self) -> (u64, u64) {
        let epoch = self.epoch.load(Ordering::Acquire);
        let consumed = if self.consumed_epoch.load(Ordering::Acquire) == epoch {
            self.consumed.load(Ordering::Acquire)
        } else {
            0
        };
        (self.base_ms.load(Ordering::Acquire) + consumed * 1000 / RATE, consumed)
    }

    pub fn consumer(self: &Arc<Self>) -> Consumer {
        Consumer { ring: self.clone(), epoch: u64::MAX }
    }
}

pub struct Consumer {
    ring: Arc<Ring>,
    epoch: u64,
}

impl Consumer {
    /// Called for each native output buffer, including while paused, to retire
    /// old queued frames promptly after seek. Silence never advances position.
    pub fn render<T>(&mut self, output: &mut [T], convert: impl Fn(f32) -> T) {
        let ring = &self.ring;
        let epoch = ring.epoch.load(Ordering::Acquire);
        if epoch != self.epoch {
            if self.epoch != u64::MAX || epoch != 0 {
                ring.tail
                    .store(ring.reset_index.load(Ordering::Acquire), Ordering::Release);
            }
            ring.consumed.store(0, Ordering::Relaxed);
            ring.consumed_epoch.store(epoch, Ordering::Release);
            self.epoch = epoch;
        }
        let playing = ring.playing.load(Ordering::Acquire);
        let muted = ring.muted.load(Ordering::Relaxed);
        let tail = ring.tail.load(Ordering::Relaxed);
        let available = ring.head.load(Ordering::Acquire).wrapping_sub(tail).min(CAPACITY);
        let take = if playing {
            available.min(output.len() / 2)
        } else {
            0
        };
        for (offset, frame) in output.chunks_exact_mut(2).enumerate() {
            let slot = &ring.samples[tail.wrapping_add(offset) & (CAPACITY - 1)];
            for channel in 0..2 {
                let sample = if offset < take && !muted {
                    f32::from_bits(slot[channel].load(Ordering::Relaxed))
                } else {
                    0.0
                };
                frame[channel] = convert(if sample.is_finite() {
                    sample.clamp(-1.0, 1.0)
                } else {
                    0.0
                });
            }
        }
        if !output.len().is_multiple_of(2) {
            *output.last_mut().unwrap() = convert(0.0);
        }
        ring.tail.store(tail.wrapping_add(take), Ordering::Release);
        ring.consumed.fetch_add(take as u64, Ordering::Release);
        if playing && take < output.len() / 2 {
            ring.underflows.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn underflow_and_pause_do_not_invent_progress() {
        let ring = Arc::new(Ring::new());
        let mut consumer = ring.consumer();
        ring.push(&[0.25, -0.25, 0.5, -0.5]);
        let mut output = [1.0; 8];
        consumer.render(&mut output, |x| x);
        assert_eq!(output, [0.0; 8]);
        assert_eq!(ring.progress().1, 0);
        ring.playing.store(true, Ordering::Release);
        consumer.render(&mut output, |x| x);
        assert_eq!(output, [0.25, -0.25, 0.5, -0.5, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(ring.progress().1, 2);
        consumer.render(&mut output, |x| x);
        assert_eq!(ring.progress().1, 2);
    }
    #[test]
    fn seek_retires_old_pcm_and_mute_still_advances_samples() {
        let ring = Arc::new(Ring::new());
        let mut consumer = ring.consumer();
        ring.push(&[0.9, 0.9]);
        ring.reset(2000);
        ring.push(&[0.2, 0.3]);
        ring.muted.store(true, Ordering::Release);
        ring.playing.store(true, Ordering::Release);
        let mut output = [1.0; 2];
        consumer.render(&mut output, |x| x);
        assert_eq!(output, [0.0, 0.0]);
        assert_eq!(ring.progress(), (2000, 1));
        assert_eq!(ring.buffered(), 0);
    }
    #[test]
    fn ring_wrap_preserves_frame_order() {
        let ring = Arc::new(Ring::new());
        let mut consumer = ring.consumer();
        ring.playing.store(true, Ordering::Release);
        for n in 0..(CAPACITY + 30) {
            let value = (n % 10) as f32 / 10.0;
            ring.push(&[value, -value]);
            let mut output = [0.0; 2];
            consumer.render(&mut output, |x| x);
            assert_eq!(output, [value, -value]);
        }
    }
}
