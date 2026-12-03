//! Pure macro editing, raw-event identity and reversible timeline operations.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::slice;

use openlogi_core::macros::{MAX_DELAY_MS, MacroDefinition, MacroEvent, MacroInput};

/// A display row backed by an exclusive range in one phase's raw timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EventRow {
    /// Identity of the first raw event, independent of its current position.
    pub(super) id: usize,
    /// All raw events represented by this row, including its following wait.
    pub(super) range: Range<usize>,
    /// Compact click or an unchanged raw event.
    pub(super) kind: RowKind,
}

/// The lossless presentation of one timeline range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowKind {
    /// An isolated, contiguous down, optional hold, up and optional wait.
    Click {
        /// The input shared by the down and up edges.
        input: MacroInput,
        /// Zero when the raw hold delay is omitted.
        hold_ms: u64,
        /// An explicit following delay; `Some(0)` differs from an omitted wait.
        wait_ms: Option<u64>,
    },
    /// An event that has not been compacted or rewritten.
    Event(MacroEvent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    definition: MacroDefinition,
    ids: [Vec<usize>; 3],
}

/// Owns a draft and history; phases are start (0), cycle (1) and finish (2).
///
/// The parent may read the exposed fields. All edits must use the methods so
/// raw identities and history remain synchronized. IDs are unique for this
/// editor's lifetime, including events removed by undo or deletion.
#[derive(Debug)]
pub(super) struct Editor {
    /// Current raw program; projection never normalizes it.
    pub(super) definition: MacroDefinition,
    /// Last saved program, unaffected by undo and redo.
    pub(super) baseline: MacroDefinition,
    /// Stable identity parallel to each phase's raw events.
    pub(super) ids: [Vec<usize>; 3],
    next_id: usize,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Editor {
    /// Start with a clean draft and assign an identity to every raw event.
    pub(super) fn new(definition: MacroDefinition) -> Self {
        let mut next_id = 0;
        let ids = std::array::from_fn(|phase| {
            fresh_ids(&mut next_id, phase_events(&definition, phase).len())
        });
        Self {
            baseline: definition.clone(),
            definition,
            ids,
            next_id,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Read raw events; an invalid phase has no events.
    pub(super) fn events(&self, phase: usize) -> &[MacroEvent] {
        if phase < self.ids.len() {
            phase_events(&self.definition, phase)
        } else {
            &[]
        }
    }

    /// Resolve a retained event ID after insertion, deletion or reordering.
    pub(super) fn index(&self, phase: usize, id: usize) -> Option<usize> {
        self.ids
            .get(phase)?
            .iter()
            .position(|candidate| *candidate == id)
    }

    /// Project a phase without mutating the definition or its identities.
    ///
    /// Detailed rows each cover one raw event. Compact rows only group an
    /// isolated contiguous `Down -> [Delay] -> matching Up -> [Delay]`.
    /// Held inputs are tracked across phase boundaries, so chords, repeated
    /// downs and holds spanning phases remain raw, even around a nested pair.
    pub(super) fn rows(&self, phase: usize, detailed: bool) -> Vec<EventRow> {
        let Some(ids) = self.ids.get(phase) else {
            return Vec::new();
        };
        let events = self.events(phase);
        let mut held = BTreeSet::new();
        for previous in 0..phase {
            for event in self.events(previous) {
                track_input(&mut held, event);
            }
        }
        let mut rows = Vec::new();
        let mut index = 0;
        while index < events.len() {
            if !detailed
                && held.is_empty()
                && let Some((end, kind)) = compact_click(events, index)
            {
                rows.push(EventRow {
                    id: ids[index],
                    range: index..end,
                    kind,
                });
                index = end;
            } else {
                let event = &events[index];
                track_input(&mut held, event);
                rows.push(EventRow {
                    id: ids[index],
                    range: index..index + 1,
                    kind: RowKind::Event(event.clone()),
                });
                index += 1;
            }
        }
        rows
    }

    /// Compare persisted content, independently of identity or history.
    pub(super) fn is_dirty(&self) -> bool {
        self.definition != self.baseline
    }

    /// Set the save point without discarding history or reallocating IDs.
    pub(super) fn mark_saved(&mut self) {
        self.baseline = self.definition.clone();
    }

    /// Apply one undoable metadata or in-place raw-value edit.
    ///
    /// Equal-length phases keep positional identities for value edits. When
    /// length changes, unchanged prefix/suffix events and matching middle
    /// events retain IDs in occurrence order. Use explicit range operations
    /// for structural edits: an arbitrary closure cannot disambiguate a move
    /// from editing identical repeated events.
    pub(super) fn change(&mut self, change: impl FnOnce(&mut MacroDefinition)) -> bool {
        let before = self.snapshot();
        change(&mut self.definition);
        if self.definition == before.definition {
            return false;
        }
        for phase in 0..self.ids.len() {
            let old = phase_events(&before.definition, phase);
            let new = phase_events(&self.definition, phase);
            if old.len() != new.len() {
                self.ids[phase] = reconcile_ids(old, &before.ids[phase], new, &mut self.next_id);
            }
        }
        self.record(before)
    }

    /// Insert raw events with fresh IDs at an exclusive raw boundary.
    /// Returns false for an invalid phase/index or empty insertion.
    pub(super) fn insert(&mut self, phase: usize, index: usize, events: Vec<MacroEvent>) -> bool {
        if phase >= self.ids.len() || index > self.events(phase).len() || events.is_empty() {
            return false;
        }
        let before = self.snapshot();
        let ids = fresh_ids(&mut self.next_id, events.len());
        phase_events_mut(&mut self.definition, phase).splice(index..index, events);
        self.ids[phase].splice(index..index, ids);
        self.record(before)
    }

    /// Replace one raw range in one undoable step, without touching neighbors.
    /// Equal-length replacements retain positional IDs for editing values.
    /// Otherwise unchanged events retain IDs and inserted events receive new
    /// ones. An empty range inserts; an empty replacement deletes.
    pub(super) fn replace_range(
        &mut self,
        phase: usize,
        range: Range<usize>,
        events: Vec<MacroEvent>,
    ) -> bool {
        if phase >= self.ids.len() {
            return false;
        }
        let Some(old) = self.events(phase).get(range.clone()) else {
            return false;
        };
        if old == events {
            return false;
        }
        let before = self.snapshot();
        let old = &phase_events(&before.definition, phase)[range.clone()];
        let phase_ids = &before.ids[phase];
        let ids = if old.len() == events.len() {
            phase_ids[range.clone()].to_vec()
        } else {
            reconcile_ids(old, &phase_ids[range.clone()], &events, &mut self.next_id)
        };
        phase_events_mut(&mut self.definition, phase).splice(range.clone(), events);
        self.ids[phase].splice(range, ids);
        self.record(before)
    }

    /// Delete the union of raw ranges in one history step.
    /// Invalid ranges reject the entire operation; empty ranges do nothing.
    pub(super) fn delete_ranges(&mut self, phase: usize, ranges: &[Range<usize>]) -> bool {
        let Some(selected) = self.selection(phase, ranges) else {
            return false;
        };
        if !selected.contains(&true) {
            return false;
        }
        let before = self.snapshot();
        let mut index = 0;
        phase_events_mut(&mut self.definition, phase).retain(|_| {
            let keep = !selected[index];
            index += 1;
            keep
        });
        let mut index = 0;
        self.ids[phase].retain(|_| {
            let keep = !selected[index];
            index += 1;
            keep
        });
        self.record(before)
    }

    /// Copy selected raw events, in timeline order, with fresh identities.
    /// `index` is a boundary in the timeline before copying. Overlaps copy once.
    pub(super) fn copy_ranges(
        &mut self,
        phase: usize,
        ranges: &[Range<usize>],
        index: usize,
    ) -> bool {
        let Some(selected) = self.selection(phase, ranges) else {
            return false;
        };
        let events = self
            .events(phase)
            .iter()
            .zip(selected)
            .filter(|(_, selected)| *selected)
            .map(|(event, _)| event.clone())
            .collect();
        self.insert(phase, index, events)
    }

    /// Move selected raw ranges, retaining every identity and relative order.
    /// `index` is a boundary before removal; boundaries inside a single moved
    /// range leave it in place. Nonselected events retain their relative order.
    pub(super) fn move_ranges(
        &mut self,
        phase: usize,
        ranges: &[Range<usize>],
        index: usize,
    ) -> bool {
        let Some(selected) = self.selection(phase, ranges) else {
            return false;
        };
        if index > selected.len() {
            return false;
        }
        let destination = index
            - selected[..index]
                .iter()
                .filter(|selected| **selected)
                .count();
        let mut order: Vec<_> = (0..selected.len())
            .filter(|index| !selected[*index])
            .collect();
        let moved = (0..selected.len()).filter(|index| selected[*index]);
        order.splice(destination..destination, moved);
        self.reorder(phase, &order)
    }

    /// Apply a complete permutation of raw indices in one phase.
    /// Missing, duplicate or out-of-bounds indices reject the whole operation.
    pub(super) fn reorder(&mut self, phase: usize, order: &[usize]) -> bool {
        if phase >= self.ids.len() || order.len() != self.events(phase).len() {
            return false;
        }
        let mut seen = vec![false; order.len()];
        for index in order {
            let Some(seen) = seen.get_mut(*index) else {
                return false;
            };
            if *seen {
                return false;
            }
            *seen = true;
        }
        if order.iter().copied().eq(0..order.len()) {
            return false;
        }
        let before = self.snapshot();
        *phase_events_mut(&mut self.definition, phase) = order
            .iter()
            .map(|index| phase_events(&before.definition, phase)[*index].clone())
            .collect();
        self.ids[phase] = order
            .iter()
            .map(|index| before.ids[phase][*index])
            .collect();
        self.record(before)
    }

    /// Set an isolated click's hold by stable down-event ID.
    /// Insert a missing positive delay; retain an existing explicit zero delay.
    /// Raw chords and cross-phase holds are rejected rather than rewritten.
    pub(super) fn set_hold(
        &mut self,
        phase: usize,
        row: &EventRow,
        millis: u64,
    ) -> Result<bool, String> {
        check_delay(millis)?;
        let row = self.click(phase, row.id)?;
        let index = row.range.start + 1;
        if matches!(self.events(phase).get(index), Some(MacroEvent::Delay(_))) {
            Ok(self.change(|definition| {
                phase_events_mut(definition, phase)[index] = MacroEvent::Delay(millis);
            }))
        } else if millis == 0 {
            Ok(false)
        } else {
            Ok(self.insert(phase, index, vec![MacroEvent::Delay(millis)]))
        }
    }

    /// Set a compact click's following wait or a detailed raw delay.
    /// Resolve the row's ID anew; its retained raw range may be out of date.
    /// Zero creates or retains an explicit delay, independent of the hold.
    pub(super) fn set_wait(
        &mut self,
        phase: usize,
        row: &EventRow,
        millis: u64,
    ) -> Result<bool, String> {
        self.set_wait_value(phase, row, Some(millis))
    }

    /// Remove only the click's following wait, or a selected detailed delay.
    pub(super) fn clear_wait(&mut self, phase: usize, row: &EventRow) -> Result<bool, String> {
        self.set_wait_value(phase, row, None)
    }

    /// Set waits across all three phases in one undo transaction.
    ///
    /// Update every existing compact-click wait and every raw delay outside
    /// held inputs. Preserve compact holds and raw delays within chords or
    /// cross-phase holds. Add an omitted wait after a compact click only when
    /// another row follows in the same phase, including a raw action. A final
    /// click with no wait gets no trailing delay or delay between phases.
    /// Existing zero delays stay explicit; a zero wait is inserted explicitly.
    /// Retain every existing event ID and leave the cycle interval unchanged.
    pub(super) fn set_uniform_wait(&mut self, millis: u64) -> Result<bool, String> {
        check_delay(millis)?;
        let before = self.snapshot();
        let rows: [Vec<EventRow>; 3] = std::array::from_fn(|phase| self.rows(phase, false));
        let mut held = BTreeSet::new();
        for (phase, rows) in rows.iter().enumerate() {
            let raw = phase_events(&before.definition, phase);
            let mut events = Vec::with_capacity(raw.len());
            let mut ids = Vec::with_capacity(raw.len());
            for (index, row) in rows.iter().enumerate() {
                let original = &raw[row.range.clone()];
                events.extend_from_slice(original);
                ids.extend_from_slice(&before.ids[phase][row.range.clone()]);
                match row.kind {
                    RowKind::Click {
                        wait_ms: Some(_), ..
                    } => {
                        let wait = events.len() - 1;
                        events[wait] = MacroEvent::Delay(millis);
                    }
                    RowKind::Click { wait_ms: None, .. } if index + 1 < rows.len() => {
                        events.push(MacroEvent::Delay(millis));
                        ids.push(fresh_id(&mut self.next_id));
                    }
                    RowKind::Event(MacroEvent::Delay(_)) if held.is_empty() => {
                        let wait = events.len() - 1;
                        events[wait] = MacroEvent::Delay(millis);
                    }
                    RowKind::Click { .. } | RowKind::Event(_) => {}
                }
                for event in original {
                    track_input(&mut held, event);
                }
            }
            *phase_events_mut(&mut self.definition, phase) = events;
            self.ids[phase] = ids;
        }
        Ok(self.record(before))
    }

    fn set_wait_value(
        &mut self,
        phase: usize,
        row: &EventRow,
        millis: Option<u64>,
    ) -> Result<bool, String> {
        if let Some(millis) = millis {
            check_delay(millis)?;
        }
        let Some(index) = self.index(phase, row.id) else {
            return Err("Select a current event in the same phase".into());
        };
        if matches!(self.events(phase)[index], MacroEvent::Delay(_)) {
            return Ok(if let Some(millis) = millis {
                self.change(|definition| {
                    phase_events_mut(definition, phase)[index] = MacroEvent::Delay(millis);
                })
            } else {
                let range = index..index + 1;
                self.delete_ranges(phase, slice::from_ref(&range))
            });
        }
        let row = self.click(phase, row.id)?;
        let RowKind::Click { wait_ms, .. } = row.kind else {
            return Err("Select an isolated click".into());
        };
        match (wait_ms, millis) {
            (Some(_), Some(millis)) => Ok(self.change(|definition| {
                phase_events_mut(definition, phase)[row.range.end - 1] = MacroEvent::Delay(millis);
            })),
            (Some(_), None) => {
                let range = row.range.end - 1..row.range.end;
                Ok(self.delete_ranges(phase, slice::from_ref(&range)))
            }
            (None, Some(millis)) => {
                Ok(self.insert(phase, row.range.end, vec![MacroEvent::Delay(millis)]))
            }
            (None, None) => Ok(false),
        }
    }

    /// Whether there is a prior definition/identity snapshot to restore.
    pub(super) fn has_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether an undone edit can be reapplied.
    pub(super) fn has_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Restore the previous raw definition and all phase IDs together.
    pub(super) fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(previous);
        true
    }

    /// Reapply an undone definition and its original event identities.
    pub(super) fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(next);
        true
    }

    fn click(&self, phase: usize, id: usize) -> Result<EventRow, String> {
        self.rows(phase, false)
            .into_iter()
            .find(|row| row.id == id && matches!(row.kind, RowKind::Click { .. }))
            .ok_or_else(|| "Select an isolated click in the same phase".into())
    }

    fn selection(&self, phase: usize, ranges: &[Range<usize>]) -> Option<Vec<bool>> {
        self.ids.get(phase)?;
        let mut selected = vec![false; self.events(phase).len()];
        for range in ranges {
            selected.get_mut(range.clone())?.fill(true);
        }
        Some(selected)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            definition: self.definition.clone(),
            ids: self.ids.clone(),
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.definition = snapshot.definition;
        self.ids = snapshot.ids;
        // The allocator is deliberately not rewound: abandoned redo IDs must
        // never identify a new event selected by a stale UI callback.
    }

    fn record(&mut self, before: Snapshot) -> bool {
        if self.definition == before.definition && self.ids == before.ids {
            return false;
        }
        self.undo.push(before);
        self.redo.clear();
        true
    }
}

fn phase_events(definition: &MacroDefinition, phase: usize) -> &Vec<MacroEvent> {
    match phase {
        0 => &definition.start,
        1 => &definition.cycle,
        _ => &definition.finish,
    }
}

fn phase_events_mut(definition: &mut MacroDefinition, phase: usize) -> &mut Vec<MacroEvent> {
    match phase {
        0 => &mut definition.start,
        1 => &mut definition.cycle,
        _ => &mut definition.finish,
    }
}

fn fresh_ids(next: &mut usize, count: usize) -> Vec<usize> {
    (0..count).map(|_| fresh_id(next)).collect()
}

fn fresh_id(next: &mut usize) -> usize {
    let id = *next;
    *next += 1;
    id
}

fn reconcile_ids(
    old: &[MacroEvent],
    ids: &[usize],
    new: &[MacroEvent],
    next: &mut usize,
) -> Vec<usize> {
    let prefix = old
        .iter()
        .zip(new)
        .take_while(|(old, new)| old == new)
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(old, new)| old == new)
        .count();
    let mut available: HashMap<&MacroEvent, VecDeque<usize>> = HashMap::new();
    for (event, id) in old[prefix..old.len() - suffix]
        .iter()
        .zip(&ids[prefix..ids.len() - suffix])
    {
        available.entry(event).or_default().push_back(*id);
    }
    let mut result = ids[..prefix].to_vec();
    for event in &new[prefix..new.len() - suffix] {
        let id = available
            .get_mut(event)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| fresh_id(next));
        result.push(id);
    }
    result.extend_from_slice(&ids[ids.len() - suffix..]);
    result
}

