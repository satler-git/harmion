package org.harmion.android.owner

import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.harmion.android.core.NodeRuntimeController
import org.harmion.sdk.AdminRequests
import org.harmion.sdk.HarmionAdminClient
import org.json.JSONObject

/**
 * Runs node App API operations with an owner assertion when the node enforces
 * owner approval.
 *
 * Management access alone is not enough for owner-required operations; the node
 * issues a single-use challenge, the app shows a biometric prompt, signs the
 * canonical statement with the Keystore-wrapped owner seed, and submits the
 * SSHSIG. When enforcement is off (no owner enrolled) the plain call is used, so
 * first-run onboarding keeps working.
 */
class OwnerAdmin(
    private val controller: NodeRuntimeController,
    private val keys: OwnerKeyStore,
) {
    suspend fun call(
        admin: HarmionAdminClient,
        activity: FragmentActivity?,
        operation: String,
        body: ByteArray,
        targetHex: String = "",
    ): JSONObject =
        withContext(Dispatchers.IO) {
            val enforced = runCatching { admin.ownerStatus().optBoolean("enforce") }.getOrDefault(false)
            if (!enforced) return@withContext admin.call(operation, body)
            val screen =
                activity
                    ?: throw IllegalStateException("所有者承認にはアプリの画面が必要です")
            if (!keys.hasKey) {
                throw IllegalStateException("所有者キーが登録されていません。設定から登録してください。")
            }
            val challenge = admin.ownerChallenge(operation, body, targetHex)
            val seed = keys.unlock(screen) ?: throw IllegalStateException("所有者キーを復号できません")
            try {
                val signed = controller.ownerSign(seed, challenge.getString("statement"))
                admin.callWithOwner(
                    operation,
                    body,
                    challenge.getString("challenge"),
                    signed.getString("signature"),
                )
            } finally {
                // The seed is a Swift String; there is no zeroize on this side.
                // The native signer drops its copy immediately after signing.
                @Suppress("UNUSED_EXPRESSION") seed
            }
        }

    suspend fun approveNode(
        admin: HarmionAdminClient,
        activity: FragmentActivity?,
        registration: ByteArray,
    ): JSONObject = call(admin, activity, "approve", registration)

    suspend fun decideConnection(
        admin: HarmionAdminClient,
        activity: FragmentActivity?,
        connectionId: String,
        allow: Boolean,
        expiresAt: String? = null,
        replace: Boolean = false,
        expectedManifestDigests: Map<String, String>? = null,
    ): JSONObject =
        call(
            admin,
            activity,
            "connect-approve",
            AdminRequests.connectionApproval(
                connectionId = connectionId,
                allow = allow,
                replace = replace,
                expiresAt = expiresAt,
                expectedManifestDigests = expectedManifestDigests,
            )
                .toString()
                .toByteArray(Charsets.UTF_8),
        )

    suspend fun interpreterApprove(
        admin: HarmionAdminClient,
        activity: FragmentActivity?,
        providerId: String,
        expectedManifestDigest: String,
        replace: Boolean = false,
    ): JSONObject =
        call(
            admin,
            activity,
            "interpreter-approve",
            AdminRequests.interpreterApprove(providerId, expectedManifestDigest, replace)
                .toString()
                .toByteArray(Charsets.UTF_8),
            targetHex = providerId,
        )

    suspend fun interpreterRevoke(
        admin: HarmionAdminClient,
        activity: FragmentActivity?,
        providerId: String,
    ): JSONObject =
        call(
            admin,
            activity,
            "interpreter-revoke",
            AdminRequests.interpreterRevoke(providerId)
                .toString()
                .toByteArray(Charsets.UTF_8),
            targetHex = providerId,
        )
}
