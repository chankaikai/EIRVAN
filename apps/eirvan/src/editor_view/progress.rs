//! Reading progress bar under the tab strip: 3px track, mint
//! fill, one tick per heading at its real position in the
//! document (byte offset / total, never evenly spaced), the
//! current heading's tick enlarged, hover shows title +
//! percent, click a tick to jump, drag to scrub. Percent at
//! the right end (not duplicated in the status bar). Tick
//! computation is cached per tab revision so the scroll path
//! never rescans the document.

use super::*;
use gpui::StatefulInteractiveElement as _;

#[derive(Clone)]
pub(super) struct ProgressTick {
    pub fraction: f32,
    pub title: String,
    pub block_index: usize,
}

/// Scroll progress 0..=1 from pixel offsets; a document that
/// fits the viewport reads as fully read.
pub(super) fn progress_fraction(offset_px: f32, max_offset_px: f32) -> f32 {
    if max_offset_px <= 0.5 {
        return 1.;
    }
    (offset_px / max_offset_px).clamp(0., 1.)
}

/// Tick fraction from a heading's byte offset in the document.
pub(super) fn tick_fraction(offset: usize, total_bytes: usize) -> f32 {
    if total_bytes == 0 {
        return 0.;
    }
    (offset as f32 / total_bytes as f32).clamp(0., 1.)
}

/// Index of the current heading: the last tick at or before
/// the reading position.
pub(super) fn current_tick(ticks: &[ProgressTick], fraction: f32) -> Option<usize> {
    ticks
        .iter()
        .rposition(|tick| tick.fraction <= fraction + 0.001)
}

/// Block index a scrub/click fraction maps to.
pub(super) fn fraction_to_block(fraction: f32, block_count: usize) -> usize {
    if block_count == 0 {
        return 0;
    }
    ((fraction.clamp(0., 1.) * block_count as f32) as usize).min(block_count - 1)
}

const MINT: u32 = 0x2f_bf_a5;

/// (tab id, document revision, ticks) cache slot.
pub(super) type ProgressCache = Rc<RefCell<Option<(u64, u64, std::sync::Arc<Vec<ProgressTick>>)>>>;

impl EditorView {
    fn progress_ticks(&self) -> std::sync::Arc<Vec<ProgressTick>> {
        let tab = self.tab();
        let revision = tab.session.revision();
        if let Some((tab_id, known, ticks)) = &*self.progress_cache.borrow()
            && *tab_id == tab.id
            && *known == revision
        {
            return ticks.clone();
        }
        let text = tab.session.text();
        let total = text.len();
        let block_count = tab.session.blocks().len();
        let ticks: Vec<ProgressTick> = eirvan_document::headings(&text)
            .into_iter()
            .map(|heading| {
                // Block containing the heading offset.
                let mut block_index = block_count.saturating_sub(1);
                for index in 0..block_count {
                    if tab
                        .session
                        .block_byte_range(index)
                        .contains(&heading.offset)
                        || tab.session.block_byte_range(index).start > heading.offset
                    {
                        block_index = index;
                        break;
                    }
                }
                ProgressTick {
                    fraction: tick_fraction(heading.offset, total),
                    title: heading.title,
                    block_index,
                }
            })
            .collect();
        let ticks = std::sync::Arc::new(ticks);
        *self.progress_cache.borrow_mut() = Some((tab.id, revision, ticks.clone()));
        ticks
    }

