//! A seat emits one down on the first device press and one up on the last
//! release. Device removal, suspension and nested focus loss close sequences
//! through the same queue as real releases, before any new presses.

use tessera_primitives::input::{ButtonState, InputEvent};

pub(super) struct SeatKeys<D>(Vec<(D, u32)>);

impl<D> Default for SeatKeys<D> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<D: PartialEq> SeatKeys<D> {
    pub(super) fn update(
        &mut self,
        device: D,
        code: u32,
        state: ButtonState,
        out: &mut Vec<InputEvent>,
    ) {
        let held = self
            .0
            .iter()
            .position(|(owner, key)| *key == code && *owner == device);
        match (state, held) {
            (ButtonState::Pressed, None) => {
                let first = !self.0.iter().any(|(_, key)| *key == code);
                self.0.push((device, code));
                if first {
                    out.push(InputEvent::Key { code, state });
                }
            }
            (ButtonState::Released, Some(i)) => self.release(i, out),
            _ => {} // duplicate down or late up after teardown
        }
    }

    fn release(&mut self, index: usize, out: &mut Vec<InputEvent>) {
        let (_, code) = self.0.remove(index);
        if !self.0.iter().any(|(_, key)| *key == code) {
            out.push(InputEvent::Key {
                code,
                state: ButtonState::Released,
            });
        }
    }

    pub(super) fn remove_device(&mut self, device: &D, out: &mut Vec<InputEvent>) {
        for i in (0..self.0.len()).rev() {
            if &self.0[i].0 == device {
                self.release(i, out);
            }
        }
    }

    /// Inactive iterations discard their input batch. Keep only the ups
    /// owed to previously delivered downs. Never replay a press from a VT
    /// that no longer owns the seat, even after several inactive polls.
    pub(super) fn suspend(&mut self, queue: &mut Vec<InputEvent>) {
        self.release_all(queue);
        let mut seen = std::collections::HashSet::new();
        queue.retain(|event| match event {
            InputEvent::Key { code, state } => seen.insert(*code) && !state.is_pressed(),
            _ => false,
        });
    }

    pub(super) fn take_active(
        &mut self,
        active: bool,
        queue: &mut Vec<InputEvent>,
    ) -> Vec<InputEvent> {
        if active {
            std::mem::take(queue)
        } else {
            self.suspend(queue);
            Vec::new()
        }
    }

    pub(super) fn release_all(&mut self, out: &mut Vec<InputEvent>) {
        for i in (0..self.0.len()).rev() {
            self.release(i, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ButtonState::{Pressed, Released};
    use proptest::prelude::*;

    proptest! {
        // The oracle stores device membership as bit masks. It never looks at
        // the implementation's ledger. Only drained events reach the client.
        #[test]
        fn delivered_keys_follow_live_devices(
            ops in prop::collection::vec((0u8..10, 0u8..4, 0usize..8), 1..256)
        ) {
            let mut seat = SeatKeys::default();
            let mut owners = [0u8; 8];
            let mut visible = [false; 8];
            let mut queue = Vec::new();
            for (op, device, key) in ops.into_iter().chain([(8, 0, 0), (9, 0, 0)]) {
                let bit = 1 << device;
                match op {
                    0..=3 => {
                        owners[key] |= bit;
                        seat.update(device, key as u32, Pressed, &mut queue);
                    }
                    4..=5 => {
                        owners[key] &= !bit;
                        seat.update(device, key as u32, Released, &mut queue);
                    }
                    6 => {
                        for mask in &mut owners {
                            *mask &= !bit;
                        }
                        seat.remove_device(&device, &mut queue);
                    }
                    7 => {
                        owners.fill(0);
                        seat.suspend(&mut queue);
                    }
                    8 => {
                        owners.fill(0);
                        prop_assert!(seat.take_active(false, &mut queue).is_empty());
                    }
                    _ => {
                        for (code, state) in edges(&seat.take_active(true, &mut queue)) {
                            let down = &mut visible[code as usize];
                            prop_assert_ne!(*down, state.is_pressed(), "duplicate edge for {}", code);
                            *down = state.is_pressed();
                        }
                        prop_assert_eq!(visible, owners.map(|mask| mask != 0));
                    }
                }
            }
            prop_assert_eq!(visible, [false; 8]);
        }
    }

    fn edges(events: &[InputEvent]) -> Vec<(u32, ButtonState)> {
        events
            .iter()
            .map(|e| match *e {
                InputEvent::Key { code, state } => (code, state),
                _ => unreachable!(),
            })
            .collect()
    }

    #[test]
    fn inactive_polls_preserve_only_owed_releases_before_new_input() {
        let mut keys = SeatKeys::default();
        let mut queue = vec![];
        for code in [29, 56, 60] {
            keys.update(1, code, Pressed, &mut queue);
        }
        let down = keys.take_active(true, &mut queue);
        assert_eq!(down.len(), 3);
        keys.update(1, 60, Released, &mut queue);
        keys.update(1, 30, Pressed, &mut queue);
        keys.update(1, 30, Released, &mut queue);
        keys.update(1, 31, Pressed, &mut queue);
        keys.suspend(&mut queue);
        for _ in 0..4 {
            assert!(keys.take_active(false, &mut queue).is_empty());
        }
        keys.update(1, 125, Pressed, &mut queue);
        keys.update(1, 15, Pressed, &mut queue);
        assert_eq!(
            edges(&keys.take_active(true, &mut queue)),
            [
                (60, Released),
                (56, Released),
                (29, Released),
                (125, Pressed),
                (15, Pressed)
            ]
        );
        assert!(keys.take_active(true, &mut queue).is_empty());
    }

    #[test]
    fn unplug_releases_only_the_last_owner_even_without_device_key_ups() {
        let mut keys = SeatKeys::default();
        let mut events = vec![];
        keys.update(1, 29, Pressed, &mut events);
        keys.update(1, 29, Pressed, &mut events);
        keys.update(2, 29, Pressed, &mut events);
        keys.update(1, 56, Pressed, &mut events);
        keys.remove_device(&1, &mut events);
        keys.update(1, 29, Released, &mut events);
        assert_eq!(
            edges(&events),
            [(29, Pressed), (56, Pressed), (56, Released)]
        );
        keys.update(2, 29, Released, &mut events);
        keys.remove_device(&2, &mut events);
        assert_eq!(edges(&events)[3..], [(29, Released)]);
    }

    #[test]
    fn suspend_finishes_only_missing_releases_before_next_chord() {
        for released in 0..=3 {
            let mut keys = SeatKeys::default();
            let mut events = vec![];
            for code in [29, 56, 60] {
                keys.update((), code, Pressed, &mut events);
            }
            for code in [60, 56, 29].into_iter().take(released) {
                keys.update((), code, Released, &mut events);
            }
            keys.release_all(&mut events);
            keys.release_all(&mut events);
            keys.update((), 29, Released, &mut events);
            keys.update((), 125, Pressed, &mut events);
            keys.update((), 15, Pressed, &mut events);
            assert_eq!(
                edges(&events),
                [
                    (29, Pressed),
                    (56, Pressed),
                    (60, Pressed),
                    (60, Released),
                    (56, Released),
                    (29, Released),
                    (125, Pressed),
                    (15, Pressed)
                ]
            );
        }
    }
}
