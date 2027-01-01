use std::{ffi::CString, fmt::Write, ptr};

use gtk4_sys as gtk;

use crate::{
    colors,
    document::{
        Theme,
        flow::{Alignment, Block, Inline, Link, Paragraph, Table, TableWidth},
    },
};

use super::{Shell, connect, css, flow::Flow, links};

pub(super) struct Item {
    pub from: usize,
    pub to: usize,
    pub widget: *mut gtk::GtkWidget,
    widths: Vec<(*mut gtk::GtkWidget, f64)>,
}

impl Item {
    pub unsafe fn new(
        table: Table,
        flow: &Flow,
        shell: &Shell,
        from: usize,
        column: i32,
        theme: Theme,
    ) -> (Self, String) {
        let mut builder = Builder {
            flow,
            shell,
            from,
            column,
            theme,
            widths: Vec::new(),
            text: String::new(),
        };
        let widget = unsafe { builder.grid(table, 1.) };
        let item = Self {
            from,
            to: from + 1 + builder.text.chars().count(),
            widget,
            widths: builder.widths,
        };
        unsafe { item.resize(column) };
        (item, builder.text)
    }

    pub unsafe fn resize(&self, column: i32) {
        for &(widget, cap) in &self.widths {
            unsafe {
                gtk::gtk_widget_set_size_request(
                    widget,
                    (f64::from(column) * cap).round() as i32,
                    -1,
                );
            }
        }
    }

    pub unsafe fn highlight(&self, found: bool, current: bool) {
        unsafe {
            for (on, class) in [(found, c"found"), (current, c"current")] {
                if on {
                    css(self.widget, class);
                } else {
                    gtk::gtk_widget_remove_css_class(self.widget, class.as_ptr());
                }
            }
        }
    }
}

struct Builder<'a> {
    flow: &'a Flow,
    shell: &'a Shell,
    from: usize,
    column: i32,
    theme: Theme,
    widths: Vec<(*mut gtk::GtkWidget, f64)>,
    text: String,
}

