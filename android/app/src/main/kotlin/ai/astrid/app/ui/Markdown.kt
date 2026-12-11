package ai.astrid.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Answers arrive as markdown — tiny models write `**bold**`, `#` headings,
 * `- lists` and fenced code — and the app used to paint that raw, asterisks
 * and hashes included. This is a deliberately small renderer: block structure
 * (headings, lists, quotes, rules, fenced code, GFM pipe tables) plus inline
 * bold, italic, inline code and links. No HTML, no images.
 */
sealed class MdBlock {
    data class Heading(val level: Int, val text: String) : MdBlock()
    data class Bullet(val indent: Int, val text: String) : MdBlock()
    data class Numbered(val number: String, val indent: Int, val text: String) : MdBlock()
    data class Code(val lang: String, val text: String) : MdBlock()
    data class Quote(val text: String) : MdBlock()
    data class Para(val text: String) : MdBlock()
    data class Table(val header: List<String>, val aligns: List<TableAlign>, val rows: List<List<String>>) : MdBlock()
    /** Display math: `\[ ... \]` or `$$ ... $$`, possibly across lines. */
    data class Math(val tex: String) : MdBlock()
    data object Rule : MdBlock()
}

/** GFM column alignment, from the colons in the delimiter row. */
enum class TableAlign { LEFT, CENTER, RIGHT }

private val HEADING = Regex("^(#{1,6})\\s+(.*)$")
private val BULLET = Regex("^(\\s*)[-*+]\\s+(.*)$")
private val NUMBERED = Regex("^(\\s*)(\\d{1,3})[.)]\\s+(.*)$")
private val RULE = Regex("^\\s*([-*_])\\1{2,}\\s*$")
private val DELIM_CELL = Regex("^:?-{1,}:?$")

/**
 * Split a table row into cells. GFM splits on pipes BEFORE inline parsing, so
 * `\|` is the only way to keep a literal pipe — including inside `code spans`.
 */
fun splitTableRow(line: String): List<String> {
    val t = line.trim().removePrefix("|").removeSuffix("|")
    val cells = mutableListOf<String>()
    val cell = StringBuilder()
    var i = 0
    while (i < t.length) {
        val c = t[i]
        when {
            c == '\\' && i + 1 < t.length && t[i + 1] == '|' -> {
                cell.append('|')
                i += 2
            }
            c == '|' -> {
                cells += cell.toString().trim()
                cell.clear()
                i++
            }
            else -> {
                cell.append(c)
                i++
            }
        }
    }
    cells += cell.toString().trim()
    return cells
}

/** The delimiter row (`|---|:--:|---:|`) → one alignment per column, or null. */
fun tableAligns(line: String): List<TableAlign>? {
    if (!line.contains('|')) return null
    val cells = splitTableRow(line)
    if (cells.isEmpty() || cells.any { !DELIM_CELL.matches(it) }) return null
    return cells.map { c ->
        when {
            c.startsWith(":") && c.endsWith(":") -> TableAlign.CENTER
            c.endsWith(":") -> TableAlign.RIGHT
            else -> TableAlign.LEFT
        }
    }
}

