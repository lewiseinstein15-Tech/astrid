package ai.astrid.app

/**
 * Issue #11 (field report 2026-12-14): 4 of the last 5 exits were kills
 * under memory pressure — a cached process holding the on-device weights is
 * the fattest thing on the phone, and lmkd does not negotiate. This object
 * is the ONE place that decides when the weights are surrendered, so the
 * JVM tests pin the exact policy the APK ships.
 */
internal object LocalModelMemoryPolicy {

    /** Live-trace event written when weights are actually dropped. */
    const val UNLOAD_EVENT = "local.model.unloaded"

    /**
     * Foreground memory pressure: only the desperate levels give the
     * weights back — the user is looking at the app, and a reload costs a
     * ~10 s first reply.
     */
    fun unloadOnTrim(level: Int): Boolean =
        level >= android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL

    /**
     * The UI is gone: release on the lifecycle itself. onTrimMemory is a
     * courtesy the killer does not always pay a cached process — the field
     * report's process outlived the user's swipe by five minutes with the
     * model resident and died to lmkd — but onStop is guaranteed, and
     * nothing in the background needs the weights (TaskWorker only writes
     * audit rows).
     */
    fun unloadOnUiHidden(): Boolean = true
}
