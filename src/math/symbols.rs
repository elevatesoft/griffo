#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    Ord,
    Op,
    Bin,
    Rel,
    Open,
    Close,
    Punct,
    Inner,
}

pub(super) const REL: &str = "\
equiv≡ prec≺ succ≻ sim∼ perp⟂ preceq⪯ succeq⪰ simeq≃ mid∣ ll≪ gg≫ asymp≍ parallel∥ bowtie⋈ \
smile⌣ sqsubseteq⊑ sqsupseteq⊒ doteq≐ frown⌢ ni∋ propto∝ vdash⊢ dashv⊣ owns∋ longleftarrow⟵ \
Leftarrow⇐ Longleftarrow⟸ longrightarrow⟶ Rightarrow⇒ Longrightarrow⟹ leftrightarrow↔ \
longleftrightarrow⟷ Leftrightarrow⇔ Longleftrightarrow⟺ mapsto↦ longmapsto⟼ nearrow↗ \
hookleftarrow↩ hookrightarrow↪ searrow↘ leftharpoonup↼ rightharpoonup⇀ swarrow↙ \
leftharpoondown↽ rightharpoondown⇁ nwarrow↖ rightleftharpoons⇌ nless≮ lneq⪇ lneqq≨ lnsim⋦ \
lnapprox⪉ nprec⊀ npreceq⋠ precnsim⋨ precnapprox⪹ nsim≁ nmid∤ nvdash⊬ nvDash⊭ ntriangleleft⋪ \
ntrianglelefteq⋬ subsetneq⊊ subsetneqq⫋ ngtr≯ gneq⪈ gneqq≩ gnsim⋧ gnapprox⪊ nsucc⊁ nsucceq⋡ \
succnsim⋩ succnapprox⪺ ncong≇ nparallel∦ nVDash⊯ ntriangleright⋫ ntrianglerighteq⋭ \
supsetneq⊋ supsetneqq⫌ nVdash⊮ precneqq⪵ succneqq⪶ nleftarrow↚ nrightarrow↛ nLeftarrow⇍ \
nRightarrow⇏ nleftrightarrow↮ nLeftrightarrow⇎ vartriangle△ leqq≦ leqslant⩽ eqslantless⪕ \
lesssim≲ lessapprox⪅ approxeq≊ lll⋘ lessgtr≶ lesseqgtr⋚ lesseqqgtr⪋ doteqdot≑ risingdotseq≓ \
fallingdotseq≒ backsim∽ backsimeq⋍ subseteqq⫅ Subset⋐ sqsubset⊏ preccurlyeq≼ curlyeqprec⋞ \
precsim≾ precapprox⪷ vartriangleleft⊲ trianglelefteq⊴ vDash⊨ Vvdash⊪ smallsmile⌣ smallfrown⌢ \
bumpeq≏ Bumpeq≎ geqq≧ geqslant⩾ eqslantgtr⪖ gtrsim≳ gtrapprox⪆ ggg⋙ gtrless≷ gtreqless⋛ \
gtreqqless⪌ eqcirc≖ circeq≗ triangleq≜ thicksim∼ thickapprox≈ supseteqq⫆ Supset⋑ sqsupset⊐ \
succcurlyeq≽ curlyeqsucc⋟ succsim≿ succapprox⪸ vartriangleright⊳ trianglerighteq⊵ Vdash⊩ \
shortmid∣ shortparallel∥ between≬ pitchfork⋔ varpropto∝ blacktriangleleft◀ therefore∴ \
backepsilon϶ blacktriangleright▶ because∵ llless⋘ gggtr⋙ eqsim≂ Join⋈ Doteq≑ dashrightarrow⇢ \
dashleftarrow⇠ leftleftarrows⇇ leftrightarrows⇆ Lleftarrow⇚ twoheadleftarrow↞ leftarrowtail↢ \
looparrowleft↫ leftrightharpoons⇋ curvearrowleft↶ circlearrowleft↺ Lsh↰ upuparrows⇈ \
upharpoonleft↿ downharpoonleft⇃ origof⊶ imageof⊷ multimap⊸ leftrightsquigarrow↭ \
rightrightarrows⇉ rightleftarrows⇄ twoheadrightarrow↠ rightarrowtail↣ looparrowright↬ \
curvearrowright↷ circlearrowright↻ Rsh↱ downdownarrows⇊ upharpoonright↾ downharpoonright⇂ \
rightsquigarrow⇝ leadsto⇝ Rrightarrow⇛ restriction↾ approx≈ cong≅ ge≥ geq≥ gets← gt> in∈ \
subset⊂ supset⊃ subseteq⊆ supseteq⊇ nsubseteq⊈ nsupseteq⊉ models⊨ leftarrow← le≤ leq≤ lt< \
rightarrow→ to→ ngeq≱ nleq≰ uparrow↑ Uparrow⇑ downarrow↓ Downarrow⇓ updownarrow↕ \
Updownarrow⇕ neq≠ ne≠ notin∉ notni∌ lvertneqq≨ gvertneqq≩ varsubsetneq⊊ varsubsetneqq⫋ \
varsupsetneq⊋ varsupsetneqq⫌ nshortmid∤ nshortparallel∦ dblcolon∷ coloncolon∷ coloneqq≔ \
colonequals≔ eqqcolon≕ equalscolon≕ Coloneqq⩴ coloncolonequals⩴ eqcolon∹ minuscolon∹ \
mapsfrom↤";

