//! Fixed-capacity ring buffer for 16 kHz mono `i16` audio samples.

use std::collections::VecDeque;
use std::sync::{atomic::AtomicU64, Arc};

/// Room beyond the longest recording, in seconds: the pre-roll in front of
/// it (500 ms), the tail after release (200 ms), the 100 ms the cap's timer
/// may be late by, and slack for the capture clock.
const HEADROOM_SECS: usize = 2;

/// The longest recording (`hotkey::MAX_UTTERANCE`, five minutes) of 16 kHz
/// mono audio plus [`HEADROOM_SECS`]. Exactly five minutes was too little:
/// the pre-roll made the buffer overflow just before the cap fired, which
/// marks the capture incomplete and discards everything transcribed ahead.
pub const DEFAULT_CAPACITY: usize = 16_000 * (300 + HEADROOM_SECS);

/// A bounded FIFO of `i16` samples that drops the oldest data on overflow.
pub struct RingBuffer {
    buf: VecDeque<i16>,
    capacity: usize,
    overflowed: bool,
    loss_events: Arc<AtomicU64>,
}

impl RingBuffer {
    /// Creates an empty buffer holding at most `capacity` samples.
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(capacity),
            capacity,
            overflowed: false,
            loss_events: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Loss counter shared with capture callbacks. Audio that is waiting for
    /// this buffer's lock counts as a loss until it is in the buffer.
    pub fn loss_events(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.loss_events)
    }

    /// Creates a buffer sized for the longest recording ([`DEFAULT_CAPACITY`]).
    pub fn with_default_capacity() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }

    /// Discard stale audio and reserve the next recording on the worker
    /// before the device callback can write. A drain transfers the backing
    /// storage to the previous utterance.
    pub fn prepare_capture(&mut self) {
        self.buf.clear();
        self.overflowed = false;
        self.buf.reserve_exact(self.capacity);
    }

    /// Appends `samples`, dropping the oldest data to stay within capacity.
    ///
    /// If any sample is dropped the [`overflowed`](Self::overflowed) flag
    /// latches until the next drain.
    pub fn push_slice(&mut self, samples: &[i16]) {
        let drop_count = samples.len().saturating_sub(self.capacity - self.buf.len());
        if drop_count > 0 {
            self.overflowed = true;
            self.buf.drain(..drop_count.min(self.buf.len()));
        }
        let start = samples.len().saturating_sub(self.capacity);
        self.buf.extend(samples[start..].iter().copied());
    }

    /// Returns all buffered samples in order, emptying the buffer and clearing
    /// the overflow flag.
    pub fn drain_all(&mut self) -> Vec<i16> {
        // A non-overflowed capture is contiguous. Hand its allocation to
        // the worker and replenish it in prepare_capture before reopening.
        let taken = std::mem::take(&mut self.buf);
        self.overflowed = false;
        Vec::from(taken)
    }

    /// Copies the samples from position `from` onward without removing them.
    /// `None` once the buffer has overflowed: positions no longer line up with
    /// what was recorded, because the oldest samples are gone.
    pub fn copy_from(&self, from: usize) -> Option<Vec<i16>> {
        if self.overflowed {
            return None;
        }
        // Normally only appends have occurred. Use a single slice copy
        // while holding the microphone lock when the deque is contiguous.
        let (samples, rest) = self.buf.as_slices();
        if rest.is_empty() {
            return Some(samples.get(from..).unwrap_or_default().to_vec());
        }
        Some(self.buf.iter().skip(from).copied().collect())
    }

    /// Returns `true` when the buffer holds exactly `capacity` samples.
    pub fn is_full(&self) -> bool {
        self.buf.len() == self.capacity
    }

    /// Returns `true` if samples have been dropped since the last drain.
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// Returns the number of buffered samples.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Returns `true` when no samples are buffered.
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_then_drain_returns_samples_in_order_and_resets() {
        let mut ring = RingBuffer::new(8);
        ring.push_slice(&[1, 2, 3]);
        ring.push_slice(&[4, 5]);

        assert_eq!(ring.drain_all(), vec![1, 2, 3, 4, 5]);
        assert_eq!(ring.len(), 0);
        assert!(ring.is_empty());
    }

    #[test]
    fn rearming_after_a_drain_restores_all_storage_off_the_capture_thread() {
        let mut ring = RingBuffer::new(1_600);
        ring.push_slice(&[42; 1_601]);
        assert!(ring.overflowed());
        drop(ring.drain_all());
        ring.push_slice(&[41; 12]); // stale input before the worker arms the mic
        ring.prepare_capture();
        assert!(ring.is_empty());
        assert!(!ring.overflowed());
        assert!(ring.buf.capacity() >= 1_600);
        let capacity = ring.buf.capacity();
        for n in 0..10 {
            ring.push_slice(&[n; 160]);
        }
        assert_eq!(ring.buf.capacity(), capacity);
        assert!(ring.is_full());
        assert!(!ring.overflowed());
        assert_eq!(ring.copy_from(1_590), Some(vec![9; 10]));
    }

    #[test]
    fn bulk_input_matches_a_bounded_fifo_at_arbitrary_edges() {
        for capacity in 0..=17 {
            let mut ring = RingBuffer::new(capacity);
            let mut all = Vec::new();
            for n in [0, 1, 3, 0, 5, 8, 2, 20, 7, 0] {
                let start = all.len();
                let next: Vec<i16> = (start..start + n).map(|k| k as i16).collect();
                all.extend_from_slice(&next);
                ring.push_slice(&next);
                let tail = &all[all.len().saturating_sub(capacity)..];
                assert_eq!(ring.len(), tail.len());
                assert_eq!(ring.overflowed(), all.len() > capacity);
                assert!(ring.buf.iter().copied().eq(tail.iter().copied()));
                if !ring.overflowed() {
                    for from in 0..=all.len() + 1 {
                        assert_eq!(ring.copy_from(from).unwrap(), &all[from.min(all.len())..]);
                    }
                }
            }
            assert_eq!(ring.drain_all(), &all[all.len() - capacity..]);
        }
    }

    #[test]
    fn overflow_drops_oldest_samples() {
        let mut ring = RingBuffer::new(4);
        ring.push_slice(&[1, 2, 3, 4, 5, 6]);

        assert!(ring.overflowed());
        assert_eq!(ring.drain_all(), vec![3, 4, 5, 6]);
    }

    #[test]
    fn drain_clears_overflow_flag_and_empties() {
        let mut ring = RingBuffer::new(4);
        ring.push_slice(&[1, 2, 3, 4, 5, 6]);
        assert!(ring.overflowed());

        let _ = ring.drain_all();

        assert!(!ring.overflowed());
        assert_eq!(ring.len(), 0);
        assert!(ring.is_empty());
    }

    #[test]
    fn copy_from_reads_the_tail_without_draining_and_refuses_after_overflow() {
        let mut ring = RingBuffer::new(4);
        ring.push_slice(&[1, 2, 3]);
        assert_eq!(ring.copy_from(1), Some(vec![2, 3]));
        assert_eq!(ring.copy_from(3), Some(vec![]));
        assert_eq!(ring.copy_from(9), Some(vec![]));
        assert_eq!(ring.len(), 3);

        ring.push_slice(&[4, 5]);
        assert_eq!(ring.copy_from(0), None);
    }

    #[test]
    fn is_full_only_at_capacity() {
        let mut ring = RingBuffer::new(3);
        assert!(!ring.is_full());
        ring.push_slice(&[1, 2]);
        assert!(!ring.is_full());
        ring.push_slice(&[3]);
        assert!(ring.is_full());
    }

    #[test]
    fn the_longest_recording_fits_with_its_preroll_and_tail() {
        use crate::{hotkey, session, tail};
        let ring = RingBuffer::with_default_capacity();
        assert_eq!(ring.len(), 0);
        // Everything a recording that runs to the cap puts in the buffer:
        // the pre-roll, five minutes, the cap's 100 ms timer being late, and
        // the tail kept after the stop.
        let cap = hotkey::MAX_UTTERANCE.as_millis() as usize * 16;
        let most = session::PREROLL_SAMPLES + cap + 100 * 16 + tail::TAIL_MS as usize * 16;
        assert_eq!(cap, 4_800_000);
        assert!(DEFAULT_CAPACITY >= most + 16_000, "under a second to spare");

        // Filled that far, nothing has been dropped.
        let mut ring = RingBuffer::with_default_capacity();
        ring.push_slice(&vec![1; most]);
        assert!(!ring.overflowed());
        assert_eq!(ring.len(), most);
    }
}
