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
        if (!AstridBridge.isReady()) return
        val token = runCatching { GithubStore(context).token() }.getOrNull()
        AstridBridge.bridge.setGithubToken(token)
    }
}
