package ai.astrid.app.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Test

/**
 * Streaming parses the same text one delta at a time, so the incremental
 * parser must produce exactly what the one-shot parser would — for every
 * split point, not just the convenient ones — and must reuse the blocks it
 * already produced instead of re-reading them.
 */
class MarkdownStreamTest {

    private val corpus = listOf(
        "# Title\n\nSome **bold** words.\n\n- one\n- two\n\n1. first\n2. second\n",
        "A single paragraph that just grows and grows without a blank line",
        "```kotlin\nval a = 1\n\nval b = 2\n```\n\nAfter the fence.",
        "| a | b |\n| --- | --- |\n| 1 | 2 |\n\nTail paragraph.\n",
        "> quote\n> continues\n\n\\[x^2 + y^2\\]\n\nDone.",
        "Intro.\n\n- item with `code`\n\n    indented note\n\nEnd.",
    )

    @Test
    fun everySplitPointMatchesTheOneShotParse() {
        for (text in corpus) {
            val expected = parseMarkdown(text)
            for (step in listOf(1, 2, 3, 7, 16, text.length)) {
                val stream = MarkdownStream()
                var at = 0
                while (at < text.length) {
                    at = (at + step).coerceAtMost(text.length)
                    stream.update(text.substring(0, at))
                }
                assertEquals("step=$step text=$text", expected, stream.update(text))
            }
        }
    }

    @Test
    fun finishedBlocksAreReusedNotReparsed() {
        val stream = MarkdownStream()
        val first = stream.update("One\n\nTwo")
        val second = stream.update("One\n\nTwo\n\nThree")
        val third = stream.update("One\n\nTwo\n\nThree\n\nFour")

        assertEquals(listOf("One", "Two", "Three", "Four"), third.map { (it as MdBlock.Para).text })
        // A block is re-parsed only while it is the growing tail. Once a blank
        // line closes it, the same instance is carried forward.
        assertSame(first[0], second[0])
        assertSame(second[1], third[1])
    }

    @Test
    fun aBlankLineInsideAnOpenFenceDoesNotEndTheBlock() {
        val stream = MarkdownStream()
        stream.update("```\ncode\n\nmore code")
        val blocks = stream.update("```\ncode\n\nmore code\n```\n\nAfter.")

        val code = blocks.first() as MdBlock.Code
        assertEquals("code\n\nmore code", code.text)
        assertEquals(listOf("After."), blocks.drop(1).map { (it as MdBlock.Para).text })
    }

    @Test
    fun aRewrittenTextStartsOver() {
        val stream = MarkdownStream()
        stream.update("One\n\nTwo")
        val rewritten = stream.update("# Fresh")
        assertEquals(parseMarkdown("# Fresh"), rewritten)
        assertNotSame(0, rewritten.size)
    }

    @Test
    fun repeatingTheSameTextReturnsTheCachedBlocks() {
        val stream = MarkdownStream()
        val first = stream.update("Stable\n\nText")
        assertSame(first, stream.update("Stable\n\nText"))
    }
}
