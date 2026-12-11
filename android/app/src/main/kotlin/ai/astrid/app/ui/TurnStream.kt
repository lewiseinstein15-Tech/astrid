package ai.astrid.app.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import uniffi.astrid_ffi.Bridge

/**
 * The live turn, read off the core's in-memory ring every ~60 ms.
 *
 * The shape is what a working agent looks like: a PLAN (a todo list that
 * ticks as each step finishes), NARRATION lines (what it is doing, in the
 * chat, not in the plan), TOOL CARDS, the live THINKING block, then the
 * ANSWER streaming in. When the turn ends the same trace collapses into the
 * assistant message it produced, so it scrolls away with the conversation
 * instead of sitting on top of it forever.
 */

/** One plan step. [label] is what will be done, [state] where it stands. */
data class Todo(val label: String, val state: TodoState)

enum class TodoState { PENDING, WORKING, DONE, FAILED }

/** A tool receipt as the trace shows it (immutable, so Compose sees changes). */
data class ToolCard(
    val tool: String,
    val command: String,
    val output: String = "",
    val error: String? = null,
    val done: Boolean = false,
)

class TurnStreamState {
    var goal: String by mutableStateOf("")
    var todos: List<Todo> by mutableStateOf(emptyList())
    var reasoning: String by mutableStateOf("")
    var thinkingLive: Boolean by mutableStateOf(false)
    var thoughtSeconds: Int by mutableIntStateOf(0)
    var narration: List<String> by mutableStateOf(emptyList())
    var toolCards: List<ToolCard> by mutableStateOf(emptyList())
    var answer: String by mutableStateOf("")
    var awaitingApproval: Boolean by mutableStateOf(false)
    var turnDone: Boolean by mutableStateOf(false)
    var servingRung: String? by mutableStateOf<String?>(null)
    var startedAtMs: Long = 0L

    fun reset() {
        goal = ""
        todos = emptyList()
        reasoning = ""
        thinkingLive = false
        thoughtSeconds = 0
        narration = emptyList()
        toolCards = emptyList()
        answer = ""
        awaitingApproval = false
        turnDone = false
        servingRung = null
        startedAtMs = System.currentTimeMillis()
    }

    /** Freeze the turn so it can live on inside the message it produced. */
    fun snapshot(): TurnTrace = TurnTrace(
        goal = goal,
        todos = todos,
        narration = narration,
        toolCards = toolCards,
        reasoning = reasoning,
        thoughtSeconds = thoughtSeconds,
        seconds = ((System.currentTimeMillis() - startedAtMs) / 1000).toInt(),
        servingRung = servingRung,
        answer = answer,
    )
}

/** A finished turn, attached to its assistant message. */
data class TurnTrace(
    val goal: String,
    val todos: List<Todo>,
    val narration: List<String>,
    val toolCards: List<ToolCard>,
    val reasoning: String,
    val thoughtSeconds: Int,
    val seconds: Int,
    val servingRung: String?,
    val answer: String,
)

/**
 * The ring's current head: a NEW turn starts here instead of at 0, so a
 * rebuilt screen (activity recreation, a long session) never replays the
 * previous turns' deltas, receipts or `turn_completed` into the new bubble.
 * An empty ring reports the sentinel back; then 0 is the true head.
 */
fun streamHead(bridge: Bridge): Long {
    val probe = Long.MAX_VALUE
    val next = runCatching { JSONObject(bridge.pollStream(probe.toULong())).optLong("next", probe) }
        .getOrDefault(probe)
    return if (next == probe) 0L else next
}

/** The blocking FFI read (call on Dispatchers.IO). Null when the core is gone. */
fun readTurnStream(bridge: Bridge, seq: Long): String? =
    runCatching { bridge.pollStream(seq.toULong()) }.getOrNull()

/**
 * Fold an envelope into [state] on the CALLER's dispatcher. Compose state
 * must be written on the main thread: folding on a worker applied the
 * recomposition there (CalledFromWrongThreadException).
 */
