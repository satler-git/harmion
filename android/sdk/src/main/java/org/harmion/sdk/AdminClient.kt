package org.harmion.sdk

import java.security.MessageDigest
import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONArray
import org.json.JSONObject

/**
 * Owner-side client for the embedded node.
 *
 * Every operation runs through the node's in-process management plane
 * (`ownerInvoke`), not through the App API or a credential. Connection data is
 * kept only to open an unauthenticated client handle for `connectStatus`.
 */
class HarmionAdminClient private constructor(
    private val connection: NodeConnection,
    private val ownerInvoke: (operation: String, body: ByteArray, challengeHex: String, signaturePem: String) -> JSONObject,
) : AutoCloseable {
    private val connectionLock = Any()
    private var handle: Long = 0L

    private fun connectionHandle(): Long =
        synchronized(connectionLock) {
            if (handle == 0L) {
                handle =
                    nativeReply(HarmionNative.anonymous(connection.discoveryJson())) {
                        it.getLong("handle")
                    }
            }
            handle
        }

    fun call(operation: String, body: ByteArray = ByteArray(0)): JSONObject =
        ownerInvoke(operation, body, "", "")

    fun callJson(operation: String, body: JSONObject = JSONObject()): JSONObject =
        call(operation, body.toString().toByteArray(Charsets.UTF_8))

    fun connections(): List<JSONObject> {
        val response = call("connect-list")
        val array = response.optJSONArray("connections") ?: return emptyList()
        return (0 until array.length()).map { array.getJSONObject(it) }
    }

    fun decideConnection(
        connectionId: String,
        allow: Boolean,
        replace: Boolean = false,
        expiresAt: String? = null,
        expectedManifestDigests: Map<String, String>? = null,
    ): JSONObject =
        callJson(
            "connect-approve",
            AdminRequests.connectionApproval(
                connectionId = connectionId,
                allow = allow,
                replace = replace,
                expiresAt = expiresAt,
                expectedManifestDigests = expectedManifestDigests,
            ),
        )

    /** Every Interpreter registration, all five states, and revoked-name tombstones. */
    fun interpreterList(): JSONObject = call("interpreter-list")

    fun interpreterDescribe(request: JSONObject = JSONObject()): JSONObject =
        callJson("interpreter-describe", request)

    fun interpreterApprove(
        providerId: String,
        expectedManifestDigest: String,
        replace: Boolean = false,
    ): JSONObject =
        callJson(
            "interpreter-approve",
            AdminRequests.interpreterApprove(providerId, expectedManifestDigest, replace),
        )

    fun interpreterRevoke(providerId: String): JSONObject =
        callJson("interpreter-revoke", AdminRequests.interpreterRevoke(providerId))

    fun changeGrants(
        appId: String,
        grants: JSONObject,
        revoked: Boolean,
        expiresAt: String? = null,
    ): JSONObject =
        callJson("change-grants", AdminRequests.changeGrants(appId, grants, revoked, expiresAt))

    fun ownerStatus(): JSONObject = call("owner-status")

    /**
     * Public connection status through an unauthenticated client handle. The
     * request secret authorizes the query; use it from host services validating
     * app approval.
     */
    fun connectStatus(request: JSONObject): JSONObject =
        nativeReply(HarmionNative.connectStatus(connectionHandle(), request.toString())) {
            it.getJSONObject("response")
        }

    /** Asks the node for an owner challenge. The returned `statement` is hex-encoded. */
    fun ownerChallenge(
        operation: String,
        body: ByteArray = ByteArray(0),
        targetHex: String = "",
        sessionHex: String = "",
    ): JSONObject {
        val request =
            JSONObject()
                .put("operation", operation)
                .put("args_sha256", sha256Hex(body))
        if (targetHex.isNotEmpty()) request.put("target", targetHex)
        if (sessionHex.isNotEmpty()) request.put("session", sessionHex)
        return callJson("owner-challenge", request)
    }

    /** Submits an operation with an armored SSHSIG owner assertion. */
    fun callWithOwner(
        operation: String,
        body: ByteArray,
        challengeHex: String,
        signaturePem: String,
    ): JSONObject = ownerInvoke(operation, body, challengeHex, signaturePem)

    /** App credentials and their grants (management read). */
    fun apps(): List<JSONObject> =
        call("apps").optJSONArray("apps")?.toJsonObjectList() ?: emptyList()

    fun memberView(): JSONObject = call("members")

    /** Conflict view for one content. */
    fun conflicts(contentHex: String): JSONObject =
        call("conflicts", decodeId(contentHex, "content id"))

    /** Management conflict view (Manage token) required for three-way merge. */
    fun inspect(contentHex: String): JSONObject {
        val bytes = decodeId(contentHex, "content id")
        return call("inspect", bytes)
    }

    fun mergeInput(
        contentHex: String,
        tokenHex: String,
        leftHex: String,
        rightHex: String,
        baseHex: String = "",
    ): JSONObject =
        call("merge-input", mergeRequest(contentHex, tokenHex, leftHex, rightHex, baseHex))

    fun mergePlan(
        contentHex: String,
        tokenHex: String,
        leftHex: String,
        rightHex: String,
        baseHex: String = "",
    ): JSONObject =
        call("merge-plan", mergeRequest(contentHex, tokenHex, leftHex, rightHex, baseHex))

    fun query(conditionJson: String, limit: Int = 32): JSONObject {
        val condition = encodeQueryRequest(conditionJson, limit)
        return call("query", condition)
    }

    /** Continues a fixed query snapshot. Cursors expire five minutes after the start. */
    fun queryNext(cursor: String, limit: Int = 32): JSONObject {
        val next = encodeQueryNextRequest(cursor, limit)
        return call("query", next)
    }

    fun select(contentHex: String, tokenHex: String, selections: JSONArray): JSONObject =
        saveSpec(contentHex, JSONObject().put("type", "select").put("token", tokenHex).put("selections", selections))

    fun resolve(contentHex: String, tokenHex: String, changes: JSONArray): JSONObject =
        saveSpec(contentHex, JSONObject().put("type", "resolve").put("token", tokenHex).put("changes", changes))

    /** Keep a content that is in a deletion conflict. */
    fun keep(contentHex: String, tokenHex: String): JSONObject =
        saveSpec(contentHex, JSONObject().put("type", "keep").put("token", tokenHex))

    fun delete(contentHex: String, tokenHex: String): JSONObject =
        saveSpec(contentHex, JSONObject().put("type", "delete").put("token", tokenHex))

    fun restore(contentHex: String, tokenHex: String, fields: JSONArray): JSONObject =
        saveSpec(contentHex, JSONObject().put("type", "restore").put("token", tokenHex).put("fields", fields))

    private fun saveSpec(contentHex: String, command: JSONObject): JSONObject {
        val request =
            JSONObject()
                .put("request_id", Requests.randomIdHex())
                .put("content_id", contentHex)
                .put("command", command)
        val bytes =
            nativeReply(HarmionNative.encodeSaveRequest(request.toString())) {
                it.getString("hex").hexToBytes()
            }
        return call("save", bytes)
    }

    private fun encodeQueryRequest(conditionJson: String, limit: Int): ByteArray =
        nativeReply(HarmionNative.encodeQueryRequest(conditionJson, limit)) {
            it.getString("hex").hexToBytes()
        }

    private fun encodeQueryNextRequest(cursor: String, limit: Int): ByteArray =
        nativeReply(HarmionNative.encodeQueryNextRequest(cursor, limit)) {
            it.getString("hex").hexToBytes()
        }

    fun metrics(): JSONObject = call("metrics")

    /** Replaces owner credentials using a one-time recovery code. */
    fun recoverOwner(recoveryCodeHex: String, publicKey: String, label: String = ""): JSONObject =
        call(
            "owner-recover",
            JSONObject()
                .put("recovery_code", recoveryCodeHex)
                .put("public_key", publicKey)
                .put("label", label)
                .toString()
                .toByteArray(Charsets.UTF_8),
        )

    fun identity(): JSONObject = call("identity")

    /** Joins a cluster using a peer registration (QR payload decoded by the caller). */
    fun join(registrationJson: ByteArray): JSONObject = call("join", registrationJson)

    fun provisionManifest(registrationJson: ByteArray): JSONObject =
        call("provision-manifest", registrationJson)

    override fun close() {
        val current =
            synchronized(connectionLock) {
                val current = handle
                handle = 0L
                current
            }
        if (current != 0L) runCatching { HarmionNative.close(current) }
    }

    companion object {
        fun connect(
            connection: NodeConnection,
            ownerInvoke: (operation: String, body: ByteArray, challengeHex: String, signaturePem: String) -> JSONObject,
        ): HarmionAdminClient = HarmionAdminClient(connection, ownerInvoke)
    }
}

