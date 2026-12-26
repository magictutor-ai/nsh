//! A probe-only visual version for the last NSH batch applied to the main window.
//! The cells change in the same Core Animation transaction as the mounted views.
// MagicTutor fork: 提供主窗口挂载批次的可视化编码探针与 Mach 单调时钟，用于外部录屏/端到端延迟测量；退场条件：上游提供等价的提交批次可视化探针后可移除。

use objc2::rc::Retained;
use objc2_core_graphics::CGColor;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::CALayer;

const GRID: usize = 8;
const CELL: f64 = 6.0;
const SIDE: f64 = GRID as f64 * CELL;
const INSET: f64 = 12.0;
const MAGIC: u16 = 0xd36a;

fn code(version: u32) -> u64 {
    let mut checksum = 0xffff_u16;
    for octet in version.to_be_bytes() {
        checksum ^= u16::from(octet) << 8;
        for _ in 0..8 {
            let polynomial = if checksum & 0x8000 == 0 { 0 } else { 0x1021 };
            checksum = (checksum << 1) ^ polynomial;
        }
    }
    (u64::from(MAGIC) << 48) | (u64::from(version) << 16) | u64::from(checksum)
}

unsafe extern "C" {
    fn mach_absolute_time() -> u64;
}

pub(crate) fn ticks() -> u64 {
    // SAFETY: reading Mach's monotonic hardware clock has no preconditions.
    unsafe { mach_absolute_time() }
}

pub(crate) struct BatchMarker {
    plate: Retained<CALayer>,
    cells: Vec<Retained<CALayer>>,
    light: objc2_core_foundation::CFRetained<CGColor>,
    dark: objc2_core_foundation::CFRetained<CGColor>,
    last: Option<u64>,
}

impl BatchMarker {
    pub(crate) fn new() -> Self {
        let plate = CALayer::new();
        plate.setZPosition(1_000_000.0);
        let cells = (0..GRID * GRID)
            .map(|index| {
                let layer = CALayer::new();
                let column = index % GRID;
                let row = index / GRID;
                layer.setFrame(NSRect::new(
                    NSPoint::new(column as f64 * CELL, (GRID - 1 - row) as f64 * CELL),
                    NSSize::new(CELL, CELL),
                ));
                plate.addSublayer(&layer);
                layer
            })
            .collect();
        Self {
            plate,
            cells,
            light: CGColor::new_srgb(1.0, 1.0, 1.0, 1.0),
            dark: CGColor::new_srgb(0.0, 0.0, 0.0, 1.0),
            last: None,
        }
    }

    pub(crate) fn show(&mut self, host: &CALayer, version: u32) -> bool {
        self.show_at(host, version, INSET)
    }

    pub(crate) fn show_text(&mut self, host: &CALayer, version: u32) -> bool {
        self.show_at(host, version, INSET + SIDE + 4.0)
    }

    pub(crate) fn hide(&mut self) {
        self.plate.removeFromSuperlayer();
    }

    fn show_at(&mut self, host: &CALayer, version: u32, inset_x: f64) -> bool {
        let size = host.bounds().size;
        if size.width < SIDE + inset_x || size.height < SIDE + INSET {
            self.plate.removeFromSuperlayer();
            return false;
        }
        if !self
            .plate
            .superlayer()
            .as_deref()
            .is_some_and(|parent| std::ptr::eq(parent, host))
        {
            host.addSublayer(&self.plate);
        }
        let bottom = if host.isGeometryFlipped() {
            size.height - INSET - SIDE
        } else {
            INSET
        };
        let frame = NSRect::new(
            NSPoint::new(size.width - inset_x - SIDE, bottom),
            NSSize::new(SIDE, SIDE),
        );
        if self.plate.frame() != frame {
            self.plate.setFrame(frame);
        }
        let next = code(version);
        let changed = self.last.map_or(u64::MAX, |previous| previous ^ next);
        for (index, cell) in self.cells.iter().enumerate() {
            let bit = 1_u64 << (63 - index);
            if changed & bit != 0 {
                cell.setBackgroundColor(Some(if next & bit == 0 {
                    &self.dark
                } else {
                    &self.light
                }));
            }
        }
        self.last = Some(next);
        true
    }
}
