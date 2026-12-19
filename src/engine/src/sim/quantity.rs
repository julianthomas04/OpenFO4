//! The count a quantity menu holds, shared by the Pip-Boy's drop menu and the container screen's
//! transfer menu: how it opens, where it is clamped and how a step moves it.

use super::inventory::ItemId;

/// How many units of a stack a quantity menu would move: a count between a smallest value and
/// the stack's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quantity {
    pub item: ItemId,
    max: u32,
    min: u32,
    value: u32,
}

impl Quantity {
    /// The menu opens at the whole stack.
    pub fn new(item: ItemId, max: u32, min: u32) -> Self {
        let max = max.max(1);
        Self {
            item,
            max,
            min: min.min(max),
            value: max,
        }
    }

    pub fn value(&self) -> u32 {
        self.value
    }

    /// The stack's size, the most the menu offers.
    pub fn max(&self) -> u32 {
        self.max
    }

    pub fn set(&mut self, value: u32) {
        self.value = value.clamp(self.min, self.max);
    }

    /// Moves the value by `delta`; a step down past zero lands on one.
    pub fn jump(&mut self, delta: i64) {
        if delta < 0 && delta.unsigned_abs() > u64::from(self.value) {
            self.value = 1.clamp(self.min, self.max);
        } else {
            let moved =
                (i64::from(self.value) + delta).clamp(i64::from(self.min), i64::from(self.max));
            self.value = moved as u32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quantity(max: u32) -> Quantity {
        Quantity::new(ItemId(1), max, 1)
    }

    #[test]
    fn the_menu_opens_at_the_whole_stack() {
        assert_eq!(quantity(9).value(), 9);
    }

    #[test]
    fn jumps_stay_between_one_and_the_stack_size() {
        let mut q = quantity(9);
        q.jump(1);
        assert_eq!(q.value(), 9);
        q.jump(-4);
        assert_eq!(q.value(), 5);
        q.jump(-100);
        assert_eq!(q.value(), 1);
        q.jump(100);
        assert_eq!(q.value(), 9);
    }

    #[test]
    fn a_stack_of_nothing_still_offers_one() {
        assert_eq!(quantity(0).value(), 1);
    }
}
