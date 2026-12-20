//! Bypass the copy-span planner when uploads are already disjoint.

use super::{CopySpan, copy_spans};

pub(super) struct Upload {
    pub(super) to: usize,
    pub(super) from: usize,
    pub(super) at: u64,
    pub(super) offset: u64,
    pub(super) len: u64,
    pub(super) class: usize,
}

pub(super) enum Plan {
    Direct(usize),
    Interleaved(usize),
    Spans(Vec<CopySpan>),
}

const DESTINATIONS: usize = 8;

/// The common case is grouped by destination, with increasing offsets.
fn linear(n: usize, upload: &impl Fn(usize) -> Upload) -> bool {
    let mut previous = None;
    for index in 0..n {
        let c = upload(index);
        let Some(end) = c.at.checked_add(c.len) else { return false };
        if c.len == 0 || previous.is_some_and(|(to, end)| c.to < to || (c.to == to && c.at < end)) {
            return false;
        }
        previous = Some((c.to, end));
    }
    true
}

/// Also accept interleaved uploads when each destination is ordered on its
/// own. Keep the number of comparisons per upload bounded.
fn interleaved(n: usize, upload: &impl Fn(usize) -> Upload) -> bool {
    let mut ends = [(0usize, 0u64); DESTINATIONS];
    let mut used = 0;
    for index in 0..n {
        let c = upload(index);
        let Some(end) = c.at.checked_add(c.len) else { return false };
        if c.len == 0 {
            return false;
        }
        if let Some((_, last)) = ends[..used].iter_mut().find(|(to, _)| *to == c.to) {
            if c.at < *last {
                return false;
            }
            *last = end;
        } else {
            if used == ends.len() {
                return false;
            }
            ends[used] = (c.to, end);
            used += 1;
        }
    }
    true
}

pub(super) fn prepare(n: usize, upload: impl Fn(usize) -> Upload) -> Plan {
    if linear(n, &upload) {
        Plan::Direct(n)
    } else if interleaved(n, &upload) {
        Plan::Interleaved(n)
    } else {
        Plan::Spans(copy_spans((0..n).map(|i| {
            let c = upload(i);
            (c.to, c.at, c.len)
        })))
    }
}

impl Plan {
    pub(super) fn is_empty(&self) -> bool {
        match self {
            Self::Direct(n) | Self::Interleaved(n) => *n == 0,
            Self::Spans(spans) => spans.is_empty(),
        }
    }

    /// Emit (upload index, destination offset, source offset, length).
    pub(super) fn emit(
        &self,
        upload: impl Fn(usize) -> Upload,
        copy: impl FnMut(usize, u64, u64, u64),
    ) {
        match self {
            Self::Interleaved(n) => emit_interleaved(*n, upload, copy),
            Self::Direct(n) => emit(
                (0..*n).map(|i| (i, upload(i))),
                copy,
            ),
            Self::Spans(spans) => emit(
                spans.iter().map(|span| {
                    let mut c = upload(span.copy);
                    c.offset += span.from - c.at;
                    c.at = span.from;
                    c.len = span.to - span.from;
                    (span.copy, c)
                }),
                copy,
            ),
        }
    }
}

impl Upload {
    fn append(&mut self, next: &Self) -> bool {
        if (self.to, self.from, self.class) == (next.to, next.from, next.class)
            && self.at.checked_add(self.len) == Some(next.at)
            && self.offset.checked_add(self.len) == Some(next.offset)
            && let Some(length) = self.len.checked_add(next.len)
        {
            self.len = length;
            return true;
        }
        false
    }
}

/// Keep one open run per destination within this drain. As in copy_spans,
/// sources are immutable and destinations do not alias. Interleaving can
/// therefore change order across buffers, never within one buffer.
fn emit_interleaved(
    n: usize,
    upload: impl Fn(usize) -> Upload,
    mut copy: impl FnMut(usize, u64, u64, u64),
) {
    let mut runs = smallvec::SmallVec::<[(usize, Upload); DESTINATIONS]>::new();
    for index in 0..n {
        let next = upload(index);
        if let Some((first, current)) = runs.iter_mut().find(|(_, c)| c.to == next.to) {
            if !current.append(&next) {
                copy(*first, current.at, current.offset, current.len);
                *first = index;
                *current = next;
            }
        } else {
            runs.push((index, next));
        }
    }
    for (first, current) in runs {
        copy(first, current.at, current.offset, current.len);
    }
}

fn emit(
    mut uploads: impl Iterator<Item = (usize, Upload)>,
    mut copy: impl FnMut(usize, u64, u64, u64),
) {
    let Some((mut first, mut current)) = uploads.next() else { return };
    for (index, next) in uploads {
        if !current.append(&next) {
            copy(first, current.at, current.offset, current.len);
            first = index;
            current = next;
        }
    }
    copy(first, current.at, current.offset, current.len);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_uploads_fold_only_matching_adjacent_ranges() {
        let info = |index| Upload {
            to: 0,
            from: 1,
            at: (index * 4) as u64,
            offset: (index * 4) as u64,
            len: 4,
            class: usize::from(index == 2),
        };
        let plan = prepare(3, info);
        assert!(matches!(plan, Plan::Direct(3)));
        let mut sent = Vec::new();
        plan.emit(info, |index, at, offset, len| sent.push((index, at, offset, len)));
        assert_eq!(sent, [(0, 0, 0, 8), (2, 8, 8, 4)]);
    }

    #[test]
    fn interleaved_uploads_need_disjoint_preordered_destinations() {
        let info = |index: usize| Upload {
            to: index % 2,
            from: 2,
            at: (index / 2 * 4) as u64,
            offset: (index * 4) as u64,
            len: 4,
            class: 0,
        };
        assert!(matches!(prepare(16, info), Plan::Interleaved(16)));
        let overlapping = |index| {
            let mut c = info(index);
            if index == 14 {
                c.at -= 2;
            }
            c
        };
        let plan = prepare(16, overlapping);
        assert!(matches!(plan, Plan::Spans(_)));
        let mut sent = Vec::new();
        plan.emit(overlapping, |index, at, offset, len| {
            if index == 12 || index == 14 {
                sent.push((index, at, offset, len));
            }
        });
        assert_eq!(sent, [(12, 24, 48, 2), (14, 26, 56, 4)]);
    }

    #[test]
    fn alternating_buffers_fold_within_a_drain_without_bridging_gaps() {
        let info = |i: usize| Upload {
            to: i % 2,
            from: 2 + i % 2,
            at: (i / 2 * 4) as u64,
            offset: (i / 2 * 4 + if i == 5 { 4 } else { 0 }) as u64,
            len: 4,
            class: 0,
        };
        let mut sent = Vec::new();
        prepare(6, info).emit(info, |i, at, offset, len| sent.push((i, at, offset, len)));
        sent.sort_unstable();
        assert_eq!(sent, [(0, 0, 0, 12), (1, 0, 0, 8), (5, 8, 12, 4)]);
    }

    #[test]
    fn many_interleaved_destinations_fall_back_to_sorted_spans() {
        let n = DESTINATIONS + 1;
        let info = |i: usize| Upload {
            to: i % n, from: n, at: (i / n) as u64, offset: i as u64, len: 1, class: 0,
        };
        assert!(matches!(prepare(n * 2, info), Plan::Spans(_)));
    }
}