fn track_input(held: &mut BTreeSet<MacroInput>, event: &MacroEvent) {
    match event {
        MacroEvent::Down(input) => {
            held.insert(*input);
        }
        MacroEvent::Up(input) => {
            held.remove(input);
        }
        MacroEvent::Delay(_) | MacroEvent::Wheel { .. } => {}
    }
}

fn compact_click(events: &[MacroEvent], index: usize) -> Option<(usize, RowKind)> {
    let MacroEvent::Down(input) = events.get(index)? else {
        return None;
    };
    let (up, hold_ms) = match events.get(index + 1)? {
        MacroEvent::Delay(millis) => (index + 2, *millis),
        _ => (index + 1, 0),
    };
    if events.get(up)? != &MacroEvent::Up(*input) {
        return None;
    }
    let wait_ms = match events.get(up + 1) {
        Some(MacroEvent::Delay(millis)) => Some(*millis),
        _ => None,
    };
    Some((
        up + 1 + usize::from(wait_ms.is_some()),
        RowKind::Click {
            input: *input,
            hold_ms,
            wait_ms,
        },
    ))
}

fn check_delay(millis: u64) -> Result<(), String> {
    if millis > MAX_DELAY_MS {
        Err("Delay exceeds one day".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openlogi_core::macros::MacroMode;

    fn key(scan_code: u16) -> MacroInput {
        MacroInput::Key {
            scan_code,
            extended: false,
        }
    }

    fn definition(cycle: Vec<MacroEvent>) -> MacroDefinition {
        MacroDefinition {
            cycle,
            ..MacroDefinition::example()
        }
    }

    fn assert_lossless(editor: &Editor, phase: usize) {
        let mut end = 0;
        let mut recovered = Vec::new();
        for row in editor.rows(phase, false) {
            assert_eq!(row.range.start, end);
            assert_eq!(row.id, editor.ids[phase][end]);
            recovered.extend_from_slice(&editor.events(phase)[row.range.clone()]);
            end = row.range.end;
        }
        assert_eq!(end, editor.events(phase).len());
        assert_eq!(recovered, editor.events(phase));
    }

    #[test]
    fn sample_is_five_clicks_or_nineteen_raw_events_without_mutation() {
        let definition = MacroDefinition::example();
        let editor = Editor::new(definition.clone());
        let original_ids = editor.ids.clone();
        let compact = editor.rows(1, false);
        assert_eq!(compact.len(), 5);
        assert_eq!(
            compact
                .iter()
                .map(|row| row.range.clone())
                .collect::<Vec<_>>(),
            vec![0..4, 4..8, 8..12, 12..16, 16..19]
        );
        for (index, row) in compact.iter().enumerate() {
            assert_eq!(
                row.kind,
                RowKind::Click {
                    input: key(u16::try_from(index + 2).unwrap()),
                    hold_ms: 50,
                    wait_ms: (index < 4).then_some(50),
                }
            );
        }
        let detailed = editor.rows(1, true);
        assert_eq!(detailed.len(), 19);
        for (index, row) in detailed.iter().enumerate() {
            assert_eq!(row.id, editor.ids[1][index]);
            assert_eq!(row.range, index..index + 1);
            assert_eq!(row.kind, RowKind::Event(definition.cycle[index].clone()));
        }
        assert_lossless(&editor, 1);
        assert_eq!(editor.definition, definition);
        assert_eq!(editor.ids, original_ids);
        assert!(!editor.is_dirty());
        assert!(!editor.has_undo());
    }

    #[test]
    fn omitted_and_explicit_zero_delays_and_mouse_clicks_stay_distinct() {
        for input in [
            key(30),
            MacroInput::Left,
            MacroInput::Right,
            MacroInput::Middle,
            MacroInput::Back,
            MacroInput::Forward,
        ] {
            for hold in [None, Some(0), Some(25)] {
                for wait in [None, Some(0), Some(75)] {
                    let mut raw = vec![MacroEvent::Down(input)];
                    raw.extend(hold.map(MacroEvent::Delay));
                    raw.push(MacroEvent::Up(input));
                    raw.extend(wait.map(MacroEvent::Delay));
                    let editor = Editor::new(definition(raw.clone()));
                    let rows = editor.rows(1, false);
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].range, 0..raw.len());
                    assert_eq!(
                        rows[0].kind,
                        RowKind::Click {
                            input,
                            hold_ms: hold.unwrap_or(0),
                            wait_ms: wait,
                        }
                    );
                    assert_eq!(editor.events(1), raw);
                    assert_lossless(&editor, 1);
                }
            }
        }
    }

    #[test]
    fn chords_repeated_downs_wheels_and_multiple_hold_delays_remain_raw() {
        let a = key(30);
        let b = key(48);
        let cases = [
            vec![
                MacroEvent::Down(a),
                MacroEvent::Down(b),
                MacroEvent::Up(b),
                MacroEvent::Up(a),
            ],
            vec![
                MacroEvent::Down(a),
                MacroEvent::Down(a),
                MacroEvent::Up(a),
                MacroEvent::Up(a),
            ],
            vec![
                MacroEvent::Down(a),
                MacroEvent::Wheel { x: -120, y: 240 },
                MacroEvent::Up(a),
            ],
            vec![
                MacroEvent::Down(a),
                MacroEvent::Delay(1),
                MacroEvent::Delay(2),
                MacroEvent::Up(a),
            ],
            vec![MacroEvent::Down(a), MacroEvent::Delay(1), MacroEvent::Up(b)],
            vec![MacroEvent::Up(a), MacroEvent::Delay(0), MacroEvent::Down(b)],
        ];
        for raw in cases {
            let editor = Editor::new(definition(raw.clone()));
            let rows = editor.rows(1, false);
            assert_eq!(rows.len(), raw.len());
            assert!(rows.iter().all(|row| matches!(row.kind, RowKind::Event(_))));
            assert_lossless(&editor, 1);
        }
    }

    #[test]
    fn repeated_clicks_keep_distinct_ids_and_extended_keys_must_match() {
        let a = key(30);
        let extended = MacroInput::Key {
            scan_code: 30,
            extended: true,
        };
        let raw = vec![
            MacroEvent::Down(a),
            MacroEvent::Up(a),
            MacroEvent::Down(a),
            MacroEvent::Delay(0),
            MacroEvent::Up(a),
            MacroEvent::Down(a),
            MacroEvent::Up(extended),
        ];
        let editor = Editor::new(definition(raw));
        let rows = editor.rows(1, false);
        assert_eq!(rows.len(), 4);
        assert_ne!(rows[0].id, rows[1].id);
        assert_eq!(rows[0].range, 0..2);
        assert_eq!(rows[1].range, 2..5);
        assert!(matches!(rows[2].kind, RowKind::Event(MacroEvent::Down(_))));
        assert!(matches!(rows[3].kind, RowKind::Event(MacroEvent::Up(_))));
        assert_lossless(&editor, 1);
    }

    #[test]
    fn cross_phase_holds_and_nested_clicks_are_not_compacted() {
        let a = key(30);
        let b = key(48);
        let definition = MacroDefinition {
            mode: MacroMode::Sequence,
            start: vec![MacroEvent::Down(a)],
            cycle: vec![
                MacroEvent::Down(b),
                MacroEvent::Delay(10),
                MacroEvent::Up(b),
            ],
            finish: vec![
                MacroEvent::Delay(20),
                MacroEvent::Up(a),
                MacroEvent::Down(b),
                MacroEvent::Up(b),
            ],
            ..definition(Vec::new())
        };
        let mut editor = Editor::new(definition.clone());
        assert_eq!(editor.rows(0, false).len(), 1);
        assert_eq!(editor.rows(1, false).len(), 3);
        let finish = editor.rows(2, false);
        assert_eq!(finish.len(), 3);
        assert_eq!(finish[2].range, 2..4);
        assert!(matches!(finish[2].kind, RowKind::Click { .. }));
        let row = editor.rows(0, true)[0].clone();
        assert_eq!(
            editor.set_hold(0, &row, 25).unwrap_err(),
            "Select an isolated click in the same phase"
        );
        assert_eq!(editor.definition, definition);
        for phase in 0..3 {
            assert_lossless(&editor, phase);
        }
        let all: Vec<_> = editor.ids.iter().flatten().copied().collect();
        assert_eq!(
            all.iter().copied().collect::<BTreeSet<_>>().len(),
            all.len()
        );
    }

    #[test]
    fn surplus_delays_and_wheels_are_never_absorbed() {
        let a = key(30);
        let editor = Editor::new(definition(vec![
            MacroEvent::Delay(9),
            MacroEvent::Down(a),
            MacroEvent::Up(a),
            MacroEvent::Delay(0),
            MacroEvent::Delay(7),
            MacroEvent::Wheel { x: 120, y: -120 },
        ]));
        let rows = editor.rows(1, false);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].range, 1..4);
        assert_eq!(rows[2].kind, RowKind::Event(MacroEvent::Delay(7)));
        assert_eq!(
            rows[3].kind,
            RowKind::Event(MacroEvent::Wheel { x: 120, y: -120 })
        );
        assert_lossless(&editor, 1);
    }

    #[test]
    fn timing_edits_resolve_ids_after_moves_and_insert_omitted_holds_safely() {
        let a = key(30);
        let b = key(48);
        let mut editor = Editor::new(definition(vec![
            MacroEvent::Down(a),
            MacroEvent::Up(a),
            MacroEvent::Down(b),
            MacroEvent::Up(b),
        ]));
        let original = editor.snapshot();
        let a_id = editor.ids[1][0];
        let row = editor.rows(1, false)[0].clone();
        let up_id = editor.ids[1][1];
        assert!(!editor.set_hold(1, &row, 0).unwrap());
        assert!(!editor.has_undo());
        assert!(editor.move_ranges(1, slice::from_ref(&(0..2)), 4));
        assert!(editor.set_hold(1, &row, 30).unwrap());
        assert_eq!(
            editor.events(1),
            &[
                MacroEvent::Down(b),
                MacroEvent::Up(b),
                MacroEvent::Down(a),
                MacroEvent::Delay(30),
                MacroEvent::Up(a)
            ]
        );
        assert_eq!(editor.index(1, a_id), Some(2));
        assert_eq!(editor.index(1, up_id), Some(4));
        let delay_id = editor.ids[1][3];
        assert!(editor.set_hold(1, &row, 0).unwrap());
        assert_eq!(editor.ids[1][3], delay_id);
        assert_eq!(editor.events(1)[3], MacroEvent::Delay(0));
        assert!(editor.set_wait(1, &row, 0).unwrap());
        let wait_id = editor.ids[1][5];
        assert!(editor.set_wait(1, &row, 45).unwrap());
        assert_eq!(editor.ids[1][5], wait_id);
        assert!(editor.clear_wait(1, &row).unwrap());
        assert_eq!(editor.events(1).len(), 5);
        assert_eq!(editor.index(1, up_id), Some(4));
        for _ in 0..6 {
            assert!(editor.undo());
        }
        assert_eq!(editor.snapshot(), original);
        for _ in 0..6 {
            assert!(editor.redo());
        }
        assert_eq!(editor.index(1, delay_id), Some(3));
        assert_eq!(editor.index(1, wait_id), None);
        assert_lossless(&editor, 1);
    }

    #[test]
    fn wait_edits_preserve_neighbors_and_do_not_remove_surplus_delays() {
        let a = key(30);
        let mut editor = Editor::new(definition(vec![
            MacroEvent::Down(a),
            MacroEvent::Up(a),
            MacroEvent::Delay(10),
            MacroEvent::Delay(20),
            MacroEvent::Wheel { x: 0, y: 120 },
        ]));
        let original = editor.snapshot();
        let row = editor.rows(1, false)[0].clone();
        assert!(editor.clear_wait(1, &row).unwrap());
        assert_eq!(
            editor.events(1),
            &[
                MacroEvent::Down(a),
                MacroEvent::Up(a),
                MacroEvent::Delay(20),
                MacroEvent::Wheel { x: 0, y: 120 }
            ]
        );
        assert_eq!(
            editor.ids[1],
            vec![
                original.ids[1][0],
                original.ids[1][1],
                original.ids[1][3],
                original.ids[1][4]
            ]
        );
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), original);
    }

    #[test]
    fn detailed_delay_edits_follow_ids_and_deleted_rows_are_rejected() {
        let mut editor = Editor::new(definition(vec![
            MacroEvent::Delay(10),
            MacroEvent::Wheel { x: 0, y: 120 },
        ]));
        let row = editor.rows(1, true)[0].clone();
        assert!(editor.move_ranges(1, slice::from_ref(&(0..1)), 2));
        assert!(editor.set_wait(1, &row, MAX_DELAY_MS).unwrap());
        assert_eq!(
            editor.events(1),
            &[
                MacroEvent::Wheel { x: 0, y: 120 },
                MacroEvent::Delay(MAX_DELAY_MS),
            ]
        );
        assert_eq!(editor.index(1, row.id), Some(1));
        assert!(editor.clear_wait(1, &row).unwrap());
        let deleted = editor.snapshot();
        assert_eq!(
            editor.set_wait(1, &row, 0).unwrap_err(),
            "Select a current event in the same phase"
        );
        assert_eq!(editor.snapshot(), deleted);
        assert!(editor.undo());
        assert_eq!(editor.index(1, row.id), Some(1));
        assert!(editor.set_wait(1, &row, 0).unwrap());
        assert_eq!(editor.events(1)[1], MacroEvent::Delay(0));
    }

    #[test]
    fn uniform_wait_changes_sample_gaps_without_changing_holds_or_ids() {
        let mut editor = Editor::new(MacroDefinition::example());
        let before = editor.snapshot();
        assert!(editor.set_uniform_wait(75).unwrap());
        assert_eq!(editor.events(1).len(), 19);
        assert_eq!(editor.ids, before.ids);
        for (index, row) in editor.rows(1, false).iter().enumerate() {
            assert_eq!(
                row.kind,
                RowKind::Click {
                    input: key(u16::try_from(index + 2).unwrap()),
                    hold_ms: 50,
                    wait_ms: (index < 4).then_some(75),
                }
            );
        }
        assert_eq!(editor.definition.interval_ms, before.definition.interval_ms);
        assert_eq!(editor.baseline, before.definition);
        let after = editor.snapshot();
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
        assert!(!editor.has_undo());
        assert!(editor.redo());
        assert_eq!(editor.snapshot(), after);
        assert!(!editor.set_uniform_wait(75).unwrap());
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
        assert!(!editor.has_undo());
    }

    #[test]
    fn uniform_wait_across_phases_inserts_gaps_preserves_zero_holds_and_is_one_edit() {
        let a = key(30);
        let b = key(48);
        let definition = MacroDefinition {
            start: vec![
                MacroEvent::Delay(0),
                MacroEvent::Down(a),
                MacroEvent::Delay(11),
                MacroEvent::Up(a),
                MacroEvent::Wheel { x: 0, y: 120 },
                MacroEvent::Down(b),
                MacroEvent::Up(b),
            ],
            cycle: vec![
                MacroEvent::Down(a),
                MacroEvent::Up(a),
                MacroEvent::Down(a),
                MacroEvent::Delay(0),
                MacroEvent::Up(a),
                MacroEvent::Delay(0),
            ],
            finish: vec![
                MacroEvent::Delay(2),
                MacroEvent::Down(b),
                MacroEvent::Delay(13),
                MacroEvent::Up(b),
            ],
            ..definition(Vec::new())
        };
        let mut editor = Editor::new(definition);
        let before = editor.snapshot();
        assert!(editor.set_uniform_wait(40).unwrap());
        assert_eq!(
            editor.events(0),
            &[
                MacroEvent::Delay(40),
                MacroEvent::Down(a),
                MacroEvent::Delay(11),
                MacroEvent::Up(a),
                MacroEvent::Delay(40),
                MacroEvent::Wheel { x: 0, y: 120 },
                MacroEvent::Down(b),
                MacroEvent::Up(b),
            ]
        );
        assert_eq!(
            editor.events(1),
            &[
                MacroEvent::Down(a),
                MacroEvent::Up(a),
                MacroEvent::Delay(40),
                MacroEvent::Down(a),
                MacroEvent::Delay(0),
                MacroEvent::Up(a),
                MacroEvent::Delay(40),
            ]
        );
        assert_eq!(
            editor.events(2),
            &[
                MacroEvent::Delay(40),
                MacroEvent::Down(b),
                MacroEvent::Delay(13),
                MacroEvent::Up(b),
            ]
        );
        let original_ids: BTreeSet<_> = before.ids.iter().flatten().copied().collect();
        for phase in 0..3 {
            let retained: Vec<_> = editor.ids[phase]
                .iter()
                .copied()
                .filter(|id| original_ids.contains(id))
                .collect();
            assert_eq!(retained, before.ids[phase]);
            assert_lossless(&editor, phase);
        }
        let all_ids: BTreeSet<_> = editor.ids.iter().flatten().copied().collect();
        assert_eq!(all_ids.len(), original_ids.len() + 2);
        assert_eq!(editor.definition.interval_ms, before.definition.interval_ms);
        let after = editor.snapshot();
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
        assert!(!editor.has_undo());
        assert!(editor.redo());
        assert_eq!(editor.snapshot(), after);
        let ids = editor.ids.clone();
        assert!(editor.set_uniform_wait(0).unwrap());
        assert_eq!(editor.ids, ids);
        let rows = editor.rows(1, false);
        let zero_wait = RowKind::Click {
            input: a,
            hold_ms: 0,
            wait_ms: Some(0),
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, zero_wait);
        assert_eq!(rows[1].kind, zero_wait);
        assert_eq!(editor.events(0)[2], MacroEvent::Delay(11));
        assert_eq!(editor.events(1)[4], MacroEvent::Delay(0));
        assert_eq!(editor.events(2)[2], MacroEvent::Delay(13));
    }

    #[test]
    fn uniform_wait_preserves_chord_and_cross_phase_hold_durations() {
        let a = key(30);
        let b = key(48);
        let definition = MacroDefinition {
            start: vec![
                MacroEvent::Down(a),
                MacroEvent::Delay(7),
                MacroEvent::Down(b),
                MacroEvent::Delay(11),
                MacroEvent::Up(b),
            ],
            cycle: vec![
                MacroEvent::Delay(13),
                MacroEvent::Wheel { x: 0, y: 120 },
                MacroEvent::Down(b),
                MacroEvent::Delay(17),
                MacroEvent::Up(b),
                MacroEvent::Up(a),
                MacroEvent::Delay(0),
                MacroEvent::Down(b),
                MacroEvent::Up(b),
            ],
            finish: vec![MacroEvent::Delay(19)],
            ..definition(Vec::new())
        };
        let mut editor = Editor::new(definition.clone());
        let ids = editor.ids.clone();
        assert!(editor.set_uniform_wait(40).unwrap());
        assert_eq!(editor.events(0), definition.start);
        let mut cycle = definition.cycle.clone();
        cycle[6] = MacroEvent::Delay(40);
        assert_eq!(editor.events(1), cycle);
        assert_eq!(editor.events(2), &[MacroEvent::Delay(40)]);
        assert_eq!(editor.ids, ids);
        assert!(editor.undo());
        assert_eq!(editor.definition, definition);
        assert_eq!(editor.ids, ids);
    }

    #[test]
    fn uniform_zero_wait_inserts_an_explicit_gap_without_materializing_zero_holds() {
        let a = key(30);
        let mut editor = Editor::new(definition(vec![
            MacroEvent::Down(a),
            MacroEvent::Up(a),
            MacroEvent::Down(a),
            MacroEvent::Up(a),
        ]));
        let before = editor.snapshot();
        assert!(editor.set_uniform_wait(0).unwrap());
        assert_eq!(
            editor.events(1),
            &[
                MacroEvent::Down(a),
                MacroEvent::Up(a),
                MacroEvent::Delay(0),
                MacroEvent::Down(a),
                MacroEvent::Up(a),
            ]
        );
        assert_eq!(&editor.ids[1][..2], &before.ids[1][..2]);
        assert_eq!(&editor.ids[1][3..], &before.ids[1][2..]);
        let inserted_id = editor.ids[1][2];
        assert!(!before.ids[1].contains(&inserted_id));
        let rows = editor.rows(1, false);
        assert_eq!(
            rows[0].kind,
            RowKind::Click {
                input: a,
                hold_ms: 0,
                wait_ms: Some(0)
            }
        );
        assert_eq!(
            rows[1].kind,
            RowKind::Click {
                input: a,
                hold_ms: 0,
                wait_ms: None
            }
        );
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
        assert!(!editor.has_undo());
        assert!(editor.redo());
        assert_eq!(editor.ids[1][2], inserted_id);
    }

    #[test]
    fn uniform_wait_noops_and_invalid_values_keep_redo_and_do_not_add_trailing_waits() {
        let a = key(30);
        let mut editor = Editor::new(definition(vec![MacroEvent::Down(a), MacroEvent::Up(a)]));
        let before = editor.snapshot();
        assert!(!editor.set_uniform_wait(0).unwrap());
        assert!(!editor.set_uniform_wait(MAX_DELAY_MS).unwrap());
        assert_eq!(editor.snapshot(), before);
        assert!(!editor.has_undo());
        assert!(editor.insert(1, 0, vec![MacroEvent::Delay(3)]));
        assert!(editor.undo());
        assert!(!editor.set_uniform_wait(10).unwrap());
        assert_eq!(
            editor.set_uniform_wait(MAX_DELAY_MS + 1).unwrap_err(),
            "Delay exceeds one day"
        );
        assert_eq!(editor.snapshot(), before);
        assert!(editor.has_redo());
        assert!(editor.redo());
        let redo_ids = editor.ids.clone();
        assert!(editor.set_uniform_wait(0).unwrap());
        assert_eq!(
            editor.events(1),
            &[MacroEvent::Delay(0), MacroEvent::Down(a), MacroEvent::Up(a),]
        );
        assert_eq!(editor.ids, redo_ids);
        let mut empty = Editor::new(definition(Vec::new()));
        assert!(!empty.set_uniform_wait(10).unwrap());
        assert!(!empty.has_undo());
    }

    #[test]
    fn invalid_timing_targets_and_excessive_delays_leave_history_untouched() {
        let a = key(30);
        let mut editor = Editor::new(definition(vec![
            MacroEvent::Down(a),
            MacroEvent::Wheel { x: 0, y: 120 },
            MacroEvent::Up(a),
            MacroEvent::Down(a),
            MacroEvent::Up(a),
        ]));
        let before = editor.snapshot();
        let rows = editor.rows(1, true);
        assert_eq!(
            editor.set_hold(1, &rows[0], 10).unwrap_err(),
            "Select an isolated click in the same phase"
        );
        assert_eq!(
            editor.set_wait(1, &rows[1], 10).unwrap_err(),
            "Select an isolated click in the same phase"
        );
        assert_eq!(
            editor.set_hold(1, &rows[3], MAX_DELAY_MS + 1).unwrap_err(),
            "Delay exceeds one day"
        );
        assert_eq!(
            editor.set_wait(1, &rows[3], u64::MAX).unwrap_err(),
            "Delay exceeds one day"
        );
        assert_eq!(
            editor.set_hold(2, &rows[3], 10).unwrap_err(),
            "Select an isolated click in the same phase"
        );
        assert_eq!(
            editor.set_wait(3, &rows[3], 10).unwrap_err(),
            "Select a current event in the same phase"
        );
        assert_eq!(editor.snapshot(), before);
        assert!(!editor.has_undo());
    }

    #[test]
    fn disjoint_moves_preserve_every_raw_event_and_identity_through_history() {
        let mut editor = Editor::new(definition((1..=8).map(MacroEvent::Delay).collect()));
        let before = editor.snapshot();
        assert!(editor.move_ranges(1, &[5..7, 1..3], 8));
        assert_eq!(
            editor.events(1),
            &[
                MacroEvent::Delay(1),
                MacroEvent::Delay(4),
                MacroEvent::Delay(5),
                MacroEvent::Delay(8),
                MacroEvent::Delay(2),
                MacroEvent::Delay(3),
                MacroEvent::Delay(6),
                MacroEvent::Delay(7)
            ]
        );
        assert_eq!(editor.ids[1], vec![0, 3, 4, 7, 1, 2, 5, 6]);
        let after = editor.snapshot();
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
        assert!(editor.redo());
        assert_eq!(editor.snapshot(), after);
        assert!(!editor.move_ranges(1, slice::from_ref(&(4..8)), 6));
        assert_eq!(editor.snapshot(), after);
        assert!(editor.move_ranges(1, slice::from_ref(&(4..8)), 0));
        assert_eq!(editor.ids[1], vec![1, 2, 5, 6, 0, 3, 4, 7]);
    }

    #[test]
    fn compact_row_copy_delete_and_move_use_the_entire_raw_range() {
        let mut editor = Editor::new(MacroDefinition::example());
        let original = editor.snapshot();
        let range = editor.rows(1, false)[1].range.clone();
        assert!(editor.copy_ranges(1, slice::from_ref(&range), 19));
        assert_eq!(&editor.events(1)[19..], &original.definition.cycle[4..8]);
        assert_eq!(&editor.ids[1][..19], &original.ids[1]);
        assert!(
            editor.ids[1][19..]
                .iter()
                .all(|id| !original.ids[1].contains(id))
        );
        let copied_ids = editor.ids[1][19..].to_vec();
        assert!(editor.move_ranges(1, slice::from_ref(&(19..23)), 0));
        assert_eq!(&editor.ids[1][..4], &copied_ids);
        assert!(editor.delete_ranges(1, slice::from_ref(&(0..4))));
        assert_eq!(editor.snapshot(), original);
        assert!(!editor.is_dirty());
        for _ in 0..3 {
            assert!(editor.undo());
        }
        assert_eq!(editor.snapshot(), original);
        for _ in 0..3 {
            assert!(editor.redo());
        }
        assert_eq!(editor.snapshot(), original);
    }

    #[test]
    fn replacements_keep_neighbors_and_surviving_edge_ids_and_undo_atomically() {
        let a = key(30);
        let b = key(48);
        let mut editor = Editor::new(definition(vec![
            MacroEvent::Wheel { x: 0, y: 120 },
            MacroEvent::Down(a),
            MacroEvent::Up(a),
            MacroEvent::Delay(10),
            MacroEvent::Down(b),
            MacroEvent::Up(b),
        ]));
        let before = editor.snapshot();
        assert!(editor.replace_range(
            1,
            1..3,
            vec![
                MacroEvent::Down(a),
                MacroEvent::Delay(20),
                MacroEvent::Up(a),
            ]
        ));
        assert_eq!(
            editor.events(1),
            &[
                MacroEvent::Wheel { x: 0, y: 120 },
                MacroEvent::Down(a),
                MacroEvent::Delay(20),
                MacroEvent::Up(a),
                MacroEvent::Delay(10),
                MacroEvent::Down(b),
                MacroEvent::Up(b),
            ]
        );
        assert_eq!(editor.index(1, before.ids[1][1]), Some(1));
        assert_eq!(editor.index(1, before.ids[1][2]), Some(3));
        assert_eq!(&editor.ids[1][4..], &before.ids[1][3..]);
        let after = editor.snapshot();
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
        assert!(editor.redo());
        assert_eq!(editor.snapshot(), after);
        assert!(editor.replace_range(
            1,
            1..4,
            vec![
                MacroEvent::Down(MacroInput::Left),
                MacroEvent::Delay(0),
                MacroEvent::Up(MacroInput::Left),
            ]
        ));
        assert_eq!(editor.ids, after.ids);
        assert!(!editor.replace_range(1, 1..2, vec![MacroEvent::Down(MacroInput::Left)]));
        let edited = editor.snapshot();
        assert!(!editor.replace_range(1, 6..8, Vec::new()));
        assert!(!editor.replace_range(3, 0..0, vec![MacroEvent::Delay(1)]));
        assert_eq!(editor.snapshot(), edited);
        assert!(editor.replace_range(1, 1..4, Vec::new()));
        assert_eq!(editor.index(1, before.ids[1][1]), None);
        assert!(editor.replace_range(1, 1..1, vec![MacroEvent::Delay(5)]));
        assert_eq!(editor.events(1)[1], MacroEvent::Delay(5));
        assert!(!after.ids[1].contains(&editor.ids[1][1]));
    }

    #[test]
    fn overlapping_ranges_are_a_union_and_invalid_ranges_are_atomic() {
        let mut editor = Editor::new(definition((0..6).map(MacroEvent::Delay).collect()));
        let before = editor.snapshot();
        assert!(editor.copy_ranges(1, &[1..4, 2..5, 1..4], 0));
        assert_eq!(
            &editor.events(1)[..4],
            &[
                MacroEvent::Delay(1),
                MacroEvent::Delay(2),
                MacroEvent::Delay(3),
                MacroEvent::Delay(4)
            ]
        );
        assert!(editor.undo());
        assert!(editor.delete_ranges(1, &[1..4, 2..5]));
        assert_eq!(
            editor.events(1),
            &[MacroEvent::Delay(0), MacroEvent::Delay(5)]
        );
        assert!(editor.undo());
        assert!(!editor.delete_ranges(1, &[0..1, 5..7]));
        let reversed = Range { start: 3, end: 2 };
        assert!(!editor.delete_ranges(1, slice::from_ref(&reversed)));
        assert!(!editor.copy_ranges(1, slice::from_ref(&(0..2)), 7));
        assert!(!editor.move_ranges(1, slice::from_ref(&(0..2)), 7));
        assert!(!editor.reorder(1, &[0, 1, 2, 3, 4, 4]));
        assert!(!editor.reorder(1, &[0, 1, 2, 3, 4, 6]));
        assert!(!editor.reorder(1, &[0, 1]));
        assert!(!editor.insert(3, 0, vec![MacroEvent::Delay(1)]));
        assert!(!editor.delete_ranges(3, slice::from_ref(&(0..0))));
        assert!(!editor.reorder(3, &[]));
        assert!(editor.events(3).is_empty());
        assert!(editor.rows(3, false).is_empty());
        assert_eq!(editor.index(3, 0), None);
        assert_eq!(editor.snapshot(), before);
        assert!(!editor.has_undo());
        assert!(editor.has_redo());
    }

    #[test]
    fn save_points_track_content_and_history_restores_all_three_phases() {
        let mut editor = Editor::new(MacroDefinition::example());
        let initial = editor.snapshot();
        assert!(editor.change(|definition| {
            definition.name = "sequence".into();
            definition.mode = MacroMode::Sequence;
            definition.interval_ms = 77;
            definition.start = vec![MacroEvent::Down(key(30))];
            definition.finish = vec![MacroEvent::Up(key(30))];
            definition.set_uniform_delay(12);
        }));
        assert_eq!(editor.ids[1], initial.ids[1]);
        assert!(editor.is_dirty());
        editor.mark_saved();
        let saved = editor.snapshot();
        assert!(!editor.is_dirty());
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), initial);
        assert_eq!(editor.baseline, saved.definition);
        assert!(editor.is_dirty());
        assert!(editor.redo());
        assert_eq!(editor.snapshot(), saved);
        assert!(!editor.is_dirty());
    }

    #[test]
    fn change_reconciles_insertions_without_losing_repeated_event_ids() {
        let mut editor = Editor::new(definition(vec![
            MacroEvent::Delay(1),
            MacroEvent::Delay(2),
            MacroEvent::Delay(2),
            MacroEvent::Delay(3),
        ]));
        let before = editor.snapshot();
        assert!(editor.change(|definition| {
            definition
                .cycle
                .insert(1, MacroEvent::Wheel { x: 120, y: 0 });
            definition.cycle.push(MacroEvent::Delay(4));
        }));
        assert_eq!(editor.ids[1][0], before.ids[1][0]);
        assert_eq!(&editor.ids[1][2..5], &before.ids[1][1..]);
        assert!(!before.ids[1].contains(&editor.ids[1][1]));
        assert!(!before.ids[1].contains(&editor.ids[1][5]));
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
    }

    #[test]
    fn noops_retain_redo_and_branching_never_recycles_abandoned_ids() {
        let mut editor = Editor::new(definition(vec![MacroEvent::Delay(1)]));
        assert!(editor.insert(1, 1, vec![MacroEvent::Delay(2)]));
        let abandoned = editor.ids[1][1];
        assert!(editor.undo());
        assert!(!editor.change(|_| {}));
        assert!(!editor.insert(1, 0, Vec::new()));
        assert!(!editor.delete_ranges(1, slice::from_ref(&(0..0))));
        assert!(!editor.move_ranges(1, slice::from_ref(&(0..1)), 0));
        assert!(!editor.reorder(1, &[0]));
        assert!(editor.has_redo());
        assert!(editor.redo());
        assert_eq!(editor.ids[1][1], abandoned);
        assert!(editor.undo());
        assert!(editor.insert(1, 1, vec![MacroEvent::Delay(2)]));
        assert_ne!(editor.ids[1][1], abandoned);
        assert!(!editor.has_redo());
        assert!(!editor.redo());
        assert_eq!(editor.index(1, abandoned), None);
    }

    #[test]
    fn equal_events_can_reorder_identity_without_making_content_dirty() {
        let mut editor = Editor::new(definition(vec![MacroEvent::Delay(1), MacroEvent::Delay(1)]));
        let before = editor.snapshot();
        assert!(editor.reorder(1, &[1, 0]));
        assert_eq!(editor.ids[1], vec![1, 0]);
        assert!(!editor.is_dirty());
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
        assert!(editor.redo());
        assert_eq!(editor.ids[1], vec![1, 0]);
    }

    #[test]
    fn phase_local_range_operations_leave_other_phases_untouched() {
        let definition = MacroDefinition {
            start: vec![MacroEvent::Delay(1), MacroEvent::Delay(2)],
            cycle: vec![MacroEvent::Delay(3), MacroEvent::Delay(4)],
            finish: vec![MacroEvent::Delay(5), MacroEvent::Delay(6)],
            ..definition(Vec::new())
        };
        for phase in 0..3 {
            let mut editor = Editor::new(definition.clone());
            let before = editor.snapshot();
            assert!(editor.move_ranges(phase, slice::from_ref(&(0..1)), 2));
            assert_eq!(
                editor.ids[phase],
                vec![before.ids[phase][1], before.ids[phase][0]]
            );
            for other in 0..3 {
                if other != phase {
                    assert_eq!(
                        editor.events(other),
                        phase_events(&before.definition, other)
                    );
                    assert_eq!(editor.ids[other], before.ids[other]);
                }
            }
            assert!(editor.undo());
            assert_eq!(editor.snapshot(), before);
            assert!(editor.copy_ranges(phase, &[0..1, 1..2], 2));
            assert_eq!(&editor.events(phase)[..2], &editor.events(phase)[2..]);
            assert!(editor.undo());
            assert_eq!(editor.snapshot(), before);
            assert!(editor.delete_ranges(phase, &[0..1, 1..2]));
            assert!(editor.events(phase).is_empty());
            assert!(editor.undo());
            assert_eq!(editor.snapshot(), before);
        }
    }

    #[test]
    fn long_sequence_projects_and_reorders_without_losing_events_or_ids() {
        let a = key(30);
        let mut raw = Vec::new();
        for millis in 0..25_000 {
            raw.extend([
                MacroEvent::Down(a),
                MacroEvent::Delay(millis),
                MacroEvent::Up(a),
                MacroEvent::Delay(0),
            ]);
        }
        let mut editor = Editor::new(definition(raw));
        let before = editor.snapshot();
        assert_eq!(editor.events(1).len(), 100_000);
        assert_eq!(editor.rows(1, false).len(), 25_000);
        assert_eq!(editor.rows(1, true).len(), 100_000);
        assert_lossless(&editor, 1);
        assert!(editor.move_ranges(1, &[0..4, 49_996..50_000], 100_000));
        assert_eq!(
            &editor.ids[1][99_992..],
            &[0, 1, 2, 3, 49_996, 49_997, 49_998, 49_999]
        );
        assert_eq!(editor.rows(1, false).len(), 25_000);
        assert_eq!(
            editor.ids[1].iter().copied().collect::<BTreeSet<_>>().len(),
            100_000
        );
        assert_lossless(&editor, 1);
        assert!(editor.undo());
        assert_eq!(editor.snapshot(), before);
        assert!(editor.redo());
        assert_eq!(editor.events(1).len(), 100_000);
    }
}
