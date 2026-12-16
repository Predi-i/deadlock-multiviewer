//! Tick arithmetic for the local Mix setup. All bounds are absolute Source 2
//! demo ticks; the 120 second limit applies only to the length of one window.
pub(crate) const TICKS_PER_SEC: i32 = 64;
const GRID: i32 = 16;
pub(crate) const MAX_WINDOW: i32 = 120 * TICKS_PER_SEC;
const DEFAULT_WINDOW: i32 = 80 * TICKS_PER_SEC;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Span {
    pub start: i32,
    pub end: i32,
}

impl Span {
    pub(crate) fn new(start: i32, end: i32) -> Option<Self> {
        (start > 0
            && start % GRID == 1
            && end
                .checked_sub(start)
                .is_some_and(|length| (0..MAX_WINDOW).contains(&length)))
        .then_some(Self { start, end })
    }

    pub(crate) fn len(self) -> i32 {
        self.end - self.start + 1
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReplayRange {
    pub first: i32,
    pub last: i32,
}

fn aligned_down(value: i32) -> i32 {
    1 + (value - 1).div_euclid(GRID) * GRID
}

impl ReplayRange {
    pub(crate) fn new(first: i32, last: i32) -> Option<Self> {
        if first <= 0 || last < first {
            return None;
        }
        let first = first.checked_add((1 - first).rem_euclid(GRID))?;
        (first <= last).then_some(Self { first, last })
    }

    pub(crate) fn contains(self, span: Span) -> bool {
        self.first <= span.start && span.end <= self.last
    }

    pub(crate) fn default_span(self) -> Span {
        // Several seconds after the first stable game-clock sample, but don't
        // skip the start of a short clip just to use that offset.
        self.window(
            self.first.saturating_add(12 * TICKS_PER_SEC),
            DEFAULT_WINDOW,
        )
    }

    pub(crate) fn window(self, preferred: i32, length: i32) -> Span {
        let length = length.clamp(1, MAX_WINDOW).min(self.last - self.first + 1);
        let last_start = aligned_down(self.last - length + 1).max(self.first);
        let start =
            aligned_down(preferred.clamp(self.first, self.last)).clamp(self.first, last_start);
        Span {
            start,
            end: start + (length - 1),
        }
    }

    pub(crate) fn shift(self, previous: Span, seconds: i32) -> Span {
        self.window(
            previous
                .start
                .saturating_add(seconds.saturating_mul(TICKS_PER_SEC)),
            previous.len(),
        )
    }

    pub(crate) fn resize(self, previous: Span, seconds: i32) -> Span {
        self.window(previous.start, seconds.saturating_mul(TICKS_PER_SEC))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_windows_not_a_bounded_absolute_clock() {
        let r = ReplayRange::new(200_005, 275_901).unwrap();
        assert_eq!(r.first, 200_017);
        let d = r.default_span();
        assert_eq!(d.len(), 5120);
        assert!(r.contains(d));
        let next = r.shift(d, 30);
        assert_eq!(next.start - d.start, 1920);
        assert_eq!(next.len(), 5120);
        assert_eq!(r.resize(next, 120).len(), MAX_WINDOW);
    }

    #[test]
    fn jumping_to_each_end_is_clamped_and_aligned() {
        let r = ReplayRange::new(833, 13_449).unwrap();
        let d = r.default_span();
        let first = r.shift(d, -200_000);
        let last = r.shift(d, i32::MAX);
        assert_eq!(first.start, r.first);
        assert!(r.contains(last));
        assert!(r.last - last.end < GRID);
        assert_eq!(last.start % GRID, 1);
        assert_eq!(last.len(), d.len());
    }

    #[test]
    fn preserves_short_replays_without_inventing_ticks() {
        let r = ReplayRange::new(35, 185).unwrap();
        assert_eq!(
            r.default_span(),
            Span {
                start: 49,
                end: 185
            }
        );
        assert_eq!(r.shift(r.default_span(), 30), r.default_span());
        assert_eq!(r.resize(r.default_span(), 120), r.default_span());
        assert!(ReplayRange::new(2, 15).is_none());
        assert!(ReplayRange::new(-1, 150).is_none());
    }

    #[test]
    fn an_outdated_known_preset_does_not_fit_a_different_demo() {
        let d = Span::new(19_361, 24_481).unwrap();
        assert!(ReplayRange::new(1, 146_155).unwrap().contains(d));
        assert!(!ReplayRange::new(1, 22_000).unwrap().contains(d));
        assert!(Span::new(19_360, 24_481).is_none());
        assert!(Span::new(1, 7681).is_none());
        assert!(Span::new(i32::MIN, i32::MAX).is_none());
    }
}
