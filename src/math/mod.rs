mod font;
mod layout;
mod parse;
mod symbols;

pub(crate) use font::{Step, outline};
pub(crate) use layout::{Drawing, Shape};
pub(crate) use parse::Macros;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Formula {
    nodes: parse::List,
    tag: Option<parse::List>,
    display: bool,
}

impl Formula {
    pub(crate) fn parse(source: &str, display: bool, macros: &mut Macros) -> Option<Self> {
        let parsed = parse::parse(source, macros)?;
        Some(Self {
            nodes: parsed.nodes,
            tag: parsed.tag,
            display,
        })
    }

    pub(crate) fn draw(&self, size: f64, width: f64) -> Option<Drawing> {
        layout::draw(&self.nodes, self.tag.as_ref(), self.display, size, width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing(input: &str, display: bool, width: f64) -> Drawing {
        Formula::parse(input, display, &mut Macros::default())
            .unwrap_or_else(|| panic!("could not parse {input}"))
            .draw(if display { 22.0 } else { 18.0 }, width)
            .expect("formula should fit the layout budget")
    }

    #[test]
    fn fraction_and_root_rules_stay_one_point_after_width_fitting() {
        let input = r"\sqrt{\frac{\partial u}{\partial t}} = \frac{1}{a^2 + b_2}";
        let wide = drawing(input, true, 576.0);
        let narrow = drawing(input, true, 40.0);
        assert!(wide.width > 40.0);
        assert!(narrow.width <= 40.5);
        for result in [wide, narrow] {
            let lines: Vec<_> = result
                .shapes
                .iter()
                .filter_map(|(shape, _)| match shape {
                    Shape::Rule { y, height, .. } => Some((*y, *height)),
                    _ => None,
                })
                .collect();
            assert_eq!(lines.len(), 3);
            assert!(lines.iter().all(|&(y, h)| y.fract() == 0.0 && h == 1.0));
        }
    }

    #[test]
    fn display_operators_use_limits_and_scripts_step_down() {
        let display = drawing(r"\sum_{i=1}^\infty x_i^2", true, 400.0);
        let inline = drawing(r"\sum_{i=1}^\infty x_i^2", false, 400.0);
        assert!(display.ascent > inline.ascent);
        assert!(display.descent > inline.descent);
        let nested = drawing(r"x^{y^z}", true, 400.0);
        let sizes: Vec<_> = nested
            .shapes
            .iter()
            .filter_map(|(shape, _)| match shape {
                Shape::Glyph { size, .. } => Some(*size),
                _ => None,
            })
            .collect();
        assert_eq!(sizes, [22.0, 22.0 * 0.7, 22.0 * 0.55]);
    }

    #[test]
    fn matrices_stretch_fences_and_aligned_tags_stay_inside_the_column() {
        let draw = drawing(
            r"\left[\begin{matrix} a & b \\ c & d \\ e & f \\ g & h \\ i & j \end{matrix}\right]",
            true,
            360.0,
        );
        assert!(draw.ascent + draw.descent > 120.0);
        assert!(draw.shapes.len() > 12);
        let tags = drawing(
            r"\begin{align} x &= y \\ a &= b + c \tag{*} \end{align}",
            true,
            230.0,
        );
        assert!((tags.width - 230.0).abs() < 0.1);
        assert!(tags.shapes.iter().any(|(shape, _)| {
            matches!(shape, Shape::Glyph { x, .. } if *x > tags.width - 20.0)
        }));
    }

    #[test]
    fn stacked_limits_centered_boxes_and_struts_use_native_layout() {
        let sum = drawing(r"\sum_{\substack{i<n\\j<m}} x_{ij}", true, 360.0);
        let explicit = drawing(
            r"\sum_{\begin{subarray}{c}i<n\\j<m\end{subarray}} x_{ij}",
            true,
            360.0,
        );
        assert_eq!(sum, explicit);
        assert!(sum.descent > drawing(r"\sum_{i<n} x_{ij}", true, 360.0).descent);

        let boxed = drawing(r"\hbox{cost $x^2$}", true, 360.0);
        assert_eq!(boxed, drawing(r"\text{cost $x^2$}", true, 360.0));
        let centered = drawing(r"\vcenter{\hbox{$\frac{a}{b}$}}", true, 360.0);
        assert!(((centered.ascent - centered.descent) * 0.5 - 22.0 * 0.258).abs() < 1e-9);
        assert!(
            centered
                .shapes
                .iter()
                .any(|(s, _)| matches!(s, Shape::Rule { .. }))
        );

        let strut = drawing(r"\mathstrut", true, 360.0);
        assert!(strut.shapes.is_empty());
        assert_eq!(strut.width, 0.0);
        assert!(strut.ascent > 0.0 && strut.descent > 0.0);
    }

    #[test]
    fn named_symbols_have_outlines_and_unsupported_input_is_not_rewritten() {
        let font = font::font();
        for table in [
            symbols::REL,
            symbols::BIN,
            symbols::ORD,
            symbols::OPEN,
            symbols::CLOSE,
            symbols::PUNCT,
            symbols::INNER,
            symbols::BIG,
            symbols::INTEGRAL,
            symbols::ACCENTS,
        ] {
            for entry in table.split_whitespace() {
                let character = entry.chars().next_back().unwrap();
                let glyph = font.find(character).unwrap_or_else(|| panic!("{entry}"));
                let mut steps = 0;
                outline(glyph, |_| steps += 1);
                assert!(steps > 0, "{entry}");
            }
        }
        for input in [
            r"\includegraphics{https://example.invalid/logo.png}",
            r"\ce{H2O}",
            r"\frac{1}",
            r"\sqrt[3{x}",
            r"\left(x",
            r"\begin{matrix}1\end{cases}",
        ] {
            assert!(
                Formula::parse(input, true, &mut Macros::default()).is_none(),
                "{input}"
            );
        }
    }

    #[test]
    fn macros_are_document_local_and_a_failed_formula_cannot_define_them() {
        let mut macros = Macros::default();
        let read = |input: &str, macros: &mut Macros| Formula::parse(input, false, macros);
        let initial = read(r"\newcommand{\abs}[1]{\left|#1\right|}\abs{x}", &mut macros).unwrap();
        let later = read(r"\abs{x}", &mut macros).unwrap();
        assert_eq!(initial, later);
        assert!(read(r"\abs{x}", &mut Macros::default()).is_none());
        assert!(read(r"\def\bad{42}\unknown", &mut macros).is_none());
        assert!(read(r"\bad", &mut macros).is_none());
        let optional = read(
            r"\newcommand{\take}[2][1]{\frac{#1}{#2}}\take[2]{x}",
            &mut macros,
        );
        assert_eq!(optional, read(r"\frac{2}{x}", &mut macros));
        assert!(optional.is_some());
        assert!(read(r"\def\a{\a}\a", &mut macros).is_none());
        assert!(read(&format!("{}x", r"\frac".repeat(500)), &mut macros).is_none());
    }

    #[test]
    fn unicode_superscripts_and_subscripts_share_tex_script_layout() {
        for (unicode, tex) in [
            ("x₁²⁺³", "x_1^{2+3}"),
            ("A²ₙ", "A^2_n"),
            ("X²_{i}", "X^2_i"),
            ("₁⁽²⁾", "_1^{(2)}"),
            ("xᵦᵞ", r"x_{\beta}^{\gamma}"),
        ] {
            assert_eq!(
                drawing(unicode, true, 360.0),
                drawing(tex, true, 360.0),
                "{unicode}"
            );
        }
        for malformed in ["x¹^2", "x_1₂", "x¹₂³"] {
            assert!(Formula::parse(malformed, true, &mut Macros::default()).is_none());
        }
    }
}