fun foldTurnStream(envelope: String, state: TurnStreamState, seq: Long): Long =
    runCatching { foldStreamEnvelope(envelope, state, seq) }.getOrDefault(seq)

/** Read + fold in one call, for callers already on the right thread. */
fun pollTurnStream(bridge: Bridge, state: TurnStreamState, seq: Long): Long {
    val envelope = readTurnStream(bridge, seq) ?: return seq
    return foldTurnStream(envelope, state, seq)
}

/**
 * JSON fold, split out of the poller so tests can feed envelopes directly.
 *
 * The cursor is monotonic ACROSS turns on purpose: rewinding it to 0 would
 * replay the previous turn's `answer.delta` events into this turn's bubble —
 * the "new request shows the old answer" bug.
 */
fun foldStreamEnvelope(envelope: String, state: TurnStreamState, seq: Long): Long {
    val root = JSONObject(envelope)
    val events = root.optJSONArray("events") ?: return seq
    val cursor = root.optLong("next", seq)
    // One envelope can carry dozens of deltas. Appending to the state per
    // delta is O(n^2) in the answer length and wakes the UI once per token;
    // collecting them here makes it one append and one recomposition.
    val reasoning = StringBuilder()
    val answer = StringBuilder()
    for (i in 0 until events.length()) {
        val ev = JSONObject(events.getString(i))
        when (ev.optString("type")) {
            "reasoning.delta" -> {
                reasoning.append(ev.optString("text"))
                state.thinkingLive = true
            }
            "answer.delta" -> {
                answer.append(ev.optString("text"))
                state.thinkingLive = false
                // The answer is the last plan step: it starts when text starts.
                if (state.todos.none { it.label == ANSWER_STEP }) {
                    state.todos = state.todos + Todo(ANSWER_STEP, TodoState.WORKING)
                }
            }
            "narration_line" -> {
                val text = ev.optString("text")
                state.narration = state.narration + text
                // The protocol pick is narrated once per turn; surface it so
                // the user can SEE which tool protocol served (their ask).
                val serving = Regex("provider (\\S+) serving \\((\\w+) tool protocol\\)").find(text)
                if (serving != null) {
                    state.servingRung = "${serving.groupValues[1]} (${serving.groupValues[2]})"
                }
            }
            "tool_started" -> {
                val receipt = ev.optJSONObject("receipt")
                val tool = receipt?.optString("tool") ?: "?"
                val args = receipt?.optString("args_json") ?: "{}"
                state.toolCards = state.toolCards + ToolCard(tool, extractCommand(args))
                state.todos = state.todos + Todo(todoLabel(tool, args), TodoState.WORKING)
            }
            "tool_completed" -> {
                state.toolCards = closeCard(state.toolCards) {
                    it.copy(output = ev.optString("result_preview"), done = true)
                }
                state.todos = closeTodo(state.todos, TodoState.DONE)
            }
            "tool_failed" -> {
                state.toolCards = closeCard(state.toolCards) {
                    it.copy(error = ev.optString("error"), done = true)
                }
                state.todos = closeTodo(state.todos, TodoState.FAILED)
            }
            "tool_refused" -> {
                state.toolCards = closeCard(state.toolCards) {
                    it.copy(error = "refused: ${ev.optString("reason")}", done = true)
                }
                state.todos = closeTodo(state.todos, TodoState.FAILED)
            }
            "approval_requested" -> state.awaitingApproval = true
            "approval_resolved" -> state.awaitingApproval = false
            "turn_completed" -> {
                state.turnDone = true
                state.thinkingLive = false
                state.todos = state.todos.map {
                    if (it.state == TodoState.WORKING) it.copy(state = TodoState.DONE) else it
                }
            }
        }
    }
    if (reasoning.isNotEmpty()) state.reasoning = state.reasoning + reasoning
    if (answer.isNotEmpty()) state.answer = state.answer + answer
    return cursor
}

