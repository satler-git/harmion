package org.harmion.sdk

import org.json.JSONObject

/** Request bodies for the owner management plane. */
object AdminRequests {
    private val HEX32 = Regex("^[0-9a-f]{64}$")

    fun connectionApproval(
        connectionId: String,
        allow: Boolean,
        replace: Boolean = false,
        expiresAt: String? = null,
        expectedManifestDigests: Map<String, String>? = null,
    ): JSONObject =
        JSONObject().apply {
            put("connection_id", connectionId)
            put("allow", allow)
            put("replace", replace)
            expiresAt?.let { put("expires_at", it) }
            expectedManifestDigests?.let { expected ->
                val map = JSONObject()
                expected.forEach { (name, digest) ->
                    require(Patterns.isValidName(name)) { "invalid provider name: $name" }
                    require(HEX32.matches(digest)) { "invalid manifest digest for $name" }
                    map.put(name, digest)
                }
                put("expected_manifest_digests", map)
            }
        }

    fun interpreterApprove(
        providerId: String,
        expectedManifestDigest: String,
        replace: Boolean = false,
    ): JSONObject {
        require(HEX32.matches(providerId)) { "provider_id must be 32 lowercase hex bytes" }
        require(HEX32.matches(expectedManifestDigest)) {
            "expected_manifest_digest must be 32 lowercase hex bytes"
        }
        return JSONObject()
            .put("provider_id", providerId)
            .put("expected_manifest_digest", expectedManifestDigest)
            .put("replace", replace)
    }

    fun interpreterRevoke(providerId: String): JSONObject {
        require(HEX32.matches(providerId)) { "provider_id must be 32 lowercase hex bytes" }
        return JSONObject().put("provider_id", providerId)
    }

    fun changeGrants(
        appId: String,
        grants: JSONObject,
        revoked: Boolean,
        expiresAt: String? = null,
    ): JSONObject =
        JSONObject().apply {
            put("app_id", appId)
            put("grants", grants)
            put("revoked", revoked)
            expiresAt?.let { put("expires_at", it) }
        }
}