private fun sha256Hex(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256").digest(bytes).toHex()

private fun decodeId(hex: String, name: String): ByteArray {
    val bytes =
        try {
            hex.hexToBytes()
        } catch (_: IllegalArgumentException) {
            throw HarmionException("invalid_request", "$name must be 32 hex bytes")
        }
    if (bytes.size != 32) throw HarmionException("invalid_request", "$name must be 32 hex bytes")
    return bytes
}

/**
 * Binary `MergeInputRequest`: content, token, left, right (32 bytes each) and a
 * part tag: 0 = base (no explicit version), 1 = explicit base version, 2 = left,
 * 3 = right.
 */
private fun mergeRequest(
    contentHex: String,
    tokenHex: String,
    leftHex: String,
    rightHex: String,
    baseHex: String,
): ByteArray {
    val content = decodeId(contentHex, "content id")
    val token = decodeId(tokenHex, "edit token")
    val left = decodeId(leftHex, "left version")
    val right = decodeId(rightHex, "right version")
    val base = if (baseHex.isBlank()) null else decodeId(baseHex, "base version")
    val out = ByteArray(4 * 32 + 1 + (base?.size ?: 0))
    var offset = 0
    for (part in listOf(content, token, left, right)) {
        part.copyInto(out, offset)
        offset += part.size
    }
    if (base == null) {
        out[offset] = 0
    } else {
        out[offset] = 1
        base.copyInto(out, offset + 1)
    }
    return out
}

internal fun JSONArray.toJsonObjectList(): List<JSONObject> =
    (0 until length()).map { getJSONObject(it) }
