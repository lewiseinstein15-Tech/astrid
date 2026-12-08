package ai.astrid.app.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.astrid_ffi.ChatMessageRecord

/**
 * The plan is a todo list, not a log: each tool call becomes one step, the
 * step ticks when its receipt closes, the answer is the last step, and the
 * finished turn can be frozen into a trace that rides along with the message
 * it produced.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w412dp-h915dp")
class PlanTraceTest {

    private fun envelope(vararg events: String, next: Long = 1) =
        """{"events":[${events.joinToString(",")}],"next":$next}"""

    private fun started(tool: String, args: String) =
        """{"type":"tool_started","receipt":{"tool":"$tool","args_json":${org.json.JSONObject.quote(args)}}}"""

    @Test
    fun eachToolCallBecomesOneTodoThatTicksOnCompletion() {
        val state = TurnStreamState()
        state.reset()
        foldStreamEnvelope(envelope(started("web_search", """{"query":"battery life"}""")), state, 0)
        assertEquals(1, state.todos.size)
        assertEquals(TodoState.WORKING, state.todos[0].state)
        assertTrue("the query is the label, not the JSON", state.todos[0].label.contains("battery life"))

        foldStreamEnvelope(envelope("""{"type":"tool_completed","result_preview":"8 results"}"""), state, 1)
        assertEquals(TodoState.DONE, state.todos[0].state)
        assertEquals("8 results", state.toolCards[0].output)
    }

    @Test
    fun aRefusedToolFailsItsStepAndSaysWhy() {
        val state = TurnStreamState()
        state.reset()
        foldStreamEnvelope(envelope(started("shell", """{"command":"rm -rf /"}""")), state, 0)
        foldStreamEnvelope(envelope("""{"type":"tool_refused","reason":"denied by rule"}"""), state, 1)
        assertEquals(TodoState.FAILED, state.todos[0].state)
        assertTrue(state.toolCards[0].error!!.contains("denied by rule"))
    }

    @Test
    fun theAnswerIsTheLastStepAndTheTurnClosesEveryStep() {
        val state = TurnStreamState()
        state.reset()
        foldStreamEnvelope(
            envelope(
                started("web_search", """{"query":"q"}"""),
                """{"type":"answer.delta","text":"Here"}""",
                """{"type":"turn_completed"}""",
            ),
            state,
            0,
        )
        assertEquals(listOf(ANSWER_STEP), state.todos.drop(1).map { it.label })
        assertTrue("every step is closed", state.todos.all { it.state == TodoState.DONE })
        assertTrue(state.turnDone)
    }

    @Test
    fun resetClearsThePreviousTurnSoItsAnswerCannotLeak() {
        val state = TurnStreamState()
        state.reset()
        foldStreamEnvelope(envelope("""{"type":"answer.delta","text":"old answer"}"""), state, 0)
        assertEquals("old answer", state.answer)

        state.reset()
        assertEquals("", state.answer)
        assertTrue(state.todos.isEmpty())
        assertTrue(state.narration.isEmpty())
        assertTrue(state.toolCards.isEmpty())
        assertFalse(state.turnDone)
    }

    @Test
    fun theSnapshotCarriesEverythingTheMessageNeeds() {
        val state = TurnStreamState()
        state.reset()
        state.goal = "find small models"
        foldStreamEnvelope(
            envelope(
                started("web_search", """{"query":"small models"}"""),
                """{"type":"narration_line","text":"step 1/2"}""",
                """{"type":"answer.delta","text":"done"}""",
                """{"type":"turn_completed"}""",
            ),
            state,
            0,
        )
        val trace = state.snapshot()
        assertEquals("find small models", trace.goal)
        assertEquals(2, trace.todos.size)
        assertEquals(listOf("step 1/2"), trace.narration)
        assertEquals("done", trace.answer)
        assertEquals(2, trace.todos.count { it.state == TodoState.DONE })
    }

    @Test
    fun aTraceRidesOnlyTheMessageThisTurnProduced() {
        val old = message(id = 1, role = "assistant")
        val fresh = message(id = 2, role = "assistant")
        assertEquals(2L, traceTargetId(setOf(1L), listOf(old, fresh)))
        // A turn that stored no reply of its own leaves older plans alone.
        assertNull(traceTargetId(setOf(1L), listOf(old)))
    }

    @Test
    fun aUserRowNeverTakesTheTrace() {
        val assistant = message(id = 1, role = "assistant")
        val user = message(id = 2, role = "user")
        assertEquals(1L, traceTargetId(emptySet(), listOf(assistant, user)))
    }

    @Test
    fun theOptimisticRowGoesAwayOnceTheStoreHasIt() {
        val typed = message(id = -7, role = "user")
        // A failed send leaves no stored user row: the words stay on screen.
        assertEquals(typed, reconcilePending(typed, listOf(message(1, "assistant"))))
        // Once the store holds the row, the optimistic copy goes.
        assertNull(reconcilePending(typed, listOf(typed.copy(id = 9))))
        assertNull(reconcilePending(null, listOf(message(9, "user"))))
    }

    private fun message(id: Long, role: String) = ChatMessageRecord(
        id = id,
        sessionId = 1L,
        role = role,
        text = "",
        provider = "",
        createdAt = 0uL,
        files = emptyList(),
    )
}