impl Builder<'_> {
    unsafe fn grid(&mut self, mut table: Table, cap: f64) -> *mut gtk::GtkWidget {
        unsafe {
            let grid = gtk::gtk_grid_new();
            css(grid, c"flow-table");
            gtk::gtk_widget_set_halign(grid, gtk::GTK_ALIGN_START);
            let columns = table.columns.max(1);
            let share = match table.width {
                Some(TableWidth::Points(points)) => {
                    (points * 96. / 72. / f64::from(self.column)).clamp(0.1, 1.)
                }
                Some(TableWidth::Fraction(fraction)) => fraction.clamp(0.1, 1.),
                None => 1.,
            } * cap;
            let stops = stops(columns, &table.grid);
            self.widths.push((grid, share));
            table.cells.sort_by_key(|cell| (cell.row, cell.column));
            let mut row = None;
            for cell in table.cells {
                if let Some(previous) = row {
                    self.text
                        .push(if previous == cell.row { '\t' } else { '\n' });
                }
                row = Some(cell.row);
                let cellbox = gtk::gtk_box_new(gtk::GTK_ORIENTATION_VERTICAL, 2);
                css(cellbox, c"flow-cell");
                let left = cell.column.min(columns - 1);
                let span = cell.columns.max(1).min(columns - left);
                let cell_share = share * (stops[left + span] - stops[left]);
                self.widths.push((cellbox, cell_share));
                gtk::gtk_grid_attach(
                    grid.cast(),
                    cellbox,
                    left as i32,
                    cell.row as i32,
                    span as i32,
                    cell.rows.max(1) as i32,
                );
                let mut separated = false;
                for block in cell.blocks {
                    if separated {
                        self.text.push('\n');
                    }
                    match block {
                        Block::Paragraph(paragraph) => {
                            self.paragraph(cellbox, paragraph, cell_share)
                        }
                        Block::Table(table) => {
                            let nested = self.grid(table, cell_share * 0.94);
                            gtk::gtk_box_append(cellbox.cast(), nested);
                        }
                    }
                    separated = true;
                }
            }
            grid
        }
    }

    unsafe fn paragraph(&mut self, cellbox: *mut gtk::GtkWidget, paragraph: Paragraph, share: f64) {
        unsafe {
            self.flow.navigation(&paragraph, self.from);
            let alignment = paragraph.style.align;
            let mut markup = String::new();
            if let Some(marker) = paragraph.marker.as_deref() {
                let marker = marker.trim_end();
                self.text.push_str(marker);
                self.text.push(' ');
                escape(&mut markup, marker);
                markup.push(' ');
            }
            for run in paragraph.runs {
                let source = match run.content {
                    Inline::Text(text) => text,
                    Inline::Math(math) => math.source,
                    Inline::Image(image) => {
                        self.label(cellbox, &markup, alignment);
                        markup.clear();
                        if let Some(alt) = image.alt.as_deref() {
                            self.text.push_str(alt);
                        }
                        let picture = self.flow.picture(self.from, image, Some(share));
                        gtk::gtk_box_append(cellbox.cast(), picture);
                        continue;
                    }
                };
                self.text.push_str(&source);
                let href = match run.link.as_ref() {
                    Some(Link::Anchor(target)) => Some(format!("#{target}")),
                    Some(Link::External(uri)) if links::allowed(uri) => Some(uri.to_string()),
                    _ => None,
                };
                if let Some(href) = &href {
                    markup.push_str("<a href=\"");
                    escape(&mut markup, href);
                    markup.push_str("\">");
                }
                let style = &run.style;
                let size = (style.size.clamp(3., 48.) * 1024.).round() as i32;
                let _ = write!(&mut markup, "<span size=\"{size}\"");
                if style.bold || style.semibold {
                    markup.push_str(if style.bold {
                        " weight=\"bold\""
                    } else {
                        " weight=\"semibold\""
                    });
                }
                if style.monospace {
                    markup.push_str(" font_family=\"monospace\"");
                }
                if style.italic {
                    markup.push_str(" style=\"italic\"");
                }
                if style.underline {
                    markup.push_str(" underline=\"single\"");
                }
                if style.strike {
                    markup.push_str(" strikethrough=\"true\"");
                }
                if let Some(token) = style.token {
                    let color = colors::code(token, self.theme);
                    let _ = write!(&mut markup, " foreground=\"{color}\"");
                }
                markup.push('>');
                escape(&mut markup, &source);
                markup.push_str("</span>");
                if href.is_some() {
                    markup.push_str("</a>");
                }
            }
            self.label(cellbox, &markup, alignment);
        }
    }

    unsafe fn label(&self, cellbox: *mut gtk::GtkWidget, markup: &str, alignment: Alignment) {
        if markup.is_empty() {
            return;
        }
        unsafe {
            let text = CString::new(markup).unwrap_or_default();
            let label = gtk::gtk_label_new(ptr::null());
            gtk::gtk_label_set_markup(label.cast(), text.as_ptr());
            gtk::gtk_label_set_selectable(label.cast(), 1);
            gtk::gtk_label_set_wrap(label.cast(), 1);
            gtk::gtk_label_set_wrap_mode(label.cast(), pango_sys::PANGO_WRAP_WORD_CHAR);
            gtk::gtk_label_set_max_width_chars(label.cast(), 1);
            gtk::gtk_label_set_xalign(
                label.cast(),
                match alignment {
                    Alignment::Center => 0.5,
                    Alignment::Right => 1.,
                    _ => 0.,
                },
            );
            connect!(
                label,
                c"activate-link",
                activate,
                ptr::from_ref(self.shell).cast_mut()
            );
            gtk::gtk_box_append(cellbox.cast(), label);
        }
    }
}

unsafe extern "C" fn activate(
    _: *mut gtk::GtkLabel,
    uri: *const std::ffi::c_char,
    data: *mut std::ffi::c_void,
) -> i32 {
    unsafe {
        let shell = &*data.cast::<Shell>();
        if let Ok(uri) = std::ffi::CStr::from_ptr(uri).to_str() {
            shell.reader.flow.open_link(shell, links::from_uri(uri));
        }
        1
    }
}

fn stops(columns: usize, sizes: &[f64]) -> Vec<f64> {
    let total: f64 = sizes.iter().take(columns).sum();
    if sizes.len() < columns
        || !total.is_finite()
        || total <= 0.
        || sizes.iter().any(|size| *size <= 0.)
    {
        return (0..=columns).map(|at| at as f64 / columns as f64).collect();
    }
    let mut at = 0.;
    std::iter::once(0.)
        .chain(sizes.iter().take(columns).map(|size| {
            at += size / total;
            at
        }))
        .collect()
}

fn escape(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\0' => out.push('�'),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_spans_use_the_sum_of_column_shares() {
        let edges = stops(3, &[20., 40., 20.]);
        assert_eq!(edges, [0., 0.25, 0.75, 1.]);
        assert_eq!(edges[3] - edges[1], 0.75);
        assert_eq!(stops(2, &[50.]), [0., 0.5, 1.]);
    }
}