const val ANSWER_STEP = "Write the answer"

/** Close the newest open card. */
private fun closeCard(cards: List<ToolCard>, edit: (ToolCard) -> ToolCard): List<ToolCard> {
    val index = cards.indexOfLast { !it.done }
    if (index < 0) return cards
    return cards.toMutableList().also { it[index] = edit(it[index]) }
}

/** Close the newest working todo (the one this receipt belongs to). */
private fun closeTodo(todos: List<Todo>, state: TodoState): List<Todo> {
    val index = todos.indexOfLast { it.state == TodoState.WORKING && it.label != ANSWER_STEP }
    if (index < 0) return todos
    return todos.toMutableList().also { it[index] = it[index].copy(state = state) }
}

/** The command a tool card shows: "command" from the receipt's redacted args. */
fun extractCommand(argsJson: String): String = runCatching {
    val v = JSONObject(argsJson)
    v.optString("command").ifEmpty { argsJson.take(120) }
}.getOrDefault(argsJson.take(120))

/** A short, human plan step for a tool call — the query, not the JSON. */
fun todoLabel(tool: String, argsJson: String): String = runCatching {
    val v = JSONObject(argsJson)
    val detail = v.optString("query")
        .ifEmpty { v.optString("path") }
        .ifEmpty { v.optString("command") }
        .ifEmpty { v.optString("name") }
    if (detail.isEmpty()) tool else "$tool · ${detail.take(48)}"
}.getOrDefault(tool)

/** The status line: what is happening RIGHT NOW, never a silent wait. */
fun statusText(state: TurnStreamState, elapsedSeconds: Int): String? {
    if (state.turnDone) return null
    if (state.awaitingApproval) return "Waiting for your approval"
    val rung = state.servingRung?.let { " · $it" } ?: ""
    return "working · $elapsedSeconds s$rung"
}

/**
 * The live turn: PLAN (ticking), narration, tools, thinking, answer.
 *
 * Every section reads its own slice of [state] inside its own composable, and
 * this bubble only reads the booleans that decide whether a section exists.
 * A token landing in the answer therefore recomposes the answer, not the plan,
 * the narration and the tool cards above it — with a 60 ms cadence that is the
 * difference between one dirty node and the whole bubble.
 */
@Composable
fun LiveTurnBubble(state: TurnStreamState) {
    val hasPlan by remember(state) { derivedStateOf { state.todos.isNotEmpty() } }
    val hasNarration by remember(state) { derivedStateOf { state.narration.isNotEmpty() } }
    val hasTools by remember(state) { derivedStateOf { state.toolCards.isNotEmpty() } }
    val hasAnswer by remember(state) { derivedStateOf { state.answer.isNotEmpty() } }
    Column(
        Modifier
            .fillMaxWidth()
            .testTag("chat/live-turn")
            .background(Surface, RoundedCornerShape(18.dp))
            .border(1.dp, Line, RoundedCornerShape(18.dp))
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        if (hasPlan) PlanSection(state)
        if (hasNarration) NarrationSection(state)
        if (hasTools) ToolSection(state)
        ThinkingBlock(state)
        if (hasAnswer) AnswerSection(state)
    }
}

@Composable
private fun PlanSection(state: TurnStreamState) {
    TurnPlan(
        goal = state.goal,
        todos = state.todos,
        live = !state.turnDone,
        seconds = state.thoughtSeconds,
    )
}

@Composable
private fun NarrationSection(state: TurnStreamState) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        state.narration.forEach { line ->
            // Each line fades in as it lands; a line that is already on screen
            // keeps its own instance, so the older ones never re-animate.
            val fresh = remember { MutableTransitionState(false).apply { targetState = true } }
            AnimatedVisibility(
                visibleState = fresh,
                enter = fadeIn(tween(180)) + expandVertically(tween(180)),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Dot(AccentOrange)
                    Spacer(Modifier.width(6.dp))
                    KitText(line, TextMuted, 12, FontWeight.Medium)
                }
            }
        }
    }
}

