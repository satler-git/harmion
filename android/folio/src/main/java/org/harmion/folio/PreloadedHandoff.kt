package org.harmion.folio

import org.harmion.sdk.AuthorizationIdentity

/**
 * Holds a preloaded resource open for at most one connection handoff.
 *
 * The resource belongs to the principal in [identityOf]. [take] transfers
 * ownership exactly once for that same principal; a mismatch closes the stale
 * resource instead of handing it to another connection. [discard] closes a
 * resource that will no longer be handed over.
 */
internal class PreloadedHandoff<T : AutoCloseable>(
    private val identityOf: (T) -> AuthorizationIdentity,
) {
    private val lock = Any()
    private var held: T? = null

    /** Keeps [value] for the next matching handoff, closing any unused previous one. */
    fun hold(value: T) {
        val previous =
            synchronized(lock) {
                val replaced = held
                held = value
                replaced
            }
        if (previous != null && previous !== value) previous.close()
    }

    /**
     * Consumes the held value for [identity]. The slot is empty after this call,
     * even when the principal does not match and the value is closed here.
     */
    fun take(identity: AuthorizationIdentity): T? {
        val value =
            synchronized(lock) {
                held.also { held = null }
            } ?: return null
        if (identityOf(value) != identity) {
            value.close()
            return null
        }
        return value
    }

    /** Closes and clears a value that was not handed to a connection. */
    fun discard() {
        val value =
            synchronized(lock) {
                val current = held
                held = null
                current
            }
        value?.close()
    }
}
