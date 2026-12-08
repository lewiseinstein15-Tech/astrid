package ai.astrid.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.max

/**
 * A small LaTeX renderer: the subset a chat model actually emits — fractions,
 * roots, scripts, big operators with limits, `\boxed`, Greek and the usual
 * relation/operator symbols. It parses to a tree, lays the tree out into a
 * display list measured against a shaper, and draws that list. Layout is pure
 * (no Compose types in the numbers), so tests can assert structure and sizes
 * without a device, and the same tree feeds inline and display math.
 */
sealed interface MTex

data class MRow(val items: List<MTex>) : MTex

/** A run of glyphs. [kind] decides the face: variables italic, numbers and operators upright. */
data class MAtom(val text: String, val kind: AtomKind = AtomKind.NUM) : MTex

data class MFrac(val num: MTex, val den: MTex) : MTex

data class MSqrt(val body: MTex, val index: MTex? = null) : MTex

data class MScript(val base: MTex, val sup: MTex? = null, val sub: MTex? = null) : MTex

data class MBoxed(val body: MTex) : MTex

data class MOver(val body: MTex) : MTex

data class MSpace(val em: Float) : MTex

enum class AtomKind { VAR, NUM, OP, FUNC, BIGOP, TEXT }

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

private val SYMBOLS = mapOf(
    "alpha" to "α", "beta" to "β", "gamma" to "γ", "delta" to "δ", "epsilon" to "ε",
    "varepsilon" to "ε", "zeta" to "ζ", "eta" to "η", "theta" to "θ", "vartheta" to "ϑ",
    "iota" to "ι", "kappa" to "κ", "lambda" to "λ", "mu" to "μ", "nu" to "ν", "xi" to "ξ",
    "pi" to "π", "rho" to "ρ", "sigma" to "σ", "tau" to "τ", "upsilon" to "υ", "phi" to "φ",
    "varphi" to "ϕ", "chi" to "χ", "psi" to "ψ", "omega" to "ω",
    "Gamma" to "Γ", "Delta" to "Δ", "Theta" to "Θ", "Lambda" to "Λ", "Xi" to "Ξ",
    "Pi" to "Π", "Sigma" to "Σ", "Phi" to "Φ", "Psi" to "Ψ", "Omega" to "Ω",
    "to" to "→", "rightarrow" to "→", "leftarrow" to "←", "Rightarrow" to "⇒",
    "leftrightarrow" to "↔", "iff" to "⇔", "infty" to "∞", "cdot" to "·",
    "times" to "×", "div" to "÷", "pm" to "±", "mp" to "∓", "approx" to "≈",
    "neq" to "≠", "ne" to "≠", "leq" to "≤", "le" to "≤", "geq" to "≥", "ge" to "≥",
    "ll" to "≪", "gg" to "≫", "propto" to "∝", "in" to "∈", "notin" to "∉",
    "subset" to "⊂", "subseteq" to "⊆", "cup" to "∪", "cap" to "∩", "emptyset" to "∅",
    "forall" to "∀", "exists" to "∃", "partial" to "∂", "nabla" to "∇", "angle" to "∠",
    "perp" to "⊥", "parallel" to "∥", "degree" to "°", "prime" to "′", "circ" to "∘",
    "ldots" to "…", "dots" to "…", "cdots" to "⋯", "therefore" to "∴", "because" to "∵",
    "star" to "⋆", "bullet" to "•", "hbar" to "ℏ", "ell" to "ℓ", "Re" to "ℜ", "Im" to "ℑ",
    "lbrace" to "{", "rbrace" to "}", "langle" to "⟨", "rangle" to "⟩", "mid" to "|",
    "sum" to "∑", "prod" to "∏", "int" to "∫", "oint" to "∮", "iint" to "∬",
    "%" to "%", "&" to "&", "#" to "#", "_" to "_", "$" to "$", "{" to "{", "}" to "}",
)

