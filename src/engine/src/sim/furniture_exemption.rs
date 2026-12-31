//! What a character that occupies furniture is not stopped or pushed by: every collider of the
//! reference it occupies, and for the step at hand every collider its capsule overlaps. While the
//! seat lasts the controller applies no displacement the furniture clip did not ask for, and a
//! push-out of what the capsule already overlaps is one.
//!
//! Only colliders that truly overlap the capsule are exempt. A collider inside the controller's
//! skin and outside the capsule is not: the controller leaves the body at the skin's distance
//! from it and never pushes it away, and a move toward it must still stop at that distance.

use rapier3d::prelude::{Collider, ColliderHandle};

use super::collider_user_data::REF_BITS;

#[derive(Copy, Clone, Default)]
pub(super) struct Exemption<'a> {
    /// The packed reference bits of the occupied furniture; `None` while none of its colliders
    /// is loaded.
    reference: Option<u128>,
    /// The colliders the capsule overlaps at the start of the step.
    overlapped: &'a [ColliderHandle],
}

impl<'a> Exemption<'a> {
    pub(super) fn of_reference(self, reference: Option<u128>) -> Self {
        Self { reference, ..self }
    }

    pub(super) fn of_overlapped(self, overlapped: &'a [ColliderHandle]) -> Self {
        Self { overlapped, ..self }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.reference.is_none() && self.overlapped.is_empty()
    }

    pub(super) fn covers(&self, handle: ColliderHandle, collider: &Collider) -> bool {
        self.reference
            .is_some_and(|bits| collider.user_data & REF_BITS == bits)
            || self.overlapped.contains(&handle)
    }
}

#[cfg(test)]
mod tests {
    use rapier3d::prelude::*;

    use super::*;
    use crate::sim::collider_user_data::pack_ref;

    const OCCUPIED: u32 = 0x0A_0001;
    const OTHER: u32 = 0x0A_0002;

    fn reference(form_id: u32) -> u128 {
        pack_ref(form_id, 1)
    }

    fn collider_of(form_id: u32) -> Collider {
        ColliderBuilder::ball(1.0)
            .user_data(reference(form_id))
            .build()
    }

    fn handle(index: u32) -> ColliderHandle {
        ColliderHandle::from_raw_parts(index, 0)
    }

    #[test]
    fn nothing_is_exempt_by_default() {
        let exemption = Exemption::default();

        assert!(exemption.is_empty());
        assert!(!exemption.covers(handle(0), &collider_of(OTHER)));
    }

    #[test]
    fn a_collider_of_the_occupied_reference_is_exempt() {
        let exemption = Exemption::default().of_reference(Some(reference(OCCUPIED)));

        assert!(!exemption.is_empty());
        assert!(exemption.covers(handle(0), &collider_of(OCCUPIED)));
        assert!(!exemption.covers(handle(0), &collider_of(OTHER)));
    }

    #[test]
    fn an_overlapped_collider_is_exempt_whatever_its_reference() {
        let overlapped = [handle(3)];
        let exemption = Exemption::default().of_overlapped(&overlapped);

        assert!(!exemption.is_empty());
        assert!(exemption.covers(handle(3), &collider_of(OTHER)));
        assert!(!exemption.covers(handle(4), &collider_of(OTHER)));
    }

    #[test]
    fn the_reference_and_the_overlapped_colliders_are_exempt_together() {
        let overlapped = [handle(3)];
        let exemption = Exemption::default()
            .of_overlapped(&overlapped)
            .of_reference(Some(reference(OCCUPIED)));

        assert!(exemption.covers(handle(3), &collider_of(OTHER)));
        assert!(exemption.covers(handle(4), &collider_of(OCCUPIED)));
    }
}
