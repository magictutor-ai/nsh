// MagicTutor fork: 流式逐字 60fps 淡入动画状态机（经 text_color alpha 命中 nsh-core 零重排通道）与流式多行 LaTeX 容错补齐；退场条件：上游 TextView 原生支持流式逐字淡入动效。
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use nsh_core::prelude::*;

use super::document::{Block, Inline, ListItem};

const REVEAL_DURATION_MS: f32 = 360.0;
const REVEAL_STAGGER_MS: f32 = 16.0;
const REVEAL_MAX_DELAY_MS: f32 = 160.0;
const REVEAL_ALPHA_LEVELS: f32 = 32.0;
const REVEAL_MAX_BATCHES: usize = 32;
pub(super) const REVEAL_MAX_SUB_UNITS: usize = 10;

#[derive(Clone, Copy)]
pub(super) struct RevealBatch {
    pub(super) start_char: usize,
    pub(super) end_char: usize,
    started_at: Instant,
    base_delay_ms: f32,
    /// 本批次内部首尾字符之间的错峰扫掠跨度（ms）；单批仅占 `batches` 1 槽，杜绝长块字符挤爆上限提前拍黑。
    sweep_ms: f32,
}

impl RevealBatch {
    pub(super) fn alpha_at_char(&self, char_idx: usize, now: Instant) -> f32 {
        let span = self.end_char.saturating_sub(self.start_char).max(1);
        let frac = if span <= 1 {
            0.0
        } else {
            let offset = char_idx.saturating_sub(self.start_char).min(span - 1);
            (offset as f32) / ((span - 1) as f32)
        };
        let delay_ms = self.base_delay_ms + self.sweep_ms * frac;
        let elapsed_ms = now.saturating_duration_since(self.started_at).as_secs_f32() * 1000.0;
        let raw = ((elapsed_ms - delay_ms) / REVEAL_DURATION_MS).clamp(0.0, 1.0);
        (raw * REVEAL_ALPHA_LEVELS).round() / REVEAL_ALPHA_LEVELS
    }

    pub(super) fn max_delay_ms(&self) -> f32 {
        self.base_delay_ms + self.sweep_ms
    }

    pub(super) fn has_sweep(&self) -> bool {
        self.sweep_ms > 1.0 && self.end_char.saturating_sub(self.start_char) > 1
    }
}

#[derive(Clone)]
pub(super) struct RevealClock {
    pub(super) tick: Signal<u64>,
    pub(super) animating: Signal<bool>,
    owner: Owner,
    alive: Rc<Cell<bool>>,
    pending_start: Rc<Cell<bool>>,
    start_timer: Rc<RefCell<Option<Spawned<()>>>>,
    timer: Rc<RefCell<Option<Spawned<()>>>>,
    deadline: Rc<Cell<Option<Instant>>>,
    last_tail: Rc<Cell<Option<(Instant, f32)>>>,
}

impl RevealClock {
    pub(super) fn new() -> Self {
        let tick = signal(0_u64);
        let animating = signal(false);
        let owner = Owner::current();
        let alive = Rc::new(Cell::new(true));
        let pending_start = Rc::new(Cell::new(false));
        let start_timer: Rc<RefCell<Option<Spawned<()>>>> = Rc::new(RefCell::new(None));
        let timer: Rc<RefCell<Option<Spawned<()>>>> = Rc::new(RefCell::new(None));
        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let last_tail: Rc<Cell<Option<(Instant, f32)>>> = Rc::new(Cell::new(None));

        let alive_cleanup = alive.clone();
        let pending_cleanup = pending_start.clone();
        let start_timer_cleanup = start_timer.clone();
        let timer_cleanup = timer.clone();
        let deadline_cleanup = deadline.clone();
        let last_tail_cleanup = last_tail.clone();
        cleanup(move || {
            alive_cleanup.set(false);
            pending_cleanup.set(false);
            deadline_cleanup.set(None);
            last_tail_cleanup.set(None);
            if let Some(h) = start_timer_cleanup.borrow_mut().take() {
                h.cancel();
            }
            if let Some(h) = timer_cleanup.borrow_mut().take() {
                h.cancel();
            }
        });

        Self {
            tick,
            animating,
            owner,
            alive,
            pending_start,
            start_timer,
            timer,
            deadline,
            last_tail,
        }
    }