/** Split markdown into blocks. Line breaks inside a paragraph fold to spaces. */
fun parseMarkdown(input: String): List<MdBlock> {
    val lines = input.replace("\r\n", "\n").replace('\r', '\n').split('\n')
    val blocks = mutableListOf<MdBlock>()
    val paragraph = StringBuilder()
    fun flush() {
        if (paragraph.isNotEmpty()) {
            blocks += MdBlock.Para(paragraph.toString().trim())
            paragraph.clear()
        }
    }
    var i = 0
    while (i < lines.size) {
        val line = lines[i]
        val trimmed = line.trim()
        when {
            trimmed.startsWith("```") -> {
                flush()
                val lang = trimmed.removePrefix("```").trim()
                val body = StringBuilder()
                i++
                while (i < lines.size && !lines[i].trim().startsWith("```")) {
                    body.appendLine(lines[i])
                    i++
                }
                blocks += MdBlock.Code(lang, body.toString().trimEnd())
            }
            trimmed.startsWith("\\[") || trimmed.startsWith("$$") -> {
                flush()
                val delim = if (trimmed.startsWith("\\[")) "\\]" else "$$"
                val opener = if (delim == "\\]") "\\[" else "$$"
                val sb = StringBuilder()
                var first = trimmed.removePrefix(opener)
                var closed = false
                if (first.contains(delim)) {
                    sb.append(first.substringBefore(delim))
                    val rest = first.substringAfter(delim).trim()
                    if (rest.isNotEmpty()) paragraph.append(rest)
                    closed = true
                } else {
                    sb.append(first)
                }
                if (!closed) {
                    i++
                    while (i < lines.size) {
                        val l = lines[i]
                        if (l.contains(delim)) {
                            sb.append(' ').append(l.substringBefore(delim))
                            val rest = l.substringAfter(delim).trim()
                            if (rest.isNotEmpty()) paragraph.append(rest)
                            break
                        }
                        sb.append(' ').append(l)
                        i++
                    }
                }
                blocks += MdBlock.Math(sb.toString().trim())
            }
            trimmed.isEmpty() -> flush()
            RULE.matches(trimmed) -> {
                flush()
                blocks += MdBlock.Rule
            }
            // GFM table: a pipe row directly above a delimiter row. The
            // delimiter must have the same cell count as the header or GFM
            // does not treat it as a table at all (it stays a paragraph).
            line.contains('|') && i + 1 < lines.size &&
                tableAligns(lines[i + 1])?.size == splitTableRow(line).size -> {
                flush()
                val header = splitTableRow(line)
                val aligns = tableAligns(lines[i + 1])!!
                var j = i + 2
                val rows = mutableListOf<List<String>>()
                while (j < lines.size && lines[j].isNotBlank() && lines[j].contains('|')) {
                    rows += splitTableRow(lines[j])
                    j++
                }
                blocks += MdBlock.Table(
                    header,
                    aligns,
                    // GFM: short rows are padded, long rows drop the extra cells.
                    rows.map { r -> List(header.size) { k -> r.getOrElse(k) { "" } } },
                )
                i = j - 1
            }
            HEADING.matches(trimmed) -> {
                flush()
                val m = HEADING.find(trimmed)!!
                blocks += MdBlock.Heading(m.groupValues[1].length, m.groupValues[2].trim())
            }
            BULLET.matches(line) -> {
                flush()
                val m = BULLET.find(line)!!
                blocks += MdBlock.Bullet(m.groupValues[1].length / 2, m.groupValues[2].trim())
            }
            NUMBERED.matches(line) -> {
                flush()
                val m = NUMBERED.find(line)!!
                blocks += MdBlock.Numbered(
                    m.groupValues[2],
                    m.groupValues[1].length / 2,
                    m.groupValues[3].trim(),
                )
            }
            trimmed.startsWith(">") -> {
                flush()
                blocks += MdBlock.Quote(trimmed.removePrefix(">").trim())
            }
            else -> {
                if (paragraph.isNotEmpty()) paragraph.append(' ')
                paragraph.append(trimmed)
            }
        }
        i++
    }
    flush()
    return blocks
}

/**
 * Inline spans: `**bold**`/`__bold__`, `*italic*`/`_italic_`, `` `code` ``,
 * `[text](url)`. An unmatched marker is kept as literal text.
 */
