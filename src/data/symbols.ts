/**
 * Math/text symbol palette data for VellTeX.
 * `cmd` is the exact LaTeX to insert; `pkg` names the package required (if any).
 * Pure static data; category names are marked for translation.
 */
import { tk } from "../i18n";

export interface SymbolItem {
  /** "\\alpha" */
  cmd: string;
  /** unicode glyph, e.g. "α" */
  char: string;
  /** "alpha" */
  name: string;
  pkg?: string;
  tags?: string[];
}

export interface SymbolCategory {
  id: string;
  name: string;
  symbols: SymbolItem[];
}

/** [cmd, char, name, pkg?, tags?] */
type S = [string, string, string, string?, string[]?];

function list(rows: S[]): SymbolItem[] {
  return rows.map(([cmd, char, name, pkg, tags]) => {
    const s: SymbolItem = { cmd, char, name };
    if (pkg) s.pkg = pkg;
    if (tags && tags.length) s.tags = tags;
    return s;
  });
}

const greekLower: S[] = [
  ["\\alpha", "α", "alpha"], ["\\beta", "β", "beta"], ["\\gamma", "γ", "gamma"], ["\\delta", "δ", "delta"],
  ["\\epsilon", "ϵ", "epsilon"], ["\\zeta", "ζ", "zeta"], ["\\eta", "η", "eta"], ["\\theta", "θ", "theta"],
  ["\\iota", "ι", "iota"], ["\\kappa", "κ", "kappa"], ["\\lambda", "λ", "lambda", undefined, ["wavelength"]],
  ["\\mu", "μ", "mu", undefined, ["micro"]], ["\\nu", "ν", "nu", undefined, ["frequency"]], ["\\xi", "ξ", "xi"],
  ["o", "ο", "omicron", undefined, ["latin o"]], ["\\pi", "π", "pi"], ["\\rho", "ρ", "rho", undefined, ["density"]],
  ["\\sigma", "σ", "sigma"], ["\\tau", "τ", "tau"], ["\\upsilon", "υ", "upsilon"], ["\\phi", "ϕ", "phi"],
  ["\\chi", "χ", "chi"], ["\\psi", "ψ", "psi", undefined, ["wavefunction"]], ["\\omega", "ω", "omega"],
];

const greekUpper: S[] = [
  ["\\Gamma", "Γ", "Gamma"], ["\\Delta", "Δ", "Delta", undefined, ["change", "difference"]], ["\\Theta", "Θ", "Theta"],
  ["\\Lambda", "Λ", "Lambda"], ["\\Xi", "Ξ", "Xi"], ["\\Pi", "Π", "Pi"], ["\\Sigma", "Σ", "Sigma"],
  ["\\Upsilon", "Υ", "Upsilon"], ["\\Phi", "Φ", "Phi"], ["\\Psi", "Ψ", "Psi"], ["\\Omega", "Ω", "Omega", undefined, ["ohm"]],
  ["A", "Α", "Alpha"], ["B", "Β", "Beta"], ["E", "Ε", "Epsilon"], ["Z", "Ζ", "Zeta"], ["H", "Η", "Eta"],
  ["I", "Ι", "Iota"], ["K", "Κ", "Kappa"], ["M", "Μ", "Mu"], ["N", "Ν", "Nu"], ["O", "Ο", "Omicron"],
  ["P", "Ρ", "Rho"], ["T", "Τ", "Tau"], ["X", "Χ", "Chi"],
];

const greekVariants: S[] = [
  ["\\varepsilon", "ε", "varepsilon"], ["\\vartheta", "ϑ", "vartheta"], ["\\varkappa", "ϰ", "varkappa", "amssymb"],
  ["\\varpi", "ϖ", "varpi"], ["\\varrho", "ϱ", "varrho"], ["\\varsigma", "ς", "varsigma"], ["\\varphi", "φ", "varphi"],
  ["\\digamma", "ϝ", "digamma", "amssymb"], ["\\varGamma", "𝛤", "varGamma", "amsmath", ["italic"]],
  ["\\varDelta", "𝛥", "varDelta", "amsmath", ["italic"]], ["\\varTheta", "𝛩", "varTheta", "amsmath", ["italic"]],
  ["\\varLambda", "𝛬", "varLambda", "amsmath", ["italic"]], ["\\varXi", "𝛯", "varXi", "amsmath", ["italic"]],
  ["\\varPi", "𝛱", "varPi", "amsmath", ["italic"]], ["\\varSigma", "𝛴", "varSigma", "amsmath", ["italic"]],
  ["\\varUpsilon", "𝛶", "varUpsilon", "amsmath", ["italic"]], ["\\varPhi", "𝛷", "varPhi", "amsmath", ["italic"]],
  ["\\varPsi", "𝛹", "varPsi", "amsmath", ["italic"]], ["\\varOmega", "𝛺", "varOmega", "amsmath", ["italic"]],
];

