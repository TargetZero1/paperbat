//! Freehand ink on the page: strokes that are not written to the PDF yet, their preview canvas,
//! the eraser, and undo while drawing.
//!
//! The preview follows the same geometry as `pdf_core::edit_ink`, so handwriting looks the same
//! before and after it is written to the file.

use crate::tauri_api::{self, InkPoint, InkStroke, InkStrokeRef, RgbColor, StoredInkStroke};
use crate::types::OpenTab;
use leptos::prelude::*;
use std::collections::HashMap;
use wasm_bindgen::JsCast;

/// Line widths offered in the draw bar, in points.
pub const INK_WIDTHS: [f32; 4] = [0.8, 1.4, 2.6, 4.5];
/// Pressure of mice and fingers. It draws exactly the chosen width.
pub const NEUTRAL_PRESSURE: f32 = 0.5;
/// Samples closer together than this (in points) add nothing visible.
const MIN_STEP_PT: f32 = 0.4;
/// Keeps the preview of a strongly zoomed page within what browsers can allocate.
const MAX_CANVAS_PIXELS: f64 = 16_000_000.0;

/// Same red as the swatch in the draw bar.
const DEFAULT_COLOR: RgbColor = RgbColor {
    r: 0.86,
    g: 0.15,
    b: 0.15,
};

const WIDTH_STORAGE_KEY: &str = "paperbat.studio.ink_width";
const COLOR_STORAGE_KEY: &str = "paperbat.studio.ink_color";

/// Line width for a pressure between 0 and 1. Same curve as `pdf_core::ink_width`.
pub fn ink_width(base: f32, pressure: f32) -> f32 {
    base * (0.4 + 1.2 * pressure.clamp(0.0, 1.0))
}

type Pt = (f32, f32);

fn mid(a: Pt, b: Pt) -> Pt {
    ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5)
}

/// Page size in points.
pub type PageSize = (f32, f32);

fn to_pt(p: &InkPoint, page: PageSize) -> Pt {
    (p.x * page.0, p.y * page.1)
}

/// Shortest distance between the segments `a`-`b` and `c`-`d`.
fn segment_distance(a: Pt, b: Pt, c: Pt, d: Pt) -> f32 {
    let cross = |o: Pt, p: Pt, q: Pt| (p.0 - o.0) * (q.1 - o.1) - (p.1 - o.1) * (q.0 - o.0);
    if cross(a, b, c) * cross(a, b, d) < 0.0 && cross(c, d, a) * cross(c, d, b) < 0.0 {
        return 0.0;
    }
    let to_segment = |p: Pt, s: Pt, e: Pt| {
        let (dx, dy) = (e.0 - s.0, e.1 - s.1);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((p.0 - s.0) * dx + (p.1 - s.1) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p.0 - s.0 - t * dx).hypot(p.1 - s.1 - t * dy)
    };
    to_segment(a, c, d)
        .min(to_segment(b, c, d))
        .min(to_segment(c, a, b))
        .min(to_segment(d, a, b))
}

/// Whether an eraser moving from `from` to `to` (normalized) touches the stroke.
fn eraser_hits(
    stroke: &InkStroke,
    from: InkPoint,
    to: InkPoint,
    radius_pt: f32,
    page: PageSize,
) -> bool {
    let (from, to) = (to_pt(&from, page), to_pt(&to, page));
    let reach = radius_pt + stroke.width * 0.5;
    let pts = &stroke.points;
    match pts.as_slice() {
        [] => false,
        [only] => segment_distance(from, to, to_pt(only, page), to_pt(only, page)) <= reach,
        _ => pts
            .windows(2)
            .any(|w| segment_distance(from, to, to_pt(&w[0], page), to_pt(&w[1], page)) <= reach),
    }
}

/// A stroke that is not written to the PDF yet.
#[derive(Clone, Debug, PartialEq)]
struct PendingInk {
    id: u64,
    tab_id: String,
    stroke: InkStroke,
}

/// Ink that is on its way into the page image: drawn strokes stay visible and erased ones stay
/// covered until the page has been rendered from the new file.
#[derive(Clone, Debug, PartialEq)]
struct SettlingInk {
    id: u64,
    tab_id: String,
    erased: bool,
    stroke: InkStroke,
    /// File before the change, and the file that contains it once it is written.
    base: String,
    out: Option<String>,
}

#[derive(Clone, Debug)]
struct ErasedInk {
    id: u64,
    tab_id: String,
    path: String,
    stored: StoredInkStroke,
}

