package org.harmion.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Test

class TokenStoreTest {
    private val credentials =
        StoredCredentials(
            nodeId = "node",
            clusterId = "cluster",
            clientId = "client",
            accessToken = "new-access",
            refreshToken = "rotated-refresh",
            expiresAtMillis = 1_800_000_000_000L,
            scope = "read write",
        )

    /** Storage that lets a test interleave another writer with the first read. */
    private class FakeStorage : TokenStorage {
        val values = mutableMapOf<String, String>()
        var onFirstRead: (() -> Unit)? = null
        private var reads = 0

        override fun get(key: String): String? {
            reads++
            if (reads == 1) {
                val callback = onFirstRead
                onFirstRead = null
                callback?.invoke()
                // Model the stale observation: the value was null when read,
                // even though another writer committed just afterwards.
                return null
            }
            return values[key]
        }

        override fun put(key: String, value: String): Boolean {
            values[key] = value
            return true
        }

        override fun remove(key: String): Boolean {
            values.remove(key)
            return true
        }
    }

    @Test
    fun loadDecodesAndCachesCredentialsObservedAfterConcurrentSave() {
        val storage = FakeStorage()
        val store = TokenStore(storage, { it }, { it })
        storage.onFirstRead = {
            // A separate TokenStore (another session) shares the same
            // preferences and saves a rotated credential between the reads.
            val other = TokenStore(storage, { it }, { it })
            other.save(credentials)
        }

        val loaded = store.load()

        assertNotNull(loaded)
        assertEquals(credentials, loaded)
        assertEquals(credentials, store.load())
    }

    @Test
    fun loadReturnsTheConcurrentSaveFromTheSameStore() {
        val storage = FakeStorage()
        val store = TokenStore(storage, { it }, { it })
        storage.onFirstRead = { store.save(credentials) }

        val loaded = store.load()

        assertNotNull(loaded)
        assertEquals(credentials, loaded)
    }
}
