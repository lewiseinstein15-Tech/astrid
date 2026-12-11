package ai.astrid.app.browser

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import kotlin.concurrent.thread

/**
 * P0 acceptance on a real device: a WebView on a private display, driven over
 * CDP, opens a local page, reads it, clicks a link and captures a PNG.
 *
 * The fixture is served on loopback by the test itself, so the test needs no
 * network and no fixture server. `engine.open` is called directly here — the
 * core's SSRF policy (which refuses loopback) is a separate, Rust-side test.
 *
 * Run with: ./gradlew connectedDebugAndroidTest --tests '*BrowserEngineDeviceTest*'
 */
@RunWith(AndroidJUnit4::class)
class BrowserEngineDeviceTest {

    private val html = """
        <!doctype html><html><head><title>P0 fixture</title></head>
        <body>
          <h1>Astrid browser sandbox</h1>
          <p id="body">the quick brown fox</p>
          <a id="next" href="/second">next page</a>
        </body></html>
    """.trimIndent()

    private val second = """
        <!doctype html><html><head><title>Second</title></head>
        <body><h1>Second page</h1><p>arrived</p></body></html>
    """.trimIndent()

    @Test
    fun aRealWebViewOpensReadsClicksAndCaptures() {
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val base = "http://127.0.0.1:${server.localPort}"
        val serving = thread(isDaemon = true) {
            while (!server.isClosed) {
                val socket = runCatching { server.accept() }.getOrNull() ?: break
                thread(isDaemon = true) {
                    socket.use { s ->
                        val request = s.getInputStream().bufferedReader().readLine().orEmpty()
                        val body = if (request.contains("/second")) second else html
                        val bytes = body.toByteArray()
                        val out: OutputStream = s.getOutputStream()
                        out.write(
                            ("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n" +
                                "Content-Length: ${bytes.size}\r\nConnection: close\r\n\r\n").toByteArray()
                        )
                        out.write(bytes)
                        out.flush()
                    }
                }
            }
        }

        val context = ApplicationProvider.getApplicationContext<Context>()
        var host: WebViewHost? = null
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            host = WebViewHost(context).also { it.start() }
        }
        val view = host ?: error("the WebView host did not start")
        try {
            val engine = BrowserEngine(LocalSocketTransport(), LocalSocketTransport.endpointFor())

            val caps = engine.probe()
            assertTrue("devtools endpoint must answer: ${caps.notes}", caps.cdp)
            assertTrue("Page must be available", caps.domains.contains("Page"))
            assertTrue("Input must be available", caps.domains.contains("Input"))

            val page = engine.open("$base/", waitMs = 10_000)
            assertEquals("P0 fixture", page.title)
            assertTrue("the heading must be in the text: ${page.text}", page.text.contains("Astrid browser sandbox"))
            assertTrue("interactive elements are counted", page.elements >= 1)

            val shot = engine.screenshot()
            assertTrue("a PNG must come back", shot.png.size > 1_000)
            assertEquals(0x89.toByte(), shot.png[0])
            assertEquals('P'.code.toByte(), shot.png[1])
            assertEquals('N'.code.toByte(), shot.png[2])
            assertEquals('G'.code.toByte(), shot.png[3])

            // The link is the only interactive element on the fixture.
            val rect = engine.evaluate(
                "(() => { const a = document.getElementById('next'); const r = a.getBoundingClientRect();" +
                    " return {x: r.left + r.width / 2, y: r.top + r.height / 2}; })()"
            )
            val point = org.json.JSONObject(rect)
            val act = engine.click(point.getDouble("x"), point.getDouble("y"))
            assertEquals("navigated", act.effect)
            assertTrue("the click must land on the second page: ${act.url}", act.url.endsWith("/second"))

            engine.close()
        } finally {
            InstrumentationRegistry.getInstrumentation().runOnMainSync { view.close() }
            server.close()
            serving.interrupt()
        }
    }
}
