package ai.astrid.app.github

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class GithubAppTest {

    private var server: FakeHttp? = null
    private val original = GithubApp.base

    @After
    fun tearDown() {
        GithubApp.base = original
        server?.close()
    }

    private fun serve(deviceBody: String, tokenBodies: List<String>) {
        var tokenCall = 0
        val fake = FakeHttp { path, _ ->
            when {
                path.startsWith("/login/device/code") -> FakeHttp.Reply(200, deviceBody)
                path.startsWith("/login/oauth/access_token") -> {
                    val body = tokenBodies[minOf(tokenCall, tokenBodies.lastIndex)]
                    tokenCall++
                    FakeHttp.Reply(200, body)
                }
                else -> FakeHttp.Reply(404, """{"error":"not found"}""")
            }
        }
        server = fake
        GithubApp.base = fake.base
    }

    @Test
    fun deviceCodeIsParsedWithItsInterval() {
        serve(
            """{"device_code":"dev-1","user_code":"ABCD-1234","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}""",
            emptyList(),
        )
        val code = GithubApp.requestDeviceCode()
        assertEquals("dev-1", code.deviceCode)
        assertEquals("ABCD-1234", code.userCode)
        assertEquals(5, code.interval)
        assertEquals(900, code.expiresIn)
    }

    @Test
    fun theDeviceCodeRequestAsksForTheRepoScope() {
        serve(
            """{"device_code":"dev-1","user_code":"ABCD-1234","expires_in":900,"interval":5}""",
            emptyList(),
        )
        GithubApp.requestDeviceCode()
        val body = server!!.requests
            .first { it.first.startsWith("/login/device/code") }
            .second
        // A token with no scope cannot see a private repo or push to one.
        assertTrue("scope=repo must be requested, got: $body", body.contains("scope=repo"))
    }

    @Test
    fun pollingWalksPendingSlowDownThenToken() {
        serve(
            """{"device_code":"dev-1","user_code":"ABCD-1234","expires_in":900,"interval":5}""",
            listOf(
                """{"error":"authorization_pending"}""",
                """{"error":"slow_down","interval":10}""",
                """{"access_token":"gho_real","token_type":"bearer","scope":""}""",
            ),
        )
        assertEquals(GithubApp.Poll.Pending, GithubApp.pollOnce("dev-1"))
        assertEquals(GithubApp.Poll.SlowDown(10), GithubApp.pollOnce("dev-1"))
        assertEquals(GithubApp.Poll.Token("gho_real"), GithubApp.pollOnce("dev-1"))
    }

    @Test
    fun denialAndExpiryAreDistinctFromFailure() {
        serve(
            """{"device_code":"d","user_code":"U","expires_in":900,"interval":5}""",
            listOf("""{"error":"access_denied"}""", """{"error":"expired_token"}"""),
        )
        assertEquals(GithubApp.Poll.Denied, GithubApp.pollOnce("d"))
        assertEquals(GithubApp.Poll.Expired, GithubApp.pollOnce("d"))
    }

    @Test
    fun anUnknownErrorIsReportedRatherThanSwallowed() {
        serve(
            """{"device_code":"d","user_code":"U","expires_in":900,"interval":5}""",
            listOf("""{"error":"incorrect_client_credentials"}"""),
        )
        val poll = GithubApp.pollOnce("d")
        assertTrue("expected Failed, got $poll", poll is GithubApp.Poll.Failed)
        assertEquals("incorrect_client_credentials", (poll as GithubApp.Poll.Failed).reason)
    }
}