/// One undoable step while drawing.
#[derive(Clone, Debug)]
enum InkStep {
    Draw(PendingInk),
    /// Removed strokes with their former positions, in ascending order.
    Erase(Vec<(usize, PendingInk)>),
}

#[derive(Clone, Debug)]
struct LiveStroke {
    stage: usize,
    id: u64,
    tab_id: String,
    page_size: PageSize,
    stroke: InkStroke,
}

#[derive(Clone, Debug)]
struct LiveErase {
    page: u32,
    page_size: PageSize,
    tab_id: String,
    last: InkPoint,
    removed: Vec<(usize, PendingInk)>,
}

/// Ink of one document that is being written.
struct InkBatch {
    tab_id: String,
    drawn: Vec<PendingInk>,
    /// Strokes to erase and the file their addresses belong to.
    erase: Vec<InkStrokeRef>,
    erase_path: String,
}

impl InkBatch {
    fn strokes(&self) -> Vec<InkStroke> {
        self.drawn.iter().map(|p| p.stroke.clone()).collect()
    }
}

/// A page as it is laid out right now: stage index, page number and size in points.
pub type PageSlot = (usize, u32, PageSize);

#[derive(Clone, Copy)]
pub struct InkSession {
    pub color: RwSignal<RgbColor>,
    pub width: RwSignal<f32>,
    /// The eraser is selected in the draw bar.
    pub eraser: RwSignal<bool>,
    pending: RwSignal<Vec<PendingInk>>,
    settling: RwSignal<Vec<SettlingInk>>,
    erased: RwSignal<Vec<ErasedInk>>,
    undo: RwSignal<Vec<InkStep>>,
    redo: RwSignal<Vec<InkStep>>,
    committing: RwSignal<bool>,
    /// Another edit of the working file is running, see `edit_finished`.
    edit_running: RwSignal<bool>,
    /// Strokes already in the PDF, and the file they were read from.
    stored: StoredValue<(String, Vec<StoredInkStroke>)>,
    live: StoredValue<Option<LiveStroke>>,
    live_erase: StoredValue<Option<LiveErase>>,
    /// Ids painted on each stage's canvas, in order.
    painted: StoredValue<HashMap<usize, Vec<u64>>>,
    next_id: StoredValue<u64>,
}