pub(super) const BIN: &str = "\
mp∓ ominus⊖ uplus⊎ sqcap⊓ ast∗ sqcup⊔ bigcirc◯ bullet• ddagger‡ wr≀ amalg⨿ And& unlhd⊴ \
unrhd⊵ lessdot⋖ gtrdot⋗ lhd⊲ rhd⊳ dotplus∔ smallsetminus∖ Cap⋒ Cup⋓ doublebarwedge⩞ \
boxminus⊟ boxplus⊞ divideontimes⋇ ltimes⋉ rtimes⋊ leftthreetimes⋋ rightthreetimes⋌ \
curlywedge⋏ curlyvee⋎ circleddash⊝ circledast⊛ centerdot⋅ intercal⊺ doublecap⋒ doublecup⋓ \
boxtimes⊠ cdot⋅ circ∘ div÷ pm± times× cap∩ cup∪ setminus∖ land∧ lor∨ wedge∧ vee∨ barwedge⊼ \
veebar⊻ odot⊙ oplus⊕ otimes⊗ oslash⊘ circledcirc⊚ boxdot⊡ bigtriangleup△ bigtriangledown▽ \
dagger† diamond⋄ star⋆ triangleleft◃ triangleright▹ minuso⦵";

pub(super) const ORD: &str = "\
alephℵ forall∀ hbarℏ exists∃ nabla∇ flat♭ ellℓ natural♮ clubsuit♣ wp℘ sharp♯ diamondsuit♢ \
Reℜ heartsuit♡ Imℑ spadesuit♠ S§ P¶ dag† ddag‡ hslashℏ triangledown▽ lozenge◊ circledSⓈ \
circledR® measuredangle∡ nexists∄ mho℧ FinvℲ Game⅁ backprime‵ blacktriangle▲ \
blacktriangledown▼ blacksquare■ blacklozenge⧫ bigstar★ sphericalangle∢ complement∁ ethð \
diagup╱ diagdown╲ square□ Box□ Diamond◊ yen¥ checkmark✓ bethℶ dalethℸ gimelℷ digammaϝ \
varkappaϰ angle∠ infty∞ prime′ triangle△ GammaΓ DeltaΔ ThetaΘ LambdaΛ XiΞ PiΠ SigmaΣ \
UpsilonΥ PhiΦ PsiΨ OmegaΩ neg¬ lnot¬ top⊤ bot⊥ emptyset∅ varnothing∅ alphaα betaβ gammaγ \
deltaδ epsilonϵ zetaζ etaη thetaθ iotaι kappaκ lambdaλ muμ nuν xiξ omicronο piπ rhoρ sigmaσ \
tauτ upsilonυ phiϕ chiχ psiψ omegaω varepsilonε varthetaϑ varpiϖ varrhoϱ varsigmaς varphiφ \
surd√ partial∂ backslash\\ vert| |‖ Vert‖ varvdots⋮ degree° pounds£ mathsterling£ maltese✠ \
imathı jmathȷ varGamma𝛤 varDelta𝛥 varTheta𝛩 varLambda𝛬 varXi𝛯 varPi𝛱 varSigma𝛴 varUpsilon𝛶 \
varPhi𝛷 varPsi𝛹 varOmega𝛺 copyright©";

