package ai.astrid.app.github

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class GithubApiTest {

    private var server: FakeHttp? = null

    @After
    fun tearDown() {
        server?.close()
    }

    private fun serve(routes: Map<String, FakeHttp.Reply>): String {
        val fake = FakeHttp { path, _ -> routes[path] ?: FakeHttp.Reply(404, """{"message":"Not Found"}""") }
        server = fake
        return fake.base
    }

    @Test
    fun theUserAndInstallationsComeBackParsed() {
        val base = serve(
            mapOf(
                "/user" to FakeHttp.Reply(200, """{"login":"lewiseinstein15-Tech","name":"Lewis","avatar_url":"https://x/y.png"}"""),
                "/user/installations" to FakeHttp.Reply(200, """{"total_count":1,"installations":[{"id":42,"repository_selection":"all","account":{"login":"lewiseinstein15-Tech","type":"User"}}]}"""),
                "/user/installations/42/repositories?per_page=100" to FakeHttp.Reply(200, """{"total_count":2,"repositories":[{"id":1,"full_name":"a/one","private":false,"default_branch":"main"},{"id":2,"full_name":"a/two","private":true,"default_branch":"trunk"}]}"""),
            )
        )
        val api = GithubApi("token", base)
        assertEquals("lewiseinstein15-Tech", api.me().login)
        val install = api.installations().single()
        assertEquals(42L, install.id)
        assertEquals("User", install.accountType)
        assertTrue(install.allRepositories)
        val repos = api.repositories(42)
        assertEquals(listOf("a/one", "a/two"), repos.map { it.fullName })
        assertEquals("trunk", repos[1].defaultBranch)
        assertTrue(repos[1].private)
    }

    @Test
    fun aRevokedTokenIsUnauthorizedNotAGenericFailure() {
        val base = serve(mapOf("/user" to FakeHttp.Reply(401, """{"message":"Bad credentials"}""")))
        val error = runCatching { GithubApi("dead", base).me() }.exceptionOrNull()
        assertTrue("expected Unauthorized, got $error", error is GithubError.Unauthorized)
    }

    @Test
    fun aMissingPermissionSaysWhichOne() {
        val base = serve(
            mapOf("/user" to FakeHttp.Reply(403, """{"message":"Resource not accessible by integration"}"""))
        )
        val error = runCatching { GithubApi("t", base).me() }.exceptionOrNull()
        assertTrue("expected Forbidden, got $error", error is GithubError.Forbidden)
        assertTrue((error as GithubError.Forbidden).message!!.contains("Resource not accessible"))
    }

    @Test
    fun aLostRepositoryIsNotFound() {
        val base = serve(mapOf("/user/installations/9/repositories?per_page=100" to FakeHttp.Reply(404, """{"message":"Not Found"}""")))
        val error = runCatching { GithubApi("t", base).repositories(9) }.exceptionOrNull()
        assertTrue("expected NotFound, got $error", error is GithubError.NotFound)
    }

    @Test
    fun rateLimitsCarryTheirRetryWindow() {
        val base = serve(
            mapOf(
                "/user" to FakeHttp.Reply(
                    403,
                    """{"message":"You have exceeded a secondary rate limit"}""",
                    mapOf("Retry-After" to "37"),
                )
            )
        )
        val error = runCatching { GithubApi("t", base).me() }.exceptionOrNull()
        assertTrue("expected RateLimited, got $error", error is GithubError.RateLimited)
        assertEquals(37L, (error as GithubError.RateLimited).retryAfterSecs)
    }
}