const relations: S[] = [
  ["<", "<", "less than"], [">", ">", "greater than"], ["=", "=", "equals"],
  ["\\leq", "≤", "less or equal", undefined, ["le"]], ["\\geq", "≥", "greater or equal", undefined, ["ge"]],
  ["\\neq", "≠", "not equal", undefined, ["ne"]], ["\\leqslant", "⩽", "leqslant", "amssymb"], ["\\geqslant", "⩾", "geqslant", "amssymb"],
  ["\\ll", "≪", "much less"], ["\\gg", "≫", "much greater"], ["\\lll", "⋘", "very much less", "amssymb"],
  ["\\ggg", "⋙", "very much greater", "amssymb"], ["\\approx", "≈", "approx"], ["\\approxeq", "≊", "approxeq", "amssymb"],
  ["\\sim", "∼", "similar", undefined, ["tilde"]], ["\\simeq", "≃", "simeq"], ["\\cong", "≅", "congruent", undefined, ["isomorphic"]],
  ["\\equiv", "≡", "equivalent", undefined, ["identical"]], ["\\propto", "∝", "proportional"], ["\\doteq", "≐", "doteq"],
  ["\\triangleq", "≜", "triangleq", "amssymb", ["defined as"]], ["\\coloneqq", "≔", "colon equals", "mathtools", ["defined as", "assign"]],
  ["\\eqqcolon", "≕", "equals colon", "mathtools"], ["\\asymp", "≍", "asymptotic"], ["\\lesssim", "≲", "less or similar", "amssymb"],
  ["\\gtrsim", "≳", "greater or similar", "amssymb"], ["\\lessgtr", "≶", "less greater", "amssymb"],
  ["\\prec", "≺", "precedes"], ["\\succ", "≻", "succeeds"], ["\\preceq", "⪯", "precedes or equal"],
  ["\\succeq", "⪰", "succeeds or equal"], ["\\perp", "⊥", "perpendicular"], ["\\parallel", "∥", "parallel"],
  ["\\nparallel", "∦", "not parallel", "amssymb"], ["\\mid", "∣", "divides"], ["\\nmid", "∤", "not divides", "amssymb"],
  ["\\vdash", "⊢", "proves"], ["\\dashv", "⊣", "dashv"], ["\\models", "⊨", "models", undefined, ["entails"]],
  ["\\vDash", "⊨", "vDash", "amssymb"], ["\\bowtie", "⋈", "bowtie", undefined, ["join"]], ["\\smile", "⌣", "smile"],
  ["\\frown", "⌢", "frown"], ["\\nless", "≮", "not less", "amssymb"], ["\\ngtr", "≯", "not greater", "amssymb"],
  ["\\nleq", "≰", "not less or equal", "amssymb"], ["\\ngeq", "≱", "not greater or equal", "amssymb"],
  ["\\nsim", "≁", "not similar", "amssymb"], ["\\ncong", "≇", "not congruent", "amssymb"],
  ["\\not\\equiv", "≢", "not equivalent"], ["\\sqsubseteq", "⊑", "square subset or equal"],
  ["\\sqsupseteq", "⊒", "square superset or equal"], ["\\llbracket", "⟦", "left double bracket", "stmaryrd"],
];

