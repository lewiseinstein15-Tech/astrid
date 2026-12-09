package ai.astrid.app.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import ai.astrid.app.github.GithubApi
import ai.astrid.app.github.GithubApp
import ai.astrid.app.github.GithubError
import ai.astrid.app.github.GithubStore
import uniffi.astrid_ffi.Bridge
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private sealed interface GithubUi {
    data object Loading : GithubUi
    data object Disconnected : GithubUi
    data class Awaiting(val code: String, val uri: String) : GithubUi
    data class Connected(val connection: GithubStore.Connection) : GithubUi
    /** Authorized, but the app is installed on no account, so there is nothing to reach. */
    data class NeedsInstall(val login: String) : GithubUi
    data class Failed(val message: String) : GithubUi
}

/**
 * The GitHub connector card. Every state it shows was produced by a real call to
 * GitHub: the login came from /user, the account and repository count from the
 * installation itself. Nothing here is a placeholder.
 */
@Composable
fun GithubCard(store: GithubStore, bridge: Bridge) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var ui by remember { mutableStateOf<GithubUi>(GithubUi.Loading) }
    var busy by remember { mutableStateOf(false) }

    fun open(url: String) {
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
    }

    suspend fun load(token: String) {
        val api = GithubApi(token)
        val user = try {
            api.me()
        } catch (e: GithubError.Unauthorized) {
            store.clear()
            bridge.setGithubToken(null)
            ui = GithubUi.Disconnected
            return
        }
        val installations = api.installations()
        if (installations.isEmpty()) {
            ui = GithubUi.NeedsInstall(user.login)
            return
        }
        val first = installations.first()
        val repos = api.repositories(first.id)
        val connection = GithubStore.Connection(
            login = user.login,
            account = first.account,
            accountType = first.accountType,
            installationId = first.id,
            repoCount = repos.size,
            connectedAt = store.connection()?.connectedAt ?: System.currentTimeMillis(),
        )
        store.saveConnection(connection)
        ui = GithubUi.Connected(connection)
    }

    LaunchedEffect(Unit) {
        val token = store.token()
        if (token == null) {
            ui = GithubUi.Disconnected
        } else {
            runCatching { load(token) }
                .onFailure { ui = GithubUi.Failed(it.message ?: "could not reach GitHub") }
        }
    }

    fun connect() {
        busy = true
        scope.launch {
            try {
                val device = withContext(Dispatchers.IO) { GithubApp.requestDeviceCode() }
                ui = GithubUi.Awaiting(device.userCode, device.verificationUri)
                var interval = device.interval
                var waited = 0
                while (waited < device.expiresIn) {
                    delay(interval * 1000L)
                    waited += interval
                    when (val poll = withContext(Dispatchers.IO) { GithubApp.pollOnce(device.deviceCode) }) {
                        is GithubApp.Poll.Token -> {
                            store.saveToken(poll.accessToken)
                            bridge.setGithubToken(poll.accessToken)
                            withContext(Dispatchers.IO) { load(poll.accessToken) }
                            busy = false
                            return@launch
                        }
                        is GithubApp.Poll.Pending -> Unit
                        is GithubApp.Poll.SlowDown -> interval = poll.interval.coerceAtLeast(interval + 5)
                        GithubApp.Poll.Expired -> {
                            ui = GithubUi.Failed("the code expired — start again")
                            busy = false
                            return@launch
                        }
                        GithubApp.Poll.Denied -> {
                            ui = GithubUi.Failed("you declined the request on GitHub")
                            busy = false
                            return@launch
                        }
                        is GithubApp.Poll.Failed -> {
                            ui = GithubUi.Failed(poll.reason)
                            busy = false
                            return@launch
                        }
                    }
                }
                ui = GithubUi.Failed("the code expired before it was approved")
            } catch (e: Exception) {
                ui = GithubUi.Failed(e.message ?: "could not start the login")
            } finally {
                busy = false
            }
        }
    }

    Card {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            KitText("GitHub", TextPrimary, 16, FontWeight.Bold)
            when (ui) {
                is GithubUi.Connected -> Chip("Connected", AccentGreen)
                is GithubUi.Awaiting -> Chip("Waiting", AccentOrange)
                is GithubUi.Failed -> Chip("Problem", Danger)
                else -> Chip("Not connected", AccentSlate)
            }
        }
        KitText(
            "Connect your GitHub account and let Astrid work with your repositories.",
            TextMuted, 12, FontWeight.Medium,
        )
        when (val s = ui) {
            GithubUi.Loading -> KitText("Checking the connection…", TextMuted, 12, FontWeight.Medium)

            GithubUi.Disconnected -> {
                FilledButton(if (busy) "Starting…" else "Connect GitHub", AccentPink, tag = "github/connect") {
                    if (!busy) connect()
                }
            }

            is GithubUi.Awaiting -> {
                Spacer(Modifier.height(4.dp))
                KitText("Enter this code on GitHub:", TextPrimary, 13, FontWeight.SemiBold)
                KitText(s.code, AccentPink, 22, FontWeight.Bold)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlineButton("Copy code", AccentPink, tag = "github/copy") {
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("GitHub code", s.code))
                    }
                    OutlineButton("Open GitHub", AccentPink, tag = "github/verify") { open(s.uri) }
                }
                KitText("Astrid is waiting for you to approve it. This screen updates on its own.", TextMuted, 11, FontWeight.Medium)
            }

            is GithubUi.Connected -> {
                val c = s.connection
                KitText("Signed in as ${c.login}", TextPrimary, 13, FontWeight.SemiBold)
                KitText(
                    "${if (c.accountType == "Organization") "organization" else "personal account"} ${c.account} · ${c.repoCount} repositories",
                    TextMuted, 12, FontWeight.Medium,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlineButton("Manage on GitHub", AccentPink, tag = "github/manage") { open(GithubApp.MANAGE_URL) }
                    OutlineButton("Disconnect", AccentSlate, tag = "github/disconnect") {
                        store.clear()
                        bridge.setGithubToken(null)
                        ui = GithubUi.Disconnected
                    }
                }
                KitText(
                    "Access is granted on GitHub and revoked on GitHub. Disconnecting here forgets the token on this device.",
                    TextMuted, 11, FontWeight.Medium,
                )
            }

            is GithubUi.NeedsInstall -> {
                KitText("Signed in as ${s.login}, but Astrid is not installed on any account yet.", TextPrimary, 13, FontWeight.SemiBold)
                FilledButton("Install on GitHub", AccentPink, tag = "github/install") { open(GithubApp.INSTALL_URL) }
                OutlineButton("I've installed it — check again", AccentPink, tag = "github/recheck") {
                    val token = store.token() ?: return@OutlineButton
                    busy = true
                    scope.launch {
                        runCatching { withContext(Dispatchers.IO) { load(token) } }
                            .onFailure { ui = GithubUi.Failed(it.message ?: "could not reach GitHub") }
                        busy = false
                    }
                }
            }

            is GithubUi.Failed -> {
                KitText(s.message, Danger, 12, FontWeight.Medium)
                OutlineButton("Try again", AccentPink, tag = "github/retry") { connect() }
            }
        }
    }
}