@Composable
private fun ToolSection(state: TurnStreamState) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        state.toolCards.forEach { card -> ToolCardRow(card) }
    }
}

@Composable
private fun AnswerSection(state: TurnStreamState) {
    StreamingMarkdownText(state.answer, size = 15)
}

/**
 * PLAN — the todo list for this task: a goal line, a progress bar, and one
 * row per step that ticks as the step finishes. Live while the turn runs;
 * the finished copy collapses into the message (see [TurnTraceCard]).
 */
@Composable
fun TurnPlan(
    goal: String,
    todos: List<Todo>,
    live: Boolean,
    seconds: Int,
) {
    val done = todos.count { it.state == TodoState.DONE }
    val working = todos.count { it.state == TodoState.WORKING }
    Column(
        Modifier
            .fillMaxWidth()
            .testTag("chat/plan")
            .clip(RoundedCornerShape(12.dp))
            .background(tinted(AccentOrange).copy(alpha = 0.05f))
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            KitText("Plan", AccentOrange, 13, FontWeight.Bold)
            Spacer(Modifier.weight(1f))
            if (live) {
                Chip("Live", AccentGreen)
                Spacer(Modifier.width(8.dp))
            }
            KitText("$done of ${todos.size} done", TextMuted, 11, FontWeight.Medium)
        }
        if (goal.isNotEmpty()) {
            KitText(goal, TextMuted, 11, FontWeight.Medium)
        }
        Box(
            Modifier
                .fillMaxWidth()
                .height(4.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(Line)
        ) {
            val fraction = if (todos.isEmpty()) 0f else done.toFloat() / todos.size
            Box(
                Modifier
                    .fillMaxWidth(fraction)
                    .height(4.dp)
                    .clip(RoundedCornerShape(2.dp))
                    .background(if (working > 0) AccentOrange else AccentGreen)
            )
        }
        todos.forEachIndexed { index, todo ->
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                PlanStepMarker(
                    when (todo.state) {
                        TodoState.DONE -> PlanStepState.DONE
                        TodoState.FAILED -> PlanStepState.FAILED
                        TodoState.WORKING -> PlanStepState.WORKING
                        TodoState.PENDING -> PlanStepState.PENDING
                    }
                )
                KitText(
                    todo.label,
                    if (todo.state == TodoState.WORKING) TextPrimary else TextMuted,
                    12,
                    if (todo.state == TodoState.WORKING) FontWeight.SemiBold else FontWeight.Normal,
                    modifier = Modifier.weight(1f)
                )
                if (todo.state == TodoState.WORKING && live && index == todos.lastIndex) {
                    KitText("$seconds s", TextMuted, 10, FontWeight.Medium)
                }
            }
        }
    }
}