const binary: S[] = [
  ["+", "+", "plus"], ["-", "−", "minus"], ["\\pm", "±", "plus minus"], ["\\mp", "∓", "minus plus"],
  ["\\times", "×", "times", undefined, ["multiply", "cross"]], ["\\div", "÷", "divide"], ["\\cdot", "⋅", "centered dot", undefined, ["multiply", "dot product"]],
  ["\\ast", "∗", "asterisk"], ["\\star", "⋆", "star"], ["\\circ", "∘", "circle", undefined, ["compose"]], ["\\bullet", "∙", "bullet"],
  ["\\oplus", "⊕", "circled plus", undefined, ["xor", "direct sum"]], ["\\ominus", "⊖", "circled minus"],
  ["\\otimes", "⊗", "circled times", undefined, ["tensor"]], ["\\oslash", "⊘", "circled slash"], ["\\odot", "⊙", "circled dot"],
  ["\\cup", "∪", "union"], ["\\cap", "∩", "intersection"], ["\\uplus", "⊎", "multiset union"], ["\\sqcup", "⊔", "square cup"],
  ["\\sqcap", "⊓", "square cap"], ["\\setminus", "∖", "set minus"], ["\\wedge", "∧", "wedge", undefined, ["and"]],
  ["\\vee", "∨", "vee", undefined, ["or"]], ["\\diamond", "⋄", "diamond"], ["\\triangleleft", "◃", "triangle left"],
  ["\\triangleright", "▹", "triangle right"], ["\\bigtriangleup", "△", "big triangle up"], ["\\bigtriangledown", "▽", "big triangle down"],
  ["\\amalg", "⨿", "amalgamation"], ["\\wr", "≀", "wreath product"], ["\\dagger", "†", "dagger", undefined, ["adjoint"]],
  ["\\ddagger", "‡", "double dagger"], ["\\ltimes", "⋉", "left semidirect", "amssymb"], ["\\rtimes", "⋊", "right semidirect", "amssymb"],
  ["\\boxplus", "⊞", "boxed plus", "amssymb"], ["\\boxtimes", "⊠", "boxed times", "amssymb"], ["\\dotplus", "∔", "dot plus", "amssymb"],
  ["\\divideontimes", "⋇", "divide on times", "amssymb"], ["\\barwedge", "⊼", "nand", "amssymb"],
  ["\\veebar", "⊻", "xor (veebar)", "amssymb"], ["\\curlywedge", "⋏", "curly wedge", "amssymb"],
  ["\\curlyvee", "⋎", "curly vee", "amssymb"], ["\\centerdot", "⋅", "center dot", "amssymb"],
  ["\\interleave", "⫴", "interleave", "stmaryrd"],
];

