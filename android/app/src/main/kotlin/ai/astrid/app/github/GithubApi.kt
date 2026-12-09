package ai.astrid.app.github

import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/** What a failed GitHub call means, in terms the UI can act on. */
sealed class GithubError(message: String) : Exception(message) {
    /** The token was revoked, or the user removed the app. Reconnect. */
    class Unauthorized : GithubError("GitHub no longer accepts this connection — reconnect")
    /** The app is installed but was not granted this permission. */
    class Forbidden(detail: String) : GithubError("missing permission: $detail")
    /** Gone: the installation lost access to this repository. */
    class NotFound : GithubError("not found — the installation may have lost access")
    class RateLimited(val retryAfterSecs: Long) : GithubError("rate limited for ${retryAfterSecs}s")
    class Network(cause: String) : GithubError("network: $cause")
    class Http(val code: Int, body: String) : GithubError("HTTP $code: ${body.take(200)}")
}

/**
 * A thin, honest client over the REST API. It does not cache, retry or invent:
 * a call either returns parsed data or one of the errors above.
 */
class GithubApi(private val token: String, private val base: String = "https://api.github.com") {

    data class User(val login: String, val name: String?, val avatarUrl: String?)

    data class Installation(
        val id: Long,
        val account: String,
        val accountType: String,
        val allRepositories: Boolean,
    )

    data class Repo(
        val id: Long,
        val fullName: String,
        val private: Boolean,
        val defaultBranch: String,
        val updatedAt: String?,
    )

    fun me(): User {
        val json = JSONObject(get("/user"))
        return User(
            login = json.optString("login"),
            name = json.optString("name").takeIf { it.isNotEmpty() },
            avatarUrl = json.optString("avatar_url").takeIf { it.isNotEmpty() },
        )
    }

    fun installations(): List<Installation> {
        val json = JSONObject(get("/user/installations"))
        val arr = json.optJSONArray("installations") ?: JSONArray()
        return (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            val account = o.optJSONObject("account") ?: return@mapNotNull null
            Installation(
                id = o.optLong("id"),
                account = account.optString("login"),
                accountType = account.optString("type", "User"),
                allRepositories = o.optString("repository_selection") == "all",
            )
        }
    }

    fun repositories(installationId: Long): List<Repo> {
        val json = JSONObject(get("/user/installations/$installationId/repositories?per_page=100"))
        val arr = json.optJSONArray("repositories") ?: JSONArray()
        return (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            Repo(
                id = o.optLong("id"),
                fullName = o.optString("full_name"),
                private = o.optBoolean("private"),
                defaultBranch = o.optString("default_branch", "main"),
                updatedAt = o.optString("updated_at").takeIf { it.isNotEmpty() },
            )
        }
    }

    /** The authenticated call every tool goes through. */
    fun get(path: String): String {
        val conn = try {
            (URL("$base$path").openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = 15_000
                readTimeout = 25_000
                setRequestProperty("Accept", "application/vnd.github+json")
                setRequestProperty("X-GitHub-Api-Version", "2022-11-28")
                setRequestProperty("User-Agent", "astrid-android")
                setRequestProperty("Authorization", "Bearer $token")
            }
        } catch (e: Exception) {
            throw GithubError.Network(e.message ?: e::class.simpleName ?: "cannot open")
        }
        return try {
            val code = try {
                conn.responseCode
            } catch (e: Exception) {
                throw GithubError.Network(e.message ?: "no response")
            }
            val text = (if (code in 200..299) conn.inputStream else conn.errorStream)
                ?.bufferedReader()?.use { it.readText() } ?: ""
            when {
                code in 200..299 -> text
                code == 401 -> throw GithubError.Unauthorized()
                code == 403 -> {
                    val retry = conn.getHeaderField("Retry-After")?.toLongOrNull()
                    if (retry != null && retry > 0) throw GithubError.RateLimited(retry)
                    val body = runCatching { JSONObject(text) }.getOrNull()
                    val msg = body?.optString("message").orEmpty()
                    throw GithubError.Forbidden(msg.ifEmpty { "the installation was not granted this" })
                }
                code == 404 -> throw GithubError.NotFound()
                code == 429 -> throw GithubError.RateLimited(
                    conn.getHeaderField("Retry-After")?.toLongOrNull() ?: 60L
                )
                else -> throw GithubError.Http(code, text)
            }
        } finally {
            conn.disconnect()
        }
    }
}
