package ai.astrid.app.ui

import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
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
import ai.astrid.app.AstridBridge
import ai.astrid.app.MainActivity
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

private fun sseDelta(json: String) =
    "{\"choices\":[{\"index\":0,\"delta\":$json,\"finish_reason\":null}]}"

// Build 2 fix: sseContent MUST JSON-escape the payload. The raw
// interpolation emitted invalid JSON for any text containing quotes or
// braces — the fenced-JSON tool block of the text-protocol fake produced
// unparseable SSE lines, the pump skipped every one and the turn ended
// with model_calls=1 and no tool narration (masked for months by the fake
// never starting). org.json's quote() escapes quotes AND newlines.
private fun sseContent(text: String) = sseDelta("{\"content\":${org.json.JSONObject.quote(text)}}")

// Reasoning streams on a separate channel; the core turns these into
// ThinkingDelta (DeepSeek-style `reasoning_content`). Putting them in
// `content` would make them part of the answer.
private fun sseReason(text: String) =
    sseDelta("{\"reasoning_content\":${org.json.JSONObject.quote(text)}}")

private fun sseFinish(reason: String) =
    "{\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"$reason\"}]}"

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
                // Drain the request BODY before responding: closing with
                // unread body bytes sends RST and the client loses the send
                // (reqwest "error sending request" — the rung then slides to
                // offline and the test sees the wrong provider).
                var contentLength = 0
                for (line in String(head.toByteArray(), Charsets.ISO_8859_1).split("\r\n").drop(1)) {
                    if (line.startsWith("Content-Length:", ignoreCase = true)) {
                        contentLength = line.substringAfter(':').trim().toInt()
                    }
                }
                if (contentLength > 0) {
                    val buf = ByteArray(contentLength)
                    var read = 0
                    while (read < contentLength) {
                        val n = input.read(buf, read, contentLength - read)
                        if (n < 0) break
                        read += n
                    }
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


    /** Streamed reasoning, then a paced answer: the STEP 4 a+b+d shape. */
    private fun reasoningThenAnswer(reason: String, answer: String): List<String> =
        reason.split(" ").map { sseReason(it) } +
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
            // The thinking block lives in the flow ABOVE the answer, so a long
            // answer can push it past the fold — it must exist, and the
            // answer must be the thing on screen.
            compose.onNodeWithTag("chat/thinking-block").assertExists()
            compose.waitUntil(15_000) {
                compose.onAllNodesWithText("STREAM-ANSWER-FINAL").fetchSemanticsNodes().isNotEmpty()
            }
            // The THINKING header collapsed to its past tense while the live
            // bubble was on screen: covered deterministically by
            // foldCollapsesThinkingWhenTheAnswerStarts below.
        } finally {
            server.stop()
        }
    }

    /**
     * The user's complaint: the plan card sat pinned on top and streamed
     * everything. Now the plan is a todo list INSIDE the live bubble, and
     * when the turn ends it collapses into the message it produced — it
     * scrolls away with the answer.
     */
    @Test
    fun theFinishedPlanRidesWithTheMessageInsteadOfPinningToTheTop() {
        val server = startFake(reasoningThenAnswer("weighing the words", "TRACE-ANSWER-OK"), paceMs = 80)
        try {
            configureRung(AstridBridge.bridge, server.port, null)
            compose.onNodeWithTag("chat/input").performTextInput("trace it")
            compose.waitForIdle()
            compose.onNodeWithTag("chat/send").performClick()
            // The fake answers in tens of milliseconds: the live bubble can
            // begin and end between two frames, so waiting for it to APPEAR
            // races the renderer and fails roughly half the time. What the
            // test is about is the end state — wait for the answer, then look.
            compose.waitUntil(60_000) {
                compose.onAllNodesWithText("TRACE-ANSWER-OK").fetchSemanticsNodes().isNotEmpty()
            }
            compose.waitForIdle()
            compose.waitUntil(10_000) { !tagExists("chat/live-turn") }
            compose.onNodeWithTag("chat/plan").assertDoesNotExist()
            compose.onNodeWithTag("chat/trace").assertExists()
            compose.onNodeWithTag("chat/trace").performClick()
            compose.waitForIdle()
            compose.onNodeWithText(ANSWER_STEP).assertIsDisplayed()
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
            1 to nativeToolCallSse("echo marker-77 > out.txt; cat out.txt"),
        ))
        try {
            val bridge = Bridge.withCoreTimeout(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
                firstTokenTimeoutSecs = 5uL,
            )
            configureRung(bridge, server.port, null)
            // The bridge-level turn hits the LIVE approval bridge (no popup
            // exists here): answer it programmatically, exactly what the
            // popup's Approve button does.
            thread(isDaemon = true) {
                repeat(100) {
                    if (runCatching { bridge.approvalRequest() }.getOrNull() != null) {
                        runCatching { bridge.resolveApproval(true) }
                        return@thread
                    }
                    Thread.sleep(50)
                }
            }
            val reply = bridge.sendMessage("run the echo")
            val stream = drainAll(bridge)
            assertTrue(
                "tool_started must reach the ring, drained: ${stream.take(1800)}",
                stream.contains("tool_started")
            )
            assertTrue("tool_completed must reach the ring", stream.contains("tool_completed"))
            // The status line ("Waiting for your approval") reads this event;
            // if it is missing from the ring the wait is invisible.
            assertTrue(
                "approval_requested must reach the ring, drained: ${stream.take(2600)}",
                stream.contains("approval_requested"),
            )
            assertTrue("the output must be in the stream", stream.contains("marker-77"))

            // The UI fold turns the same events into a tool card.
            val state = TurnStreamState()
            foldStreamEnvelope(bridge.pollStream(0.toULong()), state, 0L)
            var seq = org.json.JSONObject(bridge.pollStream(0.toULong())).optLong("next", 0L)
            repeat(20) { seq = foldStreamEnvelope(bridge.pollStream(seq.toULong()), state, seq) }
            val card = state.toolCards.firstOrNull()
            check(card != null) { "the fold must produce a tool card" }
            check(card.command == "echo marker-77 > out.txt; cat out.txt") { "card command was ${card.command}" }
            check(card.output.contains("marker-77")) { "card output was ${card.output}" }
            check(card.done) { "the card must be closed" }
            assertTrue(reply.reply.isNotEmpty())
        } finally {
            server.stop()
            dir.deleteRecursively()
        }
    }

    /** A read-only command carries no side effects, so it must not ask. */
    @Test
    fun aReadOnlyCommandRunsWithoutAnApproval() {
        val dir = tempDir()
        val server = MultiReplyFake(startFakeBare(), mapOf(
            1 to nativeToolCallSse("ls"),
        ))
        try {
            val bridge = Bridge.withCoreTimeout(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
                firstTokenTimeoutSecs = 5uL,
            )
            configureRung(bridge, server.port, null)
            bridge.sendMessage("look around")
            val stream = drainAll(bridge)
            assertTrue("the command must still run", stream.contains("tool_completed"))
            assertTrue(
                "a read-only command must not raise an approval, drained: ${stream.take(1800)}",
                !stream.contains("approval_requested"),
            )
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
            1 to textProtocolSse("echo marker-42 > out.txt; cat out.txt"),
        ))
        try {
            val bridge = Bridge.withCoreTimeout(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
                firstTokenTimeoutSecs = 5uL,
            )
            configureRung(bridge, server.port, "text")
            thread(isDaemon = true) {
                repeat(100) {
                    if (runCatching { bridge.approvalRequest() }.getOrNull() != null) {
                        runCatching { bridge.resolveApproval(true) }
                        return@thread
                    }
                    Thread.sleep(50)
                }
            }
            val reply = bridge.sendMessage("run ls")
            val stream = drainAll(bridge)
            assertTrue(
                "the protocol pick must be narrated, drained: ${stream.take(1800)}",
                stream.contains("text tool protocol"),
            )
            assertTrue("the command output must stream back, drained: ${stream.take(2200)}", stream.contains("marker-42"))
            assertTrue(reply.reply.isNotEmpty())
            val state = TurnStreamState()
            var seq = 0L
            repeat(20) { seq = foldStreamEnvelope(bridge.pollStream(seq.toULong()), state, seq) }
            val card = state.toolCards.firstOrNull()
            check(card != null) { "text-protocol runs must render as tool cards" }
            check(card.command == "echo marker-42 > out.txt; cat out.txt") { "card command was ${card.command}" }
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
            // The FFI carries ONE user provider (PROVIDER_KV) — the slide
            // target here is the implicit OFFLINE rung, which is exactly the
            // production shape after the free rungs: timeout → narrate → slide.
            bridge.setLadder(listOf("hang"))
            bridge.setProvider("hang", "http://127.0.0.1:${hang.port}/v1", "", "m1")
            val reply = bridge.sendMessage("answer me")
            val stream = drainAll(bridge)
            assertTrue(
                "the timeout must be NARRATED verbatim, drained: ${stream.take(1800)}",
                stream.contains("did not answer within 1 s (first-token timeout)"),
            )
            assertTrue(
                "the next rung (offline) must serve, got ${reply.provider}",
                reply.provider == "offline"
            )
            assertTrue("the offline rung must answer", reply.reply.isNotEmpty())
            ok.stop()
        } finally {
            hang.stop()
            ok.stop()
            dir.deleteRecursively()
        }
    }

    // ---- approval wait → popup AND status line -----------------------------------

    @Test
    fun approvalWaitShowsThePopupAndTheStatusLine() {
        // The command must be RISKY: the shell classifier auto-approves
        // read-only commands (echo, ls — see ApprovalFlowTest) and no popup
        // would ever appear. This premise was masked for months by the fake
        // never starting; with the fake fixed the classifier rules apply.
        val server = MultiReplyFake(startFakeBare(), mapOf(
            1 to nativeToolCallSse("rm -rf approval-demo"),
        ))
        try {
            configureRung(AstridBridge.bridge, server.port, null)
            compose.onNodeWithTag("chat/input").performTextInput("run it")
            compose.onNodeWithTag("chat/send").performClick()
            // The popup AND the status line both appear while waiting.
            try {
                compose.waitUntil(30_000) { tagExists("approval/approve") }
            } catch (e: Throwable) {
                println("APPROVAL-REQ: " + runCatching { AstridBridge.bridge.approvalRequest() })
                println("APPROVAL-DRAIN: " + drainAll(AstridBridge.bridge).take(2600))
                throw e
            }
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
            // Never leave a pending approval wedging the shared bridge: an
            // unresolved turn holds the core mutex up to the 120 s Bridge
            // approval timeout and blocks every later send (the streamingUi
            // timeout cascade).
            derivePendingApproval(AstridBridge.bridge)?.let { p ->
                runCatching {
                    if (p.kind == "shell") AstridBridge.bridge.resolveShell(p.approvalId, false)
                    else AstridBridge.bridge.resolveApproval(false)
                }
            }
            server.stop()
        }
    }

    // ---- fold-level unit checks (no server) ---------------------------------------

    @Test
    fun foldCollapsesThinkingWhenTheAnswerStarts() {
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
        // The THINKING block collapsed the moment the answer started.
        check(!state.thinkingLive)
        check(state.servingRung == "fake (text)")
        check(state.awaitingApproval)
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
        // Build 2 fix: every test that uses this fake points a rung at its
        // port immediately after construction — none of them called start()
        // (nothing accepted; the request sat in the listen backlog until
        // reqwest's 300 s timeout reported "error sending request", the
        // rung slid to offline and the test saw the wrong provider). Start
        // in the constructor, exactly like the startFake() helper does for
        // FakeSse. Drains request headers AND the full Content-Length body
        // before replying (the RST-mid-send discipline from 0.1.6.2).
        init { fake.start() }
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
                    var contentLength = 0
                    for (line in String(head.toByteArray(), Charsets.ISO_8859_1).split("\r\n").drop(1)) {
                        if (line.startsWith("Content-Length:", ignoreCase = true)) {
                            contentLength = line.substringAfter(':').trim().toInt()
                        }
                    }
                    if (contentLength > 0) {
                        val buf = ByteArray(contentLength)
                        var read = 0
                        while (read < contentLength) {
                            val n = input.read(buf, read, contentLength - read)
                            if (n < 0) break
                            read += n
                        }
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
