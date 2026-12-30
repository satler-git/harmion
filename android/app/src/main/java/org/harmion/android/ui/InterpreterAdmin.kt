package org.harmion.android.ui

import org.json.JSONObject

/** All five Interpreter registration states from contract §2.4. */
internal val INTERPRETER_STATES =
    listOf("pending", "approved", "superseded", "unregistered", "revoked")

internal data class InterpreterProviderView(
    val providerId: String,
    val name: String,
    val status: String,
    val title: String,
    val description: String,
    val ownerAppId: String,
    val ownerDisplay: String,
    val manifestDigest: String,
    val reads: List<String>,
    val connected: Boolean,
    val maxConcurrency: Int,
    val contractVersion: Int,
    val tombstone: Boolean,
)

internal data class InterpreterListModel(
    val providers: List<InterpreterProviderView>,
    val tombstones: List<String>,
    val counts: Map<String, Int>,
) {
    val approvedNames: Set<String>
        get() = providers.filter { it.status == "approved" }.map { it.name }.toSet()
}

internal data class ConnectionApprovalPlan(
    val providerNames: List<String>,
    val replace: Boolean,
    val expectedManifestDigests: Map<String, String>,
    val tombstonedNames: Set<String>,
)

/** How the Apps screen presents a pending connection request. */
internal enum class PendingConnectionRoute {
    /** A verified local caller: approval runs only in ApprovalActivity. */
    APPROVAL_ACTIVITY,
    /** No verified caller: the request is informational and cannot be approved here. */
    UNVERIFIED,
}

internal fun pendingConnectionRoute(hasVerifiedGrant: Boolean): PendingConnectionRoute =
    if (hasVerifiedGrant) PendingConnectionRoute.APPROVAL_ACTIVITY else PendingConnectionRoute.UNVERIFIED

/**
 * Approval needs the interpreter list so replacement and tombstone warnings
 * are shown. Missing metadata fails closed instead of approving with unknowns.
 */
internal fun canApprovePendingConnection(
    interpreterListLoaded: Boolean,
    hasVerifiedGrant: Boolean,
): Boolean = interpreterListLoaded && hasVerifiedGrant

internal fun parseInterpreterList(list: JSONObject?): InterpreterListModel {
    if (list == null) {
        return InterpreterListModel(emptyList(), emptyList(), INTERPRETER_STATES.associateWith { 0 })
    }
    val rawTombstones = stringArray(list.optJSONArray("tombstones"))
    val tombstoneSet = rawTombstones.toSet()
    val tombstones = rawTombstones.map(::sanitizeUntrusted)
    val providers =
        list.optJSONArray("providers")?.let { array ->
            (0 until array.length()).mapNotNull { index ->
                array.optJSONObject(index)?.let { provider ->
                    val rawName = provider.optString("name")
                    InterpreterProviderView(
                        providerId = provider.optString("provider_id"),
                        name = sanitizeUntrusted(rawName),
                        status = provider.optString("status"),
                        title = sanitizeUntrusted(provider.optString("title")),
                        description = sanitizeUntrusted(provider.optString("description")),
                        ownerAppId = provider.optString("owner_app_id"),
                        ownerDisplay = ownerDisplay(provider),
                        manifestDigest = provider.optString("manifest_digest"),
                        reads = stringArray(provider.optJSONArray("reads")).map(::sanitizeUntrusted),
                        connected = provider.optBoolean("connected"),
                        maxConcurrency = provider.optInt("max_concurrency"),
                        contractVersion = provider.optInt("contract_version"),
                        tombstone =
                            provider.optBoolean("tombstone") || rawName in tombstoneSet,
                    )
                }
            }
        } ?: emptyList()
    val counts = INTERPRETER_STATES.associateWith { state -> providers.count { it.status == state } }
    return InterpreterListModel(providers, tombstones, counts)
}

/** Shows the OAuth client name, falling back to a shortened `owner_app_id` when null. */
internal fun ownerDisplay(provider: JSONObject): String {
    val name =
        if (provider.has("owner_app_name") && !provider.isNull("owner_app_name")) {
            provider.optString("owner_app_name").trim()
        } else {
            ""
        }
    if (name.isNotEmpty()) return sanitizeUntrusted(name)
    return sanitizeUntrusted(shortId(provider.optString("owner_app_id")))
}

internal fun providerSummaryLines(provider: InterpreterProviderView): List<String> =
    listOf(
        "provider_id: ${sanitizeUntrusted(provider.providerId).ifEmpty { "—" }}",
        "name: ${sanitizeUntrusted(provider.name).ifEmpty { "—" }}",
        "status: ${sanitizeUntrusted(provider.status).ifEmpty { "—" }}",
        "tombstone: ${
            if (provider.tombstone) "true（過去に revoke された名前。再承認で解除）" else "false"
        }",
        "title: ${sanitizeUntrusted(provider.title).ifEmpty { "—" }}",
        "description: ${sanitizeUntrusted(provider.description).ifEmpty { "—" }}",
        "owner: ${sanitizeUntrusted(provider.ownerDisplay)} (owner_app_id: ${
            sanitizeUntrusted(provider.ownerAppId).ifEmpty { "—" }
        })",
        "manifest_digest: ${sanitizeUntrusted(provider.manifestDigest).ifEmpty { "—" }}",
        "reads: ${
            if (provider.reads.isEmpty()) {
                "なし"
            } else {
                provider.reads.joinToString(", ") { sanitizeUntrusted(it) }
            }
        }",
        "max_concurrency: ${provider.maxConcurrency}",
        "connected: ${provider.connected}",
        "contract_version: ${provider.contractVersion}",
    )

