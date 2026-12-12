// MagicTutor fork: 流式逐字 60fps 淡入动画状态机（参考 FlowDown LTXFadeInAnimator，经 text_color alpha 命中 nsh-core 零重排通道）；退场条件：上游 TextView 原生支持流式逐字淡入动效。
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use nsh_core::prelude::*;

use super::document::{Block, Inline};

const REVEAL_DURATION_MS: f32 = 500.0;
const REVEAL_STAGGER_MS: f32 = 20.0;
const REVEAL_MAX_DELAY_MS: f32 = 250.0;
const REVEAL_ALPHA_LEVELS: f32 = 32.0;
const REVEAL_MAX_BATCHES: usize = 32;
const REVEAL_MAX_UNITS_PER_BATCH: usize = 48;

#[derive(Clone, Copy)]
pub(super) struct RevealBatch {
    pub(super) start_char: usize,
    pub(super) end_char: usize,
    started_at: Instant,
    delay_ms: f32,
}

impl RevealBatch {
    pub(super) fn alpha_at(&self, now: Instant) -> f32 {
        let elapsed_ms = now.saturating_duration_since(self.started_at).as_secs_f32() * 1000.0;
        let raw = ((elapsed_ms - self.delay_ms) / REVEAL_DURATION_MS).clamp(0.0, 1.0);
        (raw * REVEAL_ALPHA_LEVELS).round() / REVEAL_ALPHA_LEVELS
    }
}

#[derive(Clone)]
pub(super) struct RevealClock {
    pub(super) tick: Signal<u64>,
    wake: Signal<u64>,
    timer: Rc<RefCell<Option<Spawned<()>>>>,
    deadline: Rc<Cell<Option<Instant>>>,
    last_tail: Rc<Cell<Option<(Instant, f32)>>>,
}

impl RevealClock {
    pub(super) fn new() -> Self {
        let tick = signal(0_u64);
        let wake = signal(0_u64);
        let timer: Rc<RefCell<Option<Spawned<()>>>> = Rc::new(RefCell::new(None));
        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let last_tail: Rc<Cell<Option<(Instant, f32)>>> = Rc::new(Cell::new(None));

        let timer_for_effect = timer.clone();
        let deadline_for_effect = deadline.clone();
        effect(move || {
            let _ = wake.get();
            if deadline_for_effect.get().is_none() || timer_for_effect.borrow().is_some() {
                return;
            }
            let deadline_tick = deadline_for_effect.clone();
            let timer_slot = timer_for_effect.clone();
            let handle = set_interval(Duration::from_millis(16), move || {
                tick.update(|v| *v = v.wrapping_add(1));
                if deadline_tick.get().is_none_or(|d| Instant::now() >= d) {
                    if let Some(h) = timer_slot.borrow_mut().take() {
                        h.cancel();
                    }
                }
            });
            *timer_for_effect.borrow_mut() = Some(handle);
        });

        Self {
            tick,
            wake,
            timer,
            deadline,
            last_tail,
        }
    }

    pub(super) fn stop(&self) {
        self.deadline.set(None);
        self.last_tail.set(None);
        if let Some(h) = self.timer.borrow_mut().take() {
            h.cancel();
        }
    }

    fn schedule_until(&self, until: Instant) {
        let prev = self.deadline.get();
        if prev.is_none_or(|p| until > p) {
            self.deadline.set(Some(until));
        }
        if self.timer.borrow().is_none() {
            self.wake.update(|v| *v = v.wrapping_add(1));
        }
    }
}

pub(super) struct RowRevealState {
    animate_initial: bool,
    initialized: bool,
    seen_chars: usize,
    batches: Vec<RevealBatch>,
    clock: RevealClock,
}

impl RowRevealState {
    pub(super) fn new(animate_initial: bool, clock: RevealClock) -> Self {
        Self {
            animate_initial,
            initialized: false,
            seen_chars: 0,
            batches: Vec::new(),
            clock,
        }
    }

