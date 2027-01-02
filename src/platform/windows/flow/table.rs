use crate::document::flow::{Table, TableWidth};

use super::*;

const PAD: f32 = 6.0;

pub(in crate::platform::windows) struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

pub(super) fn append(
    factory: &IDWriteFactory,
    format: &IDWriteTextFormat,
    font: Option<&CodeFont>,
    table: &Table,
    width: f32,
    flow: &mut FlowLayout,
) -> Result<()> {
    if table.columns == 0 || table.cells.is_empty() {
        return Ok(());
    }
    let table_width = match table.width {
        Some(TableWidth::Points(w)) => w as f32 * DIP_PER_POINT,
        Some(TableWidth::Fraction(w)) => width * w as f32,
        None => width,
    }
    .clamp(1.0, width);
    let ratios =
        (0..table.columns).map(|i| table.grid.get(i).copied().unwrap_or(1.0).max(0.01) as f32);
    let total: f32 = ratios.clone().sum();
    let mut xs = vec![0.0];
    for portion in ratios {
        xs.push(xs.last().copied().unwrap_or_default() + portion * table_width / total);
    }

    let mut rows = vec![
        24.0_f32;
        table
            .cells
            .iter()
            .map(|cell| cell.row + cell.rows.max(1))
            .max()
            .unwrap_or_default()
    ];
    let mut layouts = Vec::with_capacity(table.cells.len());
    let top = flow.height;
    for cell in &table.cells {
        let Some((&left, &right)) = xs.get(cell.column).zip(xs.get(cell.column + cell.columns))
        else {
            continue;
        };
        let mut frame = Frame {
            x: left,
            y: 0.0,
            width: right - left,
            height: 0.0,
        };
        let block_start = flow.paragraphs.len();
        let frame_start = flow.cells.len();
        let pad_x = PAD.min(frame.width * 0.2);
        flow.height = 0.0;
        super::append(
            factory,
            format,
            font,
            &cell.blocks,
            (frame.width - 2.0 * pad_x).max(1.0),
            flow,
        )?;
        let row_end = cell.row + cell.rows.max(1);
        let row_total: f32 = rows[cell.row..row_end].iter().sum();
        rows[row_end - 1] += (flow.height + 2.0 * PAD - row_total).max(0.0);
        frame.x += pad_x;
        layouts.push((
            block_start..flow.paragraphs.len(),
            frame_start..flow.cells.len(),
            cell.row..row_end,
            frame,
            pad_x,
        ));
    }
    let mut ys = vec![top];
    for height in rows {
        ys.push(ys.last().copied().unwrap_or(top) + height);
    }
    for (blocks, nested, rows, mut frame, pad_x) in layouts {
        frame.y = ys[rows.start];
        frame.height = ys[rows.end] - frame.y;
        for paragraph in &mut flow.paragraphs[blocks] {
            paragraph.x += frame.x;
            paragraph.y += frame.y + PAD;
        }
        for child in &mut flow.cells[nested] {
            child.x += frame.x;
            child.y += frame.y + PAD;
        }
        frame.x -= pad_x;
        flow.cells.push(frame);
    }
    flow.height = ys.last().copied().unwrap_or(top) + 8.0;
    Ok(())
}