private val FUNCS = setOf(
    "sin", "cos", "tan", "cot", "sec", "csc", "log", "ln", "lg", "exp",
    "max", "min", "sup", "inf", "det", "gcd", "deg", "arg", "dim", "ker", "Pr",
)
private val BIGOPS = setOf("sum", "prod", "int", "oint", "iint", "bigcup", "bigcap", "lim")
private val BLACKBOARD = mapOf(
    "R" to "ℝ", "N" to "ℕ", "Z" to "ℤ", "Q" to "ℚ", "C" to "ℂ", "P" to "ℙ",
)

/** Parse a LaTeX fragment. Never throws: an unclosed group ends at the input's end. */
fun parseTex(tex: String): MTex {
    val row = TexParser(tex).parseRow(stopAtBrace = false)
    return if (row.items.size == 1) row.items[0] else row
}

private class TexParser(private val s: String) {
    private var i = 0

    fun parseRow(stopAtBrace: Boolean): MRow {
        val items = mutableListOf<MTex>()
        while (i < s.length) {
            val c = s[i]
            when {
                c == '}' && stopAtBrace -> return MRow(items)
                c.isWhitespace() -> i++
                c == '{' -> {
                    i++
                    items += parseRow(stopAtBrace = true)
                    if (i < s.length && s[i] == '}') i++
                }
                c == '^' || c == '_' -> {
                    // A script with no base: keep the marker's argument as text.
                    val arg = parseArg()
                    items += if (c == '^') MScript(MRow(emptyList()), sup = arg) else MScript(MRow(emptyList()), sub = arg)
                }
                else -> {
                    var base = parseAtom()
                    var sup: MTex? = null
                    var sub: MTex? = null
                    while (i < s.length && (s[i] == '^' || s[i] == '_')) {
                        val isSup = s[i] == '^'
                        i++
                        val arg = parseArg()
                        if (isSup) sup = arg else sub = arg
                    }
                    if (sup != null || sub != null) base = MScript(base, sup, sub)
                    items += base
                }
            }
        }
        return MRow(items)
    }

    /** The argument of `^`/`_`/`\frac`: a braced group or the next single atom. */
    private fun parseArg(): MTex {
        while (i < s.length && s[i].isWhitespace()) i++
        if (i >= s.length) return MRow(emptyList())
        if (s[i] == '{') {
            i++
            val row = parseRow(stopAtBrace = true)
            if (i < s.length && s[i] == '}') i++
            return row
        }
        return parseAtom()
    }

    private fun parseAtom(): MTex {
        if (i >= s.length) return MRow(emptyList())
        val c = s[i]
        return when {
            c == '\\' -> parseCommand()
            c.isDigit() || c == '.' -> {
                val start = i
                while (i < s.length && (s[i].isDigit() || (s[i] == '.' && i + 1 < s.length && s[i + 1].isDigit()))) i++
                MAtom(s.substring(start, i), AtomKind.NUM)
            }
            c.isLetter() -> {
                i++
                MAtom(c.toString(), AtomKind.VAR)
            }
            c == '-' -> { i++; MAtom("−", AtomKind.OP) }
            c == '*' -> { i++; MAtom("∗", AtomKind.OP) }
            c == ',' -> { i++; MAtom(",", AtomKind.OP) }
            c == ';' -> { i++; MAtom(";", AtomKind.OP) }
            c == ':' -> { i++; MAtom(":", AtomKind.OP) }
            c == '=' || c == '<' || c == '>' || c == '+' || c == '/' || c == '|' ||
                c == '(' || c == ')' || c == '[' || c == ']' || c == '!' || c == '?' -> {
                i++
                MAtom(c.toString(), AtomKind.OP)
            }
            else -> { i++; MAtom(c.toString(), AtomKind.TEXT) }
        }
    }

