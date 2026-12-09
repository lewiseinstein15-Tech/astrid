package ai.astrid.app.github

import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

/**
 * The GitHub App itself: identity and device-flow login, nothing else.
 *
 * The client id is public — it travels in every OAuth URL — so it lives here.
 * There is no client secret and no private key on this device, by design: the
 * device flow never needs them, which is what makes a real connector possible
 * without a server.
 */
object GithubApp {
    const val CLIENT_ID = "Iv23ligkPOa1iQ8gY11T"
    const val SLUG = "astrid-core"
    const val INSTALL_URL = "https://github.com/apps/$SLUG/installations/new"
    const val MANAGE_URL = "https://github.com/settings/installations"
    const val VERIFY_URL = "https://github.com/login/device"
    /** Overridden only by tests, which serve these two endpoints locally. */
    internal var base = "https://github.com"

    data class DeviceCode(
        val deviceCode: String,
        val userCode: String,
        val verificationUri: String,
        val expiresIn: Int,
        val interval: Int,
    )

    sealed interface Poll {
        data class Token(val accessToken: String) : Poll
        /** The user has not approved yet — keep polling at the same interval. */
        data object Pending : Poll
        /** GitHub asked us to back off; poll no faster than this. */
        data class SlowDown(val interval: Int) : Poll
        data object Expired : Poll
        data object Denied : Poll
        data class Failed(val reason: String) : Poll
    }

    fun requestDeviceCode(): DeviceCode {
        // Without an explicit scope GitHub issues a token with none: public reads
        // only, no private repos and no pushes. The scope is shown on the
        // verification page, so the user sees what they are granting.
        val json = JSONObject(
            postForm("$base/login/device/code", mapOf("client_id" to CLIENT_ID, "scope" to "repo")),
        )
        json.optString("error").takeIf { it.isNotEmpty() }?.let {
            throw IllegalStateException("GitHub refused the device code request: $it")
        }
        val device = json.optString("device_code")
        val user = json.optString("user_code")
        if (device.isEmpty() || user.isEmpty()) {
            throw IllegalStateException("GitHub returned no device code")
        }
        return DeviceCode(
            deviceCode = device,
            userCode = user,
            verificationUri = json.optString("verification_uri", VERIFY_URL),
            expiresIn = json.optInt("expires_in", 900),
            interval = json.optInt("interval", 5).coerceAtLeast(1),
        )
    }

    fun pollOnce(deviceCode: String): Poll {
        val json = JSONObject(
            postForm(
                "$base/login/oauth/access_token",
                mapOf(
                    "client_id" to CLIENT_ID,
                    "device_code" to deviceCode,
                    "grant_type" to "urn:ietf:params:oauth:grant-type:device_code",
                ),
            )
        )
        json.optString("access_token").takeIf { it.isNotEmpty() }?.let { return Poll.Token(it) }
        return when (val err = json.optString("error")) {
            "authorization_pending" -> Poll.Pending
            "slow_down" -> Poll.SlowDown(json.optInt("interval", 10))
            "expired_token" -> Poll.Expired
            "access_denied" -> Poll.Denied
            else -> Poll.Failed(if (err.isEmpty()) "no access token and no error" else err)
        }
    }

    private fun postForm(url: String, form: Map<String, String>): String {
        val encoded = form.entries.joinToString("&") { (k, v) ->
            "${URLEncoder.encode(k, "UTF-8")}=${URLEncoder.encode(v, "UTF-8")}"
        }
        val conn = (URL(url).openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            connectTimeout = 15_000
            readTimeout = 20_000
            doOutput = true
            setRequestProperty("Accept", "application/json")
            setRequestProperty("Content-Type", "application/x-www-form-urlencoded")
            setRequestProperty("User-Agent", "astrid-android")
        }
        return try {
            conn.outputStream.use { it.write(encoded.toByteArray()) }
            val text = (if (conn.responseCode in 200..299) conn.inputStream else conn.errorStream)
                ?.bufferedReader()?.use { it.readText() } ?: ""
            if (text.isBlank()) throw IllegalStateException("GitHub answered ${conn.responseCode} with no body")
            text
        } finally {
            conn.disconnect()
        }
    }
}