/** The finished trace, collapsed under the assistant message it produced. */
@Composable
fun TurnTraceCard(trace: TurnTrace) {
    var open by remember { mutableStateOf(false) }
    val done = trace.todos.count { it.state == TodoState.DONE }
    Column(
        Modifier
            .fillMaxWidth()
            .testTag("chat/trace")
            .clip(RoundedCornerShape(12.dp))
            .background(Surface)
            .border(1.dp, Line, RoundedCornerShape(12.dp))
            .clickable { open = !open }
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Dot(if (trace.todos.any { it.state == TodoState.FAILED }) Danger else AccentGreen)
            Spacer(Modifier.width(6.dp))
            KitText("Plan", TextMuted, 12, FontWeight.Bold)
            Spacer(Modifier.weight(1f))
            KitText("$done of ${trace.todos.size} · ${trace.seconds}s", TextMuted, 11, FontWeight.Medium)
            Spacer(Modifier.width(4.dp))
            Box(Modifier.rotate(if (open) 180f else 0f)) { IconChevronDown(TextMuted) }
        }
        if (open) {
            if (trace.goal.isNotEmpty()) KitText(trace.goal, TextMuted, 11, FontWeight.Medium)
            trace.todos.forEach { todo ->
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    PlanStepMarker(
                        when (todo.state) {
                            TodoState.DONE -> PlanStepState.DONE
                            TodoState.FAILED -> PlanStepState.FAILED
                            TodoState.WORKING -> PlanStepState.WORKING
                            TodoState.PENDING -> PlanStepState.PENDING
                        }
                    )
                    KitText(todo.label, TextMuted, 12, FontWeight.Normal, modifier = Modifier.weight(1f))
                }
            }
            if (trace.narration.isNotEmpty()) {
                Spacer(Modifier.height(2.dp))
                trace.narration.forEach { line ->
                    KitText("· $line", TextMuted, 11, FontWeight.Normal)
                }
            }
            trace.toolCards.forEach { card -> ToolCardRow(card) }
            if (trace.reasoning.isNotEmpty()) {
                Column(
                    Modifier
                        .fillMaxWidth()
                        .height(110.dp)
                        .verticalScroll(rememberScrollState())
                ) {
                    KitText(trace.reasoning, TextMuted, 11, FontWeight.Normal)
                }
            }
        }
    }
}

/** THINKING: "Thinking... N s" live; collapses to "Thought for N s". */
@Composable
private fun ThinkingBlock(state: TurnStreamState) {
    var open by remember { mutableStateOf(true) }
    val live = state.thinkingLive && state.reasoning.isNotEmpty()
    val header = when {
        live -> "Thinking... ${state.thoughtSeconds} s"
        state.reasoning.isNotEmpty() -> "Thought for ${state.thoughtSeconds} s"
        else -> "Thinking…"
    }
    Column(
        Modifier
            .fillMaxWidth()
            .testTag("chat/thinking-block")
            .clip(RoundedCornerShape(12.dp))
            .background(tinted(AccentOrange).copy(alpha = 0.06f))
            .clickable { open = !open }
            .padding(horizontal = 10.dp, vertical = 8.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Dot(AccentOrange)
            Spacer(Modifier.width(6.dp))
            KitText(header, AccentOrange, 13, FontWeight.SemiBold)
        }
        if (open && state.reasoning.isNotEmpty()) {
            Spacer(Modifier.height(6.dp))
            val scroll = rememberScrollState()
            // The newest thought is the one that matters; a fixed 110 dp window
            // that never follows leaves the user reading the oldest line.
            LaunchedEffect(state.reasoning) {
                scroll.animateScrollTo(scroll.maxValue)
            }
            // Grow with the thought up to a ceiling: a fixed 110 dp box left a
            // brown hole under three short lines.
            Column(
                Modifier
                    .fillMaxWidth()
                    .heightIn(max = 132.dp)
                    .verticalScroll(scroll)
            ) {
                KitText(state.reasoning, TextMuted, 12, FontWeight.Normal)
            }
        }
    }
}

/** TOOL CARD: TOOL / COMMAND / STDOUT / STDERR — the Live trace look. */
@Composable
private fun ToolCardRow(card: ToolCard) {
    Column(
        Modifier
            .fillMaxWidth()
            .testTag("chat/tool-card")
            .clip(RoundedCornerShape(12.dp))
            .background(Bg)
            .border(1.dp, Line, RoundedCornerShape(12.dp))
            .padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp)
    ) {
        KitText((if (card.done) "✓ " else "▸ ") + card.tool, TextMuted, 12, FontWeight.SemiBold)
        KitText("COMMAND  ${card.command}", TextPrimary, 12, FontWeight.Normal)
        if (card.output.isNotEmpty()) {
            KitText("STDOUT  ${card.output.take(600)}", TextMuted, 12, FontWeight.Normal)
        }
        card.error?.let {
            KitText("STDERR  ${it.take(400)}", AccentOrange, 12, FontWeight.Normal)
        }
    }
}