    private fun parseCommand(): MTex {
        i++ // backslash
        val start = i
        while (i < s.length && s[i].isLetter()) i++
        val name = s.substring(start, i)
        if (name.isEmpty()) {
            // `\ `, `\,`, `\;`, `\!`, `\:`, `\\`
            if (i < s.length) {
                val ch = s[i]
                i++
                return when (ch) {
                    ',' -> MSpace(0.17f)
                    ';' -> MSpace(0.28f)
                    ':' -> MSpace(0.22f)
                    '!' -> MSpace(-0.17f)
                    ' ' -> MSpace(0.33f)
                    '\\' -> MSpace(0f)
                    else -> MAtom(ch.toString(), AtomKind.TEXT)
                }
            }
            return MRow(emptyList())
        }
        return when {
            name == "frac" || name == "dfrac" || name == "tfrac" ->
                MFrac(parseArg(), parseArg())
            name == "sqrt" -> {
                var index: MTex? = null
                while (i < s.length && s[i].isWhitespace()) i++
                if (i < s.length && s[i] == '[') {
                    i++
                    val startIdx = i
                    while (i < s.length && s[i] != ']') i++
                    index = parseTex(s.substring(startIdx, i))
                    if (i < s.length) i++
                }
                MSqrt(parseArg(), index)
            }
            name == "boxed" -> MBoxed(parseArg())
            name == "overline" || name == "bar" || name == "hat" || name == "vec" ->
                MOver(parseArg())
            name == "text" || name == "textrm" || name == "mbox" -> MAtom(textArg(), AtomKind.TEXT)
            name == "mathrm" || name == "mathbf" || name == "mathit" || name == "mathsf" ->
                MAtom(textArg(), AtomKind.TEXT)
            name == "mathbb" -> MAtom(BLACKBOARD[textArg()] ?: textArg(), AtomKind.TEXT)
            name == "operatorname" -> MAtom(textArg(), AtomKind.FUNC)
            name == "left" || name == "right" -> {
                while (i < s.length && s[i].isWhitespace()) i++
                if (i < s.length) {
                    val d = s[i]
                    i++
                    MAtom(
                        when (d) { '.' -> ""; '\\' -> "|"; else -> d.toString() },
                        AtomKind.OP,
                    )
                } else MRow(emptyList())
            }
            name == "quad" -> MSpace(1f)
            name == "qquad" -> MSpace(2f)
            name == "big" || name == "Big" || name == "bigg" || name == "Bigg" ->
                MAtom("", AtomKind.TEXT)
            name in BLACKBOARD -> MAtom(BLACKBOARD.getValue(name), AtomKind.TEXT)
            name in FUNCS -> MAtom(name, AtomKind.FUNC)
            name in BIGOPS -> MAtom(SYMBOLS[name] ?: name, AtomKind.BIGOP)
            SYMBOLS.containsKey(name) -> MAtom(SYMBOLS.getValue(name), AtomKind.OP)
            // Unknown command: show its name rather than drop the user's text.
            else -> MAtom(name, AtomKind.TEXT)
        }
    }

    /** The raw text inside `{...}` for `\text`, `\mathrm`, `\operatorname`. */
    private fun textArg(): String {
        while (i < s.length && s[i].isWhitespace()) i++
        if (i >= s.length) return ""
        if (s[i] != '{') {
            val c = s[i]
            i++
            return c.toString()
        }
        i++
        val sb = StringBuilder()
        var depth = 1
        while (i < s.length) {
            val c = s[i]
            when {
                c == '{' -> { depth++; sb.append(c); i++ }
                c == '}' -> { depth--; if (depth == 0) { i++; break }; sb.append(c); i++ }
                c == '\\' && i + 1 < s.length && !s[i + 1].isLetter() -> {
                    sb.append(s[i + 1]); i += 2
                }
                else -> { sb.append(c); i++ }
            }
        }
        return sb.toString()
    }
}

/**
 * A readable plain-text form of a formula: what a screen reader announces and
 * what inline content falls back to. Fractions become `a/b`, scripts `x^2`.
 */
fun plainTex(tex: String): String = plainOf(parseTex(tex))

private fun plainOf(node: MTex): String = when (node) {
    is MRow -> node.items.joinToString("") { plainOf(it) }
    is MAtom -> node.text
    is MFrac -> "${wrapped(plainOf(node.num))}/${wrapped(plainOf(node.den))}"
    is MSqrt -> "√(${plainOf(node.body)})"
    is MScript -> buildString {
        append(plainOf(node.base))
        node.sup?.let { append('^').append(wrapped(plainOf(it))) }
        node.sub?.let { append('_').append(wrapped(plainOf(it))) }
    }
    is MBoxed -> plainOf(node.body)
    is MOver -> plainOf(node.body)
    is MSpace -> " "
}