internal fun interpreterListSummary(model: InterpreterListModel): List<String> {
    val counts = model.counts
    val states =
        INTERPRETER_STATES.joinToString(" ") { state -> "$state=${counts[state] ?: 0}" }
    val tombstones =
        if (model.tombstones.isEmpty()) {
            "なし"
        } else {
            model.tombstones.joinToString(", ") { sanitizeUntrusted(it) }
        }
    return listOf("states: $states", "tombstones: $tombstones")
}

/** Provider names requested by a v3 connect offer (manifests, with legacy fallback). */
internal fun connectionProviderNames(connection: JSONObject): List<String> {
    val names = mutableListOf<String>()
    connection.optJSONArray("providers")?.let { array ->
        for (index in 0 until array.length()) {
            array.optJSONObject(index)?.optString("name")?.takeIf { it.isNotEmpty() }?.let {
                names += it
            }
        }
    }
    if (names.isEmpty()) {
        names += stringArray(connection.optJSONArray("provider_names"))
    }
    return names
}

/** Display lines for the Provider manifests carried by a connect offer. */
internal fun connectionProviderLines(connection: JSONObject): List<String> {
    val lines = mutableListOf<String>()
    connection.optJSONArray("providers")?.let { array ->
        for (index in 0 until array.length()) {
            val manifest = array.optJSONObject(index) ?: continue
            val name = sanitizeUntrusted(manifest.optString("name"))
            if (name.isEmpty()) continue
            val title = sanitizeUntrusted(manifest.optString("title"))
            lines += if (title.isEmpty()) "Provider: $name" else "Provider: $name — $title"
            val reads = stringArray(manifest.optJSONArray("reads")).map(::sanitizeUntrusted)
            lines += "reads: ${if (reads.isEmpty()) "なし" else reads.joinToString(", ")}"
        }
    }
    return lines
}

/** Map each replacement target name to the currently approved Provider's manifest digest. */
internal fun expectedManifestDigests(
    offerProviderNames: List<String>,
    interpreterList: JSONObject?,
): Map<String, String> {
    if (interpreterList == null) return emptyMap()
    val approved = mutableMapOf<String, String>()
    interpreterList.optJSONArray("providers")?.let { array ->
        for (index in 0 until array.length()) {
            val provider = array.optJSONObject(index) ?: continue
            if (provider.optString("status") != "approved") continue
            val name = provider.optString("name")
            val digest = provider.optString("manifest_digest")
            if (name.isNotEmpty() && digest.isNotEmpty()) approved[name] = digest
        }
    }
    val expected = linkedMapOf<String, String>()
    offerProviderNames.forEach { name ->
        approved[name]?.let { expected[name] = it }
    }
    return expected
}

internal fun connectionApprovalPlan(
    connection: JSONObject,
    interpreterList: JSONObject?,
): ConnectionApprovalPlan {
    val providerNames = connectionProviderNames(connection)
    val expected = expectedManifestDigests(providerNames, interpreterList)
    val tombstones = mutableSetOf<String>()
    interpreterList?.let { list ->
        tombstones += stringArray(list.optJSONArray("tombstones"))
        list.optJSONArray("providers")?.let { array ->
            for (index in 0 until array.length()) {
                val provider = array.optJSONObject(index) ?: continue
                val name = provider.optString("name")
                if (name.isEmpty()) continue
                if (provider.optBoolean("tombstone") ||
                    (provider.optString("status") == "revoked" && name in tombstones)
                ) {
                    tombstones += name
                }
            }
        }
    }
    return ConnectionApprovalPlan(
        providerNames = providerNames,
        replace = expected.isNotEmpty(),
        expectedManifestDigests = expected,
        tombstonedNames = tombstones,
    )
}

internal fun interpreterApproveSummary(
    providerId: String,
    name: String?,
    expectedManifestDigest: String,
    replace: Boolean,
    tombstoned: Boolean,
): String {
    val label =
        name?.let(::sanitizeUntrusted)?.takeIf { it.isNotEmpty() }?.let { "「$it」" }.orEmpty()
    val lines = mutableListOf(
        "Interpreter Provider $providerId$label を承認 — expected_manifest_digest=$expectedManifestDigest replace=$replace",
    )
    if (replace) lines += "既存の承認済み Provider を置き換えます"
    if (tombstoned) lines += APPROVE_TOMBSTONE_NOTICE
    return lines.joinToString("\n")
}

internal fun interpreterRevokeSummary(providerId: String, name: String?): String {
    val label =
        name?.let(::sanitizeUntrusted)?.takeIf { it.isNotEmpty() }?.let { "「$it」" }.orEmpty()
    return "Interpreter Provider $providerId$label を revoke — 名前${label}に tombstone が立ち、同名の再登録は所有者承認待ち (pending) になります"
}
