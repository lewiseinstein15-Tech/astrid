package ai.astrid.app.github

import android.content.Context
import ai.astrid.app.AstridBridge

/**
 * Carries the sealed token from the connector into the tool layer after a
 * process start. The tools keep it in memory only, so this has to run before
 * the first turn that touches GitHub — and again whenever the connection
 * changes.
 */
object GithubSession {
    fun inject(context: Context) {
        // A Keystore hiccup must never block startup: the worst case is a
        // turn that says GitHub is not connected.
        runCatching {
            if (!AstridBridge.isReady()) return
            val token = GithubStore(context).token()
            AstridBridge.bridge.setGithubToken(token)
        }
    }
}