private fun wrapped(s: String) = if (s.length > 1) "($s)" else s

// ---------------------------------------------------------------------------
// Layout: a pure display list, measured through a shaper
// ---------------------------------------------------------------------------

/** A measured run of glyphs. [payload] is whatever the shaper wants to hand back (a TextLayoutResult). */
class Glyph(
    val width: Float,
    val ascent: Float,
    val descent: Float,
    val payload: Any? = null,
)

fun interface Shaper {
    fun shape(text: String, sizePx: Float, italic: Boolean): Glyph
}

sealed interface MDraw {
    data class Text(val glyph: Glyph, val x: Float, val baseline: Float) : MDraw
    data class Line(val x: Float, val y: Float, val w: Float, val thickness: Float) : MDraw
    data class Polyline(val points: List<Offset>, val thickness: Float) : MDraw
    data class Rect(val x: Float, val y: Float, val w: Float, val h: Float, val thickness: Float) : MDraw
}

/** [ascent] is the height above the baseline, [descent] the depth below it. */
data class MLayout(
    val width: Float,
    val ascent: Float,
    val descent: Float,
    val draws: List<MDraw>,
)

fun layoutTex(node: MTex, sizePx: Float, shaper: Shaper): MLayout = layoutNode(node, sizePx, shaper)

private fun layoutNode(node: MTex, size: Float, shaper: Shaper): MLayout = when (node) {
    is MRow -> layoutRow(node, size, shaper)
    is MAtom -> {
        if (node.text.isEmpty()) MLayout(0f, 0f, 0f, emptyList())
        else {
            val italic = node.kind == AtomKind.VAR
            val glyph = shaper.shape(node.text, size, italic)
            MLayout(
                glyph.width,
                glyph.ascent,
                glyph.descent,
                listOf(MDraw.Text(glyph, 0f, 0f)),
            )
        }
    }
    is MFrac -> layoutFrac(node, size, shaper)
    is MSqrt -> layoutSqrt(node, size, shaper)
    is MScript -> layoutScript(node, size, shaper)
    is MBoxed -> {
        val body = layoutNode(node.body, size, shaper)
        val pad = 0.26f * size
        MLayout(
            body.width + 2 * pad,
            body.ascent + pad,
            body.descent + pad,
            body.draws.map { it.shift(pad, 0f) } + MDraw.Rect(
                0f, -(body.ascent + pad), body.width + 2 * pad, body.ascent + body.descent + 2 * pad, 1.4f,
            ),
        )
    }
    is MOver -> {
        val body = layoutNode(node.body, size, shaper)
        val y = -(body.ascent + 0.10f * size)
        MLayout(body.width, -y, body.descent, body.draws + MDraw.Line(0f, y, body.width, 1.2f))
    }
    is MSpace -> MLayout(node.em * size, 0f, 0f, emptyList())
}

private val RELATIONS = setOf("=", "<", ">", "≤", "≥", "≠", "≈", "→", "←", "⇒", "⇔", "∈", "∉", "⊂", "⊆", "∝", "≡", "∼")
private val BINARY = setOf("+", "−", "±", "∓", "×", "÷", "·", "∗", "∪", "∩")
private val PUNCT = setOf(",", ";", ":")

private fun atomOf(node: MTex?): MAtom? = when (node) {
    is MAtom -> node
    is MScript -> atomOf(node.base)
    else -> null
}

/** TeX's inter-atom spacing, at the scale this renderer uses. */
private fun spaceBetween(prev: MTex?, cur: MTex, size: Float): Float {
    if (prev == null) return 0f
    val t = (cur as? MAtom)?.text ?: ""
    val p = atomOf(prev)
    val pt = p?.text ?: ""
    return when {
        t in PUNCT -> 0f
        pt in PUNCT -> 0.17f * size
        t in RELATIONS || pt in RELATIONS -> 0.28f * size
        t in BINARY || pt in BINARY -> 0.22f * size
        p != null && (p.kind == AtomKind.FUNC || p.kind == AtomKind.BIGOP) -> 0.17f * size
        else -> 0f
    }
}

