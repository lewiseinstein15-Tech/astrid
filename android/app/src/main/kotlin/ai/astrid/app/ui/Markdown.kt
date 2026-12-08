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
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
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
                        inlineMarkdown(block.text, accent),
                        color,
                        px,
                        FontWeight.Bold,
                    )
                }
                is MdBlock.Para -> MdText(inlineMarkdown(block.text, accent), color, size, FontWeight.Normal)
                is MdBlock.Quote -> Row {
                    Box(
                        Modifier
                            .width(3.dp)
                            .padding(vertical = 2.dp)
                            .background(Line)
                    )
                    Spacer(Modifier.width(8.dp))
                    Box(Modifier.weight(1f)) {
                        MdText(inlineMarkdown(block.text, accent), TextMuted, size, FontWeight.Normal, italic = true)
                    }
                }
                is MdBlock.Bullet -> MdListItem("•", block.indent, block.text, color, size, accent)
                is MdBlock.Numbered -> MdListItem("${block.number}.", block.indent, block.text, color, size, accent)
                is MdBlock.Table -> MdTable(block, color, size, accent)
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
                        AnnotatedString(block.text),
                        TextMuted,
                        size - 2,
                        FontWeight.Normal,
                        family = FontFamily.Monospace,
                        wrap = false,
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
            inlineMarkdown(text, accent),
            color,
            size,
            weight,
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
        MdText(AnnotatedString(marker), TextMuted, size, FontWeight.Bold, wrap = false)
        Spacer(Modifier.width(6.dp))
        Box(Modifier.weight(1f)) {
            MdText(inlineMarkdown(text, accent), color, size, FontWeight.Normal)
        }
    }
}

@Composable
private fun MdText(
    text: AnnotatedString,
    color: Color,
    size: Int,
    weight: FontWeight,
    family: FontFamily = FontFamily.SansSerif,
    italic: Boolean = false,
    wrap: Boolean = true,
    align: TextAlign = TextAlign.Start,
) {
    BasicText(
        text = text,
        modifier = if (wrap) Modifier.fillMaxWidth() else Modifier,
        style = TextStyle(
            color = color,
            fontSize = size.sp,
            lineHeight = (size * 1.45).sp,
            fontWeight = weight,
            fontFamily = family,
            fontStyle = if (italic) FontStyle.Italic else FontStyle.Normal,
            textAlign = align,
        ),
    )
}
