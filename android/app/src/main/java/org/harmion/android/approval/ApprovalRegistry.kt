package org.harmion.android.approval

import java.security.SecureRandom
import org.harmion.sdk.Hex

/**
 * Single-use approval tokens.
 *
 * The bound service issues a token only after verifying the Binder caller's UID,
 * package and signing certificate. The token is bound to that identity and one
 * connection request, lives briefly, and is consumed by the approval activity.
 * No token, connection secret or credential is ever placed in an Intent result.
 */
object ApprovalRegistry {
    data class Grant(
        val token: String,
        val connectionId: String,
        val uid: Int,
        val packageName: String,
        val certificateSha256: String,
        val expiresAtMillis: Long,
    )

    data class Approved(
        val uid: Int,
        val packageName: String,
        val certificateSha256: String,
        val expiresAtMillis: Long,
    )

    private const val TTL_MILLIS = 15 * 60 * 1000L
    private const val APPROVED_TTL_MILLIS = 5 * 60 * 1000L
    private const val MAX_PENDING = 16
    private const val MAX_PENDING_PER_APP = 1

    private val random = SecureRandom()
    private val grants = mutableMapOf<String, Grant>()
    private val approved = mutableMapOf<String, Approved>()

    @Synchronized
    fun register(
        connectionId: String,
        uid: Int,
        packageName: String,
        certificateSha256: String,
    ): Grant? {
        prune()
        // One connection has one token; a retry returns the existing token.
        grants.values
            .firstOrNull { it.uid == uid && it.connectionId == connectionId }
            ?.let { return it }
        // An app needs one pending approval at a time. Replacing its own older
        // token cannot flush another app's request.
        if (grants.values.count { it.uid == uid } >= MAX_PENDING_PER_APP) {
            grants.entries.firstOrNull { it.value.uid == uid }?.let { grants.remove(it.key) }
        }
        // At the global cap, make room for the newest request. A pending
        // approval is not a security boundary; refusing forever lets one app
        // lock the owner out of the connect flow.
        if (grants.size >= MAX_PENDING) {
            grants.values.minByOrNull { it.expiresAtMillis }?.let { grants.remove(it.token) }
        }
        val token = Hex.encode(ByteArray(32).also(random::nextBytes))
        val grant =
            Grant(
                token = token,
                connectionId = connectionId,
                uid = uid,
                packageName = packageName,
                certificateSha256 = certificateSha256,
                expiresAtMillis = System.currentTimeMillis() + TTL_MILLIS,
            )
        grants[token] = grant
        return grant
    }

    @Synchronized
    fun peek(token: String): Grant? {
        prune()
        return grants[token]
    }

    /**
     * The verified caller identity for a pending connection, if the bound
     * service already issued a token to it. Used by the node's own Apps screen
     * to tell a verified local request from an unverified one.
     */
    @Synchronized
    fun grantForConnection(connectionId: String): Grant? {
        prune()
        return grants.values.firstOrNull { it.connectionId == connectionId }
    }

    @Synchronized
    fun consume(token: String): Grant? {
        prune()
        return grants.remove(token)
    }

    /** Remember which verified package the owner approved for one connection. */
    @Synchronized
    fun rememberApproved(
        connectionId: String,
        uid: Int,
        packageName: String,
        certificateSha256: String,
    ) {
        prune()
        approved[connectionId] =
            Approved(
                uid = uid,
                packageName = packageName,
                certificateSha256 = certificateSha256,
                expiresAtMillis = System.currentTimeMillis() + APPROVED_TTL_MILLIS,
            )
    }

    /**
     * Consume the approved identity for a connection. Returning false for a
     * different caller prevents a completed connection from being registered
     * by another package that learned the request secret.
     */
    @Synchronized
    fun takeApproved(
        connectionId: String,
        uid: Int,
        packageName: String,
        certificateSha256: String,
    ): Boolean {
        prune()
        val entry = approved[connectionId] ?: return false
        val matches =
            entry.uid == uid &&
                entry.packageName == packageName &&
                entry.certificateSha256 == certificateSha256
        if (!matches) return false
        approved.remove(connectionId)
        return true
    }

    private fun prune() {
        val now = System.currentTimeMillis()
        grants.entries.removeAll { it.value.expiresAtMillis <= now }
        approved.entries.removeAll { it.value.expiresAtMillis <= now }
    }
}