private fun layoutRow(row: MRow, size: Float, shaper: Shaper): MLayout {
    var cursor = 0f
    var ascent = 0f
    var descent = 0f
    val draws = mutableListOf<MDraw>()
    row.items.forEachIndexed { index, item ->
        cursor += spaceBetween(row.items.getOrNull(index - 1), item, size)
        val laid = layoutNode(item, size, shaper)
        laid.draws.forEach { draws += it.shift(cursor, 0f) }
        cursor += laid.width
        ascent = max(ascent, laid.ascent)
        descent = max(descent, laid.descent)
    }
    return MLayout(cursor, ascent, descent, draws)
}

private fun layoutFrac(frac: MFrac, size: Float, shaper: Shaper): MLayout {
    val inner = size * 0.86f
    val num = layoutNode(frac.num, inner, shaper)
    val den = layoutNode(frac.den, inner, shaper)
    val axis = 0.30f * size
    val gap = 0.16f * size
    val thickness = max(1f, size * 0.045f)
    val width = max(num.width, den.width) + 0.30f * size
    val numBaseline = -axis - gap - num.descent
    val denBaseline = -axis + gap + den.ascent
    val draws = buildList {
        addAll(num.draws.map { it.shift((width - num.width) / 2f, numBaseline) })
        addAll(den.draws.map { it.shift((width - den.width) / 2f, denBaseline) })
        add(MDraw.Line(0f, -axis, width, thickness))
    }
    return MLayout(
        width,
        -numBaseline + num.ascent,
        denBaseline + den.descent,
        draws,
    )
}

private fun layoutSqrt(sqrt: MSqrt, size: Float, shaper: Shaper): MLayout {
    val body = layoutNode(sqrt.body, size, shaper)
    val index = sqrt.index?.let { layoutNode(it, size * 0.6f, shaper) }
    val stem = 0.42f * size
    val top = -(body.ascent + 0.12f * size)
    val left = index?.width?.plus(0.05f * size) ?: 0f
    val x0 = left
    val points = listOf(
        Offset(x0 + 0.02f * size, -0.28f * size),
        Offset(x0 + 0.14f * size, 0.02f * size),
        Offset(x0 + 0.30f * size, top),
        Offset(x0 + stem + body.width, top),
    )
    val thickness = max(1f, size * 0.05f)
    val draws = buildList {
        index?.draws?.forEach { add(it.shift(0f, top + index.ascent)) }
        addAll(body.draws.map { it.shift(x0 + stem, 0f) })
        add(MDraw.Polyline(points, thickness))
    }
    return MLayout(
        x0 + stem + body.width,
        -top + thickness,
        body.descent,
        draws,
    )
}

private fun layoutScript(script: MScript, size: Float, shaper: Shaper): MLayout {
    val base = layoutNode(script.base, size, shaper)
    val sup = script.sup?.let { layoutNode(it, size * 0.70f, shaper) }
    val sub = script.sub?.let { layoutNode(it, size * 0.70f, shaper) }
    val limits = script.base is MAtom && script.base.kind == AtomKind.BIGOP
    val width: Float
    val ascent: Float
    val descent: Float
    val draws = mutableListOf<MDraw>()
    if (limits) {
        width = maxOf(base.width, sup?.width ?: 0f, sub?.width ?: 0f)
        val supBaseline = -(base.ascent + 0.16f * size + (sup?.descent ?: 0f))
        val subBaseline = base.descent + 0.16f * size + (sub?.ascent ?: 0f)
        base.draws.forEach { draws += it.shift((width - base.width) / 2f, 0f) }
        sup?.let { s ->
            s.draws.forEach { draws += it.shift((width - s.width) / 2f, supBaseline) }
        }
        sub?.let { s ->
            s.draws.forEach { draws += it.shift((width - s.width) / 2f, subBaseline) }
        }
        ascent = -supBaseline + (sup?.ascent ?: 0f)
        descent = subBaseline + (sub?.descent ?: 0f)
    } else {
        val supShift = 0.40f * size
        val subShift = 0.22f * size
        width = base.width + max(sup?.width ?: 0f, sub?.width ?: 0f) + 0.04f * size
        base.draws.forEach { draws += it }
        sup?.let { s ->
            s.draws.forEach { draws += it.shift(base.width + 0.02f * size, -supShift - s.descent) }
        }
        sub?.let { s ->
            s.draws.forEach { draws += it.shift(base.width + 0.02f * size, subShift + s.ascent) }
        }
        ascent = max(base.ascent, supShift + (sup?.ascent ?: 0f) + (sup?.descent ?: 0f))
        descent = max(base.descent, subShift + (sub?.ascent ?: 0f) + (sub?.descent ?: 0f))
    }
    return MLayout(width, ascent, descent, draws)
}