pub(super) const OPEN: &str = "\
lmoustache⎰ lgroup⟮ langle⟨ lvert| lVert‖ lbrace{ lbrack[ lparen( lfloor⌊ lceil⌈ ulcorner⌜ \
llcorner⌞ llbracket⟦ lBrace⦃";

pub(super) const CLOSE: &str = "\
rmoustache⎱ rgroup⟯ rangle⟩ rvert| rVert‖ rbrace} rbrack] rparen) rfloor⌋ rceil⌉ urcorner⌝ \
lrcorner⌟ rrbracket⟧ rBrace⦄";

pub(super) const PUNCT: &str = "\
ldotp. cdotp⋅";

pub(super) const INNER: &str = "\
mathellipsis… ldots… ddots⋱";

pub(super) const BIG: &str = "\
coprod∐ bigvee⋁ bigwedge⋀ biguplus⨄ bigcap⋂ bigcup⋃ prod∏ sum∑ \
bigotimes⨂ bigoplus⨁ bigodot⨀ bigsqcup⨆";

pub(super) const INTEGRAL: &str = "int∫ iint∬ iiint∭ oint∮ oiint∯ oiiint∰";

pub(super) const ACCENTS: &str = "\
acuté gravè ddoẗ tildẽ bar̄ brevĕ checǩ hat̂ vec⃗ doṫ mathring̊ dddot⃛ ddddot⃜";

pub(super) const TEXT_ACCENTS: &str = "'́ `̀ ^̂ ~̃ =̄ ŭ .̇ r̊ v̌ H̋ \"̈";

pub(super) const NEGATED: &str = "\
=≠ ∈∉ ∋∌ <≮ >≯ ≤≰ ≥≱ ∼≁ ≃≄ ≅≇ ≈≉ ≡≢ ⊂⊄ ⊃⊅ ⊆⊈ ⊇⊉ ∣∤ |∤ ∥∦ ⊢⊬ ⊨⊭ ⊩⊮ ∃∄ ←↚ →↛ ⇐⇍ ⇒⇏ ⇔⇎ ↔↮ ≺⊀ ≻⊁ \
⪯⋠ ⪰⋡ ≼⋠ ≽⋡ ⊲⋪ ⊳⋫ ⊴⋬ ⊵⋭ ⊑⋢ ⊒⋣ ≲≴ ≳≵ ≶≸ ≷≹ ≍≭";

pub(super) const FENCES: &str = "()[]{}|‖/\\⟨⟩⌈⌉⌊⌋⟦⟧⦃⦄⎰⎱⟮⟯⌜⌝⌞⌟↑↓↕⇑⇓⇕";

pub(super) const FUNCTIONS: &str = "\
arcsin arccos arctan arctg arcctg arg ch cos cosec cosh cot cotg coth csc ctg cth deg dim exp \
hom ker lg ln log sec sin sinh sh tan tanh tg th";

pub(super) const LIMIT_FUNCTIONS: &str = "det gcd inf lim max min Pr sup";