const arrows: S[] = [
  ["\\leftarrow", "←", "left arrow", undefined, ["gets"]], ["\\rightarrow", "→", "right arrow", undefined, ["to"]],
  ["\\to", "→", "to"], ["\\gets", "←", "gets"], ["\\leftrightarrow", "↔", "left right arrow"],
  ["\\Leftarrow", "⇐", "double left arrow"], ["\\Rightarrow", "⇒", "double right arrow", undefined, ["implies"]],
  ["\\Leftrightarrow", "⇔", "double left right arrow", undefined, ["iff"]], ["\\longleftarrow", "⟵", "long left arrow"],
  ["\\longrightarrow", "⟶", "long right arrow"], ["\\longleftrightarrow", "⟷", "long left right arrow"],
  ["\\Longleftarrow", "⟸", "long double left arrow"], ["\\Longrightarrow", "⟹", "long double right arrow"],
  ["\\Longleftrightarrow", "⟺", "long double left right arrow"], ["\\implies", "⟹", "implies", "amsmath"],
  ["\\impliedby", "⟸", "implied by", "amsmath"], ["\\iff", "⟺", "if and only if"], ["\\mapsto", "↦", "maps to"],
  ["\\longmapsto", "⟼", "long maps to"], ["\\uparrow", "↑", "up arrow"], ["\\downarrow", "↓", "down arrow"],
  ["\\updownarrow", "↕", "up down arrow"], ["\\Uparrow", "⇑", "double up arrow"], ["\\Downarrow", "⇓", "double down arrow"],
  ["\\Updownarrow", "⇕", "double up down arrow"], ["\\nearrow", "↗", "north east arrow"], ["\\searrow", "↘", "south east arrow"],
  ["\\swarrow", "↙", "south west arrow"], ["\\nwarrow", "↖", "north west arrow"], ["\\hookleftarrow", "↩", "hook left arrow"],
  ["\\hookrightarrow", "↪", "hook right arrow", undefined, ["inclusion", "injection"]],
  ["\\leftharpoonup", "↼", "left harpoon up"], ["\\leftharpoondown", "↽", "left harpoon down"],
  ["\\rightharpoonup", "⇀", "right harpoon up"], ["\\rightharpoondown", "⇁", "right harpoon down"],
  ["\\rightleftharpoons", "⇌", "equilibrium", undefined, ["reaction"]], ["\\leftrightharpoons", "⇋", "left right harpoons", "amssymb"],
  ["\\twoheadrightarrow", "↠", "two-head right arrow", "amssymb", ["surjection"]],
  ["\\twoheadleftarrow", "↞", "two-head left arrow", "amssymb"], ["\\rightarrowtail", "↣", "right arrow tail", "amssymb", ["injection"]],
  ["\\leftarrowtail", "↢", "left arrow tail", "amssymb"], ["\\rightrightarrows", "⇉", "right right arrows", "amssymb"],
  ["\\leftleftarrows", "⇇", "left left arrows", "amssymb"], ["\\rightleftarrows", "⇄", "right left arrows", "amssymb"],
  ["\\leftrightarrows", "⇆", "left right arrows", "amssymb"], ["\\upuparrows", "⇈", "up up arrows", "amssymb"],
  ["\\downdownarrows", "⇊", "down down arrows", "amssymb"], ["\\curvearrowright", "↷", "curve arrow right", "amssymb"],
  ["\\curvearrowleft", "↶", "curve arrow left", "amssymb"], ["\\circlearrowright", "↻", "circle arrow right", "amssymb"],
  ["\\circlearrowleft", "↺", "circle arrow left", "amssymb"], ["\\rightsquigarrow", "⇝", "squiggly right arrow", "amssymb", ["leadsto"]],
  ["\\leftrightsquigarrow", "↭", "squiggly left right arrow", "amssymb"], ["\\Lsh", "↰", "left shift", "amssymb"],
  ["\\Rsh", "↱", "right shift", "amssymb"], ["\\nrightarrow", "↛", "not right arrow", "amssymb"],
  ["\\nleftarrow", "↚", "not left arrow", "amssymb"], ["\\nRightarrow", "⇏", "not implies", "amssymb"],
  ["\\nLeftrightarrow", "⇎", "not iff", "amssymb"], ["\\xrightarrow{f}", "→", "extensible right arrow", "amsmath", ["over arrow"]],
  ["\\xleftarrow{f}", "←", "extensible left arrow", "amsmath"],
];

const bigOps: S[] = [
  ["\\sum", "∑", "sum"], ["\\prod", "∏", "product"], ["\\coprod", "∐", "coproduct"], ["\\int", "∫", "integral"],
  ["\\iint", "∬", "double integral", "amsmath"], ["\\iiint", "∭", "triple integral", "amsmath"],
  ["\\iiiint", "⨌", "quadruple integral", "amsmath"], ["\\oint", "∮", "contour integral"],
  ["\\oiint", "∯", "surface integral", "esint"], ["\\bigcup", "⋃", "big union"], ["\\bigcap", "⋂", "big intersection"],
  ["\\bigsqcup", "⨆", "big square union"], ["\\bigvee", "⋁", "big or"], ["\\bigwedge", "⋀", "big and"],
  ["\\bigoplus", "⨁", "big direct sum"], ["\\bigotimes", "⨂", "big tensor product"], ["\\bigodot", "⨀", "big circled dot"],
  ["\\biguplus", "⨄", "big multiset union"],
];

const delimiters: S[] = [
  ["(", "(", "left parenthesis"], [")", ")", "right parenthesis"], ["[", "[", "left bracket"], ["]", "]", "right bracket"],
  ["\\{", "{", "left brace"], ["\\}", "}", "right brace"], ["\\lbrace", "{", "lbrace"], ["\\rbrace", "}", "rbrace"],
  ["\\langle", "⟨", "left angle"], ["\\rangle", "⟩", "right angle"], ["\\lfloor", "⌊", "left floor"],
  ["\\rfloor", "⌋", "right floor"], ["\\lceil", "⌈", "left ceiling"], ["\\rceil", "⌉", "right ceiling"],
  ["|", "|", "vertical bar"], ["\\|", "‖", "double vertical bar", undefined, ["norm"]], ["\\vert", "|", "vert"],
  ["\\Vert", "‖", "Vert"], ["\\lvert", "|", "left vert", "amsmath", ["abs"]], ["\\rvert", "|", "right vert", "amsmath"],
  ["\\lVert", "‖", "left Vert", "amsmath", ["norm"]], ["\\rVert", "‖", "right Vert", "amsmath"],
  ["\\ulcorner", "⌜", "upper left corner", "amssymb"], ["\\urcorner", "⌝", "upper right corner", "amssymb"],
  ["\\llcorner", "⌞", "lower left corner", "amssymb"], ["\\lrcorner", "⌟", "lower right corner", "amssymb"],
  ["\\lgroup", "⟮", "left group"], ["\\rgroup", "⟯", "right group"], ["\\backslash", "\\", "backslash"],
];

