package ai.astrid.app.browser

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.IOException

/**
 * The protocol layer against a real socket, not a mock: discovery, the
 * WebSocket handshake, JSON-RPC correlation, error mapping and the deadline.
 * Everything the device path does on the wire is exercised here.
 */
class CdpSessionTest {

    @Test
    fun discoveryFindsThePageSocketAndTheHandshakeSucceeds() {
        FakeDevtools().use { fake ->
            val session = CdpSession(fake.transport, fake.endpoint)
            session.connect(5_000)
            assertEquals(0, session.call("Page.getNavigationHistory").length())
            session.close()
        }
    }

    @Test
    fun eventsInterleavedWithARepliesAreIgnored() {
        FakeDevtools(handler = { method, _ -> JSONObject().put("method", method) }).use { fake ->
            fake.eventsBefore["Page.navigate"] = mutableListOf(
                JSONObject().put("method", "Page.frameNavigated").put("params", JSONObject()),
                JSONObject().put("method", "Page.loadEventFired").put("params", JSONObject()),
            )
            val session = CdpSession(fake.transport, fake.endpoint)
            session.connect(5_000)
            val result = session.call("Page.navigate", JSONObject().put("url", "https://example.com"))
            assertEquals("Page.navigate", result.optString("method"))
            session.close()
        }
    }

    @Test
    fun anErrorObjectBecomesACdpExceptionWithItsCode() {
        FakeDevtools(handler = { _, _ -> throw IOException("no such target") }).use { fake ->
            val session = CdpSession(fake.transport, fake.endpoint)
            session.connect(5_000)
            try {
                session.call("Page.navigate")
                fail("an error reply must throw")
            } catch (e: CdpException) {
                assertEquals(-32000, e.code)
                assertTrue(e.message!!.contains("no such target"))
            } finally {
                session.close()
            }
        }
    }

    @Test
    fun aSlowReplyTimesOutAndClosesTheConnection() {
        FakeDevtools(handler = { _, _ -> JSONObject().put("late", true) }).use { fake ->
            fake.delayMs["Page.navigate"] = 1_500
            val session = CdpSession(fake.transport, fake.endpoint)
            session.connect(5_000)
            val started = System.currentTimeMillis()
            try {
                session.call("Page.navigate", timeoutMs = 300)
                fail("the deadline must fire")
            } catch (e: CdpTimeoutException) {
                assertTrue("timed out in ${System.currentTimeMillis() - started} ms",
                    System.currentTimeMillis() - started < 1_400)
                assertEquals("Page.navigate", e.method)
            } finally {
                session.close()
            }
        }
    }

    @Test
    fun aMissingPageTargetIsReportedHonestly() {
        // /json/list answers with an empty array: no WebView, no page.
        FakeDevtools(emptyListHandler = true).use { empty ->
            val err = runCatching { CdpSession.discover(empty.transport, empty.endpoint, 2_000) }
                .exceptionOrNull()
            assertTrue("expected a refusal, got $err", err is IOException)
            assertTrue(err!!.message!!.contains("no page target"))
        }
    }

    @Test
    fun theWebSocketPathIsTakenFromTheDebuggerUrl() {
        assertEquals(
            "/devtools/page/AB12",
            CdpSession.pathOf("ws://localhost:9222/devtools/page/AB12"),
        )
        assertEquals("/", CdpSession.pathOf("ws://localhost"))
    }

    @Test
    fun theFrameCodecRoundTripsEveryLengthClass() {
        for (size in listOf(0, 1, 125, 126, 1_000, 65_535, 70_000)) {
            val payload = ByteArray(size) { (it % 251).toByte() }
            val mask = byteArrayOf(1, 2, 3, 4)
            val framed = WsCodec.encode(WsFrame.TEXT, payload, mask)
            val decoded = WsCodec.decode(ByteArrayInputStream(framed))!!
            assertEquals(size, decoded.payload.size)
            assertTrue(decoded.payload.contentEquals(payload))
            assertTrue(decoded.fin)
        }
    }
}