private fun MDraw.shift(dx: Float, dy: Float): MDraw = when (this) {
    is MDraw.Text -> copy(x = x + dx, baseline = baseline + dy)
    is MDraw.Line -> copy(x = x + dx, y = y + dy)
    is MDraw.Polyline -> copy(points = points.map { Offset(it.x + dx, it.y + dy) })
    is MDraw.Rect -> copy(x = x + dx, y = y + dy)
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/** Draw a laid-out formula with its baseline at [baseline], left edge at [x]. */
fun DrawScope.drawMath(layout: MLayout, color: Color, x: Float, baseline: Float, measurer: TextMeasurer) {
    layout.draws.forEach { d ->
        when (d) {
            is MDraw.Text -> {
                val top = baseline + d.baseline - d.glyph.ascent
                val payload = d.glyph.payload
                if (payload is TextLayoutResult) {
                    drawText(payload, topLeft = Offset(x + d.x, top))
                } else {
                    drawText(
                        textMeasurer = measurer,
                        text = "",
                        topLeft = Offset(x + d.x, top),
                    )
                }
            }
            is MDraw.Line -> drawRect(
                color = color,
                topLeft = Offset(x + d.x, baseline + d.y - d.thickness / 2f),
                size = androidx.compose.ui.geometry.Size(d.w, d.thickness),
            )
            is MDraw.Polyline -> {
                val path = Path()
                d.points.forEachIndexed { index, p ->
                    if (index == 0) path.moveTo(x + p.x, baseline + p.y)
                    else path.lineTo(x + p.x, baseline + p.y)
                }
                drawPath(path, color, style = Stroke(width = d.thickness))
            }
            is MDraw.Rect -> drawRoundRect(
                color = color,
                topLeft = Offset(x + d.x, baseline + d.y),
                size = androidx.compose.ui.geometry.Size(d.w, d.h),
                cornerRadius = androidx.compose.ui.geometry.CornerRadius(2f, 2f),
                style = Stroke(width = d.thickness),
            )
        }
    }
}

// ---------------------------------------------------------------------------
// Compose integration
// ---------------------------------------------------------------------------

private fun composeShaper(measurer: TextMeasurer, style: TextStyle, density: Density): Shaper =
    Shaper { text, sizePx, italic ->
    val result = measurer.measure(
        text = text,
        style = style.copy(
            fontSize = with(density) { sizePx.toSp() },
            fontStyle = if (italic) FontStyle.Italic else FontStyle.Normal,
        ),
    )
    Glyph(
        width = result.size.width.toFloat(),
        ascent = result.firstBaseline,
        descent = (result.size.height - result.firstBaseline).toFloat(),
        payload = result,
    )
}

/** Display math: centred, scrolling sideways when the formula is wider than the row. */
@Composable
fun MathBlock(tex: String, color: Color, fontSize: Int = 15) {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val sizePx = with(density) { (fontSize + 1).sp.toPx() }
    val laid = remember(tex, sizePx, color) {
        runCatching { layoutTex(parseTex(tex), sizePx, composeShaper(measurer, TextStyle(color = color), density)) }
            .getOrNull()
    }
    if (laid == null || laid.width <= 0f) {
        MdText("\\[$tex\\]", color, fontSize, androidx.compose.ui.text.font.FontWeight.Normal)
        return
    }
    val w = with(density) { laid.width.toDp() }
    val h = with(density) { (laid.ascent + laid.descent).toDp() }
    val spoken = remember(tex) { plainTex(tex) }
    val scroll = rememberScrollState()
    var available by remember { mutableIntStateOf(0) }
    Box(
        Modifier
            .fillMaxWidth()
            .semantics { contentDescription = spoken }
            .onSizeChanged { available = it.width }
    ) {
        val canvasWidth = with(density) {
            (if (available > laid.width) available else laid.width.toInt()).toDp()
        }
        Box(Modifier.horizontalScroll(scroll)) {
            Canvas(Modifier.width(canvasWidth).height(h.coerceAtLeast(1.dp))) {
                val dx = if (laid.width < this.size.width) (this.size.width - laid.width) / 2f else 0f
                drawMath(laid, color, dx, laid.ascent, measurer)
            }
        }
    }
}

/** The measured inline form: a placeholder size plus the drawing itself. */
class InlineMath(val widthPx: Int, val heightPx: Int, val draw: DrawScope.(Color) -> Unit)

/** Lay out a formula for inline use at [size] sp. Returns null when it cannot be measured. */
@Composable
fun rememberInlineMath(tex: String, size: Int, color: Color): InlineMath? {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val sizePx = with(density) { size.sp.toPx() }
    return remember(tex, sizePx, color) {
        runCatching {
            val laid = layoutTex(parseTex(tex), sizePx, composeShaper(measurer, TextStyle(color = color), density))
            if (laid.width <= 0f) return@runCatching null
            InlineMath(
                widthPx = kotlin.math.ceil(laid.width).toInt(),
                heightPx = kotlin.math.ceil(laid.ascent + laid.descent).toInt(),
            ) { c -> drawMath(laid, c, 0f, laid.ascent, measurer) }
        }.getOrNull()
    }
}

/** A canvas that fills its placeholder. */
@Composable
fun InlineMathCanvas(math: InlineMath, color: Color) {
    Canvas(Modifier.fillMaxSize()) { math.draw(this, color) }
}

// ---------------------------------------------------------------------------
// Inline math splitting
// ---------------------------------------------------------------------------

sealed interface InlineSegment {
    data class Text(val text: String) : InlineSegment
    data class Math(val tex: String) : InlineSegment
}

/**
 * Split prose into text and math on `\(...\)` and `$...$`. A `$` only opens
 * math when a closing `$` follows and neither side hugs a space, so prices
 * ("$5 and $10") stay text. An unclosed opener stays literal — a half-streamed
 * formula must never swallow the rest of the message.
 */
fun splitInlineMath(input: String): List<InlineSegment> {
    val out = mutableListOf<InlineSegment>()
    val text = StringBuilder()
    fun flushText() {
        if (text.isNotEmpty()) {
            out += InlineSegment.Text(text.toString())
            text.clear()
        }
    }
    var i = 0
    while (i < input.length) {
        if (input.startsWith("\\(", i)) {
            val end = input.indexOf("\\)", i + 2)
            if (end > i + 2) {
                flushText()
                out += InlineSegment.Math(input.substring(i + 2, end))
                i = end + 2
                continue
            }
        }
        if (input[i] == '$' && !input.startsWith("$$", i)) {
            val end = findClosingDollar(input, i + 1)
            if (end > i + 1) {
                flushText()
                out += InlineSegment.Math(input.substring(i + 1, end))
                i = end + 1
                continue
            }
        }
        text.append(input[i])
        i++
    }
    flushText()
    return out
}

private fun findClosingDollar(input: String, from: Int): Int {
    var j = from
    while (j < input.length) {
        val c = input[j]
        if (c == '\\') { j += 2; continue }
        if (c == '$') {
            // No space hugging the delimiter: "$5 and $10" is money, not math.
            if (j > from && !input[j - 1].isWhitespace() && j + 1 < input.length && !input[j + 1].isDigit()) return j
            if (j > from && !input[j - 1].isWhitespace() && j + 1 >= input.length) return j
            return -1
        }
        j++
    }
    return -1
}