const accents: S[] = [
  ["\\hat{a}", "â", "hat"], ["\\widehat{ab}", "âb", "wide hat"], ["\\check{a}", "ǎ", "check"], ["\\tilde{a}", "ã", "tilde"],
  ["\\widetilde{ab}", "ãb", "wide tilde"], ["\\acute{a}", "á", "acute"], ["\\grave{a}", "à", "grave"], ["\\dot{a}", "ȧ", "dot", undefined, ["derivative"]],
  ["\\ddot{a}", "ä", "double dot", undefined, ["second derivative"]], ["\\dddot{a}", "a⃛", "triple dot", "amsmath"],
  ["\\breve{a}", "ă", "breve"], ["\\bar{a}", "ā", "bar", undefined, ["mean", "conjugate"]], ["\\vec{a}", "a⃗", "vector"],
  ["\\mathring{a}", "å", "ring"], ["\\overline{ab}", "a̅b̅", "overline"], ["\\underline{ab}", "a̲b̲", "underline"],
  ["\\overrightarrow{AB}", "AB⃗", "over right arrow", undefined, ["vector"]], ["\\overleftarrow{AB}", "AB⃖", "over left arrow"],
  ["\\overbrace{ab}", "⏞", "over brace"], ["\\underbrace{ab}", "⏟", "under brace"], ["a'", "a′", "prime"],
  ["a''", "a″", "double prime"], ["\\not=", "≠", "negation slash"],
];

const logicSets: S[] = [
  ["\\forall", "∀", "for all"], ["\\exists", "∃", "exists"], ["\\nexists", "∄", "not exists", "amssymb"],
  ["\\neg", "¬", "not", undefined, ["lnot"]], ["\\land", "∧", "logical and"], ["\\lor", "∨", "logical or"],
  ["\\top", "⊤", "top", undefined, ["true"]], ["\\bot", "⊥", "bottom", undefined, ["false"]],
  ["\\therefore", "∴", "therefore", "amssymb"], ["\\because", "∵", "because", "amssymb"],
  ["\\in", "∈", "element of"], ["\\notin", "∉", "not element of"], ["\\ni", "∋", "contains as member"],
  ["\\subset", "⊂", "subset"], ["\\supset", "⊃", "superset"], ["\\subseteq", "⊆", "subset or equal"],
  ["\\supseteq", "⊇", "superset or equal"], ["\\subsetneq", "⊊", "proper subset", "amssymb"],
  ["\\supsetneq", "⊋", "proper superset", "amssymb"], ["\\nsubseteq", "⊈", "not subset", "amssymb"],
  ["\\emptyset", "∅", "empty set"], ["\\varnothing", "∅", "empty set (round)", "amssymb"],
  ["\\complement", "∁", "complement", "amssymb"], ["\\mathbb{N}", "ℕ", "naturals", "amssymb"],
  ["\\mathbb{Z}", "ℤ", "integers", "amssymb"], ["\\mathbb{Q}", "ℚ", "rationals", "amssymb"],
  ["\\mathbb{R}", "ℝ", "reals", "amssymb"], ["\\mathbb{C}", "ℂ", "complex numbers", "amssymb"],
  ["\\mathbb{P}", "ℙ", "probability / primes", "amssymb"], ["\\aleph", "ℵ", "aleph", undefined, ["cardinality"]],
  ["\\beth", "ℶ", "beth", "amssymb"], ["\\wp", "℘", "Weierstrass p", undefined, ["power set"]],
];

