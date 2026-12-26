// MagicTutor fork: 水平标签栏双域宽分配与指针点击关闭冻结算法，对齐桌面浏览器多标签页压缩与连续关闭体验；退场条件：上游 DockArea 原生支持双域标签宽策略。
use nsh_core::prelude::*;

/// Width constraints for a horizontal tab bar. The active minimum is
/// also the crossover width shared by every tab before further compression.
#[derive(Clone, Debug, PartialEq, JsObject)]
pub struct DockTabSizing {
    /// Preferred width of each tab.
    pub preferred: f32,
    /// Minimum width of the active tab.
    pub min_active: f32,
    /// Minimum width of an inactive tab.
    pub min_inactive: f32,
    /// Space between adjacent tabs.
    pub gap: f32,
    /// Bar padding and trailing controls, excluded from tab allocation.
    pub reserved: f32,
}

impl DockTabSizing {
    /// Available bar width after a direct pointer close. Closing the
    /// trailing tab leaves the bar free to expand.
    pub fn after_pointer_close(&self, widths: &[f32], index: usize, active: usize) -> Option<f32> {
        if widths.len() <= 1 || index >= widths.len() - 1 {
            return None;
        }
        let removed = if index == active && widths[index] > widths[index + 1] {
            widths[index + 1]
        } else {
            widths[index]
        };
        Some(
            widths.iter().sum::<f32>() + self.gap * (widths.len() - 2) as f32 + self.reserved
                - removed,
        )
    }

    /// Allocate whole-point widths, preserving the active minimum in the
    /// narrow domain and assigning rounding remainder from left to right.
    pub fn widths(&self, count: usize, active: usize, bar_width: f32) -> Vec<f32> {
        if count == 0 {
            return Vec::new();
        }
        let active = active.min(count - 1);
        let inactive = self.min_inactive.max(0.0);
        let crossover = self.min_active.max(inactive);
        let preferred = self.preferred.max(crossover);
        let available = (bar_width - self.reserved - self.gap * (count - 1) as f32).floor();
        let minimum = crossover + inactive * (count - 1) as f32;
        let cross_total = crossover * count as f32;
        let narrow = available < cross_total;
        let (start, end) = if narrow {
            (minimum, cross_total)
        } else {
            (cross_total, preferred * count as f32)
        };
        let fraction = if end == start {
            1.0
        } else {
            ((available - start) / (end - start)).clamp(0.0, 1.0)
        };
        let ranges: Vec<_> = (0..count)
            .map(|index| {
                if narrow {
                    (
                        if index == active { crossover } else { inactive },
                        crossover,
                    )
                } else {
                    (crossover, preferred)
                }
            })
            .collect();
        let mut widths: Vec<_> = ranges
            .iter()
            .map(|(low, high)| (low + fraction * (high - low)).floor())
            .collect();
        if fraction > 0.0 && fraction < 1.0 {
            let mut remainder = available - widths.iter().sum::<f32>();
            for (width, (low, high)) in widths.iter_mut().zip(ranges) {
                if remainder >= 1.0 && low < high {
                    *width += 1.0;
                    remainder -= 1.0;
                }
            }
        }
        widths
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizing() -> DockTabSizing {
        DockTabSizing {
            preferred: 180.0,
            min_active: 40.0,
            min_inactive: 16.0,
            gap: 0.0,
            reserved: 0.0,
        }
    }

    #[test]
    fn spacious_tabs_stop_at_preferred_width() {
        assert_eq!(sizing().widths(3, 1, 1000.0), vec![180.0; 3]);
    }

    #[test]
    fn equal_width_domain_distributes_integer_remainder_from_left() {
        assert_eq!(sizing().widths(3, 1, 200.0), vec![67.0, 67.0, 66.0]);
    }

    #[test]
    fn narrow_domain_protects_active_and_allocates_remainder_only_to_inactive() {
        assert_eq!(sizing().widths(3, 0, 105.0), vec![40.0, 33.0, 32.0]);
        assert_eq!(sizing().widths(3, 2, 105.0), vec![33.0, 32.0, 40.0]);
    }

    #[test]
    fn reserved_action_and_gaps_are_not_distributed_to_tabs() {
        let mut policy = sizing();
        policy.gap = 4.0;
        policy.reserved = 20.0;
        assert_eq!(policy.widths(3, 0, 128.0), vec![40.0, 30.0, 30.0]);
    }

    #[test]
    fn below_minimum_keeps_controls_and_empty_bar_has_no_tabs() {
        assert_eq!(sizing().widths(3, 0, 0.0), vec![40.0, 16.0, 16.0]);
        assert!(sizing().widths(0, 0, 0.0).is_empty());
        assert_eq!(sizing().widths(1, 0, 10.0), vec![40.0]);
    }

    #[test]
    fn pointer_closure_preserves_next_close_target_in_equal_width_domain() {
        let policy = sizing();
        let widths = policy.widths(3, 0, 200.0);
        let frozen = policy.after_pointer_close(&widths, 0, 0).unwrap();
        assert_eq!(policy.widths(2, 0, frozen), vec![67.0, 66.0]);
    }

    #[test]
    fn closing_active_narrow_tab_removes_next_inactive_width() {
        let policy = sizing();
        let widths = policy.widths(3, 0, 105.0);
        let frozen = policy.after_pointer_close(&widths, 0, 0).unwrap();
        assert_eq!(frozen, 72.0);
        assert_eq!(policy.widths(2, 0, frozen), vec![40.0, 32.0]);
        assert!(policy.after_pointer_close(&widths, 2, 0).is_none());
        assert!(policy.after_pointer_close(&[40.0], 0, 0).is_none());
    }
}