    pub(super) fn advance(
        &mut self,
        total_chars: usize,
        streaming: bool,
        is_last: bool,
    ) -> (Vec<RevealBatch>, Signal<u64>) {
        let now = Instant::now();
        self.batches.retain(|b| {
            let elapsed_ms = now.saturating_duration_since(b.started_at).as_secs_f32() * 1000.0;
            elapsed_ms < b.delay_ms + REVEAL_DURATION_MS + 32.0
        });

        if !self.initialized {
            self.initialized = true;
            if !self.animate_initial || !streaming || !is_last {
                self.seen_chars = total_chars;
                return (Vec::new(), self.clock.tick);
            }
        }

        if total_chars < self.seen_chars {
            self.seen_chars = total_chars;
            self.batches.retain_mut(|b| {
                if b.start_char >= total_chars {
                    return false;
                }
                if b.end_char > total_chars {
                    b.end_char = total_chars;
                }
                b.end_char > b.start_char
            });
        }

        if streaming && total_chars > self.seen_chars {
            let new_start = self.seen_chars;
            let added = total_chars - new_start;
            let unit_count = added.clamp(1, REVEAL_MAX_UNITS_PER_BATCH);
            let step_chars = added.div_ceil(unit_count);
            let mut step_delay = if unit_count <= 1 {
                0.0
            } else {
                REVEAL_STAGGER_MS.min(REVEAL_MAX_DELAY_MS / ((unit_count - 1) as f32))
            };

            let mut base_delay_ms = 0.0_f32;
            if let Some((prev_last_at, prev_interval_ms)) = self.clock.last_tail.get() {
                let min_start_at = prev_last_at
                    + Duration::from_secs_f32(step_delay.max(prev_interval_ms) / 1000.0);
                if min_start_at > now {
                    base_delay_ms =
                        min_start_at.saturating_duration_since(now).as_secs_f32() * 1000.0;
                }
                if unit_count > 1 {
                    let room = (REVEAL_MAX_DELAY_MS - base_delay_ms).max(0.0);
                    step_delay = step_delay.min(room / ((unit_count - 1) as f32));
                }
            }

            let mut max_delay = base_delay_ms;
            let mut cursor = new_start;
            let mut idx = 0_usize;
            while cursor < total_chars {
                let end = (cursor + step_chars).min(total_chars);
                let delay_ms = base_delay_ms + (idx as f32) * step_delay;
                max_delay = max_delay.max(delay_ms);
                self.batches.push(RevealBatch {
                    start_char: cursor,
                    end_char: end,
                    started_at: now,
                    delay_ms,
                });
                cursor = end;
                idx += 1;
            }

            self.clock.last_tail.set(Some((
                now + Duration::from_secs_f32(max_delay / 1000.0),
                step_delay,
            )));

            if self.batches.len() > REVEAL_MAX_BATCHES {
                let overflow = self.batches.len() - REVEAL_MAX_BATCHES;
                self.batches.drain(0..overflow);
            }
            self.seen_chars = total_chars;
            let total_ms = (max_delay + REVEAL_DURATION_MS + 64.0) as u64;
            self.clock
                .schedule_until(now + Duration::from_millis(total_ms));
        } else if total_chars > self.seen_chars {
            self.seen_chars = total_chars;
        }

        (self.batches.clone(), self.clock.tick)
    }
}

fn inlines_char_count(inlines: &[Inline]) -> usize {
    let mut n = 0;
    for inline in inlines {
        match inline {
            Inline::Text { text } | Inline::Keyboard { text } => n += text.chars().count(),
            Inline::Code { code } => n += code.chars().count(),
            Inline::Strong { content }
            | Inline::Emphasis { content }
            | Inline::Strikethrough { content }
            | Inline::Underline { content }
            | Inline::Highlight { content, .. }
            | Inline::TextStyle { content, .. }
            | Inline::Superscript { content }
            | Inline::Subscript { content }
            | Inline::Small { content }
            | Inline::Link { content, .. } => n += inlines_char_count(content),
            _ => {}
        }
    }
    n
}

pub(super) fn block_char_count(block: &Block) -> usize {
    match block {
        Block::Paragraph { content, .. } | Block::Heading { content, .. } => {
            inlines_char_count(content)
        }
        Block::Blockquote { children, .. } => children.iter().map(block_char_count).sum(),
        Block::List { items, .. } => items
            .iter()
            .flat_map(|it| it.children.iter())
            .map(block_char_count)
            .sum(),
        Block::Table(table) => table
            .head
            .iter()
            .chain(table.rows.iter().flatten())
            .map(|cell| inlines_char_count(&cell.content))
            .sum(),
        Block::Details {
            summary, children, ..
        } => inlines_char_count(summary) + children.iter().map(block_char_count).sum::<usize>(),
        _ => 0,
    }
}
