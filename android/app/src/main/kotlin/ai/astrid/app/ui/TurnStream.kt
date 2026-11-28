package ai.astrid.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import uniffi.astrid_ffi.Bridge

/**
 * 0.1.6.2 STEP 4: the live turn stream, read off the main thread.
 *
 * The Rust core emits reasoning/answer deltas, narration lines, tool
 * receipts, approval waits and rung failures into an IN-MEMORY ring (never
 * per-token SQLite); [pollTurnStream] drains it every ~60 ms on the IO
 * dispatcher and folds events into this state. [ChatScreen] renders ONE
 * growing agent message — THINKING block (live, collapses to "Thought for
 * N s"), narration lines, TOOL CARDS, then the streamed answer — plus a
 * status line (what is happening right now: step, rung, seconds, approval
 * wait). Look and animation style follow the existing screens; nothing here
 * is a redesign.
 */
class ToolCardState {
    var tool: String = ""
    var command: String = ""
    var output: String = ""
    var error: String? = null
    var done: Boolean = false
}

class TurnStreamState {
    var reasoning: String by mutableStateOf("")
    var thinkingLive: Boolean by mutableStateOf(false)
    var thoughtSeconds: Int by mutableIntStateOf(0)
    var narration: List<String> by mutableStateOf(emptyList())
    var toolCards: List<ToolCardState> by mutableStateOf(emptyList())
    var answer: String by mutableStateOf("")
    var statusLine: String? by mutableStateOf<String?>(null)
    var awaitingApproval: Boolean by mutableStateOf(false)
    var turnDone: Boolean by mutableStateOf(false)
    var servingRung: String? by mutableStateOf<String?>(null)

    fun reset() {
        reasoning = ""
        thinkingLive = false
        thoughtSeconds = 0
        narration = emptyList()
        toolCards = emptyList()
        answer = ""
        statusLine = null
        awaitingApproval = false
        turnDone = false
        servingRung = null
    }
}

/** One poll: drain the ring after [seq], fold events into [state]. Returns the new cursor. */
fun pollTurnStream(bridge: Bridge, state: TurnStreamState, seq: Long): Long {
    val envelope = runCatching { bridge.pollStream(seq.toULong()) }.getOrNull() ?: return seq
    return runCatching { foldStreamEnvelope(envelope, state, seq) }.getOrDefault(seq)
}

/** JSON fold, split out of the poller so tests can feed envelopes directly. */
fun foldStreamEnvelope(envelope: String, state: TurnStreamState, seq: Long): Long {
    val root = JSONObject(envelope)
    val events = root.optJSONArray("events") ?: return seq
    val cursor = root.optLong("next", seq)
    for (i in 0 until events.length()) {
        val ev = JSONObject(events.getString(i))
        when (ev.optString("type")) {
            "reasoning.delta" -> {
                state.reasoning += ev.optString("text")
                state.thinkingLive = true
            }
            "answer.delta" -> {
                state.answer += ev.optString("text")
                state.thinkingLive = false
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
                val card = ToolCardState()
                card.tool = receipt?.optString("tool") ?: "?"
                card.command = extractCommand(receipt?.optString("args_json") ?: "{}")
                state.toolCards = state.toolCards + card
            }
            "tool_completed" -> {
                markLastCard(state) { card ->
                    card.output = ev.optString("result_preview")
                    card.done = true
                }
            }
            "tool_failed" -> {
                markLastCard(state) { card ->
                    card.error = ev.optString("error")
                    card.done = true
                }
            }
            "tool_refused" -> {
                markLastCard(state) { card ->
                    card.error = "refused: ${ev.optString("reason")}"
                    card.done = true
                }
            }
            "approval_requested" -> {
                state.awaitingApproval = true
                state.statusLine = "Waiting for your approval"
            }
            "approval_resolved" -> {
                state.awaitingApproval = false
                state.statusLine = "running…"
            }
            "turn_completed" -> {
                state.turnDone = true
                state.statusLine = null
                state.thinkingLive = false
            }
        }
    }
    return cursor
}

private fun markLastCard(state: TurnStreamState, edit: (ToolCardState) -> Unit) {
    val last = state.toolCards.lastOrNull() ?: return
    edit(last)
    state.toolCards = state.toolCards.toList() // new list → recompose
}

/** The command a tool card shows: "command" from the receipt's redacted args. */
fun extractCommand(argsJson: String): String = runCatching {
    val v = JSONObject(argsJson)
    v.optString("command").ifEmpty { argsJson.take(120) }
}.getOrDefault(argsJson.take(120))

/** The status line: what is happening RIGHT NOW, never a silent wait. */
fun statusText(state: TurnStreamState, elapsedSeconds: Int): String? {
    if (state.turnDone) return null
    if (state.awaitingApproval) return "Waiting for your approval"
    val rung = state.servingRung?.let { " · $it" } ?: ""
    return "working · $elapsedSeconds s$rung"
}

/** The growing agent message: THINKING, narration, TOOL CARDS, answer. */
@Composable
fun LiveTurnBubble(state: TurnStreamState) {
    Column(
        Modifier
            .fillMaxWidth()
            .testTag("chat/live-turn")
            .background(Surface, RoundedCornerShape(18.dp))
            .border(1.dp, Line, RoundedCornerShape(18.dp))
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        ThinkingBlock(state)
        state.narration.forEach { line ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Dot(AccentOrange)
                Spacer(Modifier.width(6.dp))
                KitText(line, TextMuted, 12, FontWeight.Medium)
            }
        }
        state.toolCards.forEach { card -> ToolCardRow(card) }
        if (state.answer.isNotEmpty()) {
            KitText(state.answer, TextPrimary, 15, FontWeight.Normal)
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
            Column(
                Modifier
                    .fillMaxWidth()
                    .height(110.dp)
                    .verticalScroll(rememberScrollState())
            ) {
                KitText(state.reasoning, TextMuted, 12, FontWeight.Normal)
            }
        }
    }
}

/** TOOL CARD: TOOL / COMMAND / STDOUT / STDERR — the Live trace look. */
@Composable
private fun ToolCardRow(card: ToolCardState) {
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