const calculus: S[] = [
  ["\\partial", "∂", "partial"], ["\\nabla", "∇", "nabla", undefined, ["gradient", "del"]], ["\\infty", "∞", "infinity"],
  ["\\lim", "lim", "limit"], ["\\sup", "sup", "supremum"], ["\\inf", "inf", "infimum"], ["\\max", "max", "maximum"],
  ["\\min", "min", "minimum"], ["\\limsup", "lim sup", "limit superior"], ["\\liminf", "lim inf", "limit inferior"],
  ["\\mathrm{d}", "d", "differential d", undefined, ["dx"]],
  ["\\prime", "′", "prime", undefined, ["derivative"]], ["\\sqrt{x}", "√", "square root"], ["\\sqrt[n]{x}", "ⁿ√", "n-th root"],
  ["\\frac{a}{b}", "a⁄b", "fraction"], ["\\exp", "exp", "exponential"], ["\\ln", "ln", "natural log"], ["\\log", "log", "logarithm"],
  ["\\sin", "sin", "sine"], ["\\cos", "cos", "cosine"], ["\\tan", "tan", "tangent"], ["\\det", "det", "determinant"],
  ["\\Re", "ℜ", "real part"], ["\\Im", "ℑ", "imaginary part"], ["\\hbar", "ℏ", "h-bar", undefined, ["planck"]],
  ["\\ell", "ℓ", "script l"], ["\\imath", "ı", "dotless i"], ["\\jmath", "ȷ", "dotless j"],
];

const geometry: S[] = [
  ["\\angle", "∠", "angle"], ["\\measuredangle", "∡", "measured angle", "amssymb"], ["\\sphericalangle", "∢", "spherical angle", "amssymb"],
  ["\\triangle", "△", "triangle"], ["\\square", "□", "square", "amssymb"], ["\\Box", "□", "box", "amssymb"],
  ["\\blacksquare", "■", "black square", "amssymb", ["qed"]], ["\\blacktriangle", "▴", "black triangle", "amssymb"],
  ["\\lozenge", "◊", "lozenge", "amssymb"], ["\\blacklozenge", "⧫", "black lozenge", "amssymb"],
  ["\\bigcirc", "◯", "big circle"], ["^\\circ", "°", "degree", undefined, ["angle"]],
  ["\\diamondsuit", "♢", "diamond suit"],
];

const miscMath: S[] = [
  ["\\ldots", "…", "lower dots"], ["\\cdots", "⋯", "center dots"], ["\\vdots", "⋮", "vertical dots"], ["\\ddots", "⋱", "diagonal dots"],
  ["\\colon", ":", "colon (map)"], ["\\surd", "√", "surd"], ["\\flat", "♭", "flat"], ["\\natural", "♮", "natural"],
  ["\\sharp", "♯", "sharp"], ["\\clubsuit", "♣", "club"], ["\\heartsuit", "♡", "heart"], ["\\spadesuit", "♠", "spade"],
  ["\\checkmark", "✓", "check mark", "amssymb"], ["\\maltese", "✠", "maltese", "amssymb"], ["\\mho", "℧", "mho", "amssymb"],
  ["\\eth", "ð", "eth", "amssymb"], ["\\Bbbk", "𝕜", "blackboard k", "amssymb"], ["\\hslash", "ℏ", "h-slash", "amssymb"],
  ["\\circledS", "Ⓢ", "circled S", "amssymb"], ["\\bigstar", "★", "big star", "amssymb"], ["\\blacktriangledown", "▾", "black triangle down", "amssymb"],
  ["\\mathcal{L}", "ℒ", "calligraphic L", undefined, ["Lagrangian"]], ["\\mathcal{O}", "𝒪", "big O", undefined, ["complexity"]],
  ["\\mathscr{F}", "ℱ", "script F", "mathrsfs"], ["\\mathfrak{g}", "𝔤", "fraktur g", "amssymb", ["Lie algebra"]], ["\\intercal", "⊺", "intercal", "amssymb", ["transpose"]],
  ["\\lightning", "↯", "lightning (contradiction)", "stmaryrd"], ["\\smiley", "☺", "smiley", "wasysym"],
  ["\\sun", "☼", "sun", "wasysym"], ["\\female", "♀", "female", "wasysym"], ["\\male", "♂", "male", "wasysym"],
];

