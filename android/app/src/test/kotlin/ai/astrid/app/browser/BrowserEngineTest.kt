package ai.astrid.app.browser

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The engine's own logic — settle polling, the honest click verdict, the read
 * shape — against the fake endpoint. No WebView, no device.
 */
class BrowserEngineTest {

    private fun state(url: String, title: String, text: String, elements: Int = 3) =
        JSONObject()
            .put("url", url)
            .put("title", title)
            .put("text", text)
            .put("elements", elements)

    @Test
    fun openReturnsThePageOnceItSettles() {
        FakeDevtools(handler = { method, params ->
            when (method) {
                "Page.navigate" -> JSONObject()
                "Runtime.evaluate" -> {
                    // The settle poll asks for readyState; the state read asks
                    // for the page shape. Answer each with its own shape.
                    val expression = params.optString("expression")
                    val value = if (expression.contains("readyState")) {
                        "{\"r\":\"complete\",\"n\":42}"
                    } else {
                        state("https://example.com/", "Example", "hello world").toString()
                    }
                    JSONObject().put("result", JSONObject().put("type", "string").put("value", value))
                }
                else -> JSONObject()
            }
        }).use { fake ->
            val engine = BrowserEngine(fake.transport, fake.endpoint)
            val page = engine.open("https://example.com/", waitMs = 3_000)
            assertEquals("https://example.com/", page.url)
            assertEquals("Example", page.title)
            assertEquals("hello world", page.text)
            assertEquals(3, page.elements)
            assertTrue("the page had gone quiet", page.settled)
            engine.close()
        }
    }

    @Test
    fun aClickThatChangesTheUrlIsReportedAsNavigated() {
        var reads = 0
        FakeDevtools(handler = { method, _ ->
            when (method) {
                "Runtime.evaluate" -> {
                    reads++
                    val now = if (reads <= 1) "https://example.com/a" else "https://example.com/b"
                    JSONObject().put(
                        "result",
                        JSONObject().put("type", "string")
                            .put("value", state(now, "T", "same").toString()),
                    )
                }
                else -> JSONObject()
            }
        }).use { fake ->
            val engine = BrowserEngine(fake.transport, fake.endpoint)
            val act = engine.click(10.0, 20.0)
            assertEquals("navigated", act.effect)
            assertEquals("https://example.com/b", act.url)
            assertTrue(fake.calls.contains("Input.dispatchMouseEvent"))
            engine.close()
        }
    }

    @Test
    fun aClickThatChangesNothingIsReportedAsNoEffect() {
        FakeDevtools(handler = { method, _ ->
            when (method) {
                "Runtime.evaluate" -> JSONObject().put(
                    "result",
                    JSONObject().put("type", "string")
                        .put("value", state("https://example.com/", "T", "same").toString()),
                )
                else -> JSONObject()
            }
        }).use { fake ->
            val engine = BrowserEngine(fake.transport, fake.endpoint)
            assertEquals("no_effect", engine.click(1.0, 2.0).effect)
            engine.close()
        }
    }

    @Test
    fun aNavigationErrorTextIsAFailureNotAPage() {
        FakeDevtools(handler = { method, _ ->
            when (method) {
                "Page.navigate" -> JSONObject().put("errorText", "net::ERR_NAME_NOT_RESOLVED")
                else -> JSONObject()
            }
        }).use { fake ->
            val engine = BrowserEngine(fake.transport, fake.endpoint)
            val err = runCatching { engine.open("https://nope.invalid/", 500) }.exceptionOrNull()
            assertTrue("expected a navigation failure, got $err", err is java.io.IOException)
            assertTrue(err!!.message!!.contains("ERR_NAME_NOT_RESOLVED"))
            engine.close()
        }
    }

    @Test
    fun theProbeReportsTheDomainsItActuallyReached() {
        FakeDevtools(handler = { method, _ ->
            when (method) {
                "Accessibility.getFullAXTree" -> throw java.io.IOException("not supported")
                "Fetch.enable" -> throw java.io.IOException("not supported")
                else -> JSONObject()
            }
        }).use { fake ->
            val engine = BrowserEngine(fake.transport, fake.endpoint)
            val caps = engine.probe()
            assertTrue(caps.cdp)
            assertEquals("Chrome/140.0.0.0", caps.version)
            assertTrue(caps.domains.contains("Page"))
            assertTrue(caps.domains.contains("Input"))
            assertFalse(caps.domains.contains("Fetch"))
            assertTrue(caps.notes.any { it.contains("Fetch") })
            engine.close()
        }
    }
}
