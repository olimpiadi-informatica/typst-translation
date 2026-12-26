use std::cmp::Ordering;

use typst::layout::{Abs, Frame, FrameItem, Point, Transform};
use typst::syntax::{FileId, Source};
use typst_layout::PagedDocument;

use crate::typst::SyncRect;

const MARGIN_PT: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct RectPt {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

fn clip_axis(min: f64, max: f64, limit: f64) -> Option<(f32, f32)> {
    if !limit.is_finite() || limit <= 0.0 || !min.is_finite() || !max.is_finite() || min > max {
        return None;
    }
    if max < 0.0 || (max == 0.0 && min < 0.0) || min > limit || (min == limit && max > limit) {
        return None;
    }
    let c0 = min.clamp(0.0, limit) as f32;
    let c1 = max.clamp(0.0, limit) as f32;
    if !c0.is_finite() || !c1.is_finite() || (max > min && c1 <= c0) {
        return None;
    }
    Some((c0, c1))
}

impl RectPt {
    fn from_transformed(
        ts: Transform,
        a: Point,
        b: Point,
        page_w: f64,
        page_h: f64,
    ) -> Option<Self> {
        let corners = [
            Point::new(a.x, a.y).transform(ts),
            Point::new(b.x, a.y).transform(ts),
            Point::new(a.x, b.y).transform(ts),
            Point::new(b.x, b.y).transform(ts),
        ];
        if corners
            .iter()
            .any(|p| !p.x.to_pt().is_finite() || !p.y.to_pt().is_finite())
        {
            return None;
        }
        let min_x = corners
            .iter()
            .map(|p| p.x.to_pt())
            .fold(f64::INFINITY, f64::min);
        let max_x = corners
            .iter()
            .map(|p| p.x.to_pt())
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = corners
            .iter()
            .map(|p| p.y.to_pt())
            .fold(f64::INFINITY, f64::min);
        let max_y = corners
            .iter()
            .map(|p| p.y.to_pt())
            .fold(f64::NEG_INFINITY, f64::max);
        Self::clip_to_page(min_x, min_y, max_x, max_y, page_w, page_h)
    }

    fn clip_to_page(
        min_x: f64,
        min_y: f64,
        max_x: f64,
        max_y: f64,
        page_w: f64,
        page_h: f64,
    ) -> Option<Self> {
        let (x0, x1) = clip_axis(min_x, max_x, page_w)?;
        let (y0, y1) = clip_axis(min_y, max_y, page_h)?;
        if x1 <= x0 && y1 <= y0 {
            return None;
        }
        Some(Self {
            min_x: x0,
            min_y: y0,
            max_x: x1,
            max_y: y1,
        })
    }

    fn area(&self) -> f32 {
        (self.max_x - self.min_x) * (self.max_y - self.min_y)
    }

    fn dx_dy(&self, cx: f32, cy: f32) -> (f32, f32) {
        let dx = (self.min_x - cx).max(cx - self.max_x).max(0.0);
        let dy = (self.min_y - cy).max(cy - self.max_y).max(0.0);
        (dx, dy)
    }

    fn to_sync_rect(self, page: u16, page_w: f64, page_h: f64) -> SyncRect {
        let x0 = (self.min_x as f64 / page_w).clamp(0.0, 1.0);
        let y0 = (self.min_y as f64 / page_h).clamp(0.0, 1.0);
        let x1 = (self.max_x as f64 / page_w).clamp(0.0, 1.0);
        let y1 = (self.max_y as f64 / page_h).clamp(0.0, 1.0);
        SyncRect {
            page,
            x: x0 as f32,
            y: y0 as f32,
            w: (x1 - x0).max(0.0) as f32,
            h: (y1 - y0).max(0.0) as f32,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum ClickRank {
    Inside { non_text: bool, area: f32 },
    Near { non_text: bool, dist_sq: f32 },
    Outside { dist_sq: f32, non_text: bool },
}

impl ClickRank {
    fn for_hit(rect: RectPt, cx: f32, cy: f32, is_text: bool) -> Self {
        let non_text = !is_text;
        let (dx, dy) = rect.dx_dy(cx, cy);
        let euclid_sq = dx * dx + dy * dy;
        if euclid_sq == 0.0 {
            Self::Inside {
                non_text,
                area: rect.area(),
            }
        } else if euclid_sq <= MARGIN_PT * MARGIN_PT {
            Self::Near {
                non_text,
                dist_sq: euclid_sq,
            }
        } else {
            Self::Outside {
                dist_sq: dx * dx + (dy * 4.0).powi(2),
                non_text,
            }
        }
    }

    fn cmp(self, other: Self) -> Ordering {
        match (self, other) {
            (
                Self::Inside {
                    non_text: a_nt,
                    area: a_area,
                },
                Self::Inside {
                    non_text: b_nt,
                    area: b_area,
                },
            ) => a_nt.cmp(&b_nt).then_with(|| a_area.total_cmp(&b_area)),
            (Self::Inside { .. }, _) => Ordering::Less,
            (_, Self::Inside { .. }) => Ordering::Greater,
            (
                Self::Near {
                    non_text: a_nt,
                    dist_sq: a_d,
                },
                Self::Near {
                    non_text: b_nt,
                    dist_sq: b_d,
                },
            ) => a_nt.cmp(&b_nt).then_with(|| a_d.total_cmp(&b_d)),
            (Self::Near { .. }, _) => Ordering::Less,
            (_, Self::Near { .. }) => Ordering::Greater,
            (
                Self::Outside {
                    dist_sq: a_d,
                    non_text: a_nt,
                },
                Self::Outside {
                    dist_sq: b_d,
                    non_text: b_nt,
                },
            ) => a_d.total_cmp(&b_d).then_with(|| a_nt.cmp(&b_nt)),
        }
    }
}

struct GlyphSpan {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    byte_start: usize,
}

fn resolve_glyph_offset(cx: f32, cy: f32, glyphs: &[GlyphSpan]) -> Option<usize> {
    glyphs
        .iter()
        .min_by(|a, b| {
            let seg_len_sq = |g: &GlyphSpan| {
                let dx = g.x1 - g.x0;
                let dy = g.y1 - g.y0;
                dx * dx + dy * dy
            };
            let dist_sq = |g: &GlyphSpan| {
                let dx = g.x1 - g.x0;
                let dy = g.y1 - g.y0;
                let len_sq = dx * dx + dy * dy;
                let t = if len_sq > 0.0 {
                    (((cx - g.x0) * dx + (cy - g.y0) * dy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let ex = g.x0 + t * dx - cx;
                let ey = g.y0 + t * dy - cy;
                ex * ex + ey * ey
            };
            let mid_sq = |g: &GlyphSpan| {
                let mx = (g.x0 + g.x1) * 0.5 - cx;
                let my = (g.y0 + g.y1) * 0.5 - cy;
                mx * mx + my * my
            };
            dist_sq(a)
                .total_cmp(&dist_sq(b))
                .then_with(|| (seg_len_sq(a) <= 0.0).cmp(&(seg_len_sq(b) <= 0.0)))
                .then_with(|| mid_sq(a).total_cmp(&mid_sq(b)))
        })
        .map(|g| g.byte_start)
}

struct SpanHit<'a> {
    rect: RectPt,
    byte_start: usize,
    byte_end: usize,
    is_text: bool,
    glyphs: &'a [GlyphSpan],
}

struct FrameWalker<'a, F> {
    page_w: f64,
    page_h: f64,
    source: &'a Source,
    file_id: FileId,
    collect_glyphs: bool,
    on_span: F,
}

impl<F: FnMut(SpanHit<'_>)> FrameWalker<'_, F> {
    #[allow(clippy::too_many_arguments)]
    fn emit_box(
        &mut self,
        ts: Transform,
        a: Point,
        b: Point,
        byte_start: usize,
        byte_end: usize,
        is_text: bool,
        glyphs: &[GlyphSpan],
    ) {
        let Some(rect) = RectPt::from_transformed(ts, a, b, self.page_w, self.page_h) else {
            return;
        };
        (self.on_span)(SpanHit {
            rect,
            byte_start,
            byte_end,
            is_text,
            glyphs,
        });
    }

    fn walk(&mut self, frame: &Frame, ts: Transform) {
        for (pos, item) in frame.items() {
            let item_ts = ts.pre_concat(Transform::translate(pos.x, pos.y));
            match item {
                FrameItem::Group(group) => {
                    self.walk(&group.frame, item_ts.pre_concat(group.transform));
                }
                FrameItem::Text(text) => {
                    let y0 = text.size * -0.85;
                    let y1 = text.size * 0.25;
                    let y_mid = (y0 + y1) * 0.5;
                    let mut x = Abs::zero();
                    let mut glyph_spans = Vec::new();
                    for run in text.glyphs.chunk_by(|a, b| a.span.0 == b.span.0) {
                        let x0 = x;
                        let span = run[0].span.0;
                        let target = (span.id() == Some(self.file_id))
                            .then(|| self.source.find(span))
                            .flatten();
                        let Some(node) = target else {
                            for g in run {
                                x += g.x_advance.at(text.size);
                            }
                            continue;
                        };
                        let r = node.range();
                        let (mut min_s, mut max_e) = (r.end, r.start);
                        glyph_spans.clear();
                        for g in run {
                            let gx0 = x;
                            x += g.x_advance.at(text.size);
                            let s = (r.start + g.span.1 as usize).min(r.end);
                            let e = (s + g.range().len()).min(r.end);
                            min_s = min_s.min(s);
                            max_e = max_e.max(e);
                            if self.collect_glyphs {
                                let p0 = Point::new(gx0, y_mid).transform(item_ts);
                                let p1 = Point::new(x, y_mid).transform(item_ts);
                                glyph_spans.push(GlyphSpan {
                                    x0: p0.x.to_pt() as f32,
                                    y0: p0.y.to_pt() as f32,
                                    x1: p1.x.to_pt() as f32,
                                    y1: p1.y.to_pt() as f32,
                                    byte_start: s,
                                });
                            }
                        }
                        if x == x0 {
                            continue;
                        }
                        self.emit_box(
                            item_ts,
                            Point::new(x0, y0),
                            Point::new(x, y1),
                            min_s,
                            max_e,
                            true,
                            &glyph_spans,
                        );
                    }
                }
                FrameItem::Image(_, size, span) => {
                    if span.id() == Some(self.file_id)
                        && let Some(node) = self.source.find(*span)
                    {
                        let r = node.range();
                        self.emit_box(
                            item_ts,
                            Point::zero(),
                            Point::new(size.x, size.y),
                            r.start,
                            r.end,
                            false,
                            &[],
                        );
                    }
                }
                FrameItem::Shape(shape, span) => {
                    if span.id() == Some(self.file_id)
                        && let Some(node) = self.source.find(*span)
                    {
                        let r = node.range();
                        let bbox = shape.bbox(true);
                        self.emit_box(item_ts, bbox.min, bbox.max, r.start, r.end, false, &[]);
                    }
                }
                FrameItem::Link(..) | FrameItem::Tag(..) => {}
            }
        }
    }
}

pub fn jump_from_click(
    doc: &PagedDocument,
    source: &Source,
    page: u16,
    px: f32,
    py: f32,
) -> Option<(usize, SyncRect)> {
    if !px.is_finite() || !py.is_finite() {
        return None;
    }
    let p = doc.pages().get(page as usize)?;
    let page_w = p.frame.width().to_pt();
    let page_h = p.frame.height().to_pt();
    if !page_w.is_finite() || !page_h.is_finite() || page_w <= 0.0 || page_h <= 0.0 {
        return None;
    }
    let cx = px * page_w as f32;
    let cy = py * page_h as f32;
    if !cx.is_finite() || !cy.is_finite() {
        return None;
    }

    let mut best: Option<(ClickRank, usize, RectPt)> = None;
    let mut walker = FrameWalker {
        page_w,
        page_h,
        source,
        file_id: source.id(),
        collect_glyphs: true,
        on_span: |hit: SpanHit<'_>| {
            let rank = ClickRank::for_hit(hit.rect, cx, cy, hit.is_text);
            if best.is_none_or(|(b, _, _)| rank.cmp(b) == Ordering::Less) {
                let offset = resolve_glyph_offset(cx, cy, hit.glyphs).unwrap_or(hit.byte_start);
                best = Some((rank, offset, hit.rect));
            }
        },
    };
    walker.walk(&p.frame, Transform::identity());
    best.map(|(_, offset, rect)| (offset, rect.to_sync_rect(page, page_w, page_h)))
}

pub fn jump_from_cursor(
    doc: &PagedDocument,
    source: &Source,
    byte_offset: usize,
) -> Option<SyncRect> {
    let mut best: Option<((usize, bool, usize), SyncRect)> = None;
    for (page_idx, p) in doc.pages().iter().enumerate() {
        let Ok(page) = u16::try_from(page_idx) else {
            break;
        };
        let page_w = p.frame.width().to_pt();
        let page_h = p.frame.height().to_pt();
        if !page_w.is_finite() || !page_h.is_finite() || page_w <= 0.0 || page_h <= 0.0 {
            continue;
        }
        let mut walker = FrameWalker {
            page_w,
            page_h,
            source,
            file_id: source.id(),
            collect_glyphs: false,
            on_span: |hit: SpanHit<'_>| {
                let dist = byte_offset
                    .saturating_sub(hit.byte_end)
                    .max(hit.byte_start.saturating_sub(byte_offset));
                let score = (
                    dist,
                    byte_offset < hit.byte_start,
                    hit.byte_end.saturating_sub(hit.byte_start),
                );
                if best.is_none_or(|(b, _)| score < b) {
                    best = Some((score, hit.rect.to_sync_rect(page, page_w, page_h)));
                }
            },
        };
        walker.walk(&p.frame, Transform::identity());
    }
    best.map(|(_, rect)| rect)
}

#[cfg(test)]
mod tests {
    use typst::layout::{Angle, Ratio};

    use super::*;

    fn hspan(x0: f32, x1: f32, byte_start: usize) -> GlyphSpan {
        GlyphSpan {
            x0,
            y0: 100.0,
            x1,
            y1: 100.0,
            byte_start,
        }
    }

    #[test]
    fn clip_to_page_handles_edges_offpage_and_nonfinite() {
        assert_eq!(
            RectPt::clip_to_page(-50.0, 10.0, -10.0, 40.0, 595.0, 842.0),
            None
        );
        assert_eq!(
            RectPt::clip_to_page(-50.0, 10.0, 0.0, 40.0, 595.0, 842.0),
            None
        );
        assert_eq!(
            RectPt::clip_to_page(595.0, 10.0, 620.0, 40.0, 595.0, 842.0),
            None
        );
        assert_eq!(
            RectPt::clip_to_page(10.0, 10.0, 10.0, 10.0, 595.0, 842.0),
            None
        );
        assert_eq!(
            RectPt::clip_to_page(20.0, 10.0, 10.0, 40.0, 595.0, 842.0),
            None
        );
        assert_eq!(
            RectPt::clip_to_page(0.0, 10.0, 50.0, 40.0, f64::NAN, 842.0),
            None
        );
        assert_eq!(
            RectPt::clip_to_page(0.0, 10.0, 50.0, 40.0, f64::INFINITY, 842.0),
            None
        );
        assert_eq!(
            RectPt::clip_to_page(594.99999999, 10.0, 620.0, 50.0, 595.0, 842.0),
            None
        );
        assert_eq!(
            RectPt::clip_to_page(-10.0, 20.0, 30.0, 50.0, 595.0, 842.0),
            Some(RectPt {
                min_x: 0.0,
                min_y: 20.0,
                max_x: 30.0,
                max_y: 50.0,
            })
        );
        assert_eq!(
            RectPt::clip_to_page(0.0, 10.0, 0.0, 50.0, 595.0, 842.0),
            Some(RectPt {
                min_x: 0.0,
                min_y: 10.0,
                max_x: 0.0,
                max_y: 50.0,
            })
        );
    }

    #[test]
    fn from_transformed_and_to_sync_rect() {
        let flipped = Transform::translate(Abs::pt(100.0), Abs::pt(100.0))
            .pre_concat(Transform::scale(Ratio::new(-1.0), Ratio::new(-1.0)));
        let r = RectPt::from_transformed(
            flipped,
            Point::new(Abs::pt(0.0), Abs::pt(0.0)),
            Point::new(Abs::pt(20.0), Abs::pt(10.0)),
            595.0,
            842.0,
        )
        .unwrap();
        assert_eq!(
            r,
            RectPt {
                min_x: 80.0,
                min_y: 90.0,
                max_x: 100.0,
                max_y: 100.0,
            }
        );

        let rot90 = Transform::translate(Abs::pt(100.0), Abs::pt(100.0))
            .pre_concat(Transform::rotate(Angle::deg(90.0)));
        let rr = RectPt::from_transformed(
            rot90,
            Point::new(Abs::pt(0.0), Abs::pt(0.0)),
            Point::new(Abs::pt(20.0), Abs::pt(10.0)),
            595.0,
            842.0,
        )
        .unwrap();
        assert!((rr.max_x - rr.min_x - 10.0).abs() < 1e-3);
        assert!((rr.max_y - rr.min_y - 20.0).abs() < 1e-3);

        let inf_ts = Transform::translate(Abs::inf(), Abs::pt(0.0));
        assert_eq!(
            RectPt::from_transformed(
                inf_ts,
                Point::zero(),
                Point::new(Abs::pt(10.0), Abs::pt(10.0)),
                595.0,
                842.0,
            ),
            None
        );

        let sr = RectPt {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 595.2756,
            max_y: 841.8898,
        }
        .to_sync_rect(1, 595.27559055, 841.88976378);
        assert_eq!(sr.page, 1);
        assert!(sr.x >= 0.0 && sr.x + sr.w <= 1.0);
        assert!(sr.y >= 0.0 && sr.y + sr.h <= 1.0);
    }

    #[test]
    fn click_rank_orders_inside_near_and_outside_cleanly() {
        let text_rect = RectPt {
            min_x: 100.0,
            min_y: 100.0,
            max_x: 300.0,
            max_y: 112.0,
        };
        let shape_line = RectPt {
            min_x: 100.0,
            min_y: 111.0,
            max_x: 300.0,
            max_y: 112.0,
        };
        let inside_text = ClickRank::for_hit(text_rect, 150.0, 111.5, true);
        let inside_line = ClickRank::for_hit(shape_line, 150.0, 111.5, false);
        assert_eq!(inside_text.cmp(inside_line), Ordering::Less);
        assert_eq!(inside_line.cmp(inside_text), Ordering::Greater);

        let small_text = RectPt {
            min_x: 140.0,
            min_y: 100.0,
            max_x: 160.0,
            max_y: 112.0,
        };
        let inside_small = ClickRank::for_hit(small_text, 150.0, 106.0, true);
        assert_eq!(inside_small.cmp(inside_text), Ordering::Less);

        let tiny_far = RectPt {
            min_x: 150.0,
            min_y: 97.5,
            max_x: 153.0,
            max_y: 99.0,
        };
        let near_wide = ClickRank::for_hit(text_rect, 151.0, 99.8, true);
        let near_tiny = ClickRank::for_hit(tiny_far, 151.0, 99.8, true);
        assert_eq!(near_wide.cmp(near_tiny), Ordering::Less);

        let nearby_img = RectPt {
            min_x: 100.0,
            min_y: 300.0,
            max_x: 400.0,
            max_y: 500.0,
        };
        let far_header = RectPt {
            min_x: 100.0,
            min_y: 20.0,
            max_x: 200.0,
            max_y: 32.0,
        };
        let outside_img = ClickRank::for_hit(nearby_img, 200.0, 295.0, false);
        let outside_text = ClickRank::for_hit(far_header, 200.0, 295.0, true);
        assert_eq!(outside_img.cmp(outside_text), Ordering::Less);

        // Outside prefers same-line horizontal distance over vertical distance (4x dy weight).
        let same_line = RectPt {
            min_x: 120.0,
            min_y: 200.0,
            max_x: 200.0,
            max_y: 212.0,
        };
        let above_line = RectPt {
            min_x: 80.0,
            min_y: 178.0,
            max_x: 120.0,
            max_y: 190.0,
        };
        let r_same = ClickRank::for_hit(same_line, 100.0, 206.0, true);
        let r_above = ClickRank::for_hit(above_line, 100.0, 206.0, true);
        assert_eq!(r_same.cmp(r_above), Ordering::Less);
    }

    #[test]
    fn resolve_glyph_offset_ltr() {
        let glyphs = [
            hspan(10.0, 20.0, 10),
            hspan(20.0, 25.0, 11),
            hspan(25.0, 45.0, 12),
        ];
        assert_eq!(resolve_glyph_offset(5.0, 100.0, &glyphs), Some(10));
        assert_eq!(resolve_glyph_offset(22.0, 100.0, &glyphs), Some(11));
        assert_eq!(resolve_glyph_offset(40.0, 100.0, &glyphs), Some(12));
    }

    #[test]
    fn resolve_glyph_offset_rtl() {
        let glyphs = [
            hspan(10.0, 20.0, 24),
            hspan(20.0, 30.0, 22),
            hspan(30.0, 40.0, 20),
        ];
        assert_eq!(resolve_glyph_offset(15.0, 100.0, &glyphs), Some(24));
        assert_eq!(resolve_glyph_offset(25.0, 100.0, &glyphs), Some(22));
        assert_eq!(resolve_glyph_offset(35.0, 100.0, &glyphs), Some(20));
    }

    #[test]
    fn resolve_glyph_offset_mixed_bidi_and_zero_width() {
        let glyphs = [
            hspan(10.0, 20.0, 30),
            hspan(20.0, 20.0, 19),
            hspan(20.0, 28.0, 15),
            hspan(28.0, 40.0, 16),
            hspan(40.0, 50.0, 10),
        ];
        assert_eq!(resolve_glyph_offset(20.0, 100.0, &glyphs), Some(15));
        assert_eq!(resolve_glyph_offset(20.5, 100.0, &glyphs), Some(15));
        assert_eq!(resolve_glyph_offset(35.0, 100.0, &glyphs), Some(16));
        assert_eq!(resolve_glyph_offset(45.0, 100.0, &glyphs), Some(10));
    }

    #[test]
    fn resolve_glyph_offset_rotated_vertical_and_45deg() {
        let vglyphs = [
            GlyphSpan {
                x0: 50.0,
                y0: 10.0,
                x1: 50.0,
                y1: 20.0,
                byte_start: 10,
            },
            GlyphSpan {
                x0: 50.0,
                y0: 20.0,
                x1: 50.0,
                y1: 30.0,
                byte_start: 11,
            },
            GlyphSpan {
                x0: 50.0,
                y0: 30.0,
                x1: 50.0,
                y1: 40.0,
                byte_start: 12,
            },
        ];
        assert_eq!(resolve_glyph_offset(50.0, 15.0, &vglyphs), Some(10));
        assert_eq!(resolve_glyph_offset(50.0, 25.0, &vglyphs), Some(11));
        assert_eq!(resolve_glyph_offset(50.0, 35.0, &vglyphs), Some(12));

        let dglyphs = [
            GlyphSpan {
                x0: 300.0,
                y0: 400.0,
                x1: 310.0,
                y1: 410.0,
                byte_start: 10,
            },
            GlyphSpan {
                x0: 310.0,
                y0: 410.0,
                x1: 320.0,
                y1: 420.0,
                byte_start: 11,
            },
        ];
        assert_eq!(resolve_glyph_offset(365.0, 345.0, &dglyphs), Some(10));
        assert_eq!(resolve_glyph_offset(300.0, 400.0, &[]), None);
    }
}