impl InkSession {
    pub fn new() -> Self {
        let color = tauri_api::storage_get(COLOR_STORAGE_KEY)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(DEFAULT_COLOR);
        let width = tauri_api::storage_get(WIDTH_STORAGE_KEY)
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|w| INK_WIDTHS.contains(w))
            .unwrap_or(INK_WIDTHS[1]);
        Self {
            color: RwSignal::new(color),
            width: RwSignal::new(width),
            eraser: RwSignal::new(false),
            pending: RwSignal::new(Vec::new()),
            settling: RwSignal::new(Vec::new()),
            erased: RwSignal::new(Vec::new()),
            undo: RwSignal::new(Vec::new()),
            redo: RwSignal::new(Vec::new()),
            committing: RwSignal::new(false),
            edit_running: RwSignal::new(false),
            stored: StoredValue::new((String::new(), Vec::new())),
            live: StoredValue::new(None),
            live_erase: StoredValue::new(None),
            painted: StoredValue::new(HashMap::new()),
            next_id: StoredValue::new(1),
        }
    }

    pub fn pick_color(&self, color: RgbColor) {
        self.color.set(color);
        self.eraser.set(false);
        if let Ok(json) = serde_json::to_string(&color) {
            tauri_api::storage_set(COLOR_STORAGE_KEY, &json);
        }
    }

    pub fn pick_width(&self, width: f32) {
        self.width.set(width);
        self.eraser.set(false);
        tauri_api::storage_set(WIDTH_STORAGE_KEY, &width.to_string());
    }

    fn take_id(&self) -> u64 {
        let id = self.next_id.get_value();
        self.next_id.set_value(id + 1);
        id
    }

    /// Strokes waiting to be written to this document (tracked).
    pub fn pending_count(&self, tab_id: &str) -> usize {
        self.pending
            .with(|list| list.iter().filter(|p| p.tab_id == tab_id).count())
    }

    /// Whether ink of any document is not in its working file yet (tracked).
    pub fn is_unsaved(&self) -> bool {
        self.committing.get() || self.pending.with(|l| !l.is_empty())
    }

    pub fn is_unsaved_untracked(&self) -> bool {
        self.is_committing() || self.pending.with_untracked(|l| !l.is_empty())
    }

    pub fn is_unsaved_in(&self, tab_id: &str) -> bool {
        self.pending
            .with_untracked(|l| l.iter().any(|p| p.tab_id == tab_id))
            || (self.committing.get_untracked()
                && self
                    .settling
                    .with_untracked(|l| l.iter().any(|s| s.tab_id == tab_id && s.out.is_none())))
    }

    pub fn set_edit_running(&self, running: bool) {
        self.edit_running.set(running);
    }

    pub fn is_edit_running(&self) -> bool {
        self.edit_running.get_untracked()
    }

    /// The result of an edit only counts while the file it started from is current. Writing ink
    /// replaces that file, so ink without a hurry waits for the edit.
    pub async fn edit_finished(&self) {
        while self.is_edit_running() {
            sleep_ms(50).await;
        }
    }

    fn has_work(&self) -> bool {
        self.pending.with_untracked(|l| !l.is_empty())
            || self.erased.with_untracked(|l| !l.is_empty())
    }

    fn is_committing(&self) -> bool {
        self.committing.get_untracked()
    }

    fn clear_history(&self) {
        self.undo.set(Vec::new());
        self.redo.set(Vec::new());
    }

    /// Forget everything about a closed document.
    pub fn discard(&self, tab_id: &str) {
        self.pending.update(|l| l.retain(|p| p.tab_id != tab_id));
        self.erased.update(|l| l.retain(|e| e.tab_id != tab_id));
        self.settling.update(|l| l.retain(|s| s.tab_id != tab_id));
        self.clear_history();
    }

    // --- Drawing -------------------------------------------------------------------------

    pub fn start_stroke(
        &self,
        tab_id: String,
        slot: PageSlot,
        first: InkPoint,
        stage_el: &web_sys::Element,
    ) {
        let (stage, page, page_size) = slot;
        let live = LiveStroke {
            stage,
            id: self.take_id(),
            tab_id,
            page_size,
            stroke: InkStroke {
                page,
                points: vec![first],
                width: self.width.get_untracked(),
                color: self.color.get_untracked(),
            },
        };
        if let Some((painter, resized)) = Painter::for_stage(stage_el, page_size) {
            if resized {
                // Resizing cleared the canvas: have the other strokes painted again.
                self.painted.update_value(|m| {
                    m.remove(&stage);
                });
                self.pending.notify();
            }
            painter.stroke(&live.stroke);
        }
        self.live.set_value(Some(live));
    }

    /// Add samples to the running stroke and paint only what is new.
    pub fn extend_stroke(&self, samples: &[InkPoint], stage_el: &web_sys::Element) {
        self.live.update_value(|live| {
            let Some(live) = live.as_mut() else { return };
            let painter = Painter::existing(stage_el, live.page_size);
            for sample in samples {
                let Some(last) = live.stroke.points.last().copied() else {
                    return;
                };
                let (a, b) = (to_pt(&last, live.page_size), to_pt(sample, live.page_size));
                if (a.0 - b.0).hypot(a.1 - b.1) < MIN_STEP_PT {
                    continue;
                }
                live.stroke.points.push(InkPoint {
                    // Averaging removes the sensor noise that would make the edges ragged.
                    pressure: (last.pressure + sample.pressure) * 0.5,
                    ..*sample
                });
                if let Some(painter) = &painter {
                    painter.newest_piece(&live.stroke);
                }
            }
        });
    }

    pub fn finish_stroke(&self, stage_el: &web_sys::Element) {
        let Some(live) = self.live.try_update_value(Option::take).flatten() else {
            return;
        };
        if let Some(painter) = Painter::existing(stage_el, live.page_size) {
            painter.last_piece(&live.stroke);
            self.painted
                .update_value(|m| m.entry(live.stage).or_default().push(live.id));
        }
        let pending = PendingInk {
            id: live.id,
            tab_id: live.tab_id,
            stroke: live.stroke,
        };
        self.redo.set(Vec::new());
        self.undo
            .update(|steps| steps.push(InkStep::Draw(pending.clone())));
        self.pending.update(|l| l.push(pending));
    }

    /// Drop the running stroke, for example when a second finger starts to zoom.
    pub fn cancel_stroke(&self) {
        if let Some(live) = self.live.try_update_value(Option::take).flatten() {
            self.painted.update_value(|m| {
                m.insert(live.stage, vec![u64::MAX]);
            });
            self.pending.notify();
        }
    }

    // --- Erasing -------------------------------------------------------------------------

    pub fn set_stored(&self, path: String, strokes: Vec<StoredInkStroke>) {
        self.stored.set_value((path, strokes));
    }

    pub fn start_erase(
        &self,
        tab_id: String,
        path: &str,
        slot: PageSlot,
        at: InkPoint,
        radius_pt: f32,
    ) {
        self.live_erase.set_value(Some(LiveErase {
            page: slot.1,
            page_size: slot.2,
            tab_id,
            last: at,
            removed: Vec::new(),
        }));
        self.extend_erase(path, &[at], radius_pt);
    }

    /// Width in points of the page that is being erased on, if any.
    pub fn erasing_page_width(&self) -> Option<f32> {
        self.live_erase
            .with_value(|live| live.as_ref().map(|l| l.page_size.0))
    }

    /// Erase every stroke the eraser passes over on its way through the samples.
    pub fn extend_erase(&self, path: &str, samples: &[InkPoint], radius_pt: f32) {
        self.live_erase.update_value(|live| {
            let Some(live) = live.as_mut() else { return };
            for to in samples {
                let from = std::mem::replace(&mut live.last, *to);
                let hit = |s: &InkStroke| {
                    s.page == live.page && eraser_hits(s, from, *to, radius_pt, live.page_size)
                };
                let touched = self.pending.with_untracked(|l| {
                    l.iter().any(|p| p.tab_id == live.tab_id && hit(&p.stroke))
                });
                if touched {
                    self.pending.update(|l| {
                        for i in (0..l.len()).rev() {
                            if l[i].tab_id == live.tab_id && hit(&l[i].stroke) {
                                live.removed.push((i, l.remove(i)));
                            }
                        }
                    });
                }
                let gone: Vec<StoredInkStroke> = self.stored.with_value(|(stored_path, list)| {
                    if stored_path != path {
                        return Vec::new();
                    }
                    self.erased.with_untracked(|erased| {
                        list.iter()
                            .filter(|s| hit(&s.stroke))
                            .filter(|s| {
                                !erased.iter().any(|e| e.path == path && e.stored.at == s.at)
                            })
                            .cloned()
                            .collect()
                    })
                });
                if !gone.is_empty() {
                    self.erased.update(|l| {
                        l.extend(gone.into_iter().map(|stored| ErasedInk {
                            id: self.take_id(),
                            tab_id: live.tab_id.clone(),
                            path: path.to_string(),
                            stored,
                        }));
                    });
                }
            }
        });
    }

    /// Returns whether strokes stored in the PDF were erased, so the file has to be written.
    pub fn finish_erase(&self) -> bool {
        if let Some(live) = self.live_erase.try_update_value(Option::take).flatten()
            && !live.removed.is_empty()
        {
            self.push_erase_step(live.removed);
        }
        self.erased.with_untracked(|l| !l.is_empty())
    }

    /// Remove all strokes of this document that are not written yet. Undo brings them back.
    pub fn clear_pending(&self, tab_id: &str) {
        let mut removed = Vec::new();
        self.pending.update(|l| {
            for i in (0..l.len()).rev() {
                if l[i].tab_id == tab_id {
                    removed.push((i, l.remove(i)));
                }
            }
        });
        if !removed.is_empty() {
            self.push_erase_step(removed);
        }
    }

    /// `removed` was collected back to front at changing positions, so it is replayed in reverse.
    fn push_erase_step(&self, mut removed: Vec<(usize, PendingInk)>) {
        removed.reverse();
        self.redo.set(Vec::new());
        self.undo
            .update(|steps| steps.push(InkStep::Erase(removed)));
    }

    // --- Undo and redo -------------------------------------------------------------------

    pub fn can_undo(&self) -> bool {
        self.undo.with(|s| !s.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        self.redo.with(|s| !s.is_empty())
    }

    /// Undo one step of drawing. `false` means there is none, so the document's own undo applies.
    pub fn undo_step(&self) -> bool {
        let Some(step) = self.undo.try_update(Vec::pop).flatten() else {
            self.redo.set(Vec::new());
            return false;
        };
        self.pending.update(|l| match &step {
            InkStep::Draw(p) => l.retain(|q| q.id != p.id),
            InkStep::Erase(removed) => {
                for (i, p) in removed {
                    l.insert((*i).min(l.len()), p.clone());
                }
            }
        });
        self.redo.update(|s| s.push(step));
        true
    }

    /// Redo one step of drawing. Also `true` while strokes wait to be written: a redo of the
    /// document would replace the file below them.
    pub fn redo_step(&self) -> bool {
        let Some(step) = self.redo.try_update(Vec::pop).flatten() else {
            return self.pending.with_untracked(|l| !l.is_empty());
        };
        self.pending.update(|l| match &step {
            InkStep::Draw(p) => l.push(p.clone()),
            InkStep::Erase(removed) => l.retain(|q| !removed.iter().any(|(_, p)| p.id == q.id)),
        });
        self.undo.update(|s| s.push(step));
        true
    }

    // --- Writing to the PDF ----------------------------------------------------------------

    /// Take over everything that waits to be written. New strokes can be drawn meanwhile.
    fn begin_commit(&self, path_of: impl Fn(&str) -> Option<String>) -> Vec<InkBatch> {
        let drawn = self.pending.try_update(std::mem::take).unwrap_or_default();
        let erased = self.erased.try_update(std::mem::take).unwrap_or_default();
        self.clear_history();
        let mut batches: Vec<InkBatch> = Vec::new();
        let mut settling = Vec::new();
        for p in drawn {
            settling.push(SettlingInk {
                id: p.id,
                tab_id: p.tab_id.clone(),
                erased: false,
                stroke: p.stroke.clone(),
                base: path_of(&p.tab_id).unwrap_or_default(),
                out: None,
            });
            match batches.iter_mut().find(|b| b.tab_id == p.tab_id) {
                Some(batch) => batch.drawn.push(p),
                None => batches.push(InkBatch {
                    tab_id: p.tab_id.clone(),
                    drawn: vec![p],
                    erase: Vec::new(),
                    erase_path: String::new(),
                }),
            }
        }
        for e in erased {
            settling.push(SettlingInk {
                id: e.id,
                tab_id: e.tab_id.clone(),
                erased: true,
                stroke: e.stored.stroke,
                base: e.path.clone(),
                out: None,
            });
            let batch = match batches.iter().position(|b| b.tab_id == e.tab_id) {
                Some(i) => &mut batches[i],
                None => {
                    batches.push(InkBatch {
                        tab_id: e.tab_id,
                        drawn: Vec::new(),
                        erase: Vec::new(),
                        erase_path: String::new(),
                    });
                    batches.last_mut().expect("just pushed")
                }
            };
            batch.erase_path = e.path;
            batch.erase.push(e.stored.at);
        }
        self.settling.update(|l| l.extend(settling));
        self.committing.set(true);
        batches
    }

    /// `out` replaces `base` and contains the strokes (or, for `erased`, no longer does).
    fn written(&self, tab_id: &str, erased: bool, base: &str, out: &str) {
        self.settling.update(|l| {
            for s in l.iter_mut().filter(|s| s.tab_id == tab_id) {
                let just_written = s.out.is_none() && s.erased == erased;
                if just_written || s.out.as_deref() == Some(base) {
                    s.out = Some(out.to_string());
                }
                if s.out.is_none() {
                    // Still to be erased: the cover must outlast the render of this file, too.
                    s.base = out.to_string();
                }
            }
        });
    }

    /// Done with a batch. Whatever was not written waits again (strokes) or reappears (erased).
    fn release(&self, batch: InkBatch, drawn_written: bool) {
        self.settling
            .update(|l| l.retain(|s| s.tab_id != batch.tab_id || s.out.is_some()));
        if !drawn_written {
            self.pending.update(|l| {
                let newer = std::mem::replace(l, batch.drawn);
                l.extend(newer);
            });
        }
    }

    fn end_commit(&self) {
        self.committing.set(false);
    }

    /// A page image of `path` is on screen, so ink that is part of it needs no preview any more.
    pub fn page_rendered(&self, tab_id: &str, path: &str, page: u32) {
        let done = |s: &SettlingInk| {
            s.tab_id == tab_id && s.stroke.page == page && s.out.is_some() && s.base != path
        };
        if self.settling.try_with_untracked(|l| l.iter().any(done)) == Some(true) {
            self.settling.update(|l| l.retain(|s| !done(s)));
        }
    }

    /// The document now shows `path`. After an undo the previews of undone ink are dropped.
    pub fn path_changed(&self, tab_id: &str, path: &str) {
        let stale =
            |s: &SettlingInk| s.tab_id == tab_id && s.out.as_deref().is_some_and(|out| out != path);
        if self.settling.with_untracked(|l| l.iter().any(stale)) {
            self.settling.update(|l| l.retain(|s| !stale(s)));
        }
    }

    // --- Preview ---------------------------------------------------------------------------

    /// Re-run the caller when the preview may have changed.
    pub fn track(&self) {
        self.pending.track();
        self.settling.track();
        self.erased.track();
    }

    /// Bring the canvases of all pages up to date with the strokes of this document.
    pub fn repaint(&self, tab_id: &str, slots: &[PageSlot]) {
        for &(stage, page, page_size) in slots {
            let mut items: Vec<(u64, bool, InkStroke)> = Vec::new();
            self.erased.with_untracked(|l| {
                items.extend(
                    l.iter()
                        .filter(|e| e.tab_id == tab_id && e.stored.stroke.page == page)
                        .map(|e| (e.id, true, e.stored.stroke.clone())),
                );
            });
            self.settling.with_untracked(|l| {
                let of_page = || {
                    l.iter()
                        .filter(|s| s.tab_id == tab_id && s.stroke.page == page)
                };
                items.extend(
                    of_page()
                        .filter(|s| s.erased)
                        .map(|s| (s.id, true, s.stroke.clone())),
                );
                items.extend(
                    of_page()
                        .filter(|s| !s.erased)
                        .map(|s| (s.id, false, s.stroke.clone())),
                );
            });
            self.pending.with_untracked(|l| {
                items.extend(
                    l.iter()
                        .filter(|p| p.tab_id == tab_id && p.stroke.page == page)
                        .map(|p| (p.id, false, p.stroke.clone())),
                );
            });
            let live = self.live.with_value(|live| {
                live.as_ref()
                    .filter(|l| l.stage == stage)
                    .map(|l| l.stroke.clone())
            });
            let painted = self.painted.with_value(|m| m.get(&stage).cloned());
            if items.is_empty() && live.is_none() && painted.is_none() {
                continue;
            }
            let Some(stage_el) = stage_element(stage) else {
                self.painted.update_value(|m| {
                    m.remove(&stage);
                });
                continue;
            };
            if items.is_empty() && live.is_none() {
                Painter::release(&stage_el);
                self.painted.update_value(|m| {
                    m.remove(&stage);
                });
                continue;
            }
            let Some((painter, resized)) = Painter::for_stage(&stage_el, page_size) else {
                continue;
            };
            let ids: Vec<u64> = items.iter().map(|(id, _, _)| *id).collect();
            let keep = painted
                .filter(|done| !resized && ids.starts_with(done))
                .map(|done| done.len());
            if keep.is_none() {
                painter.clear();
            }
            for (_, erased, stroke) in items.iter().skip(keep.unwrap_or(0)) {
                if *erased {
                    painter.cover(stroke);
                } else {
                    painter.stroke(stroke);
                    painter.last_piece(stroke);
                }
            }
            if keep.is_none()
                && let Some(stroke) = live
            {
                painter.stroke(&stroke);
            }
            self.painted.update_value(|m| {
                m.insert(stage, ids);
            });
        }
    }
}