    // MagicTutor fork: 通过零延迟异步回调启动 60fps 定时器并更新 animating 信号，避免在渲染期间同步调用 Signal::set 触发 v0.11.0 诊断告警；退场条件：上游 TextView 原生支持流式淡入时钟。
    pub(super) fn schedule_until(&self, until: Instant) {
        if !self.alive.get() {
            return;
        }
        let prev = self.deadline.get();
        if prev.is_none_or(|p| until > p) {
            self.deadline.set(Some(until));
        }
        if self.timer.borrow().is_some() || self.pending_start.replace(true) {
            return;
        }
        let tick = self.tick;
        let animating = self.animating;
        let owner = self.owner;
        let alive = self.alive.clone();
        let pending_start = self.pending_start.clone();
        let start_timer = self.start_timer.clone();
        let timer = self.timer.clone();
        let deadline = self.deadline.clone();
        let handle = owner.run(move || {
            set_timeout(Duration::ZERO, move || {
                pending_start.set(false);
                *start_timer.borrow_mut() = None;
                if !alive.get() || deadline.get().is_none() {
                    return;
                }
                if !animating.get_untracked() {
                    animating.set(true);
                }
                if timer.borrow().is_some() {
                    return;
                }
                let deadline_tick = deadline.clone();
                let timer_slot = timer.clone();
                let alive_tick = alive.clone();
                let interval = owner.run(move || {
                    set_interval(Duration::from_millis(16), move || {
                        if !alive_tick.get() {
                            if let Some(h) = timer_slot.borrow_mut().take() {
                                h.cancel();
                            }
                            return;
                        }
                        tick.update(|v| *v = v.wrapping_add(1));
                        if deadline_tick.get().is_none_or(|d| Instant::now() >= d) {
                            deadline_tick.set(None);
                            if let Some(h) = timer_slot.borrow_mut().take() {
                                h.cancel();
                            }
                            if alive_tick.get() && animating.get_untracked() {
                                animating.set(false);
                            }
                        }
                    })
                });
                *timer.borrow_mut() = Some(interval);
            })
        });
        *self.start_timer.borrow_mut() = Some(handle);
    }
}