fun inlineMarkdown(text: String, accent: Color): AnnotatedString = buildAnnotatedString {
    var i = 0
    while (i < text.length) {
        val c = text[i]
        val rest = text.length - i
        when {
            text.startsWith("**", i) || text.startsWith("__", i) -> {
                val marker = text.substring(i, i + 2)
                val end = text.indexOf(marker, i + 2)
                if (end > i + 2) {
                    pushStyle(SpanStyle(fontWeight = FontWeight.Bold))
                    append(text.substring(i + 2, end))
                    pop()
                    i = end + 2
                    continue
                }
            }
            text.startsWith("`", i) -> {
                val end = text.indexOf('`', i + 1)
                if (end > i + 1) {
                    pushStyle(
                        SpanStyle(fontFamily = FontFamily.Monospace, background = CodeBg, color = AccentOrange)
                    )
                    append(text.substring(i + 1, end))
                    pop()
                    i = end + 1
                    continue
                }
            }
            text.startsWith("[", i) -> {
                val close = text.indexOf("](", i)
                val end = if (close > 0) text.indexOf(')', close + 2) else -1
                if (close > i + 1 && end > close + 2) {
                    pushStyle(
                        SpanStyle(color = accent, textDecoration = TextDecoration.Underline)
                    )
                    append(text.substring(i + 1, close))
                    pop()
                    i = end + 1
                    continue
                }
            }
            (c == '*' || c == '_') && rest > 2 -> {
                val end = text.indexOf(c, i + 1)
                // `snake_case` is not emphasis: require a non-space body and a
                // non-word char right after the closing marker.
                val after = text.getOrNull(end + 1)
                if (end > i + 1 && !text[i + 1].isWhitespace() && (after == null || !after.isLetterOrDigit())) {
                    pushStyle(SpanStyle(fontStyle = FontStyle.Italic))
                    append(text.substring(i + 1, end))
                    pop()
                    i = end + 1
                    continue
                }
            }
        }
        append(c)
        i++
    }
}

/**
 * Parses a growing document without re-reading what it already parsed.
 *
 * Streaming a 3 KB answer at 60 ms cadence used to re-parse the whole text
 * ~300 times, which is O(n^2) and shows up as jank exactly when the answer is
 * longest. A blank line ends every block this parser produces, so the text up
 * to the last blank line outside a code fence is final: parse that slice once,
 * keep its blocks, and re-parse only the tail that is still growing.
 */
class MarkdownStream {
    private var text = ""
    private var stableAt = 0
    private var stableBlocks: List<MdBlock> = emptyList()
    private var blocks: List<MdBlock> = emptyList()

    fun update(next: String): List<MdBlock> {
        if (next == text) return blocks
        // A rewritten text (a different message, an edit) cannot reuse a prefix.
        if (!next.startsWith(text)) {
            text = next
            stableAt = 0
            stableBlocks = emptyList()
            return parseMarkdown(next).also { blocks = it }
        }
        text = next
        val boundary = lastStableBoundary(next, stableAt)
        if (boundary > stableAt) {
            stableBlocks = stableBlocks + parseMarkdown(next.substring(stableAt, boundary))
            stableAt = boundary
        }
        val tail = parseMarkdown(next.substring(stableAt))
        return (if (stableBlocks.isEmpty()) tail else stableBlocks + tail).also { blocks = it }
    }

    /** True when only spaces separate [i] from the start of its line. */
    private fun atLineStart(s: String, i: Int): Boolean {
        var j = i - 1
        while (j >= 0 && s[j] != '\n') {
            if (s[j] != ' ') return false
            j--
        }
        return true
    }

    /** Offset just past the last blank line at or after [from], outside a fence. */
    private fun lastStableBoundary(s: String, from: Int): Int {
        var found = from
        var i = from
        var fences = 0
        while (i < s.length) {
            if (i + 2 < s.length && s.startsWith("```", i) && atLineStart(s, i)) {
                fences++
                i += 3
                continue
            }
            if (s[i] == '\n' && i + 1 < s.length && s[i + 1] == '\n' && fences % 2 == 0) {
                var end = i + 2
                while (end < s.length && s[end] == '\n') end++
                found = end
            }
            i++
        }
        return found
    }
}

/** Renders [text] as markdown. Sizes follow the transcript: body [size]sp. */
@Composable
fun MarkdownText(
    text: String,
    color: Color = TextPrimary,
    size: Int = 14,
    accent: Color = AccentOrange,
    modifier: Modifier = Modifier,
) {
    val blocks = remember(text) { parseMarkdown(text) }
    MdBlocks(blocks, color, size, accent, modifier)
}

