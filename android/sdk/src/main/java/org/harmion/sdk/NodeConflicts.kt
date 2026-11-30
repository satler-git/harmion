package org.harmion.sdk

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent

/**
 * Contract for opening the node app's conflict resolution screen.
 *
 * Resolution stays in the node app (D-42). A caller passes only a Content ID:
 * no edit or manage token crosses the app boundary. See
 * `docs/apps/node/design.md` for the provider side.
 */
object NodeConflicts {
    /** Exported action handled by the node app's main activity. */
    const val ACTION_OPEN = "org.harmion.android.action.OPEN_CONFLICTS"

    /** Optional 64-hex Content ID; without it the node app opens the conflict list. */
    const val EXTRA_CONTENT_ID = "content_id"

    private val CONTENT_ID = Regex("^[0-9a-fA-F]{64}$")

    /**
     * Starts the node app on its conflict list, or on [contentId]'s detail when it
     * is a valid Content ID. Returns false when the node app cannot be opened.
     */
    fun open(context: Context, contentId: String? = null): Boolean {
        val intent =
            Intent(ACTION_OPEN)
                .addCategory(Intent.CATEGORY_DEFAULT)
                .setPackage(NodeClient.NODE_PACKAGE)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (contentId != null && CONTENT_ID.matches(contentId)) {
            intent.putExtra(EXTRA_CONTENT_ID, contentId)
        }
        return try {
            context.startActivity(intent)
            true
        } catch (_: ActivityNotFoundException) {
            false
        } catch (_: SecurityException) {
            false
        }
    }
}
