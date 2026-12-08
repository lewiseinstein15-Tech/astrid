package ai.astrid.app.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The formula the model wrote in the bug report, verbatim. */
private const val HOPITAL = """
Using L'Hôpital's rule:

Let \(f(x) = x^2 - 4\) and \(g(x) = x - 2\).

1. Check the form as \(x \to 2\):
   - \(f(2) = 4 - 4 = 0\)
   - \(g(2) = 2 - 2 = 0\)
   - So \(\frac{f(x)}{g(x)}\) is \(\frac{0}{0}\) indeterminate — L'Hôpital applies.

3. Evaluate the new limit:
\[ \lim_{x \to 2} \frac{2x}{1} = 2(2) = 4 \]
\[ \boxed{4} \]
"""

/** Deterministic metrics: half an em per glyph, 0.72 up and 0.22 down. */
private val fakeShaper = Shaper { text, sizePx, _ ->
    Glyph(
        width = text.length * sizePx * 0.5f,
        ascent = sizePx * 0.72f,
        descent = sizePx * 0.22f,
        payload = text,
    )
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w412dp-h915dp")
class MathTest {

    private fun layout(tex: String, size: Float = 40f) = layoutTex(parseTex(tex), size, fakeShaper)

    @Test
    fun fractionsRootsScriptsAndBoxesParseToTheirNodes() {
        assertTrue(parseTex("\\frac{2x}{1}") is MFrac)
        assertTrue(parseTex("\\sqrt{16}") is MSqrt)
        assertTrue(parseTex("x^{2}") is MScript)
        assertTrue(parseTex("\\boxed{4}") is MBoxed)

        val lim = parseTex("\\lim_{x \\to 2}") as MScript
        assertTrue("lim is a big operator", (lim.base as MAtom).kind == AtomKind.BIGOP)
        assertNotNull("its subscript is the approach", lim.sub)
    }

    @Test
    fun aFractionDrawsABarAndIsTallerThanTheLine() {
        val plain = layout("4")
        val frac = layout("\\frac{2x}{1}")
        assertTrue("a fraction has a rule", frac.draws.any { it is MDraw.Line })
        assertTrue(
            "a fraction stands taller than a plain glyph (${frac.ascent + frac.descent} vs ${plain.ascent + plain.descent})",
            frac.ascent + frac.descent > plain.ascent + plain.descent,
        )
    }

    @Test
    fun aBoxedAnswerDrawsARectAroundIt() {
        val boxed = layout("\\boxed{4}")
        assertTrue(boxed.draws.any { it is MDraw.Rect })
    }

    @Test
    fun aRootDrawsARadical() {
        val root = layout("\\sqrt{16}")
        assertTrue(root.draws.any { it is MDraw.Polyline })
    }

    @Test
    fun limitsStackAboveAndBelowTheOperator() {
        val laid = layout("\\sum_{i=1}^{n} i")
        val texts = laid.draws.filterIsInstance<MDraw.Text>()
        val sigma = texts.first { (it.glyph.payload as? String) == "∑" }
        val upper = texts.filter { it.baseline < sigma.baseline }
        val lower = texts.filter { it.baseline > sigma.baseline }
        assertTrue("a limit sits above the sum", upper.isNotEmpty())
        assertTrue("a limit sits below the sum", lower.isNotEmpty())
    }

    @Test
    fun theReportedFormulaLaysOutWithoutLosingText() {
        val laid = layout("\\lim_{x \\to 2} \\frac{2x}{1} = 2(2) = 4")
        assertTrue(laid.width > 0f)
        assertTrue(laid.ascent > 0f)
        assertTrue("the limit word is drawn", laid.draws.any { it is MDraw.Text })
        assertTrue("the fraction bar is drawn", laid.draws.any { it is MDraw.Line })
    }

    @Test
    fun unknownCommandsAndUnclosedGroupsNeverThrow() {
        val unknown = layout("\\notacommand{x}")
        assertTrue("the name survives as text", unknown.draws.any { it is MDraw.Text })
        val truncated = layout("\\frac{2x}{")
        assertTrue(truncated.width > 0f)
        assertTrue(parseTex("\\frac{") is MFrac)
    }

    // ---- inline splitting -------------------------------------------------

    @Test
    fun inlineMathIsSplitOutOfProse() {
        val segments = splitInlineMath("The limit as \\(x \\to 2\\) is 4.")
        assertEquals(3, segments.size)
        assertTrue(segments[1] is InlineSegment.Math)
        assertEquals("x \\to 2", (segments[1] as InlineSegment.Math).tex)
    }

    @Test
    fun dollarMathIsSplitButPricesAreNot() {
        val math = splitInlineMath("so \$x^2\$ grows")
        assertTrue(math.any { it is InlineSegment.Math })

        val money = splitInlineMath("It costs $5 and the other $10.")
        assertTrue("prices are not math", money.none { it is InlineSegment.Math })
        assertEquals("It costs $5 and the other $10.", (money[0] as InlineSegment.Text).text)
    }

    @Test
    fun anUnclosedDelimiterStaysLiteral() {
        val half = splitInlineMath("the formula is \\(\\frac{2x}{1")
        assertTrue(half.none { it is InlineSegment.Math })
        assertTrue((half[0] as InlineSegment.Text).text.contains("\\frac"))
    }

    // ---- block parsing ----------------------------------------------------

    @Test
    fun displayMathBecomesItsOwnBlock() {
        val blocks = parseMarkdown("\\[ \\boxed{4} \\]")
        assertEquals(1, blocks.size)
        assertEquals("\\boxed{4}", (blocks[0] as MdBlock.Math).tex)
    }

    @Test
    fun displayMathCanSpanLinesAndCarryOnAfterwards() {
        val blocks = parseMarkdown(
            """
            before
            \[ \lim_{x \to 2}
               \frac{2x}{1} = 4 \]
            after
            """.trimIndent()
        )
        val math = blocks.filterIsInstance<MdBlock.Math>()
        assertEquals(1, math.size)
        assertTrue(math[0].tex.contains("\\lim"))
        assertTrue(math[0].tex.contains("\\frac"))
        val paras = blocks.filterIsInstance<MdBlock.Para>().map { it.text }
        assertEquals(listOf("before", "after"), paras)
    }

    @Test
    fun dollarDisplayMathIsABlock() {
        val blocks = parseMarkdown("\$\$x^2 + y^2\$\$")
        assertEquals(1, blocks.size)
        assertTrue(blocks[0] is MdBlock.Math)
    }

    @Test
    fun theWholeReportedAnswerParsesIntoRenderableBlocks() {
        val blocks = parseMarkdown(HOPITAL)
        assertTrue("display math blocks exist", blocks.count { it is MdBlock.Math } == 2)
        assertTrue("prose survives", blocks.any { it is MdBlock.Para || it is MdBlock.Numbered || it is MdBlock.Bullet })
        // Every inline formula in the prose is recognised as math, not text.
        val inline = blocks.filterIsInstance<MdBlock.Para>()
            .flatMap { splitInlineMath(it.text) }
            .filterIsInstance<InlineSegment.Math>()
        assertFalse("inline formulas found", inline.isEmpty())
    }
}
