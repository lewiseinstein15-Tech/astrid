package ai.astrid.app.ui

import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.assertIsDisplayed
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.astrid_ffi.Bridge

/**
 * 0.1.6.2 STEP 4 acceptance, on the REAL stack (Compose → bridge → Rust core
 * → ladder → reqwest → SSE), hermetically: every rung is a loopback
 * ServerSocket. The user's list:
 *  - a fake SSE server streams reasoning then answer chunks with delays →
 *    partial text is visible BEFORE the stream ends;
 *  - a fake model with native tool_calls → the tool card shows output;
 *  - a fake model WITHOUT tool support → the text protocol runs the command;
 *  - a fake model that never answers → the first-token timeout fires and the
 *    next rung serves;
 *  - an approval wait → the popup AND the status line.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w412dp-h915dp")
class TurnStreamTest {

    @get:Rule
    val compose = createAndroidComposeRule<MainActivity>()

    // ---- hermetic fake servers -------------------------------------------------

    /** SSE events with pacing; `hang` = headers only, never an event. */
    private class FakeSse(
        private val server: ServerSocket,
        private val eventsForStream: () -> List<String>,
        private val paceMs: Long,
        private val hang: Boolean,
    ) {
        val port: Int get() = server.localPort
        private val running = AtomicBoolean(true)

        fun start() {
            thread(isDaemon = true) {
                while (running.get() && !server.isClosed) {
                    val socket = try { server.accept() } catch (e: Exception) { return@thread }
                    thread(isDaemon = true) { serve(socket) }
                }
            }
        }

        private fun serve(socket: Socket) {
            socket.use { s ->
                val input = s.getInputStream()
                val head = ArrayList<Byte>()
                fun headEnds(): Boolean {
                    val n = head.size
                    return n >= 4 && head[n - 4] == 13.toByte() && head[n - 3] == 10.toByte() &&
                        head[n - 2] == 13.toByte() && head[n - 1] == 10.toByte()
                }
                while (!headEnds()) {
                    val b = input.read()
                    if (b < 0) return
                    head.add(b.toByte())
                }
                val out = s.getOutputStream()
                out.write(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n".toByteArray()
                )
                out.flush()
                if (hang) {
                    // The 0.1.6.2 first-token timeout exists for exactly this.
                    Thread.sleep(30_000)
                    return
                }
                for (ev in eventsForStream()) {
                    if (!running.get()) return
                    val body = "data: $ev\n\n"
                    out.write(body.toByteArray())
                    out.flush()
                    Thread.sleep(paceMs)
                }
            }
        }

        fun stop() {
            running.set(false)
            server.close()
        }
    }

    private fun sseDelta(json: String) =
        "{\"choices\":[{\"index\":0,\"delta\":$json,\"finish_reason\":null}]}"

    private fun sseContent(text: String) = sseDelta("{\"content\":\"$text\"}")

    private fun sseFinish(reason: String) =
        "{\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"$reason\"}]}"

    /** Streamed reasoning, then a paced answer: the STEP 4 a+b+d shape. */
    private fun reasoningThenAnswer(reason: String, answer: String): List<String> =
        reason.split(" ").map { sseContent(it) } +
            answer.split(" ").map { sseContent(it) } +
            sseFinish("stop")

    private fun nativeToolCallSse(command: String): List<String> = listOf(
        sseDelta("{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"shell_run\",\"arguments\":\"\"}}]}"),
        sseDelta("{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"command\\\":\\\"$command\\\"}\"}}]}"),
        sseFinish("tool_calls"),
    )

    private fun textProtocolSse(command: String): List<String> = listOf(
        sseContent("I will run it.\n```json\n{\"tool\": \"shell_run\", \"command\": \"$command\"}\n```"),
        sseFinish("stop"),
    )

    private fun startFake(events: List<String>, paceMs: Long = 90, hang: Boolean = false): FakeSse {
        val server = FakeSse(
            ServerSocket(0, 50, InetAddress.getByName("127.0.0.1")),
            { events }, paceMs, hang
        )
        server.start()
        return server
    }

    private fun tempDir(): java.io.File =
        java.io.File(System.getProperty("java.io.tmpdir"), "astrid-stream-${System.nanoTime()}").apply { mkdirs() }

    private fun configureRung(bridge: Bridge, port: Int, protocol: String?) {
        bridge.setLadder(listOf("fake"))
        if (protocol == null) {
            bridge.setProvider("fake", "http://127.0.0.1:$port/v1", "", "fake-model")
        } else {
            bridge.setProviderProtocol("fake", "http://127.0.0.1:$port/v1", "", "fake-model", protocol)
        }
    }

    /** Drain the whole ring into a single string for assertions. */
    private fun drainAll(bridge: Bridge): String {
        var seq = 0L
        var acc = StringBuilder()
        repeat(50) {
            val env = bridge.pollStream(seq.toULong())
            acc.append(env)
            seq = org.json.JSONObject(env).optLong("next", seq)
        }
        return acc.toString()
    }

    // ---- STEP 4: partial text is visible BEFORE the stream ends -----------------

    @Test
    fun streamingShowsPartialAnswerBeforeTheStreamEnds() {
        val dir = tempDir()
        val answer = "alpha beta gamma delta epsilon"
        val reason = "thinking hard about it"
        val server = startFake(reasoningThenAnswer(reason, answer), paceMs = 150)
        try {
            val bridge = Bridge.withCoreTimeout(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
                firstTokenTimeoutSecs = 5uL,
            )
            configureRung(bridge, server.port, null)

            var observed = LinkedHashSet<Int>()
            var sawPartial = false
            var turnCompleted = false
            val sender = thread(isDaemon = true) { bridge.sendMessage("stream please") }
            var seq = 0L
            val state = TurnStreamState()
            val deadline = System.currentTimeMillis() + 30_000
            while (!turnCompleted && System.currentTimeMillis() < deadline) {
                seq = pollTurnStream(bridge, state, seq)
                observed.add(state.answer.length)
                if (state.answer.isNotEmpty() && state.answer.length < answer.length) sawPartial = true
                if (state.turnDone) turnCompleted = true
                Thread.sleep(60)
            }
            sender.join(30_000)
            val full = bridge.recentMessages(10u).firstOrNull { it.role == "assistant" }?.text ?: ""
            assertTrue("the answer must land in the store", full.contains("epsilon"))
            assertTrue(
                "partial text MUST be visible before the stream ends; lengths seen: $observed",
                sawPartial
            )
        } finally {
            server.stop()
            dir.deleteRecursively()
        }
    }

    /** Same stream, the COMPOSE level: the growing message renders. */
    @Test
    fun streamingUiRendersThinkingNarrationAndTheAnswer() {
        val server = startFake(
            reasoningThenAnswer("weighing the words carefully", "STREAM-ANSWER-FINAL"),
            paceMs = 120
        )
        try {
            configureRung(AstridBridge.bridge, server.port, null)
            compose.onNodeWithTag("chat/input").performTextInput("stream it")
            compose.onNodeWithTag("chat/send").performClick()
            // DURING the stream: the growing agent message is on screen.
            compose.waitUntil(15_000) { tagExists("chat/live-turn") }
            compose.onNodeWithTag("chat/thinking-block").assertIsDisplayed()
            compose.waitUntil(10_000) {
                compose.onAllNodesWithText("Thinking...", substring = true).fetchSemanticsNodes().isNotEmpty()
            }
            // The answer starts streaming: the block collapses to past tense.
            compose.waitUntil(15_000) {
                compose.onAllNodesWithText("Thought for", substring = true).fetchSemanticsNodes().isNotEmpty()
            }
            compose.waitUntil(15_000) {
                compose.onAllNodesWithText("STREAM-ANSWER-FINAL").fetchSemanticsNodes().isNotEmpty()
            }
        } finally {
            server.stop()
        }
    }

    // ---- native tool_calls → tool card with output -------------------------------

    @Test
    fun nativeToolCallsShowAToolCardWithTheOutput() {
        val dir = tempDir()
        // Two calls: 1 = tool call, 2 = final answer after the tool result.
        val server = MultiReplyFake(startFakeBare(), mapOf(
            1 to nativeToolCallSse("echo marker-77") ,
        ))
        try {
            val bridge = Bridge.withCoreTimeout(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
                firstTokenTimeoutSecs = 5uL,
            )
            configureRung(bridge, server.port, null)
            val reply = bridge.sendMessage("run the echo")
            val stream = drainAll(bridge)
            assertTrue("tool_started must reach the ring", stream.contains("tool_started"))
            assertTrue("tool_completed must reach the ring", stream.contains("tool_completed"))
            assertTrue(stream.contains("marker-77"), "the output must be in the stream")

            // The UI fold turns the same events into a tool card.
            val state = TurnStreamState()
            foldStreamEnvelope(bridge.pollStream(0.toULong()), state, 0L)
            var seq = org.json.JSONObject(bridge.pollStream(0.toULong())).optLong("next", 0L)
            repeat(20) { seq = foldStreamEnvelope(bridge.pollStream(seq.toULong()), state, seq) }
            val card = state.toolCards.firstOrNull()
            check(card != null) { "the fold must produce a tool card" }
            check(card.command == "echo marker-77") { "card command was ${card.command}" }
            check(card.output.contains("marker-77")) { "card output was ${card.output}" }
            check(card.done) { "the card must be closed" }
            assertTrue(reply.reply.isNotEmpty())
        } finally {
            server.stop()
            dir.deleteRecursively()
        }
    }

    // ---- no native tools → the TEXT protocol runs the command -------------------

    @Test
    fun textProtocolFakeRunsTheCommand() {
        val dir = tempDir()
        val server = MultiReplyFake(startFakeBare(), mapOf(
            1 to textProtocolSse("echo marker-42"),
        ))
        try {
            val bridge = Bridge.withCoreTimeout(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
                firstTokenTimeoutSecs = 5uL,
            )
            configureRung(bridge, server.port, "text")
            val reply = bridge.sendMessage("run ls")
            val stream = drainAll(bridge)
            assertTrue(
                "the protocol pick must be narrated",
                stream.contains("text tool protocol"),
            )
            assertTrue(stream.contains("marker-42"), "the command output must stream back")
            assertTrue(reply.reply.isNotEmpty())
            val state = TurnStreamState()
            var seq = 0L
            repeat(20) { seq = foldStreamEnvelope(bridge.pollStream(seq.toULong()), state, seq) }
            val card = state.toolCards.firstOrNull()
            check(card != null) { "text-protocol runs must render as tool cards" }
            check(card.command == "echo marker-42") { "card command was ${card.command}" }
            check(card.output.contains("marker-42"))
        } finally {
            server.stop()
            dir.deleteRecursively()
        }
    }

    // ---- never answers → timeout fires, the next rung serves ---------------------

    @Test
    fun neverAnswersRungTimesOutAndTheNextRungServes() {
        val dir = tempDir()
        val hang = startFake(emptyList(), hang = true)
        val ok = startFake(reasoningThenAnswer("quick", "SECOND-RUNG-OK"), paceMs = 20)
        try {
            val bridge = Bridge.withCoreTimeout(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
                firstTokenTimeoutSecs = 1uL,
            )
            bridge.setLadder(listOf("hang", "ok"))
            bridge.setProvider("hang", "http://127.0.0.1:${hang.port}/v1", "", "m1")
            bridge.setProvider("ok", "http://127.0.0.1:${ok.port}/v1", "", "m2")
            val reply = bridge.sendMessage("answer me")
            val stream = drainAll(bridge)
            assertTrue(
                "the timeout must be NARRATED verbatim",
                stream.contains("did not answer within 1 s (first-token timeout)"),
            )
            assertTrue("the second rung must serve", reply.provider == "ok")
            assertTrue(reply.reply.contains("SECOND-RUNG-OK"))
        } finally {
            hang.stop()
            ok.stop()
            dir.deleteRecursively()
        }
    }

    // ---- approval wait → popup AND status line -----------------------------------

    @Test
    fun approvalWaitShowsThePopupAndTheStatusLine() {
        val server = MultiReplyFake(startFakeBare(), mapOf(
            1 to nativeToolCallSse("echo approval-demo"),
        ))
        try {
            configureRung(AstridBridge.bridge, server.port, null)
            compose.onNodeWithTag("chat/input").performTextInput("run it")
            compose.onNodeWithTag("chat/send").performClick()
            // The popup AND the status line both appear while waiting.
            compose.waitUntil(30_000) { tagExists("approval/approve") }
            compose.onNodeWithTag("approval/approve").assertIsDisplayed()
            compose.waitUntil(10_000) {
                compose.onAllNodesWithText("Waiting for your approval").fetchSemanticsNodes().isNotEmpty()
            }
            compose.onNodeWithTag("chat/status").assertIsDisplayed()
            // Resolve: the turn then completes.
            compose.onNodeWithTag("approval/approve").performClick()
            compose.waitUntil(30_000) {
                compose.onAllNodesWithText("approved and ran").fetchSemanticsNodes().isNotEmpty()
            }
        } finally {
            server.stop()
        }
    }

    // ---- fold-level unit checks (no server) ---------------------------------------

    @Test
    fun foldFillsThinkingAnswerAndApproval() {
        val state = TurnStreamState()
        val env = """
            {"next": 9, "truncated": false, "events": [
              "{\"type\":\"reasoning.delta\",\"turn_id\":\"t\",\"text\":\"think\"}",
              "{\"type\":\"reasoning.delta\",\"turn_id\":\"t\",\"text\":\" more\"}",
              "{\"type\":\"answer.delta\",\"turn_id\":\"t\",\"text\":\"Ans\"}",
              "{\"type\":\"narration_line\",\"turn_id\":\"t\",\"kind\":\"progress\",\"text\":\"provider fake serving (text tool protocol)\"}",
              "{\"type\":\"approval_requested\",\"approval_id\":\"a\",\"tool\":\"shell_run\",\"details\":\"{}\"}"
            ]}
        """.trimIndent()
        val cursor = foldStreamEnvelope(env, state, 0L)
        check(cursor == 9L)
        check(state.reasoning == "think more")
        check(state.answer == "Ans")
        check(state.servingRung == "fake (text)")
        check(state.awaitingApproval)
        check(state.statusLine == "Waiting for your approval")
        check(statusText(state, 7) == "Waiting for your approval")
    }

    @Test
    fun statusLineShowsRungAndSecondsWhileWorking() {
        val state = TurnStreamState()
        val env = """
            {"next": 2, "truncated": false, "events": [
              "{\"type\":\"narration_line\",\"turn_id\":\"t\",\"kind\":\"progress\",\"text\":\"provider kilo-auto/free serving (native tool protocol)\"}"
            ]}
        """.trimIndent()
        foldStreamEnvelope(env, state, 0L)
        val status = statusText(state, 12)
        check(status == "working · 12 s · kilo-auto/free (native)") { "status was $status" }
    }

    // ---- helpers -------------------------------------------------------------------

    private fun startFakeBare(): ServerSocket =
        ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))

    /** A fake whose SSE script differs per model call (1st, 2nd, …). */
    private class MultiReplyFake(server: ServerSocket, private val scripts: Map<Int, List<String>>) {
        private val fake = ServerSseScripted(server, scripts)
        val port: Int get() = fake.port
        fun start() { fake.start() }
        fun stop() { fake.stop() }

        private class ServerSseScripted(
            private val server: ServerSocket,
            private val scripts: Map<Int, List<String>>,
        ) {
            val port: Int get() = server.localPort
            private val calls = java.util.concurrent.atomic.AtomicInteger(0)
            private val running = AtomicBoolean(true)

            fun start() {
                thread(isDaemon = true) {
                    while (running.get() && !server.isClosed) {
                        val socket = try { server.accept() } catch (e: Exception) { return@thread }
                        thread(isDaemon = true) { serve(socket) }
                    }
                }
            }

            private fun serve(socket: Socket) {
                socket.use { s ->
                    val input = s.getInputStream()
                    val head = ArrayList<Byte>()
                    fun headEnds(): Boolean {
                        val n = head.size
                        return n >= 4 && head[n - 4] == 13.toByte() && head[n - 3] == 10.toByte() &&
                            head[n - 2] == 13.toByte() && head[n - 1] == 10.toByte()
                    }
                    while (!headEnds()) {
                        val b = input.read()
                        if (b < 0) return
                        head.add(b.toByte())
                    }
                    val call = calls.incrementAndGet()
                    val events = scripts[call] ?: listOf(
                        sseContent("approved and ran"),
                        sseFinish("stop"),
                    )
                    val out = s.getOutputStream()
                    out.write(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n".toByteArray()
                    )
                    for (ev in events) {
                        out.write("data: $ev\n\n".toByteArray())
                        out.flush()
                        Thread.sleep(15)
                    }
                }
            }

            fun stop() {
                running.set(false)
                server.close()
            }
        }
    }

    private fun tagExists(tag: String): Boolean =
        compose.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty()
}