/**
 * Markdown for text that is still arriving. Same blocks as [MarkdownText],
 * but only the growing tail is parsed; the finished prefix is reused.
 */
@Composable
fun StreamingMarkdownText(
    text: String,
    color: Color = TextPrimary,
    size: Int = 14,
    accent: Color = AccentOrange,
    modifier: Modifier = Modifier,
) {
    val stream = remember { MarkdownStream() }
    val blocks = remember(text) { stream.update(text) }
    MdBlocks(blocks, color, size, accent, modifier)
}

@Composable
private fun MdBlocks(
    blocks: List<MdBlock>,
    color: Color,
    size: Int,
    accent: Color,
    modifier: Modifier = Modifier,
) {
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        blocks.forEach { block ->
            when (block) {
                is MdBlock.Heading -> {
                    val px = when (block.level) {
                        1 -> size + 5
                        2 -> size + 3
                        else -> size + 1
                    }
                    MdText(
                        block.text,
                        color,
                        px,
                        FontWeight.Bold,
                        accent = accent,
                    )
                }
                is MdBlock.Para -> MdText(block.text, color, size, FontWeight.Normal, accent = accent)
                is MdBlock.Quote -> Row {
                    Box(
                        Modifier
                            .width(3.dp)
                            .padding(vertical = 2.dp)
                            .background(Line)
                    )
                    Spacer(Modifier.width(8.dp))
                    Box(Modifier.weight(1f)) {
                        MdText(block.text, TextMuted, size, FontWeight.Normal, accent = accent, italic = true)
                    }
                }
                is MdBlock.Bullet -> MdListItem("•", block.indent, block.text, color, size, accent)
                is MdBlock.Numbered -> MdListItem("${block.number}.", block.indent, block.text, color, size, accent)
                is MdBlock.Table -> MdTable(block, color, size, accent)
                is MdBlock.Math -> MathBlock(block.tex, color, size)
                is MdBlock.Code -> Column(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .background(CodeBg)
                        .border(1.dp, Line, RoundedCornerShape(10.dp))
                        .horizontalScroll(rememberScrollState())
                        .padding(10.dp)
                ) {
                    MdText(
                        block.text,
                        TextMuted,
                        size - 2,
                        FontWeight.Normal,
                        family = FontFamily.Monospace,
                        wrap = false,
                        markdown = false,
                    )
                }
                MdBlock.Rule -> Box(
                    Modifier
                        .fillMaxWidth()
                        .padding(vertical = 2.dp)
                        .background(Line)
                        .padding(top = 1.dp)
                )
            }
        }
    }
}

/**
 * A GFM table. On a phone a wide table is unreadable when squeezed, so the
 * grid keeps a per-column width derived from its longest cell and scrolls
 * sideways — the same choice GitHub makes for wide tables.
 */
@Composable
private fun MdTable(t: MdBlock.Table, color: Color, size: Int, accent: Color) {
    val cellSize = (size - 1).coerceAtLeast(11)
    val widths = remember(t, cellSize) {
        t.header.indices.map { c ->
            val chars = (listOf(t.header[c]) + t.rows.map { it.getOrElse(c) { "" } })
                .maxOf { plainLength(it) }
                .coerceIn(6, 40)
            (chars * cellSize * 0.62f + 18f).dp
        }
    }
    Column(
        Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .clip(RoundedCornerShape(10.dp))
            .border(1.dp, Line, RoundedCornerShape(10.dp))
    ) {
        Row(Modifier.background(tinted(accent))) {
            t.header.forEachIndexed { c, cell ->
                MdCell(cell, t.aligns[c], widths[c], cellSize, TextPrimary, FontWeight.Bold, accent)
            }
        }
        t.rows.forEachIndexed { r, row ->
            if (r > 0) Box(Modifier.fillMaxWidth().height(1.dp).background(Line))
            Row {
                row.forEachIndexed { c, cell ->
                    MdCell(cell, t.aligns[c], widths[c], cellSize, color, FontWeight.Normal, accent)
                }
            }
        }
    }
}