const textSymbols: S[] = [
  ["\\S", "§", "section sign"], ["\\P", "¶", "paragraph sign", undefined, ["pilcrow"]], ["\\dag", "†", "dagger (text)"],
  ["\\ddag", "‡", "double dagger (text)"], ["\\copyright", "©", "copyright"], ["\\textregistered", "®", "registered"],
  ["\\texttrademark", "™", "trademark"], ["\\textdegree", "°", "degree (text)", "textcomp"], ["\\pounds", "£", "pound"],
  ["\\euro", "€", "euro", "eurosym"], ["\\textyen", "¥", "yen", "textcomp"], ["\\textcent", "¢", "cent", "textcomp"],
  ["\\textdollar", "$", "dollar"], ["\\%", "%", "percent"], ["\\&", "&", "ampersand"], ["\\#", "#", "hash"], ["\\_", "_", "underscore"],
  ["\\textbackslash", "\\", "backslash (text)"], ["\\textasciitilde", "~", "tilde (text)"], ["\\textasciicircum", "^", "circumflex (text)"],
  ["\\textbullet", "•", "bullet (text)"], ["\\textperiodcentered", "·", "middle dot"], ["\\textendash", "–", "en dash", undefined, ["--"]],
  ["\\textemdash", "—", "em dash", undefined, ["---"]], ["\\textellipsis", "…", "ellipsis"], ["\\textquoteleft", "‘", "left single quote"],
  ["\\textquoteright", "’", "right single quote"], ["\\textquotedblleft", "“", "left double quote"],
  ["\\textquotedblright", "”", "right double quote"], ["\\guillemotleft", "«", "left guillemet"], ["\\guillemotright", "»", "right guillemet"],
  ["\\textmu", "µ", "micro (text)", "textcomp"], ["\\textonehalf", "½", "one half", "textcomp"], ["\\textonequarter", "¼", "one quarter", "textcomp"],
  ["\\texttimes", "×", "times (text)", "textcomp"], ["\\textdiv", "÷", "divide (text)", "textcomp"],
  ["\\textpm", "±", "plus minus (text)", "textcomp"], ["\\textcelsius", "℃", "degree Celsius", "textcomp"],
  ["\\textohm", "Ω", "ohm (text)", "textcomp"], ["\\textleftarrow", "←", "left arrow (text)", "textcomp"],
  ["\\textrightarrow", "→", "right arrow (text)", "textcomp"], ["\\textvisiblespace", "␣", "visible space"],
  ["\\ding{51}", "✓", "dingbat check", "pifont"],
  ["\\ding{55}", "✗", "dingbat cross", "pifont"], ["\\o", "ø", "o slash"], ["\\O", "Ø", "O slash"], ["\\ae", "æ", "ae ligature"],
  ["\\ss", "ß", "eszett"], ["\\aa", "å", "a ring"], ["\\l", "ł", "l slash"], ["\\i", "ı", "dotless i (text)"],
];

export const symbolCategories: SymbolCategory[] = [
  // Category names are translated with t() where shown.
  { id: "greek-lower", name: tk("Greek (lowercase)"), symbols: list(greekLower) },
  { id: "greek-upper", name: tk("Greek (uppercase)"), symbols: list(greekUpper) },
  { id: "greek-variants", name: tk("Greek (variants)"), symbols: list(greekVariants) },
  { id: "relations", name: tk("Relations"), symbols: list(relations) },
  { id: "binary", name: tk("Binary operators"), symbols: list(binary) },
  { id: "arrows", name: tk("Arrows"), symbols: list(arrows) },
  { id: "big-operators", name: tk("Big operators"), symbols: list(bigOps) },
  { id: "delimiters", name: tk("Delimiters"), symbols: list(delimiters) },
  { id: "accents", name: tk("Accents"), symbols: list(accents) },
  { id: "logic-sets", name: tk("Logic & sets"), symbols: list(logicSets) },
  { id: "calculus", name: tk("Calculus & analysis"), symbols: list(calculus) },
  { id: "geometry", name: tk("Geometry"), symbols: list(geometry) },
  { id: "misc-math", name: tk("Misc math"), symbols: list(miscMath) },
  { id: "text", name: tk("Text symbols"), symbols: list(textSymbols) },
];
