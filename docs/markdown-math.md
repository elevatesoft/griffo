# Math in Markdown

Griffo renders common TeX-style math without running LaTeX, loading packages, or fetching anything. The [KaTeX support list](https://katex.org/docs/support_table.html) is the compatibility checklist, not a claim of full compatibility.

| Area | This implementation | Not covered yet or different |
| --- | --- | --- |
| Delimiters | Inline `$…$` and `\(…\)`; display `$$…$$`, `\[…\]`, and fenced `math` | Inline math must close on the same source line. `$5 and $10` stays text. |
| Arithmetic | Fractions, binomials, roots with an optional degree, scripts, and primes | Most legacy infix TeX syntax outside `\over`, `\choose`, `\atop`, `\brace`, `\brack`, and `\above`. |
| Symbols | Greek, common relations and arrows, large operators, standard function names, Unicode math alphabets | Some KaTeX-specific aliases and variant glyphs; character coverage is limited to the bundled font subset. |
| Layout | `\left`, `\middle`, `\right`, the four explicit delimiter sizes, matrices, cases, arrays, aligned and gathered equations, and `\tag` | Complete array preamble syntax and cross-reference resolution. |
| Accents and arrows | Common accents, braces, lines, several extensible arrows, and labels above and below them | Some specialized arrows and decorations. |
| Text and color | `\text`, common font variants, `\operatorname`, named or hexadecimal colors, color boxes | Unbundled text scripts, arbitrary CSS, URLs, and images. Formula colors are adjusted when needed for contrast. |
| Macros | Simple `\newcommand` and `\def` with bounded expansion. Definitions do not leak across documents. | TeX conditionals, arbitrary token expansion primitives, packages and whole LaTeX documents. |
| Other | Spacing, rules, boxed and canceled terms, and phantoms | Chemistry extensions, TikZ and page layout. |

Unknown or malformed expressions remain visible as source rather than rendering a partial formula. On macOS, selecting a rendered formula copies the original expression, including delimiters, and Find searches that source. The Windows viewer displays the source until its native formula renderer is added.
