//! Recover closed table grids whose borders share a single painted PDF path.

use pdf_oxide::{
    elements::{PathContent, PathOperation},
    geometry::Rect,
    layout::TextSpan,
    structure::table_extractor::{Table, TableCell, TableRow},
};

const SNAP: f32 = 1.0;
const MIN_SEGMENT: f32 = 5.0;
const MAX_RULES: usize = 512;

#[derive(Clone, Copy)]
struct Rule {
    position: f32,
    start: f32,
    end: f32,
}

pub(super) fn extract(spans: &[TextSpan], paths: &[PathContent]) -> Vec<Table> {
    let mut horizontal = Vec::new();
    let mut vertical = Vec::new();
    let mut segment = |(x0, y0): (f32, f32), (x1, y1): (f32, f32)| {
        if ![x0, x1, y0, y1].into_iter().all(f32::is_finite) {
            return;
        }
        if (y1 - y0).abs() <= SNAP && (x1 - x0).abs() >= MIN_SEGMENT {
            horizontal.push(Rule {
                position: (y0 + y1) / 2.0,
                start: x0.min(x1),
                end: x0.max(x1),
            });
        } else if (x1 - x0).abs() <= SNAP && (y1 - y0).abs() >= MIN_SEGMENT {
            vertical.push(Rule {
                position: (x0 + x1) / 2.0,
                start: y0.min(y1),
                end: y0.max(y1),
            });
        }
    };
    let mut operation_count = 0usize;
    for path in paths.iter().filter(|path| path.stroke_color.is_some()) {
        operation_count += path.operations.len();
        if operation_count > MAX_RULES {
            return Vec::new();
        }
        let (mut current, mut start) = (None, None);
        for operation in &path.operations {
            match *operation {
                PathOperation::MoveTo(x, y) => {
                    current = Some((x, y));
                    start = current;
                }
                PathOperation::LineTo(x, y) => {
                    if let Some(point) = current {
                        segment(point, (x, y));
                    }
                    current = Some((x, y));
                }
                PathOperation::Rectangle(x, y, width, height) => {
                    let vertices = [
                        (x, y),
                        (x + width, y),
                        (x + width, y + height),
                        (x, y + height),
                        (x, y),
                    ];
                    for pair in vertices.windows(2) {
                        segment(pair[0], pair[1]);
                    }
                    current = Some((x, y));
                    start = current;
                }
                PathOperation::ClosePath => {
                    if let (Some(from), Some(to)) = (current, start) {
                        segment(from, to);
                    }
                    current = start;
                }
                PathOperation::CurveTo(_, _, _, _, x, y) => current = Some((x, y)),
            }
        }
    }
    let horizontal = join_segments(horizontal);
    let mut groups: Vec<Vec<Rule>> = Vec::new();
    for rule in join_segments(vertical) {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| near(group[0].start, rule.start) && near(group[0].end, rule.end))
        {
            group.push(rule);
        } else {
            groups.push(vec![rule]);
        }
    }
    groups
        .into_iter()
        .filter_map(|group| grid(&group, &horizontal, spans))
        .collect()
}

// Cell-by-cell borders produce short, often duplicated strokes. Join only
// collinear strokes that touch or overlap, leaving gaps between tables intact.
fn join_segments(mut rules: Vec<Rule>) -> Vec<Rule> {
    rules.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut joined: Vec<Rule> = Vec::new();
    for rule in rules {
        if let Some(line) = joined
            .iter_mut()
            .find(|line| near(line.position, rule.position) && rule.start <= line.end + SNAP)
        {
            line.end = line.end.max(rule.end);
        } else {
            joined.push(rule);
        }
    }
    joined
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= SNAP
}

fn cuts(mut values: Vec<f32>) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    values.dedup_by(|a, b| near(*a, *b));
    values
}

fn grid(vertical: &[Rule], horizontal: &[Rule], spans: &[TextSpan]) -> Option<Table> {
    let xs = cuts(vertical.iter().map(|rule| rule.position).collect());
    if !(3..=16).contains(&xs.len()) {
        return None;
    }
    let (left, right) = (xs[0], xs[xs.len() - 1]);
    let (bottom, top) = (vertical[0].start, vertical[0].end);
    let ys = cuts(
        horizontal
            .iter()
            .filter(|rule| {
                near(left, rule.start)
                    && near(right, rule.end)
                    && rule.position >= bottom - SNAP
                    && rule.position <= top + SNAP
            })
            .map(|rule| rule.position)
            .collect(),
    );
    if ys.len() < 3 || !near(ys[0], bottom) || !near(ys[ys.len() - 1], top) {
        return None;
    }
    let row_count = ys.len() - 1;
    let col_count = xs.len() - 1;
    let mut contents = vec![vec![Vec::<&TextSpan>::new(); col_count]; row_count];
    for span in spans.iter().filter(|span| !span.text.trim().is_empty()) {
        let x = span.bbox.x + span.bbox.width / 2.0;
        let y = span.bbox.y + span.bbox.height / 2.0;
        let Some(row) = interval(&ys, y) else {
            continue;
        };
        let Some(col) = interval(&xs, x) else {
            continue;
        };
        contents[row_count - row - 1][col].push(span);
    }
    if contents
        .iter()
        .filter(|row| row.iter().filter(|cell| !cell.is_empty()).count() >= 2)
        .count()
        < 2
    {
        return None;
    }
    let rows = contents
        .into_iter()
        .enumerate()
        .map(|(row, cells)| TableRow {
            cells: cells
                .into_iter()
                .map(|mut spans| {
                    spans.sort_by(|a, b| {
                        b.bbox
                            .y
                            .round()
                            .total_cmp(&a.bbox.y.round())
                            .then_with(|| a.bbox.x.total_cmp(&b.bbox.x))
                    });
                    TableCell {
                        text: spans
                            .iter()
                            .map(|span| span.text.trim())
                            .collect::<Vec<_>>()
                            .join(" "),
                        spans: Vec::new(),
                        colspan: 1,
                        rowspan: 1,
                        mcids: Vec::new(),
                        bbox: None,
                        is_header: row == 0,
                    }
                })
                .collect(),
            is_header: row == 0,
        })
        .collect();
    Some(Table {
        rows,
        has_header: true,
        col_count,
        bbox: Some(Rect::new(left, bottom, right - left, top - bottom)),
    })
}

fn interval(cuts: &[f32], value: f32) -> Option<usize> {
    cuts.windows(2)
        .position(|pair| value >= pair[0] && value < pair[1])
}