@Composable
private fun MdCell(
    text: String,
    align: TableAlign,
    width: androidx.compose.ui.unit.Dp,
    size: Int,
    color: Color,
    weight: FontWeight,
    accent: Color,
) {
    Box(
        Modifier.width(width).padding(horizontal = 8.dp, vertical = 6.dp),
        contentAlignment = when (align) {
            TableAlign.LEFT -> Alignment.CenterStart
            TableAlign.CENTER -> Alignment.Center
            TableAlign.RIGHT -> Alignment.CenterEnd
        }
    ) {
        MdText(
            text,
            color,
            size,
            weight,
            accent = accent,
            align = when (align) {
                TableAlign.LEFT -> TextAlign.Start
                TableAlign.CENTER -> TextAlign.Center
                TableAlign.RIGHT -> TextAlign.End
            },
        )
    }
}

/** Visible length of a cell, ignoring the markers the renderer consumes. */
private fun plainLength(cell: String): Int =
    cell.replace(Regex("\\*\\*|__|`|\\[|\\]\\([^)]*\\)"), "").trim().length

@Composable
private fun MdListItem(
    marker: String,
    indent: Int,
    text: String,
    color: Color,
    size: Int,
    accent: Color,
) {
    Row(Modifier.padding(start = (indent * 14).dp), verticalAlignment = Alignment.Top) {
        MdText(marker, TextMuted, size, FontWeight.Bold, wrap = false, markdown = false)
        Spacer(Modifier.width(6.dp))
        Box(Modifier.weight(1f)) {
            MdText(text, color, size, FontWeight.Normal, accent = accent)
        }
    }
}

@Composable
internal fun MdText(
    text: String,
    color: Color,
    size: Int,
    weight: FontWeight,
    accent: Color = AccentOrange,
    family: FontFamily = FontFamily.SansSerif,
    italic: Boolean = false,
    wrap: Boolean = true,
    align: TextAlign = TextAlign.Start,
    markdown: Boolean = true,
) {
    val style = TextStyle(
        color = color,
        fontSize = size.sp,
        lineHeight = (size * 1.45).sp,
        fontWeight = weight,
        fontFamily = family,
        fontStyle = if (italic) FontStyle.Italic else FontStyle.Normal,
        textAlign = align,
    )
    val segments = remember(text, markdown) {
        if (markdown) splitInlineMath(text) else listOf(InlineSegment.Text(text))
    }
    if (segments.none { it is InlineSegment.Math }) {
        val annotated = remember(text, accent, markdown) {
            if (markdown) inlineMarkdown(text, accent) else AnnotatedString(text)
        }
        BasicText(
            text = annotated,
            modifier = if (wrap) Modifier.fillMaxWidth() else Modifier,
            style = style,
        )
        return
    }
    // Math rides inline as a placeholder: its size comes from the same layout
    // the display blocks use, so a fraction is taller than the line, not
    // squashed into it.
    val builder = AnnotatedString.Builder()
    val contents = mutableMapOf<String, InlineTextContent>()
    val density = LocalDensity.current
    segments.forEachIndexed { index, segment ->
        when (segment) {
            is InlineSegment.Text -> builder.append(inlineMarkdown(segment.text, accent))
            is InlineSegment.Math -> {
                val math = rememberInlineMath(segment.tex, size, color)
                if (math == null) {
                    builder.append(segment.tex)
                } else {
                    val id = "m$index"
                    builder.appendInlineContent(id, plainTex(segment.tex))
                    contents[id] = InlineTextContent(
                        Placeholder(
                            width = with(density) { math.widthPx.toSp() },
                            height = with(density) { math.heightPx.toSp() },
                            placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                        )
                    ) { InlineMathCanvas(math, color) }
                }
            }
        }
    }
    BasicText(
        text = builder.toAnnotatedString(),
        modifier = if (wrap) Modifier.fillMaxWidth() else Modifier,
        style = style,
        inlineContent = contents,
    )
}
