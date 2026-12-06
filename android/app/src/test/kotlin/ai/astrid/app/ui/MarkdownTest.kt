package ai.astrid.app.ui

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The on-device models answer in markdown (`**bold**`, `1. lists`, fenced
 * code). The transcript used to show the raw markers; these are the shapes
 * the renderer must understand.
 */
class MarkdownTest {

    @Test
    fun headingsKeepTheirLevelAndDropTheHashes() {
        val blocks = parseMarkdown("# Title\n\n### Small")
        assertEquals(
            listOf(MdBlock.Heading(1, "Title"), MdBlock.Heading(3, "Small")),
            blocks,
        )
    }

    @Test
    fun listsBecomeItemsWithTheirMarker() {
        val blocks = parseMarkdown("- first\n- second\n\n1. one\n2) two")
        assertEquals(
            listOf(
                MdBlock.Bullet(0, "first"),
                MdBlock.Bullet(0, "second"),
                MdBlock.Numbered("1", 0, "one"),
                MdBlock.Numbered("2", 0, "two"),
            ),
            blocks,
        )
    }

    @Test
    fun indentedBulletsKeepTheirDepth() {
        val blocks = parseMarkdown("  - nested")
        assertEquals(listOf(MdBlock.Bullet(1, "nested")), blocks)
    }

    @Test
    fun fencedCodeKeepsLinesAndLanguage() {
        val blocks = parseMarkdown("before\n```sh\nls -l\n\necho hi\n```\nafter")
        assertEquals(
            listOf(
                MdBlock.Para("before"),
                MdBlock.Code("sh", "ls -l\n\necho hi"),
                MdBlock.Para("after"),
            ),
            blocks,
        )
    }

    @Test
    fun anUnclosedFenceStillRendersAsCode() {
        // Streaming: the closing fence has not arrived yet.
        val blocks = parseMarkdown("```rust\nfn main() {}")
        assertEquals(listOf(MdBlock.Code("rust", "fn main() {}")), blocks)
    }

    @Test
    fun quotesAndRulesAreBlocks() {
        val blocks = parseMarkdown("> be brief\n\n---")
        assertEquals(listOf(MdBlock.Quote("be brief"), MdBlock.Rule), blocks)
    }

    @Test
    fun wrappedLinesFoldIntoOneParagraph() {
        val blocks = parseMarkdown("one\ntwo\n\nthree")
        assertEquals(listOf(MdBlock.Para("one two"), MdBlock.Para("three")), blocks)
    }

    @Test
    fun inlineBoldItalicAndCodeCarryStyles() {
        val text = inlineMarkdown("a **b** *c* `d` [e](https://x.y)", Color.Red)
        assertEquals("a b c d e", text.text)
        val styles = text.spanStyles
        assertTrue("bold span", styles.any { it.item.fontWeight != null })
        assertTrue("italic span", styles.any { it.item.fontStyle != null })
        assertTrue("code span", styles.any { it.item.fontFamily != null })
        assertTrue("link span", styles.any { it.item.textDecoration != null })
    }

    @Test
    fun snakeCaseIsNotEmphasis() {
        val text = inlineMarkdown("set max_tokens_now please", Color.Red)
        assertEquals("set max_tokens_now please", text.text)
        assertTrue(text.spanStyles.isEmpty())
    }

    @Test
    fun unmatchedMarkersStayLiteral() {
        val text = inlineMarkdown("2 * 3 = 6 and **unclosed", Color.Red)
        assertEquals("2 * 3 = 6 and **unclosed", text.text)
    }
}