    fn progress_jump(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let block_count = self.tab().session.blocks().len();
        let index = fraction_to_block(fraction, block_count);
        self.tab().preview_list.scroll_to(gpui::ListOffset {
            item_ix: index,
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    fn progress_scrub_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(bounds) = *self.progress_bounds.borrow() else {
            return;
        };
        let width = bounds.size.width.as_f32().max(1.);
        let fraction = ((x - bounds.origin.x.as_f32()) / width).clamp(0., 1.);
        // Snap to a heading tick when scrubbing near one.
        let ticks = self.progress_ticks();
        if let Some(tick) = ticks
            .iter()
            .find(|tick| (tick.fraction - fraction).abs() < 0.01)
        {
            let index = tick.block_index;
            self.tab().preview_list.scroll_to(gpui::ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
            cx.notify();
        } else {
            self.progress_jump(fraction, cx);
        }
    }

    /// The bar itself. Rendered under the tab strip, and in
    /// focus mode (where the strip hides) as chapter nav.
    pub(super) fn reading_progress_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let list = &self.tab().preview_list;
        let offset = -list.scroll_px_offset_for_scrollbar().y.as_f32();
        let max = list.max_offset_for_scrollbar().y.as_f32();
        let fraction = progress_fraction(offset, max);
        let ticks = self.progress_ticks();
        let current = current_tick(&ticks, fraction);
        let bounds_slot = self.progress_bounds.clone();
        let percent = (fraction * 100.).round() as i32;

        let mut bar = div()
            .id("reading-progress")
            .relative()
            .flex_none()
            .h(px(12.))
            .cursor_pointer()
            .child(
                // Track + mint fill (3px, centred in the hit area).
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(4.5))
                    .h(px(3.))
                    .rounded_full()
                    .bg(theme.muted.opacity(0.55))
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(rgb(MINT))
                            .w(gpui::relative(fraction)),
                    ),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        *bounds_slot.borrow_mut() = Some(bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.progress_dragging = true;
                    this.progress_scrub_to(event.position.x.as_f32(), cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.progress_dragging {
                    this.progress_scrub_to(event.position.x.as_f32(), cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
                    this.progress_dragging = false;
                    cx.notify();
                }),
            );
        for (index, tick) in ticks.iter().enumerate() {
            let is_current = current == Some(index);
            let tick_percent = (tick.fraction * 100.).round() as i32;
            bar = bar.child(
                div()
                    .id(("progress-tick", index))
                    .absolute()
                    .top(px(if is_current { 1. } else { 2.5 }))
                    .left(gpui::relative(tick.fraction))
                    .ml(px(if is_current { -4. } else { -2.5 }))
                    .w(px(if is_current { 8. } else { 5. }))
                    .h(px(if is_current { 10. } else { 7. }))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(MINT))
                    .bg(if is_current {
                        rgb(MINT).into()
                    } else {
                        theme.background
                    })
                    .tooltip({
                        let label = format!("{} · {}%", tick.title, tick_percent);
                        move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                        }
                    }),
            );
        }
        // Percent sits in a fixed-width slot flush with the
        // track's right end, inside the tab strip's padding —
        // it used to float at the document area's far edge,
        // reading as a stray element at 0%.
        h_flex()
            .flex_none()
            .items_center()
            .px_2()
            .child(div().flex_1().min_w_0().child(bar))
            .child(
                div()
                    .flex_none()
                    .w(px(40.))
                    .pl_2()
                    .text_right()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{percent}%")),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(fraction: f32) -> ProgressTick {
        ProgressTick {
            fraction,
            title: String::new(),
            block_index: 0,
        }
    }

    #[test]
    fn progress_and_tick_math() {
        assert_eq!(progress_fraction(0., 1000.), 0.);
        assert_eq!(progress_fraction(500., 1000.), 0.5);
        assert_eq!(progress_fraction(1500., 1000.), 1.);
        assert_eq!(progress_fraction(0., 0.), 1.);
        // Ticks at real positions, not evenly spaced.
        assert_eq!(tick_fraction(0, 400), 0.);
        assert_eq!(tick_fraction(100, 400), 0.25);
        assert_eq!(tick_fraction(390, 400), 0.975);
        assert_eq!(tick_fraction(10, 0), 0.);
        let ticks = [tick(0.), tick(0.25), tick(0.9)];
        assert_eq!(current_tick(&ticks, 0.), Some(0));
        assert_eq!(current_tick(&ticks, 0.5), Some(1));
        assert_eq!(current_tick(&ticks, 1.), Some(2));
        assert_eq!(current_tick(&[], 0.5), None);
        // Click/scrub mapping to blocks.
        assert_eq!(fraction_to_block(0., 10), 0);
        assert_eq!(fraction_to_block(0.55, 10), 5);
        assert_eq!(fraction_to_block(1., 10), 9);
        assert_eq!(fraction_to_block(0.5, 0), 0);
    }
}