/// 按文档级 `last_tail` 单调时间线规划单个 Chunk 批次（纯函数，不依赖响应式运行时，便于单测验证）。
fn plan_chunk_batch(
    new_start: usize,
    total_chars: usize,
    now: Instant,
    last_tail: &Cell<Option<(Instant, f32)>>,
) -> RevealBatch {
    let added = total_chars.saturating_sub(new_start);
    let unit_count = added.clamp(1, REVEAL_MAX_SUB_UNITS);
    let mut step_delay = if unit_count <= 1 {
        0.0
    } else {
        REVEAL_STAGGER_MS.min(REVEAL_MAX_DELAY_MS / ((unit_count - 1) as f32))
    };

    let mut base_delay_ms = 0.0_f32;
    if let Some((prev_last_at, prev_interval_ms)) = last_tail.get() {
        let min_start_at =
            prev_last_at + Duration::from_secs_f32(step_delay.max(prev_interval_ms) / 1000.0);
        if min_start_at > now {
            // 严格单调：后续块起跑时间不早于前块尾字，且封顶避免积压拖尾
            base_delay_ms = (min_start_at.saturating_duration_since(now).as_secs_f32() * 1000.0)
                .min(REVEAL_MAX_DELAY_MS);
        }
        if unit_count > 1 {
            let room = (REVEAL_MAX_DELAY_MS - base_delay_ms).max(0.0);
            step_delay = step_delay.min(room / ((unit_count - 1) as f32));
        }
    }

    let sweep_ms = if unit_count > 1 {
        step_delay * ((unit_count - 1) as f32)
    } else {
        0.0
    };
    let max_delay = base_delay_ms + sweep_ms;

    last_tail.set(Some((
        now + Duration::from_secs_f32(max_delay / 1000.0),
        step_delay,
    )));

    RevealBatch {
        start_char: new_start,
        end_char: total_chars,
        started_at: now,
        base_delay_ms,
        sweep_ms,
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
            elapsed_ms < b.max_delay_ms() + REVEAL_DURATION_MS + 32.0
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
            // 每次增量只追加 1 个 Chunk 级批次（内部通过 `sweep_ms` 计算字符错峰），
            // 32 槽足以覆盖 >2.5s 连续流式更新，绝不会提前淘汰列表前段造成跨块倒挂。
            let batch = plan_chunk_batch(new_start, total_chars, now, &self.clock.last_tail);
            let max_delay = batch.max_delay_ms();
            self.batches.push(batch);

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

pub(super) fn inlines_char_count(inlines: &[Inline]) -> usize {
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
            | Inline::SearchMatch { content, .. }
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

pub(super) fn list_item_char_count(item: &ListItem) -> usize {
    item.children.iter().map(block_char_count).sum()
}

pub(super) fn block_char_count(block: &Block) -> usize {
    match block {
        Block::Paragraph { content, .. } | Block::Heading { content, .. } => {
            inlines_char_count(content)
        }
        Block::Blockquote { children, .. } => children.iter().map(block_char_count).sum(),
        Block::List { items, .. } => items.iter().map(list_item_char_count).sum(),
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

/// MagicTutor fork: 为流式未闭合的多行 LaTeX 数学块生成可排版的容错候选串：
/// 1. 裁剪末尾尚未吐完的半截 `\end{...`、反斜杠命令或悬空上/下标；
/// 2. 自动补齐未闭合的 `{}`、`\left` 与 `\begin{env}` 环境栈；
/// 3. 同步给出“去掉当前残行后再补齐”的第二候选，确保每完整吐出一行公式就能实时渲染为真数学排版。
pub(super) fn repair_streaming_math_candidates(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return out;
    }
    if let Some(c1) = close_partial_tex(trimmed) {
        out.push(c1);
    }
    if let Some(nl) = trimmed.rfind('\n') {
        let head = trimmed[..nl].trim_end();
        if !head.is_empty()
            && let Some(c2) = close_partial_tex(head)
            && !out.contains(&c2)
        {
            out.push(c2);
        }
    }
    out
}

fn strip_incomplete_tex_tail(s: &str) -> &str {
    let mut cur = s.trim_end();
    // 去掉末尾半截 `\end{...`（尚未闭合 `}`）或孤立 `\end`
    if let Some(idx) = cur.rfind("\\end") {
        let tail = &cur[idx..];
        if !tail.contains('}') {
            cur = cur[..idx].trim_end();
        }
    }
    // 去掉末尾半截 `\begin{...`（尚未闭合 `}`）
    if let Some(idx) = cur.rfind("\\begin") {
        let tail = &cur[idx..];
        if !tail.contains('}') {
            cur = cur[..idx].trim_end();
        }
    }
    // 去掉末尾悬空换行符 `\\`（例如刚吐完 `a &= b \\` 准备吐下一行）
    while let Some(stripped) = cur.strip_suffix("\\\\") {
        cur = stripped.trim_end();
    }
    // 去掉末尾悬空单反斜杠、半截命令前导符号（`^` / `_` / `&` / `\`）
    loop {
        if let Some(stripped) = cur.strip_suffix('^').or_else(|| cur.strip_suffix('_')) {
            cur = stripped.trim_end();
            continue;
        }
        if let Some(stripped) = cur.strip_suffix('&') {
            cur = stripped.trim_end();
            continue;
        }
        // 单独一个末尾 `\`（非 `\\`）
        if cur.ends_with('\\') && !cur.ends_with("\\\\") {
            cur = cur[..cur.len() - 1].trim_end();
            continue;
        }
        break;
    }
    cur
}

fn close_partial_tex(raw: &str) -> Option<String> {
    let body = strip_incomplete_tex_tail(raw);
    if body.is_empty() {
        return None;
    }
    let bytes = body.as_bytes();
    let mut i = 0;
    let mut brace_depth: usize = 0;
    let mut left_depth: usize = 0;
    let mut envs: Vec<String> = Vec::new();

    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if i + 1 >= bytes.len() {
                    break;
                }
                let next = bytes[i + 1];
                if !next.is_ascii_alphabetic() {
                    // 转义符号如 `\{` `\}` `\\` `\,`
                    i += 2;
                    continue;
                }
                let cmd_start = i + 1;
                let mut cmd_end = cmd_start;
                while cmd_end < bytes.len() && bytes[cmd_end].is_ascii_alphabetic() {
                    cmd_end += 1;
                }
                let cmd = &body[cmd_start..cmd_end];
                i = cmd_end;
                match cmd {
                    "begin" | "end" => {
                        let mut j = i;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < bytes.len()
                            && bytes[j] == b'{'
                            && let Some(rel_close) = body[j + 1..].find('}')
                        {
                            let name = body[j + 1..j + 1 + rel_close].trim();
                            if cmd == "begin" {
                                if !name.is_empty() {
                                    envs.push(name.to_owned());
                                }
                            } else if let Some(pos) = envs.iter().rposition(|e| e == name) {
                                envs.truncate(pos);
                            }
                            i = j + 1 + rel_close + 1;
                        }
                    }
                    "left" => {
                        left_depth += 1;
                    }
                    "right" => {
                        left_depth = left_depth.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            b'{' => {
                brace_depth += 1;
                i += 1;
            }
            b'}' => {
                brace_depth = brace_depth.saturating_sub(1);
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    // 只有纯粹 `\begin{aligned}` 而内部尚无公式内容时，不急于渲染空白块
    if envs.len() == 1
        && body
            .strip_prefix(&format!("\\begin{{{}}}", envs[0]))
            .is_some_and(|rest| rest.trim().is_empty())
    {
        return None;
    }

    let mut repaired = String::with_capacity(body.len() + 32);
    repaired.push_str(body);
    for _ in 0..brace_depth {
        repaired.push('}');
    }
    for _ in 0..left_depth {
        repaired.push_str("\\right.");
    }
    for env in envs.iter().rev() {
        repaired.push('\n');
        repaired.push_str("\\end{");
        repaired.push_str(env);
        repaired.push('}');
    }
    Some(repaired)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_batches_stay_strictly_monotonic_across_blocks_without_premature_drain() {
        let last_tail = Cell::new(None);
        let t0 = Instant::now();

        // Heading receives 19 chars across 2 chunks (0..10, 10..19)
        let h1 = plan_chunk_batch(0, 10, t0, &last_tail);
        let h2 = plan_chunk_batch(10, 19, t0 + Duration::from_millis(85), &last_tail);

        // List receives 120 chars across 4 chunks — 4 chunk batches total (well under 32 cap)
        let mut list_batches = Vec::new();
        let mut prev = 0;
        for (i, total) in [30, 60, 90, 120].into_iter().enumerate() {
            let now = t0 + Duration::from_millis(85 * (i as u64 + 1));
            list_batches.push(plan_chunk_batch(prev, total, now, &last_tail));
            prev = total;
        }
        assert_eq!(list_batches.len(), 4);
        assert!(list_batches.len() < REVEAL_MAX_BATCHES);

        // At every sampled instant, heading tail must never lag behind list head
        let list_first = &list_batches[0];
        for ms in (0..=700).step_by(20) {
            let t = t0 + Duration::from_millis(ms);
            let a_h1 = h1.alpha_at_char(9, t);
            let a_h2 = h2.alpha_at_char(18, t);
            let a_list = list_first.alpha_at_char(0, t);
            assert!(
                a_h1 + 1e-4 >= a_h2 && a_h2 + 1e-4 >= a_list,
                "monotonicity violated at +{ms}ms: h1={a_h1}, h2={a_h2}, list={a_list}"
            );
        }

        // Last chunk finishes strictly within 550ms tail grace window
        let last_b = list_batches.last().unwrap();
        let after_grace = last_b.started_at + Duration::from_millis(540);
        assert_eq!(last_b.alpha_at_char(119, after_grace), 1.0);
    }

    #[test]
    fn streaming_math_repair_closes_aligned_and_braces() {
        let partial = "\\begin{aligned}\ne^{-\\omega \\Delta t} &= \\exp(-10 \\cdot \\Delta t) \\\\\nx(t + \\Delta t) &= x_{\\text{target}} \\\\\n\\end{a";
        let candidates = repair_streaming_math_candidates(partial);
        assert!(!candidates.is_empty());
        assert!(candidates[0].ends_with("\\end{aligned}"));
        assert!(!candidates[0].contains("\\end{a\n"));

        let unclosed_brace = "\\begin{aligned}\nx_{\\text{tar";
        let c_brace = repair_streaming_math_candidates(unclosed_brace);
        assert!(c_brace[0].contains("}}"));
        assert!(c_brace[0].ends_with("\\end{aligned}"));

        // Bare `\begin{aligned}` with no equation body yet yields no candidate (quiet placeholder)
        assert!(repair_streaming_math_candidates("\\begin{aligned}").is_empty());
    }

    #[test]
    fn inlines_char_count_includes_search_match() {
        let inlines = vec![
            Inline::Text {
                text: "hello ".into(),
            },
            Inline::SearchMatch {
                index: 0,
                current: true,
                content: vec![Inline::Text {
                    text: "world".into(),
                }],
            },
        ];
        assert_eq!(inlines_char_count(&inlines), 11);
    }
}