fn stage_element(stage: usize) -> Option<web_sys::Element> {
    web_sys::window()?
        .document()?
        .get_element_by_id(&format!("pdf-page-stage-{stage}"))
}

async fn sleep_ms(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(win) = web_sys::window() {
            let _ = win.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Write all waiting ink to the working files of its documents. Every document gets one undo
/// step for what was drawn and one for what was erased. Returns the files to report on.
pub async fn flush(
    ink: InkSession,
    tabs: ReadSignal<Vec<OpenTab>>,
    set_tabs: WriteSignal<Vec<OpenTab>>,
) -> Result<Option<String>, String> {
    // One writer at a time. A second caller waits, so that it finds the finished file.
    while ink.is_committing() {
        sleep_ms(15).await;
    }
    if !ink.has_work() {
        ink.clear_history();
        return Ok(None);
    }
    let path_of = move |tab_id: &str| {
        tabs.with_untracked(|list| {
            list.iter()
                .find(|t| t.id == tab_id)
                .map(|t| t.meta.file_path.clone())
        })
    };
    let write = async |tab_id: &str, erase: &[InkStrokeRef], add: &[InkStroke]| {
        loop {
            let Some(base) = path_of(tab_id) else {
                return Ok::<_, String>(None);
            };
            let out = tauri_api::create_temp_output("ink").await?;
            tauri_api::edit_ink(&base, erase, add, &out).await?;
            let meta = tauri_api::inspect_pdf(&out).await?;
            if path_of(tab_id).as_ref() != Some(&base) {
                // Another edit was applied meanwhile: build on its result instead. Addresses of
                // stored strokes are not valid there.
                if erase.is_empty() {
                    continue;
                }
                return Ok(None);
            }
            ink.written(tab_id, !erase.is_empty(), &base, &out);
            set_tabs.update(|list| {
                if let Some(tab) = list.iter_mut().find(|t| t.id == tab_id) {
                    tab.undo_stack.push(base.clone());
                    tab.redo_stack.clear();
                    tab.meta = meta;
                    tab.dirty = true;
                }
            });
            return Ok(Some((base, out)));
        }
    };
    let mut result = Ok(None);
    for mut batch in ink.begin_commit(path_of) {
        let mut drawn_written = true;
        let strokes = batch.strokes();
        if !strokes.is_empty() {
            match write(&batch.tab_id, &[], &strokes).await {
                Ok(done) => {
                    if let Some((base, out)) = done {
                        // New strokes are appended, so the addresses stay valid in this file.
                        if batch.erase_path == base {
                            batch.erase_path.clone_from(&out);
                        }
                        result = result.map(|_| Some(out));
                    }
                }
                Err(err) => {
                    drawn_written = false;
                    result = Err(err);
                }
            }
        }
        if drawn_written
            && !batch.erase.is_empty()
            && path_of(&batch.tab_id).as_ref() == Some(&batch.erase_path)
        {
            match write(&batch.tab_id, &batch.erase, &[]).await {
                Ok(Some((_, out))) => result = result.map(|_| Some(out)),
                Ok(None) => {}
                Err(err) => result = Err(err),
            }
        }
        ink.release(batch, drawn_written);
    }
    ink.end_commit();
    result
}

/// Draws strokes on the canvas of one page, in page points.
struct Painter {
    ctx: web_sys::CanvasRenderingContext2d,
    page: PageSize,
    /// Canvas pixels per point, horizontally and vertically.
    scale: (f64, f64),
    size: (f64, f64),
}

impl Painter {
    fn canvas(stage: &web_sys::Element) -> Option<web_sys::HtmlCanvasElement> {
        stage
            .query_selector(".pdf-ink-canvas")
            .ok()
            .flatten()?
            .dyn_into()
            .ok()
    }

    fn with_canvas(canvas: &web_sys::HtmlCanvasElement, page: PageSize) -> Option<Self> {
        let ctx: web_sys::CanvasRenderingContext2d =
            canvas.get_context("2d").ok().flatten()?.dyn_into().ok()?;
        ctx.set_line_cap("round");
        ctx.set_line_join("round");
        let size = (f64::from(canvas.width()), f64::from(canvas.height()));
        Some(Self {
            ctx,
            page,
            scale: (size.0 / f64::from(page.0), size.1 / f64::from(page.1)),
            size,
        })
    }

    /// The canvas as it is, without looking at the layout.
    fn existing(stage: &web_sys::Element, page: PageSize) -> Option<Self> {
        Self::with_canvas(&Self::canvas(stage)?, page)
    }

    /// The canvas in the resolution of the screen. The flag tells that resizing cleared it.
    fn for_stage(stage: &web_sys::Element, page: PageSize) -> Option<(Self, bool)> {
        let canvas = Self::canvas(stage)?;
        let rect = stage.get_bounding_client_rect();
        let dpr = web_sys::window()?.device_pixel_ratio();
        let (w, h) = (rect.width() * dpr, rect.height() * dpr);
        let shrink = (MAX_CANVAS_PIXELS / (w * h).max(1.0)).sqrt().min(1.0);
        let want = (
            (w * shrink).round().max(1.0) as u32,
            (h * shrink).round().max(1.0) as u32,
        );
        let resized = canvas.width().abs_diff(want.0) > 1 || canvas.height().abs_diff(want.1) > 1;
        if resized {
            canvas.set_width(want.0);
            canvas.set_height(want.1);
        }
        Some((Self::with_canvas(&canvas, page)?, resized))
    }

    /// Give the memory of a canvas without strokes back.
    fn release(stage: &web_sys::Element) {
        if let Some(canvas) = Self::canvas(stage) {
            canvas.set_width(1);
            canvas.set_height(1);
        }
    }

    fn clear(&self) {
        self.ctx.clear_rect(0.0, 0.0, self.size.0, self.size.1);
    }

    fn px(&self, p: Pt) -> (f64, f64) {
        (f64::from(p.0) * self.scale.0, f64::from(p.1) * self.scale.1)
    }

    fn pt(&self, stroke: &InkStroke, i: usize) -> Pt {
        to_pt(&stroke.points[i], self.page)
    }

    /// Width at a sample, rounded like in the PDF.
    fn width(stroke: &InkStroke, i: usize) -> f32 {
        (ink_width(stroke.width, stroke.points[i].pressure) * 10.0)
            .round()
            .max(1.0)
            / 10.0
    }

    fn pen(&self, color: RgbColor) {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        self.ctx.set_stroke_style_str(&format!(
            "rgb({},{},{})",
            c(color.r),
            c(color.g),
            c(color.b)
        ));
    }

    fn line(&self, from: Pt, to: Pt, width: f32) {
        let (from, to) = (self.px(from), self.px(to));
        self.ctx.set_line_width(f64::from(width) * self.scale.0);
        self.ctx.begin_path();
        self.ctx.move_to(from.0, from.1);
        self.ctx.line_to(to.0, to.1);
        self.ctx.stroke();
    }

    /// The curve through sample `i`, from the midpoint before it to the midpoint after it.
    fn curve(&self, stroke: &InkStroke, i: usize) {
        let at = self.pt(stroke, i);
        let from = self.px(mid(self.pt(stroke, i - 1), at));
        let to = self.px(mid(at, self.pt(stroke, i + 1)));
        let at = self.px(at);
        self.ctx
            .set_line_width(f64::from(Self::width(stroke, i)) * self.scale.0);
        self.ctx.begin_path();
        self.ctx.move_to(from.0, from.1);
        self.ctx.quadratic_curve_to(at.0, at.1, to.0, to.1);
        self.ctx.stroke();
    }

    /// Everything up to the midpoint before the last sample; the rest follows with the next one.
    fn stroke(&self, stroke: &InkStroke) {
        self.pen(stroke.color);
        match stroke.points.len() {
            0 => {}
            1 => {
                let p = self.pt(stroke, 0);
                self.line(p, (p.0 + 0.01, p.1), Self::width(stroke, 0));
            }
            n => {
                let (a, b) = (self.pt(stroke, 0), self.pt(stroke, 1));
                self.line(a, mid(a, b), Self::width(stroke, 0));
                for i in 1..n - 1 {
                    self.curve(stroke, i);
                }
            }
        }
    }

    /// The part that became final with the newest sample.
    fn newest_piece(&self, stroke: &InkStroke) {
        self.pen(stroke.color);
        match stroke.points.len() {
            0 | 1 => {}
            2 => {
                let (a, b) = (self.pt(stroke, 0), self.pt(stroke, 1));
                self.line(a, mid(a, b), Self::width(stroke, 0));
            }
            n => self.curve(stroke, n - 2),
        }
    }

    fn last_piece(&self, stroke: &InkStroke) {
        let n = stroke.points.len();
        if n >= 2 {
            self.pen(stroke.color);
            let (a, b) = (self.pt(stroke, n - 2), self.pt(stroke, n - 1));
            self.line(mid(a, b), b, Self::width(stroke, n - 1));
        }
    }

    /// Fade an erased stroke until the page has been rendered without it.
    fn cover(&self, stroke: &InkStroke) {
        let white = InkStroke {
            width: stroke.width + 0.8,
            color: RgbColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
            },
            ..stroke.clone()
        };
        self.stroke(&white);
        self.last_piece(&white);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: PageSize = (600.0, 800.0);

    fn point(x: f32, y: f32) -> InkPoint {
        InkPoint {
            x,
            y,
            pressure: NEUTRAL_PRESSURE,
        }
    }

    fn stroke(points: Vec<InkPoint>) -> InkStroke {
        InkStroke {
            page: 1,
            points,
            width: 2.0,
            color: RgbColor {
                r: 0.0,
                g: 0.0,
                b: 0.0,
            },
        }
    }

    #[test]
    fn neutral_pressure_draws_the_chosen_width() {
        assert!((ink_width(1.4, NEUTRAL_PRESSURE) - 1.4).abs() < 1e-6);
        assert!(ink_width(1.4, 0.0) > 0.0);
        assert!(ink_width(1.4, 1.0) > ink_width(1.4, 0.6));
    }

    #[test]
    fn a_fast_eraser_hits_the_line_it_crosses() {
        let line = stroke(vec![point(0.2, 0.5), point(0.8, 0.5)]);
        let hits = |from, to| eraser_hits(&line, from, to, 4.0, A4);
        assert!(hits(point(0.5, 0.1), point(0.5, 0.9)));
        assert!(hits(point(0.5, 0.504), point(0.5, 0.504)));
        assert!(!hits(point(0.5, 0.52), point(0.7, 0.52)));
        assert!(!hits(point(0.1, 0.1), point(0.1, 0.9)));
    }

    #[test]
    fn a_dot_can_be_erased() {
        let dot = stroke(vec![point(0.5, 0.5)]);
        assert!(eraser_hits(&dot, point(0.4, 0.5), point(0.6, 0.5), 4.0, A4));
        assert!(!eraser_hits(
            &dot,
            point(0.4, 0.6),
            point(0.6, 0.6),
            4.0,
            A4
        ));
    }
}
