package ai.astrid.app.github

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class GithubStoreTest {

    private class MemoryKv : Kv {
        val data = mutableMapOf<String, String>()
        override fun get(key: String): String? = data[key]
        override fun put(key: String, value: String?) {
            if (value == null) data.remove(key) else data[key] = value
        }
    }

    /** Stands in for the Keystore so the storage logic is testable off-device. */
    private class ReversingBox : SecretBox {
        override fun seal(plain: String): String = plain.reversed()
        override fun open(sealed: String): String = sealed.reversed()
    }

    private fun store(kv: MemoryKv = MemoryKv()) = GithubStore(kv, ReversingBox()) to kv

    @Test
    fun theTokenRoundTripsAndIsNeverStoredInTheClear() {
        val (s, kv) = store()
        s.saveToken("gho_secret_value")
        assertEquals("gho_secret_value", s.token())
        assertEquals("eulav_terces_ohg", kv.data["token"])
    }

    @Test
    fun theConnectionRoundTrips() {
        val (s, _) = store()
        val c = GithubStore.Connection(
            login = "lewiseinstein15-Tech",
            account = "lewiseinstein15-Tech",
            accountType = "User",
            installationId = 42,
            repoCount = 7,
            connectedAt = 1_700_000_000_000,
        )
        s.saveConnection(c)
        assertEquals(c, s.connection())
    }

    @Test
    fun disconnectForgetsEverything() {
        val (s, _) = store()
        s.saveToken("t")
        s.saveConnection(GithubStore.Connection("a", "a", "User", 1, 1, 1))
        s.clear()
        assertNull(s.token())
        assertNull(s.connection())
    }

    @Test
    fun aCorruptSealedValueIsTreatedAsNoConnectionRatherThanCrashing() {
        val (s, kv) = store()
        kv.data["connection"] = "not-valid-json"
        assertNull(s.connection())
    }
}