pub(super) const COLORS: &[(&str, u32)] = &[
    ("black", 0x000000),
    ("white", 0xffffff),
    ("red", 0xff0000),
    ("green", 0x008000),
    ("blue", 0x0000ff),
    ("yellow", 0xffff00),
    ("orange", 0xffa500),
    ("purple", 0x800080),
    ("violet", 0xee82ee),
    ("pink", 0xffc0cb),
    ("brown", 0xa52a2a),
    ("cyan", 0x00ffff),
    ("magenta", 0xff00ff),
    ("teal", 0x008080),
    ("navy", 0x000080),
    ("maroon", 0x800000),
    ("olive", 0x808000),
    ("lime", 0x00ff00),
    ("gold", 0xffd700),
    ("gray", 0x808080),
    ("grey", 0x808080),
    ("silver", 0xc0c0c0),
    ("lightgray", 0xd3d3d3),
    ("lightgrey", 0xd3d3d3),
    ("darkgray", 0xa9a9a9),
    ("darkgrey", 0xa9a9a9),
    ("darkred", 0x8b0000),
    ("darkgreen", 0x006400),
    ("darkblue", 0x00008b),
    ("darkorange", 0xff8c00),
    ("lightblue", 0xadd8e6),
    ("lightgreen", 0x90ee90),
    ("skyblue", 0x87ceeb),
    ("steelblue", 0x4682b4),
    ("royalblue", 0x4169e1),
    ("dodgerblue", 0x1e90ff),
    ("crimson", 0xdc143c),
    ("tomato", 0xff6347),
    ("salmon", 0xfa8072),
    ("coral", 0xff7f50),
    ("indigo", 0x4b0082),
    ("turquoise", 0x40e0d0),
    ("forestgreen", 0x228b22),
    ("seagreen", 0x2e8b57),
    ("chocolate", 0xd2691e),
    ("firebrick", 0xb22222),
];

pub(super) const MACROS: &[&str] = &[
    r"iff 0 \;\Longleftrightarrow\;",
    r"implies 0 \;\Longrightarrow\;",
    r"impliedby 0 \;\Longleftarrow\;",
    r"bmod 0 \mathbin{\rm mod}",
    r"pod 1 \mkern8mu(#1)",
    r"pmod 1 \pod{{\rm mod}\mkern6mu#1}",
    r"mod 1 \mkern12mu{\rm mod}\,\,#1",
    r"colon 0 \mathpunct{:}\mkern2mu",
    r"vcentcolon 0 \mathrel{:}",
    r"ratio 0 \mathrel{:}",
    r"ordinarycolon 0 \mathord{:}",
    r"coloneq 0 \mathrel{:\mathord{-}}",
    r"colonminus 0 \coloneq",
    r"Coloneq 0 \mathrel{::\mathord{-}}",
    r"coloncolonminus 0 \Coloneq",
    r"Eqqcolon 0 \mathrel{=::}",
    r"equalscoloncolon 0 \Eqqcolon",
    r"Eqcolon 0 \mathrel{\mathord{-}::}",
    r"minuscoloncolon 0 \Eqcolon",
    r"colonapprox 0 \mathrel{:\approx}",
    r"Colonapprox 0 \mathrel{::\approx}",
    r"coloncolonapprox 0 \Colonapprox",
    r"colonsim 0 \mathrel{:\sim}",
    r"Colonsim 0 \mathrel{::\sim}",
    r"coloncolonsim 0 \Colonsim",
    r"simcolon 0 \mathrel{\sim:}",
    r"simcoloncolon 0 \mathrel{\sim::}",
    r"approxcolon 0 \mathrel{\approx:}",
    r"approxcoloncolon 0 \mathrel{\approx::}",
    r"limsup 0 \operatorname*{lim\,sup}",
    r"liminf 0 \operatorname*{lim\,inf}",
    r"injlim 0 \operatorname*{inj\,lim}",
    r"projlim 0 \operatorname*{proj\,lim}",
    r"argmin 0 \operatorname*{arg\,min}",
    r"argmax 0 \operatorname*{arg\,max}",
    r"plim 0 \operatorname*{plim}",
    r"varlimsup 0 \mathop{\overline{\rm lim}}",
    r"varliminf 0 \mathop{\underline{\rm lim}}",
    r"varinjlim 0 \mathop{\underrightarrow{\rm lim}}",
    r"varprojlim 0 \mathop{\underleftarrow{\rm lim}}",
    r"dotsb 0 \cdots",
    r"dotsm 0 \cdots",
    r"dotsi 0 \!\cdots",
    r"dotsx 0 \ldots\,",
    r"dotsc 0 \ldots",
    r"dotso 0 \ldots",
    r"bra 1 \mathinner{\langle{#1}|}",
    r"ket 1 \mathinner{|{#1}\rangle}",
    r"braket 1 \mathinner{\langle{#1}\rangle}",
    r"Bra 1 \left\langle#1\right|",
    r"Ket 1 \left|#1\right\rangle",
    r"set 1 \{\,#1\,\}",
    r"Set 1 \left\{\:#1\:\right\}",
    r"boxed 1 \fbox{$\displaystyle{#1}$}",
    r"substack 1 \begin{subarray}{c}#1\end{subarray}",
    r"mathstrut 0 \vphantom{(}",
    r"Alpha 0 \mathrm{A}",
    r"Beta 0 \mathrm{B}",
    r"Epsilon 0 \mathrm{E}",
    r"Zeta 0 \mathrm{Z}",
    r"Eta 0 \mathrm{H}",
    r"Iota 0 \mathrm{I}",
    r"Kappa 0 \mathrm{K}",
    r"Mu 0 \mathrm{M}",
    r"Nu 0 \mathrm{N}",
    r"Omicron 0 \mathrm{O}",
    r"Rho 0 \mathrm{P}",
    r"Tau 0 \mathrm{T}",
    r"Chi 0 \mathrm{X}",
    r"Bbbk 0 \mathbb{k}",
    r"N 0 \mathbb{N}",
    r"R 0 \mathbb{R}",
    r"Z 0 \mathbb{Z}",
    r"natnums 0 \mathbb{N}",
    r"reals 0 \mathbb{R}",
    r"Reals 0 \mathbb{R}",
    r"cnums 0 \mathbb{C}",
    r"Complex 0 \mathbb{C}",
    r"alef 0 \aleph",
    r"alefsym 0 \aleph",
    r"bull 0 \bullet",
    r"clubs 0 \clubsuit",
    r"Dagger 0 \ddagger",
    r"darr 0 \downarrow",
    r"dArr 0 \Downarrow",
    r"Darr 0 \Downarrow",
    r"diamonds 0 \diamondsuit",
    r"empty 0 \emptyset",
    r"exist 0 \exists",
    r"harr 0 \leftrightarrow",
    r"hArr 0 \Leftrightarrow",
    r"Harr 0 \Leftrightarrow",
    r"hearts 0 \heartsuit",
    r"image 0 \Im",
    r"infin 0 \infty",
    r"isin 0 \in",
    r"lang 0 \langle",
    r"larr 0 \leftarrow",
    r"lArr 0 \Leftarrow",
    r"Larr 0 \Leftarrow",
    r"lrarr 0 \leftrightarrow",
    r"lrArr 0 \Leftrightarrow",
    r"Lrarr 0 \Leftrightarrow",
    r"plusmn 0 \pm",
    r"rang 0 \rangle",
    r"rarr 0 \rightarrow",
    r"rArr 0 \Rightarrow",
    r"Rarr 0 \Rightarrow",
    r"real 0 \Re",
    r"sdot 0 \cdot",
    r"sect 0 \S",
    r"spades 0 \spadesuit",
    r"sub 0 \subset",
    r"sube 0 \subseteq",
    r"supe 0 \supseteq",
    r"thetasym 0 \vartheta",
    r"uarr 0 \uparrow",
    r"uArr 0 \Uparrow",
    r"Uarr 0 \Uparrow",
    r"weierp 0 \wp",
    r"AA 0 \text{Å}",
    r"aa 0 \text{å}",
    r"TeX 0 \mathrm{T\mkern-3mu\raisebox{-0.5ex}{E}\mkern-2.25mu X}",
    r"LaTeX 0 \mathrm{L\mkern-6.5mu\raisebox{0.2em}{$\scriptstyle\rm A$}\mkern-2.7mu\TeX}",
    r"KaTeX 0 \mathrm{K\mkern-3mu\raisebox{0.2em}{$\scriptstyle\rm A$}\mkern-2.7mu\TeX}",
];
